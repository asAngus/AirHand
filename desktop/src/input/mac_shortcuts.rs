// The filter and GPUI view both run on the macOS main run loop. Only
// OS-reserved shortcuts from the active remote canvas cross this boundary.
use super::Keyboard;
use gpui_kit::{Context, Modifiers, Task, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::RefCell, ffi::c_void, ptr::NonNull};

struct Sink {
    wake: async_channel::Sender<()>,
    pending: RefCell<Vec<Shortcut>>,
}

pub(super) struct Shortcut {
    pub code: &'static str,
    pub mods: Modifiers,
}

pub(super) struct Lock {
    handle: NonNull<c_void>,
    sink: Box<Sink>,
    _listener: Task<()>,
}

#[derive(Default)]
pub(super) enum Forwarding {
    #[default]
    Ready,
    Active(Lock),
    Local,
}

type Forward = extern "C" fn(*const c_void, u16, bool, bool, bool, bool) -> bool;
unsafe extern "C" {
    fn ah_shortcuts_start(view: *mut c_void, sink: *const c_void, forward: Forward) -> *mut c_void;
    fn ah_shortcuts_stop(handle: *mut c_void);
    fn ah_shortcuts_active(handle: *mut c_void) -> bool;
}

extern "C" fn push(
    sink: *const c_void,
    key: u16,
    platform: bool,
    control: bool,
    alt: bool,
    shift: bool,
) -> bool {
    let code = match key {
        48 => "Tab",
        50 => "Backquote",
        49 => "Space",
        12 => "KeyQ",
        20 => "Digit3",
        21 => "Digit4",
        23 => "Digit5",
        123 => "ArrowLeft",
        124 => "ArrowRight",
        125 => "ArrowDown",
        126 => "ArrowUp",
        _ => return false,
    };
    // SAFETY: Lock owns the stable Box and invalidates the main-loop source
    // synchronously before freeing it. No events are delivered on other threads.
    let sink = unsafe { &*sink.cast::<Sink>() };
    let Ok(mut queue) = sink.pending.try_borrow_mut() else {
        return false;
    };
    if queue.len() >= 32 || sink.wake.is_closed() {
        return false;
    }
    queue.push(Shortcut {
        code,
        mods: Modifiers {
            platform,
            control,
            alt,
            shift,
            ..Default::default()
        },
    });
    let _ = sink.wake.try_send(());
    true
}

impl Lock {
    pub(super) fn take(&self) -> Vec<Shortcut> {
        self.sink.pending.take()
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: exactly one retained native handle per Lock, owned by the UI thread.
        unsafe {
            ah_shortcuts_stop(self.handle.as_ptr());
        }
    }
}

impl Keyboard {
    pub fn stop_lock(&mut self) {
        self.forwarding = Forwarding::Ready;
    }
    pub fn pause_shortcuts(&mut self) {
        self.forwarding = Forwarding::Local;
    }
    pub fn resume_shortcuts(&mut self) {
        if matches!(self.forwarding, Forwarding::Local) {
            self.stop_lock();
        }
    }
    pub fn lock_active(&self) -> bool {
        matches!(&self.forwarding,Forwarding::Active(lock) if unsafe{ah_shortcuts_active(lock.handle.as_ptr())})
    }
    pub fn ready_for_shortcuts(&self) -> bool {
        matches!(self.forwarding, Forwarding::Ready) && !self.pressed() && self.local.is_empty()
    }
    pub fn ensure_shortcuts<T: 'static>(
        &mut self,
        window: &Window,
        cx: &Context<T>,
        deliver: fn(&mut T, &mut Window, &mut Context<T>),
    ) {
        if !self.ready_for_shortcuts() || window.modifiers().modified() {
            return;
        }
        let Ok(hwnd) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::AppKit(view) = hwnd.as_raw() else {
            return;
        };
        let (wake, rx) = async_channel::bounded(1);
        let sink = Box::new(Sink {
            wake,
            pending: RefCell::default(),
        });
        // SAFETY: GPUI owns the view. The native code holds its window weakly.
        let handle = unsafe {
            ah_shortcuts_start(
                view.ns_view.as_ptr(),
                std::ptr::from_ref(&*sink).cast(),
                push,
            )
        };
        let Some(handle) = NonNull::new(handle) else {
            self.pause_shortcuts();
            return;
        };
        self.forwarding = Forwarding::Active(Lock {
            handle,
            sink,
            _listener: cx.spawn_in(window, async move |view, cx| {
                while rx.recv().await.is_ok() {
                    if view.update_in(cx, deliver).is_err() {
                        break;
                    }
                }
            }),
        });
    }
}
