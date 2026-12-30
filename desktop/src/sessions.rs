//! The hub owns the tabs. App-level lookups for file drops and update
//! recovery must not keep a closed session alive.
use crate::{launch::ConnectionMode, remote::Remote};
use airhand_profile::Device;
use gpui_kit::{App, Entity, EntityId, Global, WeakEntity, WindowId};

struct Entry {
    server: String,
    code: String,
    mode: ConnectionMode,
    window: WindowId,
    view: WeakEntity<Remote>,
}

fn may_reuse(mode: ConnectionMode) -> bool {
    !matches!(mode, ConnectionMode::Application | ConnectionMode::Terminal)
}

#[derive(Default)]
struct Sessions(Vec<Entry>);
impl Global for Sessions {}

pub(super) fn init(cx: &mut App) {
    cx.bind_keys(crate::input::remote_key_bindings());
    cx.set_global(Sessions::default());
    cx.on_window_closed(|cx, id| {
        cx.global_mut::<Sessions>()
            .0
            .retain(|entry| entry.window != id);
    })
    .detach();
}

pub(super) fn register(
    device: &Device,
    mode: ConnectionMode,
    window: WindowId,
    view: &Entity<Remote>,
    cx: &mut App,
) {
    cx.global_mut::<Sessions>().0.push(Entry {
        server: device.server.clone(),
        code: device.code.clone(),
        mode,
        window,
        view: view.downgrade(),
    });
}

pub(super) fn forget(id: EntityId, cx: &mut App) {
    cx.global_mut::<Sessions>()
        .0
        .retain(|e| e.view.entity_id() != id);
}

/// Insertion is synchronous. No second launch can race an unregistered tab.
pub(super) fn find(device: &Device, mode: ConnectionMode, cx: &App) -> Option<EntityId> {
    if !may_reuse(mode) {
        return None;
    }
    cx.global::<Sessions>().0.iter().find_map(|entry| {
        let view = entry.view.upgrade()?;
        view.read(cx)
            .reusable(device, mode)
            .then(|| view.entity_id())
    })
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
        if !device.matches_target(&entry.server, &entry.code)
            || !matches!(entry.mode, ConnectionMode::Control | ConnectionMode::Watch)
        {
            continue;
        }
        blocked = true;
        if let Some(view) = entry.view.upgrade()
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
            let view = entry.view.upgrade()?;
            view.read(cx).update_target(cx)
        })
        .collect()
}

#[test]
fn applications_and_terminals_can_open_multiple_tabs() {
    assert!(may_reuse(ConnectionMode::Control));
    assert!(may_reuse(ConnectionMode::Watch));
    assert!(may_reuse(ConnectionMode::Extend));
    assert!(!may_reuse(ConnectionMode::Application));
    assert!(!may_reuse(ConnectionMode::Terminal));
}
