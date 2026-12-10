//! Airhand 鸿蒙（HarmonyOS NEXT / API 18+）控制端核心：C++ NDK / NAPI 通过 C ABI 调用。
//!
//! 复用了 `crates/airhand-mobile` 的网络、会话、文件传输和在途码率控制：
//! * `ah_ctl_*`：中转连接、控制端会话与音视频/事件轮询；
//! * `ah_files_*`：远端剪贴板文件列目录与按块读取；
//! * Rust 返回的字符串用 [`ah_string_free`] 释放，字节用 [`ah_bytes_free`] 释放。

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Once};
use std::time::Duration;

use airhand_mobile::ctl::{Ctl, LinkSettings};
use airhand_mobile::files;

pub use airhand_mobile::{hex, unhex};

static NEXT: AtomicI64 = AtomicI64::new(1);
static CTLS: LazyLock<Mutex<HashMap<i64, Arc<Ctl>>>> = LazyLock::new(Mutex::default);

fn ctl(h: i64) -> Option<Arc<Ctl>> {
    CTLS.lock().unwrap().get(&h).cloned()
}

/// # Safety
/// `s` 为空或者是以 `\0` 结尾的 UTF-8 C 字符串。
unsafe fn read_str(s: *const c_char) -> Option<String> {
    if s.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(s) }.to_str().ok().map(str::to_owned)
}

fn out_str(s: Option<String>) -> *mut c_char {
    match s {
        Some(s) => CString::new(s.replace('\0', ""))
            .map(CString::into_raw)
            .unwrap_or(std::ptr::null_mut()),
        None => std::ptr::null_mut(),
    }
}

/// # Safety
/// `err` 为空或者指向可写指针。
unsafe fn set_err(err: *mut *mut c_char, msg: String) {
    if !err.is_null() {
        unsafe { *err = out_str(Some(msg)) };
    }
}

fn timeout(ms: i32) -> Duration {
    Duration::from_millis(ms.max(0) as u64)
}

fn guard<T>(default: T, f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(default)
}

/// # Safety
/// `ptr` 为空或指向至少 `len` 个可读字节。
unsafe fn bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

/// 释放由本库返回的 C 字符串。
///
/// # Safety
/// `s` 必须为本库返回的有效字符串或空指针，且仅释放一次。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}

/// 释放由 [`ah_ctl_poll_session`] 返回的字节缓冲区。
///
/// # Safety
/// `p` 与 `len` 必须来自 [`ah_ctl_poll_session`] 且仅释放一次。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_bytes_free(p: *mut u8, len: usize) {
    if !p.is_null() {
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, len)) });
    }
}

/// 鸿蒙 HiLog 桥接回调：`level` 为 1..5（Error/Warn/Info/Debug/Trace）。
pub type LogFn = extern "C" fn(level: i32, msg: *const c_char);

static LOGGER: Mutex<Option<LogFn>> = Mutex::new(None);

struct LogLine {
    level: i32,
    buf: Vec<u8>,
}

impl std::io::Write for LogLine {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for LogLine {
    fn drop(&mut self) {
        while self.buf.last().is_some_and(|c| *c == b'\n') {
            self.buf.pop();
        }
        self.buf.retain(|c| *c != 0);
        let f = *LOGGER.lock().unwrap();
        match (f, CString::new(std::mem::take(&mut self.buf))) {
            (Some(cb), Ok(msg)) => cb(self.level, msg.as_ptr()),
            (None, Ok(msg)) => eprintln!("{}", msg.to_string_lossy()),
            _ => {}
        }
    }
}

struct MakeLogLine;

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for MakeLogLine {
    type Writer = LogLine;

    fn make_writer(&'a self) -> LogLine {
        LogLine {
            level: 3,
            buf: Vec::new(),
        }
    }

    fn make_writer_for(&'a self, meta: &tracing::Metadata<'_>) -> LogLine {
        let level = match *meta.level() {
            tracing::Level::ERROR => 1,
            tracing::Level::WARN => 2,
            tracing::Level::INFO => 3,
            tracing::Level::DEBUG => 4,
            tracing::Level::TRACE => 5,
        };
        LogLine {
            level,
            buf: Vec::new(),
        }
    }
}

/// 初始化日志（仅首调生效）。
///
/// # Safety
/// `filter` 为空或以 `\0` 结尾。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_init(filter: *const c_char, log: Option<LogFn>) {
    let filter = unsafe { read_str(filter) }.unwrap_or_else(|| "info".into());
    *LOGGER.lock().unwrap() = log;
    static ONCE: Once = Once::new();
    ONCE.call_once(move || {
        let env_filter = tracing_subscriber::EnvFilter::try_new(&filter)
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
        let _ = tracing_subscriber::fmt()
            .with_env_filter(env_filter)
            .with_ansi(false)
            .with_target(true)
            .without_time()
            .with_writer(MakeLogLine)
            .try_init();
        std::panic::set_hook(Box::new(|info| tracing::error!("panic: {info}")));
        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            protocol = airhand_proto::SIGNAL_VERSION,
            "airhand ohos native library loaded"
        );
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_protocol_version() -> i32 {
    airhand_proto::SIGNAL_VERSION as i32
}

/// 校验服务器证书指纹格式：合法返回 NULL，否则返回错误原因。
///
/// # Safety
/// `fp` 为空或以 `\0` 结尾。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_check_fingerprint(fp: *const c_char) -> *mut c_char {
    let fp = unsafe { read_str(fp) }.unwrap_or_default();
    out_str(
        airhand_link::net::parse_fingerprint(&fp)
            .err()
            .map(|e| e.to_string()),
    )
}

/// 启动控制端服务（自动重连中转），失败返回 0。
///
/// # Safety
/// `cfg` 为以 `\0` 结尾的 `LinkSettings` JSON；`err` 为空或可写。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_start(cfg: *const c_char, err: *mut *mut c_char) -> i64 {
    let Some(cfg) = (unsafe { read_str(cfg) }) else {
        unsafe { set_err(err, "null config".into()) };
        return 0;
    };
    let cfg: LinkSettings = match serde_json::from_str(&cfg) {
        Ok(c) => c,
        Err(e) => {
            unsafe { set_err(err, format!("bad config: {e}")) };
            return 0;
        }
    };
    match guard(Err(anyhow::anyhow!("panic")), || Ctl::start(&cfg)) {
        Ok(c) => {
            let h = NEXT.fetch_add(1, Ordering::Relaxed);
            CTLS.lock().unwrap().insert(h, c);
            h
        }
        Err(e) => {
            unsafe { set_err(err, format!("{e:#}")) };
            0
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_ctl_stop(h: i64) {
    let c = CTLS.lock().unwrap().remove(&h);
    guard((), move || drop(c));
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_ctl_poll_event(h: i64, timeout_ms: i32) -> *mut c_char {
    let Some(c) = ctl(h) else {
        return std::ptr::null_mut();
    };
    out_str(guard(None, || c.poll_event(timeout(timeout_ms))))
}

/// 执行控制端 JSON 命令。
///
/// # Safety
/// `json` 为以 `\0` 结尾的 JSON 字符串。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_call(h: i64, json: *const c_char) -> *mut c_char {
    let json = unsafe { read_str(json) }.unwrap_or_default();
    let r = match ctl(h) {
        Some(c) => guard(
            r#"{"err":{"kind":"failed","detail":"panic"}}"#.to_string(),
            || c.call(&json),
        ),
        None => r#"{"err":{"kind":"notConnected"}}"#.to_string(),
    };
    out_str(Some(r))
}

/// 轮询会话媒体包或事件：1 有数据（`*out` / `*len`）；0 超时；-1 会话已关闭。
///
/// # Safety
/// `out` 和 `len` 必须有效可写。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_poll_session(
    h: i64,
    sid: u32,
    timeout_ms: i32,
    out: *mut *mut u8,
    len: *mut usize,
) -> i32 {
    if out.is_null() || len.is_null() {
        return -1;
    }
    let Some(c) = ctl(h) else {
        return -1;
    };
    if !c.has_session(sid) {
        return -1;
    }
    match guard(None, || c.poll_session(sid, timeout(timeout_ms))) {
        Some(b) => {
            let b = b.into_boxed_slice();
            let size = b.len();
            unsafe {
                *len = size;
                *out = Box::into_raw(b).cast::<u8>();
            }
            1
        }
        None => 0,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_ctl_ack(h: i64, sid: u32, seq: u32) {
    if let Some(c) = ctl(h) {
        guard((), || c.ack(sid, seq));
    }
}

/// 发送麦克风 Opus 包。
///
/// # Safety
/// `data` 必须指向至少 `len` 字节。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_mic(h: i64, sid: u32, data: *const u8, len: usize) {
    let data = unsafe { bytes(data, len) };
    if let Some(c) = ctl(h) {
        guard((), || c.mic(sid, data));
    }
}

/// 列出远端剪贴板共享目录。
///
/// # Safety
/// `path` 为以 `\0` 结尾的 JSON 数组字符串。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_files_list(key: i64, path: *const c_char, recursive: bool) -> *mut c_char {
    let path = unsafe { read_str(path) }.unwrap_or_default();
    out_str(Some(guard(r#"{"error":"io"}"#.to_string(), || {
        files::list(key, &path, recursive)
    })))
}

/// 打开远端剪贴板文件，返回文件句柄（0 表示失败）。
///
/// # Safety
/// `path` 为以 `\0` 结尾的 JSON 数组字符串。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_files_open(key: i64, path: *const c_char, size: i64, mtime: i64) -> i64 {
    let path = unsafe { read_str(path) }.unwrap_or_default();
    guard(0, || files::open(key, &path, size, mtime))
}

/// 从 `offset` 起读取远端文件数据到 `buf`。
///
/// # Safety
/// `buf` 必须指向至少 `len` 个可写字节。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_files_read(file: i64, offset: i64, buf: *mut u8, len: usize) -> i64 {
    if buf.is_null() {
        return -1;
    }
    let buf = unsafe { std::slice::from_raw_parts_mut(buf, len) };
    guard(-1, || files::read(file, offset.max(0) as u64, buf))
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_files_close(file: i64) {
    guard((), || files::close(file));
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_files_ready(key: i64) {
    guard((), || files::ready(key));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_and_fingerprint_check() {
        assert!(ah_protocol_version() > 0);
        let ok = CString::new("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef").unwrap();
        let res = unsafe { ah_check_fingerprint(ok.as_ptr()) };
        assert!(res.is_null());

        let bad = CString::new("zz").unwrap();
        let err = unsafe { ah_check_fingerprint(bad.as_ptr()) };
        assert!(!err.is_null());
        unsafe { ah_string_free(err) };
    }
}
