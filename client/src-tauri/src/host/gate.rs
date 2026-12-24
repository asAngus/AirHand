//! 被控端的端到端身份和授权（协议见 `airhand_proto::handshake`）：本机的身份密钥、配对码、配对过的控制端。
//!
//! * 都保存在 config.toml 里（`[host]`、`[[paired]]`，见 [`crate::config`]），身份密钥和配对码加密保存；
//! * 配对的规则（没配对过的都要配对码、连错几次暂停、换码之后旧握手作废）和 Android 共用，在
//!   [`airhand_link::host::pairing`]；这里只管保存到哪里、托盘里显示什么；
//! * 更换控制码时配对码也换一个、配对过的控制端全部忘掉（见 [`DesktopGate::reset`]）。

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

use airhand_link::host::{Admitted, Gate, Pairing, PairingState, PairingStore};
use airhand_link::secure::{Admission, Identity, PairingAttempt, hex};
use airhand_proto::handshake::PublicKey;
use tracing::{info, warn};

use crate::config;
use crate::status::{HostVisit, StatusHub};

static VISIT_SAVE_LOCK: Mutex<()> = Mutex::new(());

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Default)]
struct VisitLog {
    next_id: u64,
    items: Vec<(u64, HostVisit)>,
    active: HashMap<(String, u64), u64>,
}

impl VisitLog {
    fn snapshot(&self) -> Vec<HostVisit> {
        self.items.iter().map(|(_, v)| v.clone()).collect()
    }
}

static VIEW_ONLY: LazyLock<watch::Sender<bool>> =
    LazyLock::new(|| watch::Sender::new(config::settings().host_view_only));

pub struct DesktopGate {
    identity: Identity,
    pairing: Pairing,
    hub: StatusHub,
    visits: Arc<Mutex<VisitLog>>,
}

/// 配对状态写进 config.toml，托盘里显示配对码、暂停了没有、配对过几个
struct ConfigStore(StatusHub);

impl PairingStore for ConfigStore {
    fn changed(&self, state: &PairingState) {
        if let Err(e) = config::save_pairing_state(state) {
            warn!("can't save the pairing state: {e:#}");
        }
        publish(&self.0, state);
    }

    fn temp_changed(&self, temp_code: Option<&str>) {
        publish_temp(&self.0, temp_code);
    }
}

fn publish(hub: &StatusHub, state: &PairingState) {
    let pairing = Some(state.code.clone());
    let (locked, paired) = (state.locked, state.paired.len());
    hub.send_if_modified(|s| {
        let changed =
            s.host.pairing != pairing || s.host.pairing_locked != locked || s.host.paired != paired;
        s.host.pairing = pairing;
        s.host.pairing_locked = locked;
        s.host.paired = paired;
        changed
    });
}

fn publish_temp(hub: &StatusHub, temp_code: Option<&str>) {
    let temp = temp_code.map(str::to_string);
    hub.send_if_modified(|s| {
        let changed = s.host.temp_pairing != temp;
        s.host.temp_pairing = temp;
        changed
    });
}

impl DesktopGate {
    /// 读出 config.toml 里的身份、配对码、配对过的控制端；没有的生成并保存（写不进去的只在这次运行里有效）
    pub fn load(hub: StatusHub) -> Arc<Self> {
        hub.send_modify(|s| s.host.view_only = Some(*VIEW_ONLY.borrow()));
        let saved = config::host_security();
        let identity = match saved.key {
            Some(k) => Identity::from_private(k),
            None => {
                let id = Identity::generate();
                if let Err(e) = config::save_host_key(id.private()) {
                    warn!(
                        "can't save this computer's identity ({e:#}); controllers will see a new one after a restart"
                    );
                }
                info!(key = %hex(id.public()), "created this computer's end-to-end identity");
                id
            }
        };
        let pairing = Pairing::new(Some(saved.pairing), ConfigStore(hub.clone()));
        let state = pairing.state();
        let initial_visits = config::visits();
        info!(key = %hex(identity.public()), paired = state.paired.len(), "host identity loaded");
        publish(&hub, &state);
        let log = VisitLog {
            next_id: 0,
            items: initial_visits
                .iter()
                .enumerate()
                .map(|(i, v)| (i as u64 + 1, v.clone()))
                .collect(),
            active: HashMap::new(),
        };
        let mut log = log;
        log.next_id = log.items.len() as u64;
        hub.send_modify(|s| s.host.visits = initial_visits);
        Arc::new(Self {
            identity,
            pairing,
            hub,
            visits: Arc::new(Mutex::new(log)),
        })
    }

    /// 本机用户换一个永久配对码（托盘菜单）：暂停的配对也随之恢复。配对过的控制端不受影响
    pub fn new_pairing_code(&self) {
        self.pairing.new_code();
    }

    /// 生成或刷新一次性临时配对码（用后自动废弃；若配对已暂停也会顺便恢复）
    pub fn new_temp_pairing_code(&self) {
        self.pairing.new_temp_code();
    }

    /// 立即废弃当前的临时配对码
    pub fn clear_temp_pairing_code(&self) {
        self.pairing.clear_temp_code();
    }

    /// 忘掉所有配对过的控制端（托盘菜单）：它们下次要重新输入配对码
    pub fn forget_paired(&self) {
        self.pairing.forget();
    }

    /// 清空本机被连接历史记录
    pub fn clear_visits(&self) {
        {
            let mut log = self.visits.lock().unwrap_or_else(|e| e.into_inner());
            log.items.clear();
            log.active.clear();
        }
        self.hub.send_modify(|s| s.host.visits.clear());
        self.persist_visits();
    }

    /// 更换控制码：配对码也换一个，配对过的控制端全部忘掉
    pub fn reset(&self) {
        self.pairing.reset();
    }

    pub fn set_view_only(&self, on: bool) {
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
        self.hub
            .send_modify(|s| s.host.view_only = Some(*VIEW_ONLY.borrow()));
    }

    pub fn mode_changed(&self, session_id: u64, view_only: bool) {
        self.hub.send_modify(|s| {
            if let Some(c) = s
                .host
                .controllers
                .iter_mut()
                .find(|c| c.session_id == session_id)
            {
                c.view_only = view_only;
            }
        });
    }

    /// 会话已经通过认证并开始：只显示加密握手中确认过的名称。服务器的 Incoming 不发布到列表。
    pub fn admitted(&self, session_id: u64, server: &str, ip: std::net::IpAddr, a: &Admitted) {
        let visit = HostVisit {
            started_at: now_millis(),
            ended_at: None,
            active: true,
            name: a.name.clone(),
            os: a.os.clone(),
            ip: ip.to_string(),
            key: hex(&a.key),
            safety: a.safety.clone(),
            server: server.to_string(),
            terminal: a.mode == airhand_proto::handshake::SessionMode::Terminal,
            newly_paired: matches!(a.admission, Admission::Paired),
        };
        let snapshot = {
            let mut log = self.visits.lock().unwrap_or_else(|e| e.into_inner());
            log.next_id += 1;
            let vid = log.next_id;
            log.active.insert((server.to_string(), session_id), vid);
            log.items.insert(0, (vid, visit));
            log.items.truncate(config::MAX_VISITS);
            log.snapshot()
        };
        self.hub.send_modify(|s| {
            s.host.controllers.push(crate::status::Controller {
                session_id,
                peer: airhand_proto::signal::Peer {
                    name: a.name.clone(),
                    ip,
                },
                safety: Some(a.safety.clone()),
                terminal: a.mode == airhand_proto::handshake::SessionMode::Terminal,
                application: a.mode == airhand_proto::handshake::SessionMode::Application,
                extension: matches!(a.mode, airhand_proto::handshake::SessionMode::Extension(_)),
                view_only: a.mode == airhand_proto::handshake::SessionMode::ViewOnly,
            });
            s.host.visits = snapshot;
        });
        self.persist_visits();
    }

    /// 会话结束：给对应来访记录补上断开时间并写回 config.toml
    pub fn ended(&self, server: &str, session_id: u64) {
        let snapshot = {
            let mut log = self.visits.lock().unwrap_or_else(|e| e.into_inner());
            let Some(vid) = log.active.remove(&(server.to_string(), session_id)) else {
                return;
            };
            let now = now_millis();
            if let Some((_, v)) = log.items.iter_mut().find(|(id, _)| *id == vid) {
                v.active = false;
                v.ended_at = Some(now.max(v.started_at));
            }
            log.snapshot()
        };
        self.hub.send_modify(|s| s.host.visits = snapshot);
        self.persist_visits();
    }

    /// 中转服务器断线：把该服务器上仍标记活跃的来访记录收尾
    pub fn end_server(&self, server: &str) {
        let snapshot = {
            let mut log = self.visits.lock().unwrap_or_else(|e| e.into_inner());
            let vids: Vec<u64> = log
                .active
                .iter()
                .filter(|((srv, _), _)| srv == server)
                .map(|(_, &vid)| vid)
                .collect();
            if vids.is_empty() {
                return;
            }
            log.active.retain(|(srv, _), _| srv != server);
            let now = now_millis();
            for (id, v) in &mut log.items {
                if vids.contains(id) {
                    v.active = false;
                    v.ended_at = Some(now.max(v.started_at));
                }
            }
            log.snapshot()
        };
        self.hub.send_modify(|s| s.host.visits = snapshot);
        self.persist_visits();
    }

    fn persist_visits(&self) {
        let visits = self.visits.clone();
        let write = move || {
            let _guard = VISIT_SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let snapshot = visits.lock().unwrap_or_else(|e| e.into_inner()).snapshot();
            if let Err(e) = config::save_visits(&snapshot) {
                warn!("can't save host visit history: {e:#}");
            }
        };
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn_blocking(write);
        } else {
            write();
        }
    }
}

impl Gate for DesktopGate {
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

    /// 远程终端：本机用户没关掉就提供（见 `host::terminal`）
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

    /// 名额被占满时，真的握手也被拒绝，控制端不会出现在托盘的列表里；名额放掉之后暂停配对，托盘里看得到
    #[tokio::test]
    async fn reserved_pairing_budget_rejects_a_real_handshake_without_publishing_a_controller() {
        use airhand_link::secure::{
            InitiatorParams, ResponderParams, controller_intro, initiate, respond,
        };
        let hub = crate::status::new_hub();
        let gate = DesktopGate::load(hub.clone());
        let reserved: Vec<_> = (0..MAX_FAILURES)
            .map(|_| gate.begin_pairing().unwrap())
            .collect();
        let code = reserved[0].code().to_string();
        assert_eq!(hub.borrow().host.pairing.as_deref(), Some(code.as_str()));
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
        assert!(hub.borrow().host.pairing_locked);
        gate.new_pairing_code();
        assert!(!hub.borrow().host.pairing_locked);
        assert_ne!(hub.borrow().host.pairing.as_deref(), Some(code.as_str()));
    }

    /// 托盘里的配对过几个跟着变；更换控制码时全部忘掉
    #[test]
    fn the_tray_follows_the_pairing_state() {
        let hub = crate::status::new_hub();
        let gate = DesktopGate::load(hub.clone());
        let key = *Identity::generate().public();
        assert!(
            gate.begin_pairing()
                .unwrap()
                .complete(key, "PC", false, true)
        );
        assert!(gate.is_known(&key));
        assert_eq!(hub.borrow().host.paired, 1);
        gate.new_temp_pairing_code();
        assert!(hub.borrow().host.temp_pairing.is_some());
        gate.clear_temp_pairing_code();
        assert!(hub.borrow().host.temp_pairing.is_none());
        gate.reset();
        assert!(!gate.is_known(&key));
        assert_eq!(hub.borrow().host.paired, 0);
    }

    #[test]
    fn visits_record_connect_disconnect_and_clear() {
        use airhand_proto::session::QualitySettings;
        let hub = crate::status::new_hub();
        let gate = DesktopGate::load(hub.clone());
        let key = *Identity::generate().public();
        let admitted = Admitted {
            key,
            name: "Remote-PC".into(),
            os: "Windows 11".into(),
            safety: "654321".into(),
            admission: Admission::Paired,
            settings: QualitySettings {
                fps: 30,
                bitrate_kbps: 4000,
                max_short: 1080,
                adaptive: true,
                codec: airhand_proto::session::Codec::H264,
                riv_video_mask: 0,
                draw_cursor: false,
                video_paused: false,
            },
            audio: false,
            view: Vec::new(),
            privacy: false,
            mode: airhand_proto::handshake::SessionMode::Desktop,
            extension_position: None,
        };
        gate.admitted(
            7,
            "192.168.20.90:4433",
            "10.0.0.5".parse().unwrap(),
            &admitted,
        );
        {
            let st = hub.borrow();
            assert_eq!(st.host.controllers.len(), 1);
            assert_eq!(st.host.visits.len(), 1);
            assert!(st.host.visits[0].active);
            assert_eq!(st.host.visits[0].name, "Remote-PC");
            assert_eq!(st.host.visits[0].ip, "10.0.0.5");
            assert!(st.host.visits[0].newly_paired);
        }
        gate.ended("192.168.20.90:4433", 7);
        {
            let st = hub.borrow();
            assert_eq!(st.host.visits.len(), 1);
            assert!(!st.host.visits[0].active);
            assert!(st.host.visits[0].ended_at.is_some());
        }
        gate.clear_visits();
        assert!(hub.borrow().host.visits.is_empty());
    }
}
