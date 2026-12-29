//! Windows GDI 屏幕采集回退：当 DXGI Desktop Duplication 不可用（例如 RDP 会话、部分虚拟显卡
//! 或控制台被锁屏/安全策略限制返回 `0x80070005` `E_ACCESSDENIED`）时通过 `BitBlt` 采集桌面。

use std::ffi::c_void;
use std::time::Duration;

use airhand_proto::session::{CursorShape, DisplayInfo};
use anyhow::{Context, Result, anyhow, bail};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC,
    GetDIBits, GetMonitorInfoW, GetObjectW, HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITORINFO,
    MONITORINFOEXW, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSOR_SUPPRESSED, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo,
    GetIconInfo, HICON, ICONINFO,
};
use windows::core::BOOL;

use super::{CaptureUpdate, Capturer, CursorVisibility, FramePool};

struct Monitor {
    hmon: HMONITOR,
    rect: RECT,
    name: String,
    primary: bool,
}

unsafe extern "system" fn enum_monitor(
    hmon: HMONITOR,
    _: HDC,
    _: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = unsafe { &mut *(lparam.0 as *mut Vec<Monitor>) };
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(hmon, (&raw mut mi).cast::<MONITORINFO>()) }.as_bool() {
        let r = mi.monitorInfo.rcMonitor;
        if r.right > r.left && r.bottom > r.top {
            let raw = String::from_utf16_lossy(&mi.szDevice);
            let name = raw
                .trim_end_matches('\0')
                .trim_start_matches(r"\\.\")
                .to_string();
            list.push(Monitor {
                hmon,
                rect: r,
                name,
                primary: mi.monitorInfo.dwFlags & 1 != 0,
            });
        }
    }
    true.into()
}

fn monitors() -> Result<Vec<Monitor>> {
    let mut list: Vec<Monitor> = Vec::new();
    let ptr = (&raw mut list) as isize;
    unsafe {
        if !EnumDisplayMonitors(None, None, Some(enum_monitor), LPARAM(ptr)).as_bool() {
            bail!("EnumDisplayMonitors failed");
        }
    }
    list.sort_by_key(|m| (!m.primary, m.rect.left, m.rect.top));
    Ok(list)
}

pub fn displays() -> Result<Vec<DisplayInfo>> {
    Ok(monitors()?
        .into_iter()
        .enumerate()
        .map(|(i, m)| DisplayInfo {
            index: i as u8,
            name: m.name,
            x: m.rect.left,
            y: m.rect.top,
            width: (m.rect.right - m.rect.left) as u32,
            height: (m.rect.bottom - m.rect.top) as u32,
            primary: m.primary,
        })
        .collect())
}

struct ScreenDc(HDC);

impl ScreenDc {
    fn open() -> Result<Self> {
        let dc = unsafe { GetDC(None) };
        if dc.is_invalid() {
            bail!("GetDC returned null");
        }
        Ok(Self(dc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseDC(None, self.0);
        }
    }
}

pub struct GdiCapturer {
    hmon: HMONITOR,
    rect: RECT,
    width: u32,
    height: u32,
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    dib_bits: *mut u8,
    prev_buf: Vec<u8>,
    first: bool,
    drawn_fresh: bool,
    cursor_vis: Option<CursorVisibility>,
    cursor_here: Option<bool>,
    cursor_pos: (i32, i32),
    last_cursor: isize,
    hotspot: (i32, i32),
}

impl Drop for GdiCapturer {
    fn drop(&mut self) {
        unsafe {
            if !self.old_obj.is_invalid() {
                let _ = SelectObject(self.mem_dc, self.old_obj);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            if !self.mem_dc.is_invalid() {
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

impl GdiCapturer {
    pub fn open(index: u8) -> Result<Self> {
        if !crate::runtime::desktop::follow() {
            bail!("input desktop unavailable");
        }
        let list = monitors()?;
        let m = list
            .get(index as usize)
            .ok_or_else(|| anyhow!("display {index} doesn't exist"))?;
        let width = (m.rect.right - m.rect.left) as u32;
        let height = (m.rect.bottom - m.rect.top) as u32;
        if width == 0 || height == 0 {
            bail!("display {index} has zero size");
        }

        let screen = ScreenDc::open()?;
        let mem_dc = unsafe { CreateCompatibleDC(Some(screen.0)) };
        if mem_dc.is_invalid() {
            bail!("CreateCompatibleDC returned null");
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits_ptr: *mut c_void = std::ptr::null_mut();
        let bitmap = match unsafe {
            CreateDIBSection(Some(screen.0), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
        } {
            Ok(b) if !b.is_invalid() && !bits_ptr.is_null() => b,
            Ok(b) => {
                unsafe {
                    if !b.is_invalid() {
                        let _ = DeleteObject(b.into());
                    }
                    let _ = DeleteDC(mem_dc);
                }
                bail!("CreateDIBSection returned null");
            }
            Err(e) => {
                unsafe {
                    let _ = DeleteDC(mem_dc);
                }
                return Err(e).context("CreateDIBSection");
            }
        };
        let old_obj = unsafe { SelectObject(mem_dc, bitmap.into()) };
        if old_obj.is_invalid() {
            unsafe {
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(mem_dc);
            }
            bail!("SelectObject failed");
        }

        Ok(Self {
            hmon: m.hmon,
            rect: m.rect,
            width,
            height,
            mem_dc,
            bitmap,
            old_obj,
            dib_bits: bits_ptr.cast::<u8>(),
            prev_buf: vec![0u8; width as usize * height as usize * 4],
            first: true,
            drawn_fresh: false,
            cursor_vis: None,
            cursor_here: None,
            cursor_pos: (0, 0),
            last_cursor: 0,
            hotspot: (0, 0),
        })
    }

    fn dib_slice(&self) -> &[u8] {
        unsafe {
            std::slice::from_raw_parts(
                self.dib_bits,
                self.width as usize * self.height as usize * 4,
            )
        }
    }
}

impl Capturer for GdiCapturer {
    fn next(
        &mut self,
        timeout: Duration,
        pool: &mut FramePool,
        draw: bool,
    ) -> Result<CaptureUpdate> {
        if !crate::runtime::desktop::on_input_desktop() {
            bail!("input desktop changed");
        }
        let mut mi = MONITORINFO::default();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if !unsafe { GetMonitorInfoW(self.hmon, &mut mi) }.as_bool() || mi.rcMonitor != self.rect {
            bail!("display layout changed");
        }

        let screen = ScreenDc::open()?;
        unsafe {
            BitBlt(
                self.mem_dc,
                0,
                0,
                self.width as i32,
                self.height as i32,
                Some(screen.0),
                self.rect.left,
                self.rect.top,
                SRCCOPY | CAPTUREBLT,
            )
            .context("BitBlt")?;
            // Finish writing the DIB before its memory is read on this thread.
            if !GdiFlush().as_bool() {
                bail!("GdiFlush failed");
            }
        }
        drop(screen);

        let mut update = CaptureUpdate::default();
        // SAFETY: `self.dib_bits` holds `width * height * 4` bytes until `DrawIconEx` below.
        let dib = unsafe {
            std::slice::from_raw_parts(
                self.dib_bits,
                self.width as usize * self.height as usize * 4,
            )
        };
        if self.first || dib != self.prev_buf.as_slice() {
            self.prev_buf.copy_from_slice(dib);
            let mut frame = pool.checkout(self.width, self.height);
            std::sync::Arc::get_mut(&mut frame)
                .expect("unique frame")
                .pixels_mut()
                .copy_from_slice(&self.prev_buf);
            update.frame = Some(frame);
            self.first = false;
        }

        let mut ci = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        let has_cursor = unsafe { GetCursorInfo(&mut ci) }.is_ok()
            && (ci.flags.0 & CURSOR_SHOWING.0) != 0
            && (ci.flags.0 & CURSOR_SUPPRESSED.0) == 0
            && !ci.hCursor.is_invalid();
        let vis = if has_cursor {
            CursorVisibility::Shown
        } else {
            CursorVisibility::Hidden
        };
        if self.cursor_vis != Some(vis) {
            self.cursor_vis = Some(vis);
            update.cursor_visibility = Some(vis);
        }

        let pos = (ci.ptScreenPos.x, ci.ptScreenPos.y);
        let here = has_cursor
            && (self.rect.left..self.rect.right).contains(&pos.0)
            && (self.rect.top..self.rect.bottom).contains(&pos.1);
        if self.cursor_here != Some(here) {
            self.cursor_here = Some(here);
            update.cursor_here = Some(here);
        }
        let cursor_moved = pos != self.cursor_pos;
        self.cursor_pos = pos;

        let cursor_id = if has_cursor { ci.hCursor.0 as isize } else { 0 };
        let mut cursor_changed = false;
        if has_cursor && cursor_id != self.last_cursor {
            self.last_cursor = cursor_id;
            cursor_changed = true;
            if let Some((shape, hot)) = read_cursor_shape(HICON(ci.hCursor.0)) {
                self.hotspot = hot;
                update.cursor_shape = Some(shape);
            } else {
                self.hotspot = (0, 0);
            }
        }

        if !draw {
            self.drawn_fresh = false;
        } else if update.frame.is_some() || cursor_moved || cursor_changed || !self.drawn_fresh {
            if has_cursor {
                let x = pos.0 - self.rect.left - self.hotspot.0;
                let y = pos.1 - self.rect.top - self.hotspot.1;
                unsafe {
                    let _ = DrawIconEx(
                        self.mem_dc,
                        x,
                        y,
                        HICON(ci.hCursor.0),
                        0,
                        0,
                        0,
                        None,
                        DI_NORMAL,
                    );
                    if !GdiFlush().as_bool() {
                        bail!("GdiFlush failed");
                    }
                }
            }
            let mut drawn = pool.checkout(self.width, self.height);
            std::sync::Arc::get_mut(&mut drawn)
                .expect("unique frame")
                .pixels_mut()
                .copy_from_slice(self.dib_slice());
            update.drawn = Some(drawn);
            self.drawn_fresh = true;
        }

        // BitBlt does not wait for a new frame. Avoid spinning on a static desktop.
        if update.frame.is_none() && update.drawn.is_none() {
            std::thread::sleep(timeout.min(Duration::from_millis(16)));
        }
        Ok(update)
    }
}

fn read_cursor_shape(icon: HICON) -> Option<(CursorShape, (i32, i32))> {
    let mut ii = ICONINFO::default();
    unsafe { GetIconInfo(icon, &mut ii) }.ok()?;
    struct IconGuard(ICONINFO);
    impl Drop for IconGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.0.hbmMask.is_invalid() {
                    let _ = DeleteObject(self.0.hbmMask.into());
                }
                if !self.0.hbmColor.is_invalid() {
                    let _ = DeleteObject(self.0.hbmColor.into());
                }
            }
        }
    }
    let guard = IconGuard(ii);
    let hot = (guard.0.xHotspot as i32, guard.0.yHotspot as i32);

    let dc = ScreenDc::open().ok()?;
    let target_bm = if !guard.0.hbmColor.is_invalid() {
        guard.0.hbmColor
    } else {
        guard.0.hbmMask
    };
    if target_bm.is_invalid() {
        return None;
    }
    let mut bm = BITMAP::default();
    if unsafe {
        GetObjectW(
            target_bm.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&raw mut bm).cast()),
        )
    } == 0
    {
        return None;
    }
    let w = bm.bmWidth as usize;
    let h = if guard.0.hbmColor.is_invalid() {
        (bm.bmHeight as usize) / 2
    } else {
        bm.bmHeight as usize
    };
    if w == 0 || h == 0 || w > 256 || h > 256 {
        return None;
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut rgba = vec![0u8; w * h * 4];
    if !guard.0.hbmColor.is_invalid() {
        let lines = unsafe {
            GetDIBits(
                dc.0,
                guard.0.hbmColor,
                0,
                h as u32,
                Some(rgba.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        };
        if lines == 0 {
            return None;
        }
        let has_alpha = rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
        for p in rgba.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            if !has_alpha {
                p[3] = 255;
            }
        }
        if !has_alpha && !guard.0.hbmMask.is_invalid() {
            let mut mask = vec![0u8; w * h * 4];
            let mut mask_bmi = bmi;
            if unsafe {
                GetDIBits(
                    dc.0,
                    guard.0.hbmMask,
                    0,
                    h as u32,
                    Some(mask.as_mut_ptr().cast()),
                    &mut mask_bmi,
                    DIB_RGB_COLORS,
                )
            } > 0
            {
                for (px, m) in rgba
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(mask.as_chunks::<4>().0)
                {
                    if m[0] != 0 && px[0] == 0 && px[1] == 0 && px[2] == 0 {
                        px[3] = 0;
                    }
                }
            }
        }
    } else {
        // 单色光标（例如文本 I 形指针）：上半 AND、下半 XOR
        let mut mask_bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -((h * 2) as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut mask = vec![0u8; w * h * 2 * 4];
        let lines = unsafe {
            GetDIBits(
                dc.0,
                guard.0.hbmMask,
                0,
                (h * 2) as u32,
                Some(mask.as_mut_ptr().cast()),
                &mut mask_bmi,
                DIB_RGB_COLORS,
            )
        };
        if lines == 0 {
            return None;
        }
        let row = w * 4;
        for y in 0..h {
            for x in 0..w {
                let i = y * row + x * 4;
                let and = mask[i] != 0;
                let xor = mask[(y + h) * row + x * 4] != 0;
                let out = &mut rgba[i..i + 4];
                match (and, xor) {
                    (false, false) => out.copy_from_slice(&[0, 0, 0, 255]),
                    (false, true) => out.copy_from_slice(&[255, 255, 255, 255]),
                    (true, false) => {}
                    (true, true) => out.copy_from_slice(&[0, 0, 0, 255]),
                }
            }
        }
    }
    Some((
        CursorShape {
            width: w as u16,
            height: h as u16,
            hot_x: hot.0.clamp(0, w as i32 - 1) as u16,
            hot_y: hot.1.clamp(0, h as i32 - 1) as u16,
            rgba,
        },
        hot,
    ))
}
