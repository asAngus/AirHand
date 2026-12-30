//! 被控端的配对（协议见 `airhand_proto::handshake` 的"配对"）：配对码、配对过的控制端、未成功尝试的预算。
//!
//! 桌面版和 Android 共用这一份，保存在哪里由平台决定（[`PairingStore`]：桌面版写 config.toml，Android 交给 Kotlin）：
//!
//! * 没配对过的控制端都要输入配对码（只凭控制码不行：服务器知道所有控制码）。配对码显示在本机上
//!   （桌面的托盘菜单、手机的"共享本机"页），从不经过服务器；
//! * 每次配对握手开始时先占一个名额：未成功的尝试（输错、中断、超时）加上在途的，最多 [`MAX_FAILURES`] 次。
//!   用完了就暂停配对（`locked`，保存下来，重启之后也一样），本机用户换一个配对码才恢复：中间人（包括中转服务器）
//!   一共只能猜这么几次；
//! * 换配对码、忘掉配对过的控制端之后，之前开始的握手不能再记住控制端（代际）；
//! * 更换控制码时配对码也换一个、配对过的控制端全部忘掉（[`Pairing::reset`]）。

use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use airhand_proto::handshake::PublicKey;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::secure::{PairingAttempt, hex, unhex32};

/// 未成功和在途的配对尝试合计上限
pub const MAX_FAILURES: u32 = 5;

/// 最多记住这么多个配对过的控制端（再多就忘掉最早的）
pub const MAX_PAIRED: usize = 64;

/// 配对过的控制端的名称最多这么多个字符
const MAX_NAME: usize = 64;

/// 配对过的一个控制端
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paired {
    /// 公钥（64 位小写十六进制）
    pub key: String,
    /// 它配对时报的名称
    pub name: String,
    /// 配对的时间（Unix 毫秒）
    pub since: i64,
}

/// 要保存、要显示的配对状态
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PairingState {
    /// 配对码（[`airhand_proto::PAIRING_DIGITS`] 位数字）
    pub code: String,
    /// 有人多次输错，暂停了配对：本机用户换一个配对码才恢复
    pub locked: bool,
    pub paired: Vec<Paired>,
}

/// 配对状态保存在哪里、显示在哪里（各平台实现）
pub trait PairingStore: Send + Sync + 'static {
    /// 配对状态变了：保存下来，刷新界面。在配对状态的锁里调用，保存的顺序和变化的顺序一致；
    /// 不要在这里回头调用 [`Pairing`]。保存失败也不能撤销本次运行里的授权变更。
    fn changed(&self, state: &PairingState);

    /// Local UI only. The temporary code must never enter the persisted state.
    /// Like changed(), this runs under the pairing lock.
    fn display(&self, _state: &PairingState, _temporary: Option<&str>) {}

    /// A shared desktop can suspend new grants on *all* of its endpoints.
    /// Any change invalidates attempts that predate that suspension.
    fn grant_epoch(&self) -> Option<u64> {
        Some(0)
    }
}

pub struct Pairing {
    state: Mutex<Inner>,
    store: Box<dyn PairingStore>,
}

const TEMPORARY_TTL: Duration = Duration::from_secs(5 * 60);

struct Temporary {
    code: String,
    started: Instant,
    wall: SystemTime,
}

impl Temporary {
    fn expired(&self) -> bool {
        // Also count time asleep on platforms that suspend the monotonic clock.
        self.started.elapsed() >= TEMPORARY_TTL
            || !self
                .wall
                .elapsed()
                .is_ok_and(|elapsed| elapsed < TEMPORARY_TTL)
    }
}

struct Inner {
    saved: PairingState,
    // A mode change invalidates submissions but does not release reserved
    // attempts or reset the failure budget as a permanent rotation would.
    temporary: Option<Temporary>,
    revision: u64,
    /// 未成功几次（配对成功、换配对码时清零；不保存：重启之后从零数，但暂停是保存的）
    failures: u32,
    /// 在途的尝试
    pending: u32,
    /// 换配对码、忘掉配对过的控制端时加一：之前开始的尝试不能再提交
    generation: u64,
}

/// 新的配对码：[`airhand_proto::PAIRING_DIGITS`] 位随机数字
fn new_code() -> String {
    format!("{:06}", rand::random_range(0..1_000_000u32))
}

fn rotated_code(st: &Inner) -> String {
    loop {
        let code = new_code();
        if code != st.saved.code && !st.temporary.as_ref().is_some_and(|t| t.code == code) {
            return code;
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// 保存过的配对状态，去掉不对的：配对码不对就没有（[`Pairing::new`] 换一个新的），公钥不对的控制端去掉
fn sanitize(saved: Option<PairingState>) -> (Option<String>, bool, Vec<Paired>) {
    let Some(s) = saved else {
        return (None, false, Vec::new());
    };
    let code = airhand_proto::parse_pairing(&s.code);
    let mut paired: Vec<Paired> = s
        .paired
        .into_iter()
        .filter_map(|p| {
            let key = p.key.trim().to_ascii_lowercase();
            unhex32(&key)?;
            Some(Paired {
                key,
                name: p.name.chars().take(MAX_NAME).collect(),
                since: p.since,
            })
        })
        .collect();
    let extra = paired.len().saturating_sub(MAX_PAIRED);
    paired.drain(..extra);
    (code, s.locked, paired)
}

impl Pairing {
    /// `saved`：上次保存的。没有、或者配对码不对时生成一个新的配对码（并保存）
    pub fn new(saved: Option<PairingState>, store: impl PairingStore) -> Self {
        let (code, locked, paired) = sanitize(saved);
        let fresh = code.is_none();
        let pairing = Self {
            state: Mutex::new(Inner {
                saved: PairingState {
                    code: code.unwrap_or_else(new_code),
                    // 新的配对码不会是暂停的
                    locked: locked && !fresh,
                    paired,
                },
                temporary: None,
                revision: 0,
                failures: 0,
                pending: 0,
                generation: 0,
            }),
            store: Box::new(store),
        };
        if fresh {
            let st = pairing.lock();
            pairing.save(&st);
        }
        pairing
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 现在的配对状态
    pub fn state(&self) -> PairingState {
        self.lock().saved.clone()
    }

    /// Serialize a retry with live edits. Never write a queued copy of an
    /// earlier list after an intervening revocation.
    pub fn persist(&self) {
        let mut st = self.lock();
        self.expire(&mut st);
        self.save(&st);
    }

    fn save(&self, st: &Inner) {
        self.store.changed(&st.saved);
        self.show(st);
    }

    fn show(&self, st: &Inner) {
        self.store
            .display(&st.saved, st.temporary.as_ref().map(|t| t.code.as_str()));
    }

    pub fn publish(&self) {
        let mut st = self.lock();
        self.expire(&mut st);
        self.show(&st);
    }

    fn clear_temporary(&self, st: &mut Inner) {
        if st.temporary.take().is_some() {
            st.revision += 1;
            self.show(st);
        }
    }

    fn expire(&self, st: &mut Inner) {
        if st.temporary.as_ref().is_some_and(Temporary::expired) {
            self.clear_temporary(st);
        }
    }

    /// Refresh idle UI without blocking other registrations on a disk write.
    /// begin and complete always enforce the deadline themselves.
    pub fn expire_temporary(&self) {
        if let Ok(mut st) = self.state.try_lock() {
            self.expire(&mut st);
        }
    }

    /// Temporarily replace the code for new controllers only. Neither
    /// repeated requests nor cancellation can reset a lockout or a guess.
    pub fn set_temporary(&self, enabled: bool) {
        let mut st = self.lock();
        self.expire(&mut st);
        if !enabled {
            self.clear_temporary(&mut st);
        } else if !st.saved.locked && st.temporary.is_none() {
            let mut code = new_code();
            while code == st.saved.code {
                code = new_code();
            }
            st.temporary = Some(Temporary {
                code,
                started: Instant::now(),
                wall: SystemTime::now(),
            });
            st.revision += 1;
            self.show(&st);
        }
    }

    /// 本机用户换一个配对码：暂停的配对也随之恢复，之前开始的配对作废。配对过的控制端不受影响
    pub fn new_code(&self) {
        let mut st = self.lock();
        st.saved.code = rotated_code(&st);
        st.temporary = None;
        st.saved.locked = false;
        st.failures = 0;
        st.pending = 0;
        st.generation += 1;
        self.save(&st);
        info!("new pairing code");
    }

    /// 忘掉所有配对过的控制端：它们下次要重新输入配对码
    pub fn forget(&self) {
        let mut st = self.lock();
        st.saved.paired.clear();
        // Invalidate in-flight attempts without refunding the failure budget.
        st.temporary = None;
        st.revision += 1;
        self.save(&st);
        info!("forgot all paired controllers");
    }

    /// 更换控制码：配对码也换一个，配对过的控制端全部忘掉
    pub fn reset(&self) {
        let mut st = self.lock();
        st.saved = PairingState {
            code: rotated_code(&st),
            locked: false,
            paired: Vec::new(),
        };
        st.temporary = None;
        st.failures = 0;
        st.pending = 0;
        st.generation += 1;
        self.save(&st);
        info!("new pairing code, forgot all paired controllers");
    }

    /// 原子地占一个配对名额；暂停了、预算用完了为 `None`（见 [`crate::secure::Gate::begin_pairing`]）
    pub fn begin(&self) -> Option<Box<dyn PairingAttempt + '_>> {
        let mut st = self.lock();
        self.expire(&mut st);
        let epoch = self.store.grant_epoch()?;
        if st.saved.locked || st.failures + st.pending >= MAX_FAILURES {
            return None;
        }
        st.pending += 1;
        Some(Box::new(Attempt {
            pairing: self,
            code: st
                .temporary
                .as_ref()
                .map_or(&st.saved.code, |t| &t.code)
                .clone(),
            generation: st.generation,
            revision: st.revision,
            epoch,
            temporary: st.temporary.is_some(),
            completed: false,
        }))
    }

    /// 这个控制端配对过
    pub fn is_known(&self, key: &PublicKey) -> bool {
        let k = hex(key);
        self.lock().saved.paired.iter().any(|p| p.key == k)
    }

    #[cfg(test)]
    fn pending(&self) -> u32 {
        self.lock().pending
    }
}

struct Attempt<'a> {
    pairing: &'a Pairing,
    code: String,
    generation: u64,
    revision: u64,
    epoch: u64,
    temporary: bool,
    completed: bool,
}

impl PairingAttempt for Attempt<'_> {
    fn code(&self) -> &str {
        &self.code
    }

    fn temporary(&self) -> bool {
        self.temporary
    }

    fn complete(mut self: Box<Self>, key: PublicKey, name: &str) -> bool {
        let mut st = self.pairing.lock();
        self.pairing.expire(&mut st);
        if st.generation != self.generation
            || st.revision != self.revision
            || st.temporary.is_some() != self.temporary
            || (!self.temporary && self.pairing.store.grant_epoch() != Some(self.epoch))
            || st.saved.locked
        {
            return false;
        }
        st.pending -= 1;
        self.completed = true;
        if self.temporary {
            // Authorize only this successful handshake. No remembered key,
            // no change to existing pairings, no reset of previous failures.
            self.pairing.clear_temporary(&mut st);
            return true;
        }
        let k = hex(&key);
        let paired = &mut st.saved.paired;
        paired.retain(|p| p.key != k);
        paired.push(Paired {
            key: k,
            name: name.chars().take(MAX_NAME).collect(),
            since: now_ms(),
        });
        let extra = paired.len().saturating_sub(MAX_PAIRED);
        paired.drain(..extra);
        st.failures = 0;
        self.pairing.save(&st);
        true
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let mut st = self.pairing.lock();
        if st.generation != self.generation {
            return;
        }
        st.pending -= 1;
        st.failures += 1;
        warn!(failures = st.failures, "a pairing attempt did not complete");
        if st.failures >= MAX_FAILURES && !st.saved.locked {
            st.saved.locked = true;
            st.temporary = None;
            self.pairing.save(&st);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secure::Identity;
    use std::sync::Arc;

    /// 记下每次保存的状态
    #[derive(Clone, Default)]
    struct Saved(Arc<Mutex<Vec<PairingState>>>);

    impl PairingStore for Saved {
        fn changed(&self, state: &PairingState) {
            self.0.lock().unwrap().push(state.clone());
        }
    }

    impl Saved {
        fn last(&self) -> PairingState {
            self.0.lock().unwrap().last().cloned().unwrap()
        }
        fn count(&self) -> usize {
            self.0.lock().unwrap().len()
        }
    }

    fn key() -> PublicKey {
        *Identity::generate().public()
    }

    /// 第一次没有配对码：生成一个并保存；保存过的照样用，不对的去掉
    #[test]
    fn loads_or_creates_the_state() {
        let store = Saved::default();
        let p = Pairing::new(None, store.clone());
        assert_eq!(store.count(), 1);
        assert_eq!(store.last(), p.state());
        assert_eq!(p.state().code.len(), airhand_proto::PAIRING_DIGITS);

        let good = hex(&key());
        let saved = PairingState {
            code: "482 913".into(),
            locked: true,
            paired: vec![
                Paired {
                    key: good.to_ascii_uppercase(),
                    name: "x".repeat(100),
                    since: 1,
                },
                Paired {
                    key: "not a key".into(),
                    name: "bad".into(),
                    since: 2,
                },
            ],
        };
        let store = Saved::default();
        let p = Pairing::new(Some(saved.clone()), store.clone());
        assert_eq!(store.count(), 0, "nothing changed, nothing to save");
        let s = p.state();
        assert_eq!((s.code.as_str(), s.locked), ("482913", true));
        assert_eq!(s.paired.len(), 1);
        assert_eq!(s.paired[0].key, good);
        assert_eq!(s.paired[0].name.chars().count(), MAX_NAME);
        assert!(p.begin().is_none(), "paused pairing stays paused");

        // 配对码坏了：换一个新的（不暂停），配对过的照样记得
        let p = Pairing::new(
            Some(PairingState {
                code: "12".into(),
                ..saved
            }),
            store.clone(),
        );
        assert!(!p.state().locked);
        assert_eq!(store.last(), p.state());
        assert_eq!(p.state().paired.len(), 1);
    }

    #[test]
    fn wrong_codes_pause_pairing_until_a_new_code() {
        let store = Saved::default();
        let p = Pairing::new(None, store.clone());
        let attempts: Vec<_> = (0..MAX_FAILURES).map(|_| p.begin().unwrap()).collect();
        assert_eq!(attempts[0].code(), p.state().code);
        assert!(
            p.begin().is_none(),
            "in-flight attempts already reserve the budget"
        );
        drop(attempts);
        assert!(p.begin().is_none());
        assert!(p.state().locked);
        assert!(store.last().locked, "the pause is saved");
        p.new_code();
        assert!(!p.state().locked);
        assert!(!store.last().locked);

        // 换配对码、忘掉配对过的、更换控制码之后，之前开始的尝试不能再记住控制端
        let stale = p.begin().unwrap();
        p.new_code();
        let k = key();
        assert!(!stale.complete(k, "stale"));
        assert!(!p.is_known(&k));
        assert!(p.begin().unwrap().complete(k, "PC"));
        assert!(p.is_known(&k));
        assert_eq!(store.last().paired[0].name, "PC");
        let stale = p.begin().unwrap();
        p.forget();
        assert!(!stale.complete(k, "stale"));
        assert!(!p.is_known(&k));
        assert!(p.begin().unwrap().complete(k, "PC"));
        let code = p.state().code;
        let stale = p.begin().unwrap();
        p.reset();
        assert!(!stale.complete(k, "stale"));
        assert!(!p.is_known(&k));
        assert_ne!(p.state().code, code);
        assert_eq!(p.pending(), 0);
        assert!(store.last().paired.is_empty());
    }

    /// 再配对一次不会重复记；记太多了忘掉最早的
    #[test]
    fn paired_controllers_are_deduplicated_and_bounded() {
        let p = Pairing::new(None, Saved::default());
        let first = key();
        assert!(p.begin().unwrap().complete(first, "a"));
        assert!(p.begin().unwrap().complete(first, "b"));
        assert_eq!(p.state().paired.len(), 1);
        assert_eq!(p.state().paired[0].name, "b");
        for _ in 0..MAX_PAIRED {
            assert!(p.begin().unwrap().complete(key(), "x"));
        }
        assert_eq!(p.state().paired.len(), MAX_PAIRED);
        assert!(!p.is_known(&first));
    }

    #[test]
    fn temporary_code_is_single_use_and_never_persisted() {
        let saved = Saved::default();
        let p = Pairing::new(None, saved.clone());
        let known = key();
        assert!(p.begin().unwrap().complete(known, "known"));
        let permanent = p.state();
        let before = p.begin().unwrap();
        p.set_temporary(true);
        assert!(!before.complete(key(), "stale"));
        assert!(p.is_known(&known));
        let first = p.begin().unwrap();
        let other = p.begin().unwrap();
        assert_ne!(first.code(), permanent.code);
        assert_eq!(first.code(), other.code());
        p.persist();
        assert_eq!(saved.last(), permanent);
        let guest = key();
        assert!(first.complete(guest, "guest"));
        assert!(!other.complete(guest, "replay"));
        assert!(!p.is_known(&guest));
        assert!(p.is_known(&known));
        assert_eq!(p.state(), permanent);
        assert_eq!(p.begin().unwrap().code(), permanent.code);
        assert_eq!(saved.last(), permanent);
    }

    #[test]
    fn cancellation_and_expiry_revoke_pending_attempts() {
        for cancel in [true, false] {
            let p = Pairing::new(None, Saved::default());
            let normal = p.state();
            p.set_temporary(true);
            let attempt = p.begin().unwrap();
            if cancel {
                p.set_temporary(false);
            } else {
                p.lock().temporary.as_mut().unwrap().started = Instant::now() - TEMPORARY_TTL;
            }
            assert!(!attempt.complete(key(), "stale"));
            assert_eq!(p.begin().unwrap().code(), normal.code);
            p.set_temporary(true);
            p.lock().temporary.as_mut().unwrap().wall = SystemTime::now() - TEMPORARY_TTL;
            p.expire_temporary();
            assert!(p.lock().temporary.is_none());
        }
    }

    #[test]
    fn temporary_mode_never_refunds_failures_or_bypasses_a_pause() {
        let saved = Saved::default();
        let p = Pairing::new(None, saved.clone());
        let original = p.state().code;
        for _ in 1..MAX_FAILURES {
            drop(p.begin().unwrap());
            p.set_temporary(true);
            p.set_temporary(false);
        }
        p.set_temporary(true);
        assert!(p.begin().unwrap().complete(key(), "guest"));
        let last = p.begin().unwrap();
        p.set_temporary(true);
        assert!(p.begin().is_none());
        drop(last);
        assert!(saved.last().locked);
        assert_eq!(saved.last().code, original);
        assert!(p.lock().temporary.is_none());
        p.set_temporary(true);
        assert!(p.begin().is_none());
        assert!(p.lock().temporary.is_none());
        p.new_code();
        assert!(p.begin().is_some());
    }

    #[tokio::test]
    async fn guest_handshake_cannot_reconnect_with_a_saved_host_key_or_reuse_the_code() {
        use crate::secure::{
            Gate, InitiatorParams, ResponderParams, controller_intro, initiate, respond,
        };

        struct Host(Identity, Pairing);
        impl Gate for Host {
            fn identity(&self) -> Identity {
                self.0.clone()
            }
            fn protect_guest(&self) -> Option<Box<dyn Send + Sync>> {
                Some(Box::new(()))
            }
            fn begin_pairing(&self) -> Option<Box<dyn PairingAttempt + '_>> {
                self.1.begin()
            }
            fn is_known(&self, key: &PublicKey) -> bool {
                self.1.is_known(key)
            }
        }

        async fn connect(host: &Host, guest: &Identity, pairing: Option<&str>) -> bool {
            let temporary = pairing.is_some() && host.1.lock().temporary.is_some();
            let intro = controller_intro("guest", "test", Default::default(), false, vec![], false);
            let (initiator, init) = initiate(InitiatorParams {
                code: 123456,
                me: guest,
                host_key: Some(*host.0.public()),
                pairing,
                intro: &intro,
            })
            .unwrap();
            let (a, b) = tokio::io::duplex(65536);
            let (mut ar, mut aw) = tokio::io::split(a);
            let (mut br, mut bw) = tokio::io::split(b);
            let (controller, receiver) = tokio::join!(
                async move { initiator.finish(&mut ar, &mut aw).await },
                async move {
                    let (mut server, _) = respond(
                        &init,
                        &mut bw,
                        async { Ok(&mut br) },
                        ResponderParams {
                            code: 123456,
                            gate: host,
                        },
                    )
                    .await?;
                    // A known controller sends its first frame only after
                    // respond returns. Keep the stream alive for confirmation.
                    let mut frame = Vec::new();
                    crate::wire::read_frame(&mut br, 1 << 16, &mut frame).await?;
                    server.opener.open(&mut frame)?;
                    let _: airhand_proto::handshake::Confirm =
                        airhand_proto::framing::decode_known(&frame)?;
                    Ok::<_, anyhow::Error>(server)
                },
            );
            assert_eq!(controller.is_ok(), receiver.is_ok());
            if let (Ok(client), Ok(server)) = (&controller, &receiver) {
                assert_eq!(
                    server.admission == crate::secure::Admission::Temporary,
                    temporary
                );
                assert_eq!(client.temporary, temporary);
                assert_eq!(server.guest_guard.is_some(), temporary);
            }
            controller.is_ok()
        }

        let host = Host(Identity::generate(), Pairing::new(None, Saved::default()));
        let regular = host.1.state().code;
        let guest = Identity::generate();
        host.1.set_temporary(true);
        let code = host.1.lock().temporary.as_ref().unwrap().code.clone();
        assert!(connect(&host, &guest, Some(&code)).await);
        assert!(!host.is_known(guest.public()));
        assert!(!connect(&host, &guest, None).await);
        assert!(!connect(&host, &guest, Some(&code)).await);
        assert!(connect(&host, &guest, Some(&regular)).await);
        assert!(host.is_known(guest.public()));

        // The type of the successful attempt, not previous trust, determines
        // how this particular session is handled. Existing grants survive.
        let saved = host.1.state();
        host.1.set_temporary(true);
        let code = host.1.lock().temporary.as_ref().unwrap().code.clone();
        assert!(connect(&host, &guest, Some(&code)).await);
        assert_eq!(host.1.state(), saved);
        assert!(connect(&host, &guest, None).await);
    }
}
