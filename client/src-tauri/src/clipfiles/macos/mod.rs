//! macOS places offered files into a local staging cache and writes their file URLs to
//! `NSPasteboard.generalPasteboard` so standard Finder `⌘V` / Paste drops them straight into any
//! chosen directory. The tray menu's "Receive files to…" stays available as a fallback for large
//! transfers or manual destination selection.

mod staging;
mod transfer;

use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use airhand_link::files::RemoteOffer;
use airhand_proto::files::{FileKind, MAX_TREE};
use anyhow::Result;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSModalResponseOK, NSOpenPanel, NSPasteboard};
use objc2_foundation::NSString;
use tauri::AppHandle;
use tokio::sync::oneshot;

use crate::status::StatusHub;

/// 超过这个总大小的公告不自动后台缓存到剪贴板，留给菜单栏“接收文件到…”手动选目录
const AUTO_STAGE_MAX_BYTES: u64 = 512 * 1024 * 1024;
const CACHE_TTL: Duration = Duration::from_secs(180);
const NO_SEQ: isize = -1;

static OUR_CHANGE_COUNT: AtomicIsize = AtomicIsize::new(NO_SEQ);
static STAGE_ROOT: OnceLock<PathBuf> = OnceLock::new();

#[derive(Default)]
struct Inbox {
    offer: Option<RemoteOffer>,
    stage_cancel: Option<oneshot::Sender<()>>,
    choosing: bool,
    job: Option<Job>,
    stopped: bool,
}

struct Job {
    cancel: Option<oneshot::Sender<()>>,
    worker: JoinHandle<()>,
}

fn inbox() -> &'static Mutex<Inbox> {
    static INBOX: OnceLock<Mutex<Inbox>> = OnceLock::new();
    INBOX.get_or_init(Default::default)
}

static HUB: OnceLock<StatusHub> = OnceLock::new();

fn pasteboard_change_count() -> isize {
    objc2::rc::autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount())
}

fn stage_root() -> io::Result<&'static PathBuf> {
    if let Some(p) = STAGE_ROOT.get() {
        return Ok(p);
    }
    let base = dirs::cache_dir()
        .map(|d| d.join("app.airhand.client"))
        .or_else(|| staging::config_dir().ok())
        .ok_or_else(|| io::Error::other("cannot locate macOS cache directory"))?;
    let raw = base.join("clipfiles");
    if !raw.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&raw)?;
    }
    let canonical = raw.canonicalize()?;
    let _ = STAGE_ROOT.set(canonical);
    Ok(STAGE_ROOT.get().expect("stage root initialized"))
}

pub fn is_ours() -> bool {
    let seq = OUR_CHANGE_COUNT.load(Ordering::Acquire);
    seq != NO_SEQ && pasteboard_change_count() == seq
}

pub fn is_our_path(p: &Path) -> bool {
    let Some(root) = STAGE_ROOT.get() else {
        return false;
    };
    p.starts_with(root) || p.canonicalize().is_ok_and(|c| c.starts_with(root))
}

pub fn init(hub: &StatusHub) {
    let _ = HUB.set(hub.clone());
    if let Err(e) = recover() {
        tracing::warn!("cleaning up an interrupted file transfer: {e}");
    }
    clean_stage_cache(None);
}

fn refresh() {
    if let Some(hub) = HUB.get() {
        hub.send_modify(|_| {});
    }
}

pub(super) fn apply(offer: RemoteOffer) {
    let (tx, rx) = oneshot::channel();
    {
        let mut state = inbox().lock().unwrap();
        state.stage_cancel.take();
        if state.stopped || !offer.is_current() {
            drop(state);
            offer.unavailable();
            return;
        }
        state.offer = Some(offer.clone());
        if !offer.items().is_empty() {
            state.stage_cancel = Some(tx);
        }
    }
    refresh();
    if offer.items().is_empty() {
        offer.unavailable();
        return;
    }
    let rt = offer.runtime().clone();
    let on_failure = offer.clone();
    if std::thread::Builder::new()
        .name("airhand-clip-stage".into())
        .spawn(move || {
            rt.block_on(stage_offer(offer, rx));
        })
        .is_err()
    {
        on_failure.unavailable();
        tracing::warn!("couldn't spawn macOS clipboard stage thread");
    }
}

pub(super) fn withdraw(key: u64) {
    let mut state = inbox().lock().unwrap();
    if state.offer.as_ref().is_some_and(|o| o.key() == key) {
        state.offer = None;
        state.stage_cancel.take();
        drop(state);
        refresh();
    }
}

async fn within_auto_stage_limit(offer: &RemoteOffer) -> Option<bool> {
    let mut total = 0u64;
    let mut entries_count = 0usize;
    for root in offer.items() {
        match root.kind {
            FileKind::File => {
                total = total.saturating_add(root.size);
                entries_count += 1;
            }
            FileKind::Dir => {
                let list = offer.list(&root.path, true).await.ok()?;
                if list.len() > MAX_TREE {
                    return Some(false);
                }
                for e in &list {
                    entries_count += 1;
                    if e.kind == FileKind::File {
                        total = total.saturating_add(e.size);
                    }
                    if total > AUTO_STAGE_MAX_BYTES || entries_count > MAX_TREE {
                        return Some(false);
                    }
                }
            }
            _ => {}
        }
        if total > AUTO_STAGE_MAX_BYTES || entries_count > MAX_TREE {
            return Some(false);
        }
    }
    Some(entries_count > 0 && total <= AUTO_STAGE_MAX_BYTES)
}

async fn stage_to_cache(offer: RemoteOffer) -> Result<Vec<PathBuf>> {
    if !within_auto_stage_limit(&offer).await.unwrap_or(false) {
        return Ok(Vec::new());
    }
    let key = offer.key();
    let root = stage_root()?;
    clean_stage_cache(Some(key));
    let dest = root.join(format!("clip-{key}"));
    if dest.exists() {
        let _ = fs::remove_dir_all(&dest);
    }
    fs::DirBuilder::new().mode(0o700).create(&dest)?;
    let config_dir = staging::config_dir()?;
    let (_tx, never_cancel) = oneshot::channel();
    let saved = staging::receive(&config_dir, &dest, never_cancel, async |stage| {
        transfer::download(&offer, stage).await
    })
    .await;
    match saved {
        Ok(Some((n, _))) if n > 0 => {}
        Ok(_) => {
            let _ = fs::remove_dir_all(&dest);
            return Ok(Vec::new());
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&dest);
            return Err(e);
        }
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(&dest)? {
        let entry = entry?;
        let path = entry.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| !n.starts_with('.'))
        {
            paths.push(path);
        }
    }
    Ok(paths)
}

async fn stage_offer(offer: RemoteOffer, cancel: oneshot::Receiver<()>) {
    let key = offer.key();
    tokio::select! {
        biased;
        _ = cancel => {
            offer.unavailable();
        }
        res = stage_to_cache(offer.clone()) => {
            match res {
                Ok(paths) if !paths.is_empty() => {
                    let current = {
                        let state = inbox().lock().unwrap();
                        !state.stopped && state.offer.as_ref().is_some_and(|o| o.key() == key) && offer.is_current()
                    };
                    if current {
                        match tokio::task::spawn_blocking(move || set_pasteboard_files(&paths)).await {
                            Ok(Ok(())) if offer.is_current() => return offer.ready(),
                            Ok(Ok(())) => {}
                            Ok(Err(e)) => tracing::warn!("couldn't place remote files onto macOS pasteboard: {e}"),
                            Err(e) => tracing::warn!("pasteboard task panicked: {e}"),
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::debug!("auto-staging macOS clipboard files skipped: {e:#}");
                }
            }
            offer.unavailable();
        }
    }
}

fn set_pasteboard_files(paths: &[PathBuf]) -> std::result::Result<(), arboard::Error> {
    let mut cb = arboard::Clipboard::new()?;
    cb.set().file_list(paths)?;
    OUR_CHANGE_COUNT.store(pasteboard_change_count(), Ordering::Release);
    Ok(())
}

fn clean_stage_cache(keep_key: Option<u64>) {
    let Ok(root) = stage_root() else {
        return;
    };
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let keep_name = keep_key.map(|k| format!("clip-{k}"));
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if keep_name.as_deref() == Some(name_str.as_ref()) {
            continue;
        }
        let expired = keep_key.is_none()
            || entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|age| age > CACHE_TTL);
        if expired {
            let p = entry.path();
            if p.is_dir() {
                let _ = fs::remove_dir_all(p);
            } else {
                let _ = fs::remove_file(p);
            }
        }
    }
}

impl Inbox {
    fn available(&self) -> Option<&RemoteOffer> {
        self.offer
            .as_ref()
            .filter(|o| !o.items().is_empty() && o.is_current())
    }
}

pub fn menu_item() -> (&'static str, String, bool) {
    let state = inbox().lock().unwrap();
    if let Some(job) = &state.job {
        (
            "cancel_receive",
            tr!("取消接收文件", "Cancel file transfer"),
            job.cancel.is_some(),
        )
    } else {
        (
            "receive_files",
            tr!("接收文件到…", "Receive files to…"),
            !state.stopped && !state.choosing && state.available().is_some(),
        )
    }
}

pub fn cancel() {
    if let Some(tx) = inbox()
        .lock()
        .unwrap()
        .job
        .as_mut()
        .and_then(|j| j.cancel.take())
    {
        let _ = tx.send(());
    }
    refresh();
}

/// Snapshot before showing the panel. A copy in another session while the panel is open
/// cannot switch which files the user is accepting.
pub fn choose(app: &AppHandle) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let offer = {
        let mut state = inbox().lock().unwrap();
        if state.choosing || state.job.is_some() || state.stopped {
            return;
        }
        let Some(offer) = state.available().cloned() else {
            return;
        };
        state.choosing = true;
        offer
    };
    refresh();
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setCanCreateDirectories(true);
    panel.setAllowsMultipleSelection(false);
    let count = offer.items().len();
    let first = offer.items()[0].name();
    panel.setMessage(Some(&NSString::from_str(&tr!(
        "选择接收“{first}”等 {count} 项的文件夹。",
        "Choose a folder for {count} item(s), starting with “{first}”."
    ))));
    panel.setPrompt(Some(&NSString::from_str(&tr!("接收", "Receive"))));
    crate::tray::front_panel(mtm, &panel);
    let dest = (panel.runModal() == NSModalResponseOK)
        .then(|| panel.URL().and_then(|u| u.to_file_path()))
        .flatten();
    let mut state = inbox().lock().unwrap();
    state.choosing = false;
    let result = match dest {
        Some(dest) if !state.stopped && state.available() == Some(&offer) => {
            Job::start(app.clone(), offer, dest)
                .map(|job| state.job = Some(job))
                .map_err(|e| e.to_string())
        }
        Some(_) if !state.stopped => Err(tr!(
            "文件清单已改变，请重新选择“接收文件到…”。",
            "The file offer changed. Choose Receive files to… again."
        )),
        _ => Ok(()),
    };
    drop(state);
    refresh();
    if let Err(e) = result {
        message_box(&e);
    }
}

fn message_box(message: &str) {
    if crate::EXITING.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(message));
    alert.addButtonWithTitle(&NSString::from_str(&tr!("好", "OK")));
    crate::tray::front_panel(mtm, &alert.window());
    alert.runModal();
}

impl Job {
    fn start(app: AppHandle, offer: RemoteOffer, dest: PathBuf) -> io::Result<Self> {
        let (tx, rx) = oneshot::channel();
        let worker = std::thread::Builder::new()
            .name("airhand-receive".into())
            .spawn(move || {
                let result = offer.runtime().block_on(async {
                    staging::receive(&staging::config_dir()?, &dest, rx, async |stage| {
                        transfer::download(&offer, stage).await
                    })
                    .await
                });
                Self::finished(&app, result);
            })?;
        Ok(Self {
            cancel: Some(tx),
            worker,
        })
    }

    fn finished(app: &AppHandle, result: Result<Option<(usize, usize)>>) {
        let mut state = inbox().lock().unwrap();
        state.job = None;
        let stopped = state.stopped;
        drop(state);
        if stopped {
            return;
        }
        refresh();
        let message = match result {
            Ok(Some((n, 0))) => tr!("已接收 {n} 项。", "Received {n} item(s)."),
            Ok(Some((n, skipped))) => tr!(
                "已接收 {n} 项，跳过了 {skipped} 个链接或不支持的项目。",
                "Received {n} item(s). Skipped {skipped} links or unsupported entries."
            ),
            Ok(None) => return,
            Err(e) => tr!(
                "接收文件失败。\n{e:#}",
                "Could not receive the files.\n{e:#}"
            ),
        };
        let _ = app.run_on_main_thread(move || message_box(&message));
    }
}

fn recover() -> io::Result<()> {
    staging::recover(&staging::config_dir()?)
}

/// The worker must finish before uninstall removes its recovery record or resets permissions.
pub fn shutdown() -> io::Result<()> {
    let job = {
        let mut state = inbox().lock().unwrap();
        state.stopped = true;
        state.offer = None;
        state.stage_cancel.take();
        state.job.take()
    };
    if let Some(job) = job {
        drop(job.cancel);
        let _ = job.worker.join();
    }
    clean_stage_cache(None);
    recover()
}
