//! Linux（X11）系统快捷键捕获：聚焦期间通过 `XGrabKeyboard` 让 X11 键盘事件直接落入当前窗口而不被窗口管理器拦截。

use std::sync::Mutex;

use tracing::debug;
use x11rb::CURRENT_TIME;
use x11rb::protocol::xproto::{ConnectionExt as _, GrabMode};

use super::GrabStatus;
use crate::host::x11::X11;

static STATE: Mutex<Option<X11>> = Mutex::new(None);

fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
}

pub fn sync(_app: &tauri::AppHandle, target: Option<&str>) -> GrabStatus {
    if wayland() {
        return GrabStatus {
            active: false,
            permission_missing: false,
        };
    }
    let mut guard = STATE.lock().unwrap();
    if target.is_none() {
        if let Some(x) = guard.as_ref() {
            let _ = x.conn.ungrab_keyboard(CURRENT_TIME);
            let _ = x.sync();
        }
        return GrabStatus {
            active: false,
            permission_missing: false,
        };
    }
    if guard.is_none() {
        match X11::connect() {
            Ok(x) => *guard = Some(x),
            Err(e) => {
                debug!("can't connect to X11 for keyboard grab: {e:#}");
                return GrabStatus {
                    active: false,
                    permission_missing: false,
                };
            }
        }
    }
    let x = guard.as_ref().unwrap();
    let Ok(focus) = x
        .conn
        .get_input_focus()
        .ok()
        .and_then(|c| c.reply().ok())
        .ok_or(())
    else {
        *guard = None;
        return GrabStatus {
            active: false,
            permission_missing: false,
        };
    };
    if focus.focus == 0 || focus.focus == x11rb::NONE {
        return GrabStatus {
            active: false,
            permission_missing: false,
        };
    }
    let grabbed = x
        .conn
        .grab_keyboard(
            true,
            focus.focus,
            CURRENT_TIME,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )
        .ok()
        .and_then(|c| c.reply().ok())
        .is_some_and(|r| r.status == x11rb::protocol::xproto::GrabStatus::SUCCESS);
    GrabStatus {
        active: grabbed,
        permission_missing: false,
    }
}

pub fn stop() {
    if let Ok(mut guard) = STATE.lock()
        && let Some(x) = guard.take()
    {
        let _ = x.conn.ungrab_keyboard(CURRENT_TIME);
        let _ = x.sync();
    }
}
