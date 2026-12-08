//! Windows 隐私屏桌面遮罩：在每个物理显示器上创建一个排除了桌面采集（`WDA_EXCLUDEFROMCAPTURE`）
//! 的顶层无边框全屏窗口，显示屏保壁纸（或纯黑）。
//!
//! 物理显示器保持开启（单屏、双屏、多屏布局完全保留），本机屏幕前的人看到屏保壁纸，
//! 远程控制端通过 DXGI 桌面复制看到并操作下面的真实桌面。需要 Windows 10 2004（内部版本 19041）或更高版本。

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tracing::{info, warn};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, CreateSolidBrush, DIB_RGB_COLORS,
    DeleteObject, EndPaint, EnumDisplayMonitors, FillRect, HALFTONE, HBRUSH, HDC, HMONITOR,
    InvalidateRect, PAINTSTRUCT, SRCCOPY, SetBrushOrgEx, SetStretchBltMode, StretchDIBits,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClientRect, GetMessageW, HCURSOR, HICON, HWND_TOPMOST, HTTRANSPARENT, KillTimer, LWA_ALPHA,
    MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, RegisterClassW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOREDRAW, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity, SetWindowPos, ShowWindow,
    TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_NCHITTEST,
    WM_PAINT, WM_QUIT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, s, w};

use crate::config::{self, PrivacyStyle};
use crate::host::desktop;

const MIN_BUILD_EXCLUDE_FROM_CAPTURE: u32 = 19041;
const CLASS_NAME: PCWSTR = w!("AirhandPrivacyCover");
const TIMER_INTERVAL_MS: u32 = 400;

struct DibImage {
    width: i32,
    height: i32,
    bgra: Vec<u8>,
}

static VISUAL: Mutex<Option<Arc<DibImage>>> = Mutex::new(None);
static CLASS_ONCE: OnceLock<Result<(), String>> = OnceLock::new();

/// Windows 10 2004（19041）及以上才支持 `WDA_EXCLUDEFROMCAPTURE`，不会把遮罩窗体录进远程画面
pub fn usable() -> bool {
    static USABLE: OnceLock<bool> = OnceLock::new();
    *USABLE.get_or_init(|| {
        os_build().is_some_and(|(major, build)| major > 10 || (major == 10 && build >= MIN_BUILD_EXCLUDE_FROM_CAPTURE))
    })
}

fn os_build() -> Option<(u32, u32)> {
    unsafe {
        let ntdll = GetModuleHandleW(w!("ntdll.dll")).ok()?;
        let proc = GetProcAddress(ntdll, s!("RtlGetVersion"))?;
        let rtl_get_version: unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32 =
            core::mem::transmute(proc);
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        if rtl_get_version(&mut info) != 0 {
            return None;
        }
        Some((info.dwMajorVersion, info.dwBuildNumber))
    }
}

pub(super) struct WinCurtain {
    stop: Arc<AtomicBool>,
    tid: u32,
    thread: Option<JoinHandle<()>>,
}

impl WinCurtain {
    pub fn start() -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel::<Result<u32, String>>(1);
        let thread = std::thread::Builder::new()
            .name("airhand-win-curtain".into())
            .spawn(move || run_thread(stop_bg, tx))
            .map_err(|e| format!("can't start privacy cover thread: {e}"))?;

        match rx.recv() {
            Ok(Ok(tid)) => Ok(Self {
                stop,
                tid,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err("privacy cover thread exited unexpectedly".into())
            }
        }
    }
}

impl Drop for WinCurtain {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if self.tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn ensure_class() -> Result<(), String> {
    CLASS_ONCE
        .get_or_init(|| unsafe {
            let hmod = GetModuleHandleW(None)
                .map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
            let hinst = HINSTANCE(hmod.0);
            let brush = CreateSolidBrush(COLORREF(0));
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: HICON::default(),
                hCursor: HCURSOR::default(),
                hbrBackground: brush,
                lpszMenuName: PCWSTR::null(),
                lpszClassName: CLASS_NAME,
            };
            if RegisterClassW(&wc) == 0 {
                return Err("RegisterClassW failed".into());
            }
            Ok(())
        })
        .clone()
}

fn load_visual() -> Option<Arc<DibImage>> {
    if config::privacy_style() == PrivacyStyle::Black {
        return None;
    }
    let bytes = config::privacy_image_bytes();
    let (w, h, mut pixels) = crate::clipboard::decode_png(&bytes)?;
    for px in pixels.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Some(Arc::new(DibImage {
        width: w as i32,
        height: h as i32,
        bgra: pixels,
    }))
}

fn refresh_visual() {
    let img = load_visual();
    *VISUAL.lock().unwrap() = img;
}

struct CoverSet {
    windows: Vec<(RECT, HWND)>,
}

impl CoverSet {
    fn new() -> Self {
        Self {
            windows: Vec::new(),
        }
    }

    fn destroy_all(&mut self) {
        for (_, hwnd) in self.windows.drain(..) {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    fn sync(&mut self) -> Result<(), String> {
        let on_input = desktop::on_input_desktop();
        if !on_input {
            // 线程上有窗口时 SetThreadDesktop 会失败：先全部撤掉再切桌面
            self.destroy_all();
            desktop::follow();
        }
        let rects = monitor_rects();
        let unchanged = on_input
            && !self.windows.is_empty()
            && self.windows.len() == rects.len()
            && self
                .windows
                .iter()
                .zip(&rects)
                .all(|((a, _), b)| a == b);
        if unchanged {
            for (_, hwnd) in &self.windows {
                unsafe {
                    let _ = SetWindowPos(
                        *hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOREDRAW | SWP_NOOWNERZORDER,
                    );
                }
            }
            return Ok(());
        }

        self.destroy_all();
        if !desktop::on_input_desktop() && !desktop::follow() {
            // 非 SYSTEM 构建无法切进 Winlogon 安全桌面，暂不创建窗口，等切回 Default 后再盖上
            return Ok(());
        }
        if rects.is_empty() {
            return Ok(());
        }
        let hinst = unsafe {
            let hmod = GetModuleHandleW(None)
                .map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
            HINSTANCE(hmod.0)
        };
        for rect in rects {
            let w = (rect.right - rect.left).max(1);
            let h = (rect.bottom - rect.top).max(1);
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST
                        | WS_EX_TOOLWINDOW
                        | WS_EX_NOACTIVATE
                        | WS_EX_TRANSPARENT
                        | WS_EX_LAYERED,
                    CLASS_NAME,
                    w!("Airhand Privacy"),
                    WS_POPUP | WS_VISIBLE,
                    rect.left,
                    rect.top,
                    w,
                    h,
                    None,
                    None,
                    Some(hinst),
                    None,
                )
            }
            .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

            let setup = unsafe {
                SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)
                    .map_err(|e| format!("SetLayeredWindowAttributes failed: {e}"))
                    .and_then(|()| {
                        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)
                            .map_err(|e| format!("SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) failed: {e}"))
                    })
            };
            if let Err(e) = setup {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                self.destroy_all();
                return Err(e);
            }
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    rect.left,
                    rect.top,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
                );
            }
            self.windows.push((rect, hwnd));
        }
        Ok(())
    }

    fn repaint_all(&self) {
        for (_, hwnd) in &self.windows {
            unsafe {
                let _ = InvalidateRect(Some(*hwnd), None, false);
            }
        }
    }
}

impl Drop for CoverSet {
    fn drop(&mut self) {
        self.destroy_all();
    }
}

fn run_thread(stop: Arc<AtomicBool>, ready: std::sync::mpsc::SyncSender<Result<u32, String>>) {
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut msg = MSG::default();
        // 先创建本线程消息队列，确保 Drop 里 PostThreadMessageW(WM_QUIT) 一定能送达
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
    }
    if let Err(e) = ensure_class() {
        let _ = ready.send(Err(e));
        return;
    }
    desktop::follow();
    let mut rev = config::privacy_rev();
    refresh_visual();

    let mut covers = CoverSet::new();
    if let Err(e) = covers.sync() {
        let _ = ready.send(Err(e));
        return;
    }

    let timer_id = unsafe { SetTimer(None, 0, TIMER_INTERVAL_MS, None) };
    let tid = unsafe { GetCurrentThreadId() };
    let _ = ready.send(Ok(tid));
    info!(monitors = covers.windows.len(), "Windows privacy cover is active");

    let mut last_sync = Instant::now();
    unsafe {
        let mut msg = MSG::default();
        while !stop.load(Ordering::Acquire) {
            let ret = GetMessageW(&mut msg, None, 0, 0);
            if ret.0 <= 0 {
                break;
            }
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);

            if stop.load(Ordering::Acquire) {
                break;
            }
            if msg.message == WM_TIMER || last_sync.elapsed() >= Duration::from_millis(250) {
                last_sync = Instant::now();
                let new_rev = config::privacy_rev();
                if new_rev != rev {
                    rev = new_rev;
                    refresh_visual();
                    covers.repaint_all();
                }
                if let Err(e) = covers.sync() {
                    warn!("can't refresh privacy cover windows: {e}");
                }
            }
        }
        if timer_id != 0 {
            let _ = KillTimer(None, timer_id);
        }
    }
    drop(covers);
    *VISUAL.lock().unwrap() = None;
}

unsafe extern "system" fn enum_monitor(
    _hmon: HMONITOR,
    _hdc: HDC,
    rect: *mut RECT,
    lparam: LPARAM,
) -> windows::core::BOOL {
    if !rect.is_null() {
        let out = unsafe { &mut *(lparam.0 as *mut Vec<RECT>) };
        let r = unsafe { *rect };
        if r.right > r.left && r.bottom > r.top {
            out.push(r);
        }
    }
    true.into()
}

fn monitor_rects() -> Vec<RECT> {
    let mut rects = Vec::new();
    let ptr = (&mut rects as *mut Vec<RECT>) as isize;
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(enum_monitor), LPARAM(ptr));
    }
    rects
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_DISPLAYCHANGE => {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rc = RECT::default();
            if unsafe { GetClientRect(hwnd, &mut rc) }.is_ok() {
                paint_cover(hdc, &rc);
            }
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_cover(hdc: HDC, rc: &RECT) {
    let cw = rc.right - rc.left;
    let ch = rc.bottom - rc.top;
    if cw <= 0 || ch <= 0 {
        return;
    }
    let visual = VISUAL.lock().unwrap().clone();
    let Some(img) = visual else {
        unsafe {
            let brush: HBRUSH = CreateSolidBrush(COLORREF(0));
            let _ = FillRect(hdc, rc, brush);
            let _ = DeleteObject(brush.into());
        }
        return;
    };
    if img.width <= 0 || img.height <= 0 {
        return;
    }

    let iw = img.width as i64;
    let ih = img.height as i64;
    let cw64 = cw as i64;
    let ch64 = ch as i64;

    // Aspect-fill：等比缩放铺满整块屏幕并居中裁剪溢出边
    let (dx, dy, dw, dh) = if cw64 * ih > iw * ch64 {
        let dw = cw;
        let dh = ((cw64 * ih) / iw).max(1) as i32;
        (0, (ch - dh) / 2, dw, dh)
    } else {
        let dh = ch;
        let dw = ((ch64 * iw) / ih).max(1) as i32;
        ((cw - dw) / 2, 0, dw, dh)
    };

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: img.width,
            biHeight: -img.height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [Default::default(); 1],
    };

    unsafe {
        let _ = SetStretchBltMode(hdc, HALFTONE);
        let _ = SetBrushOrgEx(hdc, 0, 0, None);
        let _ = StretchDIBits(
            hdc,
            dx,
            dy,
            dw,
            dh,
            0,
            0,
            img.width,
            img.height,
            Some(img.bgra.as_ptr() as *const c_void),
            &bmi,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}
