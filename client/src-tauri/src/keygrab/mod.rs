//! 控制台 / 弹出窗口的系统快捷键传递（macOS `CGEventTap`、Windows `WH_KEYBOARD_LL`、Linux X11 `GrabKeyboard`）。
//!
//! * 仅在界面明确请求开启 **且** 目标窗口当前持有系统焦点时才生效；窗口失焦、切到菜单或销毁时立即解除；
//! * 仅吞掉“在拦截状态期间按下”的按键松开，进入窗口前已经按住的键（如 `Cmd+Tab` / `Alt+Tab` 切进 Airhand）
//!   松开时照常放行给本机系统，防止本机卡键；
//! * 所有拦截事件由极轻量的回调推入无阻塞通道，在独立工作线程里通过 `native-key` 事件发给控制台主窗口，
//!   由 `RemoteInput` 统一按序入队处理（支持主窗口与弹出窗口、Ctrl↔Command 互换、长按 Esc 解除指针锁定等）。

mod keys;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::sync::Mutex;

use serde::Serialize;
#[cfg(any(target_os = "macos", windows))]
use tauri::Emitter;
use tauri::{AppHandle, Manager, WebviewWindow, WindowEvent};

/// 推给前端控制台（`"main"`）的原生键盘事件（`window` 指明当前接收它的是主窗口还是哪个弹出窗口）。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeKeyEvent {
    pub window: String,
    pub code: &'static str,
    pub down: bool,
    pub repeat: bool,
}

/// 返回给前端的当前系统拦截状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrabStatus {
    pub active: bool,
    pub permission_missing: bool,
}

#[derive(Default)]
pub struct Coordinator {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    wanted: bool,
    target_window: Option<String>,
    focused_window: Option<String>,
}

impl Inner {
    fn effective_target(&self) -> Option<&str> {
        if self.wanted
            && let (Some(t), Some(f)) = (
                self.target_window.as_deref(),
                self.focused_window.as_deref(),
            )
            && t == f
        {
            Some(t)
        } else {
            None
        }
    }
}

pub fn set_grab(app: &AppHandle, window: &WebviewWindow, enabled: bool) -> GrabStatus {
    let label = window.label().to_owned();
    let is_focused = window.is_focused().unwrap_or(false);
    let target = {
        let state = app.state::<crate::AppState>();
        let mut g = state.keygrab.inner.lock().unwrap();
        if enabled {
            g.wanted = true;
            g.target_window = Some(label.clone());
            if is_focused {
                g.focused_window = Some(label);
            } else if g.focused_window.as_deref() == Some(&label) {
                // 失焦通知可能还在队列里，不能沿用旧焦点接管本机快捷键。
                g.focused_window = None;
            }
        } else if g.target_window.as_deref() == Some(label.as_str()) || g.target_window.is_none() {
            g.wanted = false;
            g.target_window = None;
        }
        g.effective_target().map(str::to_owned)
    };
    sync(app, target.as_deref())
}

pub fn on_window_event(app: &AppHandle, label: &str, event: &WindowEvent) {
    if label != crate::CONSOLE && !label.starts_with("popout-") {
        return;
    }
    let next = match event {
        WindowEvent::Focused(focused) => {
            let state = app.state::<crate::AppState>();
            let mut g = state.keygrab.inner.lock().unwrap();
            if *focused {
                g.focused_window = Some(label.to_owned());
            } else {
                if g.focused_window.as_deref() == Some(label) {
                    g.focused_window = None;
                }
                if g.target_window.as_deref() == Some(label) {
                    g.wanted = false;
                    g.target_window = None;
                }
            }
            Some(g.effective_target().map(str::to_owned))
        }
        WindowEvent::Destroyed => {
            let state = app.state::<crate::AppState>();
            let mut g = state.keygrab.inner.lock().unwrap();
            if g.focused_window.as_deref() == Some(label) {
                g.focused_window = None;
            }
            if g.target_window.as_deref() == Some(label) {
                g.wanted = false;
                g.target_window = None;
            }
            Some(g.effective_target().map(str::to_owned))
        }
        _ => None,
    };
    if let Some(target) = next {
        sync(app, target.as_deref());
    }
}

pub fn shutdown() {
    #[cfg(target_os = "macos")]
    macos::stop();
    #[cfg(windows)]
    windows::stop();
    #[cfg(target_os = "linux")]
    linux::stop();
}

fn sync(app: &AppHandle, target: Option<&str>) -> GrabStatus {
    #[cfg(target_os = "macos")]
    return macos::sync(app, target);
    #[cfg(windows)]
    return windows::sync(app, target);
    #[cfg(target_os = "linux")]
    return linux::sync(app, target);
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    {
        let _ = (app, target);
        GrabStatus {
            active: false,
            permission_missing: false,
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
fn emit_native_key(app: &AppHandle, window: &str, code: &'static str, down: bool, repeat: bool) {
    let _ = app.emit_to(
        crate::CONSOLE,
        "native-key",
        NativeKeyEvent {
            window: window.to_owned(),
            code,
            down,
            repeat,
        },
    );
}
