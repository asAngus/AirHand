//! 被控端的端到端身份和授权（协议见 `airhand_proto::handshake`）：本机的身份密钥、配对码、配对过的控制端。
//!
//! * 每个中转地址和局域网入口各有一份身份和配对记录。仅观看等本机策略仍对所有入口生效；
//! * 配对的规则（没配对过的都要配对码、连错几次暂停、换码之后旧握手作废）和 Android 共用，在
//!   [`airhand_link::host::pairing`]；这里只管保存到哪里、托盘里显示什么；
//! * 更换控制码时配对码也换一个、配对过的控制端全部忘掉（见 [`DesktopGate::reset`]）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use tokio::sync::watch;

use airhand_link::host::{Admitted, Gate, Pairing, PairingState, PairingStore};
use airhand_link::secure::{Identity, PairingAttempt, hex};
use airhand_proto::handshake::{PublicKey, SessionMode};
use tracing::{info, warn};

use crate::config;
use crate::status::StatusHub;

static VIEW_ONLY: LazyLock<watch::Sender<bool>> =
    LazyLock::new(|| watch::Sender::new(config::settings().host_view_only));

pub struct DesktopGate {
    server: String,
    identity: Identity,
    pairing: Pairing,
    unsaved: Arc<AtomicBool>,
    hub: StatusHub,
}

/// A temporary code is consumed before platform confirmation. Hold protection
/// independently of controller rows, which can be removed early on disconnect.
struct GuestGuard(StatusHub);

impl Drop for GuestGuard {
    fn drop(&mut self) {
        self.0.send_modify(|s| s.host.guest_sessions -= 1);
    }
}

/// 配对状态写进 config.toml，托盘里显示配对码、暂停了没有、配对过几个
struct ConfigStore {
    hub: StatusHub,
    server: String,
    identity: Identity,
    unsaved: Arc<AtomicBool>,
}

impl PairingStore for ConfigStore {
    fn grant_epoch(&self) -> Option<u64> {
        self.hub.grant_epoch()
    }

    fn changed(&self, state: &PairingState) {
        let result = config::save_security(&self.server, self.identity.private(), state);
        if let Err(e) = &result {
            warn!("can't save the pairing state: {e:#}");
        }
        self.unsaved.store(result.is_err(), Ordering::Release);
    }

    fn display(&self, state: &PairingState, temporary: Option<&str>) {
        publish(
            &self.hub,
            &self.server,
            state,
            temporary,
            self.unsaved.load(Ordering::Acquire),
        );
    }
}

fn publish(
    hub: &StatusHub,
    server: &str,
    state: &PairingState,
    temporary: Option<&str>,
    unsaved: bool,
) {
    let pairing = Some(temporary.unwrap_or(&state.code).to_owned());
    let (locked, paired) = (state.locked, state.paired.len());
    hub.send_if_modified(|s| {
        let (code, paused, count, dirty, one_time) = if server == airhand_link::lan::NAMESPACE {
            let lan = &mut s.host.lan;
            if !lan.settings.enabled {
                return false;
            }
            (
                &mut lan.pairing,
                &mut lan.pairing_locked,
                &mut lan.paired,
                &mut lan.pairing_unsaved,
                &mut lan.pairing_temporary,
            )
        } else if let Some(r) = s
            .host
            .relays
            .iter_mut()
            .find(|r| r.relay.enabled && r.relay.choice.server == server)
        {
            (
                &mut r.pairing,
                &mut r.pairing_locked,
                &mut r.paired,
                &mut r.pairing_unsaved,
                &mut r.pairing_temporary,
            )
        } else {
            return false;
        };
        let changed =
            *code != pairing || *paused != locked || *count != paired || *dirty != unsaved;
        let changed = changed || *one_time != temporary.is_some();
        *one_time = temporary.is_some();
        *dirty = unsaved;
        *code = pairing;
        *paused = locked;
        *count = paired;
        changed
    });
}

impl DesktopGate {
    /// 读出 config.toml 里的身份、配对码、配对过的控制端；没有的生成并保存（写不进去的只在这次运行里有效）
    pub(super) fn load(hub: StatusHub, server: String, saved: config::HostSecurity) -> Arc<Self> {
        let identity = match saved.key {
            Some(k) => Identity::from_private(k),
            None => {
                let id = Identity::generate();
                info!(key = %hex(id.public()), "created this computer's end-to-end identity");
                id
            }
        };
        let unsaved = Arc::new(AtomicBool::new(false));
        let pairing = Pairing::new(
            // A new identity starts with a fresh code and no inherited grants.
            saved.key.map(|_| saved.pairing),
            ConfigStore {
                hub: hub.clone(),
                server: server.clone(),
                identity: identity.clone(),
                unsaved: unsaved.clone(),
            },
        );
        Arc::new(Self {
            server,
            identity,
            pairing,
            unsaved,
            hub,
        })
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    #[cfg(target_os = "linux")]
    pub(super) fn status(&self) -> StatusHub {
        self.hub.clone()
    }

    pub(super) fn public_key(&self) -> PublicKey {
        *self.identity.public()
    }

    pub(super) fn publish(&self) {
        self.pairing.publish();
    }

    pub(super) fn temporary_pairing(&self, enabled: bool) {
        if self.hub.borrow().guest_active() {
            return;
        }
        self.pairing.set_temporary(enabled);
    }

    pub(super) fn expire_temporary(&self) {
        self.pairing.expire_temporary();
    }

    pub(super) fn needs_save(&self) -> bool {
        self.unsaved.load(Ordering::Acquire)
    }

    pub(super) fn retry_save(&self) {
        if self.needs_save() {
            self.pairing.persist();
        }
    }

    #[cfg(test)]
    pub(super) fn security(&self) -> config::HostSecurity {
        config::HostSecurity {
            key: Some(*self.identity.private()),
            pairing: self.pairing.state(),
        }
    }

    /// 本机用户换一个配对码（托盘菜单）：暂停的配对也随之恢复。配对过的控制端不受影响
    pub fn new_pairing_code(&self) {
        if self.hub.borrow().guest_active() {
            return;
        }
        self.pairing.new_code();
    }

    /// 忘掉所有配对过的控制端（托盘菜单）：它们下次要重新输入配对码
    pub fn forget_paired(&self) {
        if self.hub.borrow().guest_active() {
            return;
        }
        self.pairing.forget();
    }

    /// 更换控制码：配对码也换一个，配对过的控制端全部忘掉
    pub fn reset(&self) {
        self.pairing.reset();
    }

    pub(super) fn view_only_enabled() -> bool {
        *VIEW_ONLY.borrow()
    }

    pub(crate) fn set_view_only(hub: &StatusHub, on: bool) {
        match config::save_host_view_only(on) {
            Ok(()) => {
                VIEW_ONLY.send_replace(on);
                if on {
                    // 也结束断线后保留、没有活动会话的终端。
                    super::terminal::kill_all();
                }
            }
            Err(e) => warn!("can't change view-only access: {e:#}"),
        }
        hub.send_modify(|s| s.host.view_only = Some(*VIEW_ONLY.borrow()));
    }

    pub fn mode_changed(&self, session_id: u64, view_only: bool) {
        self.hub.send_modify(|s| {
            if let Some(c) = s
                .host
                .controllers
                .iter_mut()
                .find(|c| c.relay == self.server && c.session_id == session_id)
            {
                c.view_only = view_only;
            }
        });
    }

    /// 会话已经通过认证并开始：只显示加密握手中确认过的名称。服务器的 Incoming 不发布到列表。
    pub fn admitted(&self, session_id: u64, ip: std::net::IpAddr, a: &Admitted) {
        self.hub.send_modify(|s| {
            s.host.controllers.push(crate::status::Controller {
                relay: self.server.clone(),
                session_id,
                os: a.os.clone(),
                used_pairing: a.admission != airhand_link::secure::Admission::Known,
                temporary: a.admission == airhand_link::secure::Admission::Temporary,
                admitted_ms: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |time| time.as_millis() as i64),
                peer: airhand_proto::signal::Peer {
                    name: a.name.clone(),
                    ip,
                },
                safety: Some(a.safety.clone()),
                terminal: a.mode == SessionMode::Terminal,
                application: a.mode == SessionMode::Application,
                extension: matches!(a.mode, SessionMode::Extension { .. }),
                view_only: a.mode == SessionMode::ViewOnly,
            });
        });
    }
}

impl Gate for DesktopGate {
    fn protect_guest(&self) -> Option<Box<dyn Send + Sync>> {
        self.hub.send_modify(|s| s.host.guest_sessions += 1);
        Some(Box::new(GuestGuard(self.hub.clone())))
    }

    fn view_only(&self) -> watch::Receiver<bool> {
        VIEW_ONLY.subscribe()
    }

    fn identity(&self) -> Identity {
        self.identity.clone()
    }

    fn begin_pairing(&self) -> Option<Box<dyn PairingAttempt + '_>> {
        self.pairing.begin()
    }

    fn is_known(&self, key: &PublicKey) -> bool {
        self.pairing.is_known(key)
    }

    /// 远程终端：本机用户没关掉就提供（见 `runtime::terminal`）
    fn terminal(&self) -> bool {
        super::terminal::allowed()
    }

    fn extension(&self) -> bool {
        super::virtual_display::available()
    }

    #[cfg(windows)]
    fn application(&self) -> bool {
        super::capture::window::supported()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_link::host::pairing::MAX_FAILURES;

    fn gate(hub: &StatusHub, server: &str) -> Arc<DesktopGate> {
        let relay = config::HostRelay {
            choice: config::ServerChoice::new(server, "").unwrap(),
            enabled: true,
        };
        hub.send_modify(|s| s.host.relays.push(crate::status::RelayStatus::new(relay)));
        DesktopGate::load(hub.clone(), server.to_owned(), Default::default())
    }

    #[test]
    fn guest_blocks_other_grants_and_stale_handshakes_but_keeps_existing_trust() {
        let text = "autostart = false\n[[relays]]\nserver = 'a:4433'\nfingerprint = ''\nenabled = true\n[[relays]]\nserver = 'b:4433'\nfingerprint = ''\nenabled = true\n";
        config::tests::with_file(text, |_| {
            let hub = crate::status::new_hub();
            let a = gate(&hub, "a:4433");
            let b = gate(&hub, "b:4433");
            let known = *Identity::generate().public();
            assert!(b.begin_pairing().unwrap().complete(known, "known"));
            let before = b.pairing.state();
            let persisted = config::tests::saved()[1].security.pairing.clone();
            let lan = DesktopGate::load(
                hub.clone(),
                airhand_link::lan::NAMESPACE.into(),
                b.security(),
            );
            let pending = b.begin_pairing().unwrap();
            let late = lan.begin_pairing().unwrap();
            a.temporary_pairing(true);
            let guest = *Identity::generate().public();
            let attempt = a.begin_pairing().unwrap();
            assert!(attempt.temporary());
            let lease = a.protect_guest().unwrap();
            assert!(attempt.complete(guest, "guest"));
            assert!(hub.borrow().guest_active());
            assert!(!a.is_known(&guest));
            assert!(b.is_known(&known));
            assert!(
                [&a, &b, &lan]
                    .into_iter()
                    .all(|g| g.begin_pairing().is_none())
            );
            assert!(!pending.complete(guest, "denied"));
            b.new_pairing_code();
            b.forget_paired();
            b.temporary_pairing(true);
            assert_eq!(b.pairing.state(), before);
            assert!(!hub.borrow().host.relays[1].pairing_temporary);
            let second = b.protect_guest().unwrap();
            drop(lease);
            assert!(hub.borrow().guest_active());
            drop(second);
            assert!(!hub.borrow().guest_active());
            assert!(!late.complete(guest, "also denied after the guest left"));
            assert!(b.is_known(&known) && !lan.is_known(&guest));
            assert_eq!(config::tests::saved()[1].security.pairing, persisted);
            assert!(
                b.begin_pairing()
                    .unwrap()
                    .complete(guest, "new authorized attempt")
            );
        });
    }

    #[test]
    fn temporary_pairing_publishes_only_the_active_code_and_never_saves_the_guest() {
        let text =
            "autostart = false\n[[relays]]\nserver = 'a:4433'\nfingerprint = ''\nenabled = true\n";
        config::tests::with_file(text, |_| {
            let hub = crate::status::new_hub();
            let gate = gate(&hub, "a:4433");
            let original = gate.pairing.state();
            gate.temporary_pairing(true);
            let guest = *Identity::generate().public();
            let attempt = gate.begin_pairing().unwrap();
            assert_ne!(attempt.code(), original.code);
            gate.pairing.persist();
            {
                let view = hub.borrow();
                let relay = &view.host.relays[0];
                assert!(relay.pairing_temporary);
                assert_eq!(relay.pairing.as_deref(), Some(attempt.code()));
            }
            assert_eq!(config::tests::saved().remove(0).security.pairing, original);
            assert!(attempt.complete(guest, "guest"));
            assert!(!gate.is_known(&guest));
            assert_eq!(config::tests::saved().remove(0).security.pairing, original);
            let view = hub.borrow();
            let relay = &view.host.relays[0];
            assert!(!relay.pairing_temporary);
            assert_eq!(relay.pairing.as_deref(), Some(original.code.as_str()));
        });
    }

    #[test]
    fn failed_initial_save_retries_identity_and_grants_in_one_edit() {
        let text =
            "autostart = false\n[[relays]]\nserver = 'a:4433'\nfingerprint = ''\nenabled = true\n";
        config::tests::with_file(text, |path| {
            std::fs::write(path, "invalid = [").unwrap();
            let hub = crate::status::new_hub();
            let gate = gate(&hub, "a:4433");
            assert!(gate.needs_save());
            let key = *Identity::generate().public();
            assert!(gate.begin_pairing().unwrap().complete(key, "PC"));
            std::fs::write(path, text).unwrap();
            gate.retry_save();
            let loaded = config::tests::saved().remove(0).security;
            let reopened = DesktopGate::load(hub, "a:4433".into(), loaded);
            assert_eq!(reopened.public_key(), gate.public_key());
            assert_eq!(reopened.pairing.state().code, gate.pairing.state().code);
            assert!(reopened.is_known(&key));
            assert!(!gate.needs_save());
        });
    }

    #[test]
    fn revocation_survives_a_failed_write_and_retries_the_latest_state() {
        let server = "a:4433";
        config::tests::with_file(
            "autostart = false\n[[relays]]\nserver = 'a:4433'\nfingerprint = ''\nenabled = true\n",
            |path| {
                let hub = crate::status::new_hub();
                let gate = gate(&hub, server);
                let key = *Identity::generate().public();
                assert!(gate.begin_pairing().unwrap().complete(key, "PC"));
                let previous = std::fs::read(path).unwrap();
                std::fs::write(path, "invalid = [").unwrap();
                gate.forget_paired();
                assert!(!gate.is_known(&key));
                assert!(hub.borrow().host.relays[0].pairing_unsaved);
                gate.new_pairing_code();
                std::fs::write(path, previous).unwrap();
                gate.retry_save();
                assert!(!hub.borrow().host.relays[0].pairing_unsaved);
                let loaded = config::tests::saved().remove(0);
                assert_eq!(loaded.security.pairing, gate.security().pairing);
                assert!(loaded.security.pairing.paired.is_empty());
            },
        );
    }

    /// 名额被占满时，真的握手也被拒绝，控制端不会出现在托盘的列表里；名额放掉之后暂停配对，托盘里看得到
    #[tokio::test]
    async fn reserved_pairing_budget_rejects_a_real_handshake_without_publishing_a_controller() {
        use airhand_link::secure::{
            InitiatorParams, ResponderParams, controller_intro, initiate, respond,
        };
        let hub = crate::status::new_hub();
        let gate = gate(&hub, "a:4433");
        let reserved: Vec<_> = (0..MAX_FAILURES)
            .map(|_| gate.begin_pairing().unwrap())
            .collect();
        let code = reserved[0].code().to_string();
        assert_eq!(
            hub.borrow().host.relays[0].pairing.as_deref(),
            Some(code.as_str())
        );
        let me = Identity::generate();
        let intro = controller_intro(
            "unverified",
            "test",
            Default::default(),
            false,
            Vec::new(),
            false,
        );
        let (a, b) = tokio::io::duplex(65536);
        let (mut ar, mut aw) = tokio::io::split(a);
        let (br, mut bw) = tokio::io::split(b);
        let (initiator, init) = initiate(InitiatorParams {
            code: 123456,
            me: &me,
            host_key: None,
            pairing: Some(&code),
            intro: &intro,
        })
        .unwrap();
        let (controller, host) = tokio::join!(
            initiator.finish(&mut ar, &mut aw),
            respond(
                &init,
                &mut bw,
                async { Ok(br) },
                ResponderParams {
                    code: 123456,
                    gate: &*gate
                }
            ),
        );
        let error = controller
            .err()
            .expect("a sixth concurrent attempt must be refused");
        assert_eq!(
            error.downcast_ref::<airhand_link::Problem>(),
            Some(&airhand_link::Problem::PairingUnavailable)
        );
        assert!(host.is_err());
        assert!(hub.borrow().host.controllers.is_empty());
        drop(reserved);
        assert!(hub.borrow().host.relays[0].pairing_locked);
        gate.new_pairing_code();
        assert!(!hub.borrow().host.relays[0].pairing_locked);
    }

    /// 托盘里的配对过几个跟着变；更换控制码时全部忘掉
    #[test]
    fn the_tray_follows_the_pairing_state() {
        let hub = crate::status::new_hub();
        let other = gate(&hub, "b:4433");
        let gate = gate(&hub, "a:4433");
        assert_ne!(other.identity().public(), gate.identity().public());
        let key = *Identity::generate().public();
        assert!(gate.begin_pairing().unwrap().complete(key, "PC"));
        assert!(gate.is_known(&key));
        assert!(!other.is_known(&key));
        assert_eq!(hub.borrow().host.relays[1].paired, 1);
        for _ in 0..MAX_FAILURES {
            drop(other.begin_pairing().unwrap());
        }
        assert!(hub.borrow().host.relays[0].pairing_locked);
        assert!(!hub.borrow().host.relays[1].pairing_locked);
        gate.reset();
        assert!(!gate.is_known(&key));
        assert_eq!(hub.borrow().host.relays[1].paired, 0);
        assert!(hub.borrow().host.relays[0].pairing_locked);
    }
}
