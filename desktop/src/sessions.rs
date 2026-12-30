//! The hub may be closed while sessions keep running. Keep weak references
//! at app scope, and reserve the target *before* waiting on GPUI to open it.
use crate::{launch::ConnectionMode, remote::Remote};
use airhand_profile::Device;
use gpui_kit::{AnyWindowHandle, App, Entity, Global, WeakEntity};
use std::rc::Rc;

#[derive(PartialEq, Eq)]
struct Target {
    server: String,
    code: String,
    host_key: Option<String>,
    mode: ConnectionMode,
}

impl Target {
    fn matches(&self, d: &Device, mode: ConnectionMode, pending: bool) -> bool {
        !matches!(mode, ConnectionMode::Application | ConnectionMode::Terminal)
            // Only a pending window has no live mode yet. An established
            // desktop may have switched between viewing and controlling.
            && (!pending || (self.mode == mode && self.host_key == d.host_key))
            && d.matches_target(&self.server, &self.code)
    }
}

struct Entry {
    target: Rc<Target>,
    window: Option<(AnyWindowHandle, WeakEntity<Remote>)>,
}

#[derive(Default)]
struct Sessions(Vec<Entry>);
impl Global for Sessions {}

pub(super) fn init(cx: &mut App) {
    cx.bind_keys(crate::input::remote_key_bindings());
    cx.set_global(Sessions::default());
    cx.on_window_closed(|cx, id| {
        cx.global_mut::<Sessions>().0.retain(|entry| {
            entry
                .window
                .as_ref()
                .is_none_or(|(handle, _)| handle.window_id() != id)
        });
    })
    .detach();
}

/// Reuse only a live, authenticated control session. A pending, read-only,
/// mismatched or disconnected desktop must not be bypassed by opening another.
pub(super) fn file_target(
    device: &Device,
    controller: &std::sync::Arc<crate::controller::Controller>,
    cx: &App,
) -> Result<Option<u32>, ()> {
    let mut blocked = false;
    for entry in &cx.global::<Sessions>().0 {
        if !device.matches_target(&entry.target.server, &entry.target.code)
            || !matches!(
                entry.target.mode,
                ConnectionMode::Control | ConnectionMode::Watch
            )
        {
            continue;
        }
        blocked = true;
        if let Some((_, weak)) = &entry.window
            && let Some(view) = weak.upgrade()
            && let Some(sid) = view.read(cx).drop_session(device, controller)
        {
            return Ok(Some(sid));
        }
    }
    if blocked { Err(()) } else { Ok(None) }
}

#[cfg(target_os = "macos")]
pub(super) fn live_desktops(cx: &App) -> Vec<(u32, crate::update_resume::Target)> {
    cx.global::<Sessions>()
        .0
        .iter()
        .filter_map(|entry| {
            let view = entry.window.as_ref()?.1.upgrade()?;
            view.read(cx).update_target(cx)
        })
        .collect()
}

#[cfg(target_os = "macos")]
pub(super) fn empty(cx: &App) -> bool {
    cx.global::<Sessions>().0.is_empty()
}

pub(super) struct Ticket(Rc<Target>);

pub(super) fn open(device: &Device, mode: ConnectionMode, cx: &mut App) -> Option<Ticket> {
    let mut found = None;
    for entry in &cx.global::<Sessions>().0 {
        if !entry.target.matches(device, mode, entry.window.is_none()) {
            continue;
        }
        // Pending: ignore a second click rather than race a second handshake.
        let (handle, weak) = entry.window.as_ref()?;
        if let Some(view) = weak.upgrade()
            && view.read(cx).reusable(device, mode)
        {
            found = Some(*handle);
            break;
        }
    }
    if let Some(handle) = found
        && handle
            .update(cx, |_, w, cx| {
                cx.activate(true);
                w.activate_window();
            })
            .is_ok()
    {
        return None;
    }
    let target = Rc::new(Target {
        server: device.server.clone(),
        code: device.code.clone(),
        host_key: device.host_key.clone(),
        mode,
    });
    cx.global_mut::<Sessions>().0.push(Entry {
        target: target.clone(),
        window: None,
    });
    Some(Ticket(target))
}

impl Ticket {
    pub(super) fn finish(self, opened: Option<&(AnyWindowHandle, Entity<Remote>)>, cx: &mut App) {
        cx.global_mut::<Sessions>().0.retain_mut(|entry| {
            if !Rc::ptr_eq(&entry.target, &self.0) {
                return true;
            }
            entry.window = opened.map(|(handle, view)| (*handle, view.downgrade()));
            entry.window.is_some()
        });
    }
}

#[test]
fn sessions_do_not_cross_role_or_relay_boundaries() {
    let mut device = Device {
        server: "a:4433".into(),
        code: "123456".into(),
        ..Default::default()
    };
    let mut t = Target {
        server: device.server.clone(),
        code: device.code.clone(),
        host_key: None,
        mode: ConnectionMode::Control,
    };
    assert!(t.matches(&device, ConnectionMode::Control, true));
    assert!(!t.matches(&device, ConnectionMode::Watch, true));
    assert!(t.matches(&device, ConnectionMode::Watch, false));
    device.host_key = Some("ab".repeat(32));
    assert!(!t.matches(&device, ConnectionMode::Control, true));
    t.host_key.clone_from(&device.host_key);
    assert!(t.matches(&device, ConnectionMode::Control, true));
    t.mode = ConnectionMode::Watch;
    assert!(t.matches(&device, ConnectionMode::Control, false));
    assert!(!t.matches(&device, ConnectionMode::Control, true));
    for mode in [ConnectionMode::Application, ConnectionMode::Terminal] {
        t.mode = mode;
        assert!(!t.matches(&device, mode, true));
        assert!(!t.matches(&device, mode, false));
    }
    t.mode = ConnectionMode::Extend;
    device.server = "b:4433".into();
    assert!(!t.matches(&device, ConnectionMode::Extend, false));
}
