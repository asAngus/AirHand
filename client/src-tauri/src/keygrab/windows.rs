//! Windows 系统快捷键捕获：基于低级键盘钩子 `WH_KEYBOARD_LL`（仅在目标窗口聚焦且开启时安装）。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, mpsc};
use std::time::Duration;

use tauri::Manager;
use tracing::warn;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_PACKET;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetForegroundWindow, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_EXTENDED, LLKHF_INJECTED, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW,
    PostThreadMessageW, QS_ALLINPUT, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WM_KEYDOWN, WM_KEYUP, WM_NULL, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use super::keys::win_code;
use super::{GrabStatus, emit_native_key};
use crate::host::input::INJECTED;

const POLL_MS: u32 = 250;

static ARMED: AtomicBool = AtomicBool::new(false);
static TARGET_HWND: AtomicUsize = AtomicUsize::new(0);

struct DispatchMsg {
    window: String,
    code: &'static str,
    down: bool,
    repeat: bool,
}

#[derive(Default)]
struct Shared {
    app: Option<tauri::AppHandle>,
    target: Option<String>,
    hwnd: usize,
    shutdown: bool,
    thread_id: u32,
    status: Option<GrabStatus>,
}

struct Control {
    shared: Mutex<Shared>,
    cv: Condvar,
    status_cv: Condvar,
}

static CONTROL: OnceLock<Control> = OnceLock::new();
static TX: OnceLock<mpsc::Sender<DispatchMsg>> = OnceLock::new();

thread_local! {
    static SWALLOWED: std::cell::RefCell<HashSet<&'static str>> = std::cell::RefCell::new(HashSet::new());
    static HOOK_WINDOW: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

fn control() -> &'static Control {
    CONTROL.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<DispatchMsg>();
        let _ = TX.set(tx);
        let ctrl = Control {
            shared: Mutex::new(Shared::default()),
            cv: Condvar::new(),
            status_cv: Condvar::new(),
        };
        let _ = std::thread::Builder::new()
            .name("airhand-keygrab-dispatch".into())
            .spawn(move || dispatch_loop(rx));
        let _ = std::thread::Builder::new()
            .name("airhand-keygrab".into())
            .spawn(manager_loop);
        ctrl
    })
}

fn dispatch_loop(rx: mpsc::Receiver<DispatchMsg>) {
    while let Ok(msg) = rx.recv() {
        let app = control().shared.lock().unwrap().app.clone();
        if let Some(app) = app {
            emit_native_key(&app, &msg.window, msg.code, msg.down, msg.repeat);
        }
    }
}

pub fn sync(app: &tauri::AppHandle, target: Option<&str>) -> GrabStatus {
    let hwnd = target
        .and_then(|label| app.get_webview_window(label))
        .and_then(|w| w.hwnd().ok())
        .map(|h| h.0 as usize)
        .unwrap_or(0);
    if target.is_none() || hwnd == 0 {
        ARMED.store(false, Ordering::Release);
        TARGET_HWND.store(0, Ordering::Release);
    } else {
        TARGET_HWND.store(hwnd, Ordering::Release);
    }
    let ctrl = control();
    let mut s = ctrl.shared.lock().unwrap();
    if s.app.is_none() {
        s.app = Some(app.clone());
    }
    let next = (hwnd != 0).then(|| target.unwrap().to_owned());
    let changed = s.target != next || s.hwnd != hwnd;
    s.target = next.clone();
    s.hwnd = hwnd;
    if next.is_none() {
        s.status = Some(GrabStatus {
            active: false,
            permission_missing: false,
        });
    } else if changed {
        s.status = None;
    }
    let tid = s.thread_id;
    ctrl.cv.notify_all();
    if tid != 0 {
        let _ = unsafe { PostThreadMessageW(tid, WM_NULL, WPARAM(0), LPARAM(0)) };
    }
    if next.is_some() && s.status.is_none() {
        let (guard, _) = ctrl
            .status_cv
            .wait_timeout_while(s, Duration::from_millis(500), |st| {
                !st.shutdown && st.status.is_none()
            })
            .unwrap();
        return guard.status.unwrap_or(GrabStatus {
            active: false,
            permission_missing: false,
        });
    }
    s.status.unwrap_or(GrabStatus {
        active: false,
        permission_missing: false,
    })
}

pub fn stop() {
    ARMED.store(false, Ordering::Release);
    TARGET_HWND.store(0, Ordering::Release);
    if let Some(ctrl) = CONTROL.get() {
        let mut s = ctrl.shared.lock().unwrap();
        s.shutdown = true;
        s.target = None;
        let tid = s.thread_id;
        ctrl.cv.notify_all();
        if tid != 0 {
            let _ = unsafe { PostThreadMessageW(tid, WM_NULL, WPARAM(0), LPARAM(0)) };
        }
    }
}

struct Hook(HHOOK);

impl Hook {
    fn install() -> windows::core::Result<Self> {
        let module = unsafe { GetModuleHandleW(None) }
            .ok()
            .map(|m| HINSTANCE(m.0));
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0) }.map(Self)
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

fn manager_loop() {
    let ctrl = control();
    {
        ctrl.shared.lock().unwrap().thread_id = unsafe { GetCurrentThreadId() };
    }
    loop {
        let window = {
            let mut s = ctrl.shared.lock().unwrap();
            while s.target.is_none() && !s.shutdown {
                s = ctrl.cv.wait(s).unwrap();
            }
            if s.shutdown {
                return;
            }
            s.target.clone()
        };
        let Some(window) = window else { continue };
        HOOK_WINDOW.with(|w| *w.borrow_mut() = window.clone());
        SWALLOWED.with(|set| set.borrow_mut().clear());
        let hook = match Hook::install() {
            Ok(h) => h,
            Err(e) => {
                warn!("can't install keyboard hook: {e}");
                let mut s = ctrl.shared.lock().unwrap();
                s.status = Some(GrabStatus {
                    active: false,
                    permission_missing: false,
                });
                ctrl.status_cv.notify_all();
                while s.target.as_deref() == Some(window.as_str()) && !s.shutdown {
                    s = ctrl.cv.wait(s).unwrap();
                }
                continue;
            }
        };
        {
            let mut s = ctrl.shared.lock().unwrap();
            if s.target.as_deref() != Some(window.as_str()) || s.shutdown {
                ARMED.store(false, Ordering::Release);
                drop(hook);
                continue;
            }
            ARMED.store(true, Ordering::Release);
            s.status = Some(GrabStatus {
                active: true,
                permission_missing: false,
            });
            ctrl.status_cv.notify_all();
        }
        loop {
            {
                let s = ctrl.shared.lock().unwrap();
                if s.shutdown || s.target.as_deref() != Some(window.as_str()) {
                    break;
                }
            }
            let _ = unsafe { MsgWaitForMultipleObjects(None, false, POLL_MS, QS_ALLINPUT) };
            let mut msg = MSG::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&msg) };
            }
        }
        ARMED.store(false, Ordering::Release);
        SWALLOWED.with(|set| set.borrow_mut().clear());
        drop(hook);
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && ARMED.load(Ordering::Acquire) {
        let target_hwnd = TARGET_HWND.load(Ordering::Acquire);
        let fg = unsafe { GetForegroundWindow() };
        if target_hwnd != 0 && fg == HWND(target_hwnd as *mut _) {
            let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let ours = k.flags.contains(LLKHF_INJECTED) && k.dwExtraInfo == INJECTED;
            if !ours && k.vkCode != VK_PACKET.0 as u32 {
                let down = match wparam.0 as u32 {
                    WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
                    WM_KEYUP | WM_SYSKEYUP => Some(false),
                    _ => None,
                };
                if let Some(down) = down
                    && let Some(w3c) =
                        win_code(k.vkCode, k.scanCode, k.flags.contains(LLKHF_EXTENDED))
                {
                    let handle = if down {
                        let repeat = SWALLOWED.with(|set| !set.borrow_mut().insert(w3c));
                        Some((true, repeat))
                    } else {
                        let was_ours = SWALLOWED.with(|set| set.borrow_mut().remove(w3c));
                        was_ours.then_some((false, false))
                    };
                    if let Some((down, repeat)) = handle {
                        if let Some(tx) = TX.get() {
                            HOOK_WINDOW.with(|w| {
                                let _ = tx.send(DispatchMsg {
                                    window: w.borrow().clone(),
                                    code: w3c,
                                    down,
                                    repeat,
                                });
                            });
                        }
                        return LRESULT(1);
                    }
                }
            }
        } else {
            SWALLOWED.with(|set| set.borrow_mut().clear());
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
