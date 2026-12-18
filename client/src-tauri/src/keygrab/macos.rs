//! macOS 系统快捷键捕获：基于 `CGEventTapCreate`（HIDEventTap → SessionEventTap fallback）。

use std::collections::HashSet;
use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, mpsc};
use std::time::Duration;

use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, kCFRunLoopDefaultMode,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType,
};
use tracing::warn;

use super::keys::{mac_code, mac_modifier_down};
use super::{GrabStatus, emit_native_key};
use crate::host::input::INJECTED;
use crate::host::macos;

const MASK: u64 = (1 << CGEventType::KeyDown.0)
    | (1 << CGEventType::KeyUp.0)
    | (1 << CGEventType::FlagsChanged.0);
const POLL: Duration = Duration::from_millis(250);

/// 回调内零开销总开关：解除时同步置为 false，防止在 run loop 唤醒前吞掉任何按键。
static ARMED: AtomicBool = AtomicBool::new(false);

struct SyncLoop(CFRetained<CFRunLoop>);
// SAFETY: Apple CoreFoundation 文档明确 `CFRunLoopStop` 可从任意线程安全调用。
unsafe impl Send for SyncLoop {}
unsafe impl Sync for SyncLoop {}

struct DispatchMsg {
    window: String,
    code: &'static str,
    down: bool,
    repeat: bool,
}

#[derive(Default)]
struct Shared {
    app: Option<AppHandleHolder>,
    target: Option<String>,
    shutdown: bool,
    status: Option<GrabStatus>,
    run_loop: Option<SyncLoop>,
}

impl Shared {
    fn set_target(&mut self, target: Option<&str>) {
        let changed = self.target.as_deref() != target;
        self.target = target.map(str::to_owned);
        if target.is_none() {
            self.status = Some(GrabStatus {
                active: false,
                permission_missing: false,
            });
        } else if changed || self.status.is_some_and(|status| !status.active) {
            self.status = None;
        }
    }

    fn keep_running(&self, window: &str) -> bool {
        // 快速失焦再聚焦时窗口名可能没变，但旧 tap 已停用。新的请求没有回执，
        // 必须重建 tap，同时丢弃上次按住的键，不能继续等旧的 run loop。
        !self.shutdown && self.target.as_deref() == Some(window) && self.status.is_some()
    }
}

struct AppHandleHolder(tauri::AppHandle);

struct Control {
    shared: Mutex<Shared>,
    cv: Condvar,
    status_cv: Condvar,
    tx: mpsc::Sender<DispatchMsg>,
}

static CONTROL: OnceLock<Control> = OnceLock::new();

fn control() -> &'static Control {
    CONTROL.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<DispatchMsg>();
        let ctrl = Control {
            shared: Mutex::new(Shared::default()),
            cv: Condvar::new(),
            status_cv: Condvar::new(),
            tx,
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
        let app = control()
            .shared
            .lock()
            .unwrap()
            .app
            .as_ref()
            .map(|h| h.0.clone());
        if let Some(app) = app {
            emit_native_key(&app, &msg.window, msg.code, msg.down, msg.repeat);
        }
    }
}

pub fn sync(app: &tauri::AppHandle, target: Option<&str>) -> GrabStatus {
    let ctrl = control();
    let mut s = ctrl.shared.lock().unwrap();
    // 与安装成功后的置位共用同一把锁，确保失焦后旧 tap 不能重新抢到键盘。
    if target.is_none() || s.target.as_deref() != target {
        ARMED.store(false, Ordering::Release);
    }
    if s.app.is_none() {
        s.app = Some(AppHandleHolder(app.clone()));
    }
    s.set_target(target);
    if let Some(rl) = &s.run_loop {
        rl.0.stop();
    }
    ctrl.cv.notify_all();
    if target.is_none() {
        ctrl.status_cv.notify_all();
    }
    if target.is_some() && s.status.is_none() {
        let (guard, _) = ctrl
            .status_cv
            .wait_timeout_while(s, Duration::from_millis(500), |st| {
                !st.shutdown && st.target.as_deref() == target && st.status.is_none()
            })
            .unwrap();
        return guard.status.unwrap_or(GrabStatus {
            active: false,
            permission_missing: !macos::accessibility_allowed(),
        });
    }
    s.status.unwrap_or(GrabStatus {
        active: false,
        permission_missing: false,
    })
}

pub fn stop() {
    ARMED.store(false, Ordering::Release);
    if let Some(ctrl) = CONTROL.get() {
        let mut s = ctrl.shared.lock().unwrap();
        s.shutdown = true;
        s.target = None;
        if let Some(rl) = &s.run_loop {
            rl.0.stop();
        }
        ctrl.cv.notify_all();
    }
}

fn manager_loop() {
    let ctrl = control();
    loop {
        let target = {
            let mut s = ctrl.shared.lock().unwrap();
            while s.target.is_none() && !s.shutdown {
                s = ctrl.cv.wait(s).unwrap();
            }
            if s.shutdown {
                return;
            }
            s.target.clone()
        };
        let Some(window) = target else { continue };
        run_tap(&window);
    }
}

fn run_tap(window: &str) {
    let ctrl = control();
    let tap = match Tap::install(window, ctrl.tx.clone()) {
        Ok(t) => t,
        Err(permission_missing) => {
            ARMED.store(false, Ordering::Release);
            let mut s = ctrl.shared.lock().unwrap();
            if s.target.as_deref() != Some(window) || s.shutdown {
                return;
            }
            s.status = Some(GrabStatus {
                active: false,
                permission_missing,
            });
            ctrl.status_cv.notify_all();
            // 权限缺失时先退出等待，避免空转；用户重新请求或打开权限后会再次 sync
            while s.keep_running(window) {
                s = ctrl.cv.wait_timeout(s, Duration::from_secs(2)).unwrap().0;
                if macos::accessibility_allowed() {
                    break;
                }
            }
            return;
        }
    };
    {
        let mut s = ctrl.shared.lock().unwrap();
        if s.target.as_deref() != Some(window) || s.shutdown {
            ARMED.store(false, Ordering::Release);
            return;
        }
        s.run_loop = Some(SyncLoop(tap.run_loop.clone()));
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
            if !s.keep_running(window) {
                break;
            }
        }
        tap.keep_enabled();
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, POLL.as_secs_f64(), false);
    }

    ARMED.store(false, Ordering::Release);
    {
        let mut s = ctrl.shared.lock().unwrap();
        s.run_loop = None;
    }
    drop(tap);
}

struct CallbackCtx {
    window: String,
    tx: mpsc::Sender<DispatchMsg>,
    port: AtomicPtr<CFMachPort>,
    swallowed: HashSet<u16>,
}

struct Tap {
    port: CFRetained<CFMachPort>,
    source: CFRetained<CFRunLoopSource>,
    run_loop: CFRetained<CFRunLoop>,
    ctx: Box<CallbackCtx>,
}

impl Tap {
    fn install(window: &str, tx: mpsc::Sender<DispatchMsg>) -> std::result::Result<Self, bool> {
        let mut ctx = Box::new(CallbackCtx {
            window: window.to_owned(),
            tx,
            port: AtomicPtr::new(null_mut()),
            swallowed: HashSet::new(),
        });
        let info = (&mut *ctx as *mut CallbackCtx).cast::<c_void>();
        let create = |at| unsafe {
            CGEvent::tap_create(
                at,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                MASK,
                Some(filter),
                info,
            )
        };
        let port = create(CGEventTapLocation::HIDEventTap)
            .or_else(|| create(CGEventTapLocation::SessionEventTap))
            .ok_or_else(|| {
                let missing = !macos::accessibility_allowed();
                warn!(
                    permission_missing = missing,
                    "can't create macOS keyboard event tap"
                );
                missing
            })?;
        ctx.port
            .store(CFRetained::as_ptr(&port).as_ptr(), Ordering::Release);
        let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
            return Err(false);
        };
        let Some(run_loop) = CFRunLoop::current() else {
            return Err(false);
        };
        run_loop.add_source(Some(&source), unsafe { kCFRunLoopDefaultMode });
        CGEvent::tap_enable(&port, true);
        Ok(Self {
            port,
            source,
            run_loop,
            ctx,
        })
    }

    fn keep_enabled(&self) {
        if !CGEvent::tap_is_enabled(&self.port) {
            CGEvent::tap_enable(&self.port, true);
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        CGEvent::tap_enable(&self.port, false);
        self.run_loop
            .remove_source(Some(&self.source), unsafe { kCFRunLoopDefaultMode });
        self.port.invalidate();
        self.ctx.swallowed.clear();
    }
}

unsafe extern "C-unwind" fn filter(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    info: *mut c_void,
) -> *mut CGEvent {
    let pass = event.as_ptr();
    let ctx = unsafe { &mut *info.cast::<CallbackCtx>() };
    if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
        let port = ctx.port.load(Ordering::Acquire);
        if let Some(port) = unsafe { port.as_ref() } {
            CGEvent::tap_enable(port, true);
        }
        return pass;
    }
    if !ARMED.load(Ordering::Acquire) {
        return pass;
    }
    let ev = unsafe { event.as_ref() };
    let field = |f| CGEvent::integer_value_field(Some(ev), f);
    if field(CGEventField::EventSourceUserData) == INJECTED {
        return pass;
    }
    let keycode = field(CGEventField::KeyboardEventKeycode) as u16;
    let Some(code) = mac_code(keycode) else {
        return pass;
    };

    let (down, repeat) = match kind {
        CGEventType::KeyDown => {
            let rep = field(CGEventField::KeyboardEventAutorepeat) != 0;
            (true, rep)
        }
        CGEventType::KeyUp => (false, false),
        CGEventType::FlagsChanged => {
            let flags = CGEvent::flags(Some(ev)).0;
            let Some(down) = mac_modifier_down(keycode, flags) else {
                return pass;
            };
            (down, false)
        }
        _ => return pass,
    };

    if down {
        ctx.swallowed.insert(keycode);
    } else if !ctx.swallowed.remove(&keycode) {
        // 进入 Airhand 之前就按下的键（如 Cmd+Tab 切入）：松开时放给系统，避免卡键
        return pass;
    }

    let _ = ctx.tx.send(DispatchMsg {
        window: ctx.window.clone(),
        code,
        down,
        repeat,
    });
    null_mut()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refocusing_the_same_window_restarts_a_disarmed_tap() {
        let mut s = Shared::default();
        s.set_target(Some("main"));
        s.status = Some(GrabStatus {
            active: true,
            permission_missing: false,
        });
        s.set_target(Some("main"));
        assert!(s.keep_running("main"));
        // The worker has not yet returned from CFRunLoop when focus comes back.
        s.set_target(None);
        s.set_target(Some("main"));
        assert!(!s.keep_running("main"));
        assert!(s.status.is_none());
    }

    #[test]
    fn retrying_a_failed_tap_requests_a_fresh_install() {
        let mut s = Shared::default();
        s.set_target(Some("main"));
        s.status = Some(GrabStatus {
            active: false,
            permission_missing: true,
        });
        s.set_target(Some("main"));
        assert!(s.status.is_none());
    }
}
