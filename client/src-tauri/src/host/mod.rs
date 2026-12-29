//! 被控端服务：保持与服务器的连接（自动重连、取回原控制码），并为每个控制端请求启动会话。

mod annotation;
#[cfg(windows)]
mod application;
pub(crate) mod audio;
pub(crate) mod camera;
pub mod capture;
pub(crate) mod clock;
mod cursor;
#[cfg(windows)]
pub(crate) mod desktop;
mod device_action;
#[cfg(any(windows, target_os = "linux"))]
pub(crate) mod dock;
pub mod encoder;
pub(crate) mod ending;
pub(crate) mod gamepad;
pub mod gate;
pub(crate) mod input;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
pub(crate) mod mic;
mod pace;
mod pipeline;
mod power;
pub(super) mod resolution;
#[cfg(target_os = "macos")]
pub(crate) mod sck;
mod session;
pub(crate) mod terminal;
#[cfg(windows)]
mod user_process;
pub mod virtual_display;
#[cfg(target_os = "linux")]
pub(crate) mod wayland;
#[cfg(target_os = "linux")]
pub(crate) mod x11;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use airhand_link::ServerState;
use airhand_link::files::LocalFs;
use airhand_link::host::HostEvents;
use airhand_proto::signal::Reclaim;

use gate::DesktopGate;
use tauri::async_runtime::JoinHandle;
use tokio::sync::mpsc;
use tracing::{info, warn};

pub use airhand_link::host::HostCmd;

use crate::config;
use crate::status::{HostServerStatus, StatusHub};

/// 在"每显示器 DPI 感知"上下文中执行（线程级）。
///
/// DXGI 返回的是物理像素坐标，而 DPI 未感知的线程调用 `GetSystemMetrics` 等 API 会得到
/// 缩放后的逻辑坐标，两者混用会导致鼠标位置错位。所有涉及坐标的调用都包在这里面。
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn dpi_aware<T>(f: impl FnOnce() -> T) -> T {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };
        let old = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let r = f();
        if !old.is_invalid() {
            SetThreadDpiAwarenessContext(old);
        }
        r
    }
    #[cfg(not(windows))]
    f()
}

/// 整个被控端缺少的系统权限：`(屏幕与系统录音, 辅助功能)`，true = 缺少。Wayland 的授权是每会话独立的。
pub(crate) fn missing_permissions() -> (bool, bool) {
    #[cfg(target_os = "macos")]
    {
        let p = macos::permissions();
        (!p.screen, !p.input)
    }
    #[cfg(not(target_os = "macos"))]
    {
        (false, false)
    }
}

/// 走 Wi-Fi、AWDL 开着（只有 macOS 看，见 `crate::awdl::hint`）：告诉控制端画面可能周期性地卡顿
pub(crate) fn awdl_hint() -> bool {
    #[cfg(target_os = "macos")]
    {
        crate::awdl::hint()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// 本机复制的文件交给谁读（公告给控制端，它粘贴时来取）：一般是本进程直接读（[`LocalFs`]）；
/// Windows 服务里的被控端是 SYSTEM，交给托盘以登录的用户的身份读（见 `winsvc::clip`），没有托盘就不公告。
/// 一个都不在了（剪贴板里的路径都没了）时也不公告
pub(crate) async fn clip_provider(
    paths: Vec<std::path::PathBuf>,
) -> Option<Arc<dyn airhand_link::files::Provider>> {
    #[cfg(windows)]
    if crate::winsvc::is_agent() {
        return crate::winsvc::clip::provider(paths).await;
    }
    let local = tokio::task::spawn_blocking(move || LocalFs::new(&paths))
        .await
        .ok()?;
    (!local.is_empty()).then(|| Arc::new(local) as Arc<dyn airhand_link::files::Provider>)
}

/// 托盘菜单里切换"结束远程后锁屏"（见 [`ending`]）：写进 config.toml，马上生效，托盘里跟着变。
/// 写不进去就不改（不然重新启动之后又变回去，和菜单里看到的不一样）。要写文件：不在主线程、异步任务里调用
pub(crate) fn set_lock_on_end(hub: &StatusHub, on: bool) {
    match config::save_lock_on_end(on) {
        Ok(()) => {
            ending::set_lock_on_end(on);
            info!(
                on,
                "locking the screen when the remote control ends: changed"
            );
        }
        Err(e) => warn!("can't change locking the screen when the remote control ends: {e:#}"),
    }
    // 勾选项被点击时系统已经翻转了勾选状态：没改成也要按现在的刷新一次
    let on = ending::lock_on_end();
    hub.send_modify(|s| s.host.lock_on_end = Some(on));
}

/// 同时控制桌面的会话共用键鼠。只在创建新的一套时读取，不在改设置时插拔设备。
#[cfg(windows)]
static USB_KEYBOARD_MOUSE: std::sync::LazyLock<Mutex<bool>> =
    std::sync::LazyLock::new(|| Mutex::new(config::settings().usb_keyboard_mouse));

#[cfg(windows)]
fn usb_keyboard_mouse() -> bool {
    *USB_KEYBOARD_MOUSE.lock().unwrap()
}

#[cfg(windows)]
pub(crate) fn set_usb_keyboard_mouse(hub: &StatusHub, on: bool) {
    // 多个托盘可以同时修改：按保存顺序更新偏好和界面。
    let mut preference = USB_KEYBOARD_MOUSE.lock().unwrap();
    if let Err(e) = config::save_usb_keyboard_mouse(on) {
        warn!("can't save the USB keyboard and mouse setting: {e:#}");
        return;
    }
    *preference = on;
    hub.send_modify(|s| s.host.usb_keyboard_mouse = Some(on));
}

/// 菜单栏图标的菜单里切换"不自动睡眠"（macOS，见 [`power`]）：写进 config.toml，马上生效，菜单里跟着变。
/// 写不进去就不改（理由同 [`set_lock_on_end`]）。要写文件：不在主线程、异步任务里调用
/// 切换"不自动睡眠"后写进配置并同步状态
pub(crate) fn set_prevent_sleep(hub: &StatusHub, on: bool) {
    match config::save_prevent_sleep(on) {
        Ok(()) => {
            power::set_prevent_sleep(on);
            info!(on, "preventing automatic sleep: changed");
        }
        Err(e) => warn!("can't change preventing automatic sleep: {e:#}"),
    }
    let on = power::prevent_sleep();
    hub.send_modify(|s| s.host.prevent_sleep = Some(on));
}

pub(crate) fn refresh_privacy_status(hub: &StatusHub) {
    let style = config::privacy_style();
    let custom = config::has_custom_privacy_image();
    let auto_privacy = config::auto_privacy();
    let rev = config::privacy_rev();
    hub.send_if_modified(|s| {
        let changed = s.host.privacy_style != style
            || s.host.privacy_custom_image != custom
            || s.host.auto_privacy != auto_privacy
            || s.host.privacy_rev != rev;
        s.host.privacy_style = style;
        s.host.privacy_custom_image = custom;
        s.host.auto_privacy = auto_privacy;
        s.host.privacy_rev = rev;
        changed
    });
}

/// 切换隐私屏显示内容（屏保图片或纯黑黑屏）
pub(crate) fn set_privacy_style(hub: &StatusHub, style: config::PrivacyStyle) {
    if let Err(e) = config::save_privacy_style(style) {
        warn!("can't change privacy style: {e:#}");
    }
    virtual_display::poke_privacy();
    refresh_privacy_status(hub);
}

/// 切换被远程控制时自动开启隐私屏
pub(crate) fn set_auto_privacy(hub: &StatusHub, on: bool) {
    if let Err(e) = config::save_auto_privacy(on) {
        warn!("can't change auto privacy: {e:#}");
    }
    refresh_privacy_status(hub);
}

/// 保存或清除自定义隐私屏图片
pub(crate) fn set_privacy_image(hub: &StatusHub, png: Option<&[u8]>) -> anyhow::Result<()> {
    config::save_privacy_image(png)?;
    virtual_display::poke_privacy();
    refresh_privacy_status(hub);
    Ok(())
}

/// 采集失败是不是因为缺少系统权限（这种情况由会话用 `Notice::MissingPermissions` 单独说明）。
pub(crate) fn missing_permission(e: &anyhow::Error) -> bool {
    #[cfg(target_os = "macos")]
    {
        e.chain().any(|c| c.is::<macos::PermissionDenied>())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = e;
        false
    }
}

/// 本机的控制码和取回它用的密钥（服务器分配的，固定不变，见 `airhand_proto::signal` 的"固定控制码"）。克隆出来的是同一份。
///
/// 同一个进程里被控端停下再启动时（托盘进程里被控端一直运行，现在只有测试这样做；以前 macOS / Linux 打开控制台时
/// 被控端会停下）要接着用现在的控制码，所以服务器分配、更换控制码、换密钥时都记在这里，
/// 不能再从 [`config::settings`] 拿：那是进程启动时读到的内容，之后的变化都不在里面——拿着它去取回，
/// 刚装好（还没有控制码）时每次都会领到一个新的，更换过控制码时又会把换掉的旧控制码取回来。
/// 只在内存里：配置文件写不进去时，这次运行里也不会丢
#[derive(Clone, Default)]
pub struct HostCode(Arc<Mutex<HashMap<String, Option<Reclaim>>>>);

impl HostCode {
    fn current_for(&self, server: &str) -> Option<Reclaim> {
        *self
            .lock()
            .entry(server.to_string())
            .or_insert_with(|| config::settings().code_for(server))
    }

    fn set_for(&self, server: &str, code: Option<Reclaim>) {
        self.lock().insert(server.to_string(), code);
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Option<Reclaim>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct HostService {
    task: JoinHandle<()>,
    cmd: mpsc::UnboundedSender<HostCmd>,
    targeted_new_code: mpsc::UnboundedSender<Option<String>>,
    gate: Arc<DesktopGate>,
    /// 被控端运行期间按"不自动睡眠"不让电脑空闲睡眠（macOS，见 [`power`]）
    _hosting: power::Hosting,
}

impl HostService {
    /// 启动被控端，状态写进 `hub` 的 [`AppStatus::host`](crate::status::AppStatus::host)。
    /// `code`：取回哪个控制码；同一个进程里停下再启动的被控端要用同一个 [`HostCode`]
    pub fn start(hub: StatusHub, code: HostCode) -> Self {
        clock::init();
        let lock_on_end = Some(ending::lock_on_end());
        // 不自动睡眠只有 macOS 有（菜单里只在知道现在的设置时显示）
        let prevent_sleep = cfg!(target_os = "macos").then(power::prevent_sleep);
        let remote_terminal = Some(terminal::allowed());
        #[cfg(windows)]
        let usb_keyboard_mouse = Some(usb_keyboard_mouse());
        #[cfg(not(windows))]
        let usb_keyboard_mouse = None;
        #[cfg(windows)]
        let virtual_display_gpu =
            virtual_display::installed().then(virtual_display::gpu::preference);
        #[cfg(not(windows))]
        let virtual_display_gpu = None;
        #[cfg(any(windows, target_os = "macos"))]
        let privacy_settings = Some(virtual_display::settings::current());
        #[cfg(not(any(windows, target_os = "macos")))]
        let privacy_settings = None;
        hub.send_if_modified(|s| {
            let changed = s.host.lock_on_end != lock_on_end
                || s.host.prevent_sleep != prevent_sleep
                || s.host.remote_terminal != remote_terminal
                || s.host.usb_keyboard_mouse != usb_keyboard_mouse
                || s.host.virtual_display_gpu != virtual_display_gpu
                || s.host.privacy_settings != privacy_settings;
            s.host.lock_on_end = lock_on_end;
            s.host.prevent_sleep = prevent_sleep;
            s.host.remote_terminal = remote_terminal;
            s.host.usb_keyboard_mouse = usb_keyboard_mouse;
            s.host.virtual_display_gpu = virtual_display_gpu;
            s.host.privacy_settings = privacy_settings;
            changed
        });
        refresh_privacy_status(&hub);
        let gate = DesktopGate::load(hub.clone());
        let (cmd, rx) = mpsc::unbounded_channel();
        let (targeted_new_code, targeted_rx) = mpsc::unbounded_channel();
        let task = tauri::async_runtime::spawn(run(hub, gate.clone(), code, rx, targeted_rx));
        Self {
            task,
            cmd,
            targeted_new_code,
            gate,
            _hosting: power::hosting(),
        }
    }

    pub fn send(&self, c: HostCmd) {
        let _ = self.cmd.send(c);
    }

    /// 仅给指定的服务端（按 `id` 或地址匹配）换新的控制码；`None` 时全部更换
    pub fn new_code_for(&self, server: Option<String>) {
        let _ = self.targeted_new_code.send(server);
    }

    /// 按服务端换控制码的内部通道（供 Windows 服务转发）
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn targeted_new_code(&self) -> mpsc::UnboundedSender<Option<String>> {
        self.targeted_new_code.clone()
    }

    /// 本机的身份、配对码、配对过的控制端（托盘菜单里换配对码、忘掉配对过的控制端）
    pub fn gate(&self) -> &Arc<DesktopGate> {
        &self.gate
    }

    /// 向被控端发命令的另一个入口（系统服务里的被控端经命名管道收到托盘的命令）
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn commands(&self) -> mpsc::UnboundedSender<HostCmd> {
        self.cmd.clone()
    }
}

impl Drop for HostService {
    fn drop(&mut self) {
        // 中止任务会依次释放会话、QUIC 连接（自动向服务器发送关闭帧）
        self.task.abort();
        terminal::kill_all();
    }
}

fn sync_aggregate_host(host: &mut crate::status::HostStatus) {
    let best = host
        .servers
        .iter()
        .find(|s| matches!(s.state, ServerState::Connected) && s.code.is_some())
        .or_else(|| {
            host.servers
                .iter()
                .find(|s| matches!(s.state, ServerState::Connected))
        })
        .or_else(|| {
            host.servers
                .iter()
                .find(|s| matches!(s.state, ServerState::Connecting))
        })
        .or_else(|| host.servers.first());
    if let Some(b) = best {
        host.server = b.state.clone();
        host.code = b.code;
    } else {
        host.server = ServerState::Connecting;
        host.code = None;
    }
}

async fn run(
    hub: StatusHub,
    gate: Arc<DesktopGate>,
    code: HostCode,
    mut cmds: mpsc::UnboundedReceiver<HostCmd>,
    mut targeted_new_code: mpsc::UnboundedReceiver<Option<String>>,
) {
    // 上次意外退出时虚拟显示器还启用着、防窥撤下的本机显示器还没放回来：先恢复，再接会话。
    // 没有本机显示器时留下的补屏接着用
    let _ = tokio::task::spawn_blocking(virtual_display::start).await;
    let mut links = config::watch_links();
    let host_terms = terminal::host();
    let mut terminals = host_terms.subscribe();
    loop {
        let active = links.borrow_and_update().clone();
        let initial_servers: Vec<HostServerStatus> = active
            .iter()
            .map(|sl| HostServerStatus {
                id: sl.id.clone(),
                name: sl.name.clone(),
                server: sl.link.server.clone(),
                state: ServerState::Connecting,
                code: None,
            })
            .collect();
        hub.send_modify(|s| {
            s.host.servers = initial_servers;
            s.host.controllers.clear();
            sync_aggregate_host(&mut s.host);
        });

        let mut cmd_txs = Vec::with_capacity(active.len());
        let mut runner_tasks = tokio::task::JoinSet::new();
        for (idx, sl) in active.iter().enumerate() {
            let server_addr = sl.link.server.clone();
            let reclaim = code.current_for(&server_addr);
            let (tx, rx) = mpsc::unbounded_channel();
            cmd_txs.push((sl.id.clone(), server_addr.clone(), tx));
            let events = Arc::new(TrayStatus {
                hub: hub.clone(),
                gate: gate.clone(),
                code: code.clone(),
                index: idx,
                server_addr: server_addr.clone(),
            });
            let g = gate.clone();
            let srv = server_addr;
            let link = sl.link.clone();
            runner_tasks.spawn(async move {
                airhand_link::host::run(
                    link,
                    config::persistent(),
                    reclaim,
                    events,
                    move |inc| {
                        let gate = g.clone();
                        let srv = srv.clone();
                        let sid = inc.session_id;
                        async move {
                            let _ = session::run(inc, gate.clone(), srv.clone()).await;
                            gate.ended(&srv, sid);
                        }
                    },
                    rx,
                )
                .await;
            });
        }

        loop {
            tokio::select! {
                Some(_) = runner_tasks.join_next(), if !runner_tasks.is_empty() => {
                    if runner_tasks.is_empty() {
                        break;
                    }
                }
                Ok(()) = terminals.changed() => {
                    let list = host_terms.list();
                    hub.send_if_modified(|s| {
                        if s.host.terminals == list {
                            return false;
                        }
                        s.host.terminals = list;
                        true
                    });
                }
                Some(cmd) = cmds.recv() => {
                    for (_, _, tx) in &cmd_txs {
                        let _ = tx.send(cmd);
                    }
                }
                Some(target) = targeted_new_code.recv() => {
                    for (id, srv, tx) in &cmd_txs {
                        if target.as_deref().is_none_or(|t| t == id || t == srv) {
                            let _ = tx.send(HostCmd::NewCode);
                        }
                    }
                }
                // 控制台里换了服务器设置（见 config::set_servers / set_server）
                Ok(()) = links.changed() => {
                    info!("the relay server settings changed, reconnecting the host");
                    break;
                }
            }
        }
        runner_tasks.abort_all();
        while runner_tasks.join_next().await.is_some() {}
    }
}

/// 被控端的状态写进托盘的 [`StatusHub`]，控制码记在 [`HostCode`] 里，并保存在 config.toml 里
struct TrayStatus {
    hub: StatusHub,
    gate: Arc<DesktopGate>,
    code: HostCode,
    index: usize,
    server_addr: String,
}

/// 保存控制码（找不到配置文件的位置时什么也不做）。写不进去只是下次启动时换一个控制码，不影响这次运行
async fn save_code(server: String, code: Option<Reclaim>) {
    let r = tokio::task::spawn_blocking(move || config::save_code_for(&server, code)).await;
    if let Ok(Err(e)) = r {
        warn!("can't save the control code: {e:#}");
    }
}

impl HostEvents for TrayStatus {
    fn server(&self, state: ServerState) {
        self.hub.send_if_modified(|st| {
            let Some(entry) = st.host.servers.get_mut(self.index) else {
                let changed = st.host.server != state;
                st.host.server = state;
                return changed;
            };
            if entry.state == state {
                return false;
            }
            entry.state = state;
            sync_aggregate_host(&mut st.host);
            true
        });
    }

    async fn registered(&self, code: Reclaim, changed: bool) {
        // 先记下来再保存：保存的时候被控端被停下（任务在这里被中止）也不丢
        self.code.set_for(&self.server_addr, Some(code));
        if changed {
            save_code(self.server_addr.clone(), Some(code)).await;
        }
        self.hub.send_modify(|s| {
            if let Some(entry) = s.host.servers.get_mut(self.index) {
                entry.code = Some(code.code);
            }
            sync_aggregate_host(&mut s.host);
        });
    }

    async fn released(&self) {
        self.code.set_for(&self.server_addr, None);
        save_code(self.server_addr.clone(), None).await;
    }

    fn ended(&self, session_id: u64) {
        self.gate.ended(&self.server_addr, session_id);
        self.hub
            .send_modify(|s| s.host.controllers.retain(|c| c.session_id != session_id));
    }

    fn offline(&self) {
        self.gate.end_server(&self.server_addr);
        self.hub.send_modify(|s| {
            if let Some(entry) = s.host.servers.get_mut(self.index) {
                entry.code = None;
            }
            sync_aggregate_host(&mut s.host);
            if s.host
                .servers
                .iter()
                .all(|srv| !matches!(srv.state, ServerState::Connected))
            {
                s.host.controllers.clear();
            }
        });
    }

    fn kicked(&self, cmd: HostCmd) {
        // 包括已经断开的终端
        terminal::kill_all();
        // 更换控制码：配对码也换一个，配对过的控制端全部忘掉（被断开的人不能拿着旧的配对连回来）
        if cmd == HostCmd::NewCode {
            self.gate.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 服务器分配、换了密钥、放弃（更换控制码）都记进 [`HostCode`]：被控端停下再启动时取回的是现在的控制码，
    /// 不是进程启动时配置文件里的（测试里没有配置文件：一开始没有控制码）
    #[tokio::test]
    async fn restarted_host_reclaims_the_current_code() {
        let code = HostCode::default();
        assert_eq!(code.current_for("relay.example.com:4433"), None);
        let hub = crate::status::new_hub();
        hub.send_modify(|s| {
            s.host.servers = vec![HostServerStatus {
                id: "default".into(),
                name: "relay.example.com:4433".into(),
                server: "relay.example.com:4433".into(),
                state: ServerState::Connected,
                code: None,
            }];
        });
        let events = TrayStatus {
            hub: hub.clone(),
            gate: DesktopGate::load(hub.clone()),
            code: code.clone(),
            index: 0,
            server_addr: "relay.example.com:4433".into(),
        };
        // 托盘里只有一份，被控端每次启动拿的是它的克隆
        let next_start = code.clone();

        let first = Reclaim {
            code: 123_456,
            secret: [1; 16],
        };
        events.registered(first, true).await;
        assert_eq!(
            next_start.current_for("relay.example.com:4433"),
            Some(first)
        );
        assert_eq!(hub.borrow().host.code, Some(123_456));

        // 断开所有控制端之后服务器换了密钥
        let rekeyed = Reclaim {
            secret: [2; 16],
            ..first
        };
        events.registered(rekeyed, true).await;
        assert_eq!(
            next_start.current_for("relay.example.com:4433"),
            Some(rekeyed)
        );

        // 更换控制码：先放弃旧的（这时停下的话，再启动时领一个新的，不会取回旧的），再领到新的
        events.released().await;
        assert_eq!(next_start.current_for("relay.example.com:4433"), None);
        let second = Reclaim {
            code: 654_321,
            secret: [3; 16],
        };
        events.registered(second, true).await;
        assert_eq!(
            next_start.current_for("relay.example.com:4433"),
            Some(second)
        );
    }
}
