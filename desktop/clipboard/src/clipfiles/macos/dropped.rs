//! Stage only explicit, authorized drops. Never auto-fetch a normal clipboard offer.
use super::{UI, staging, transfer};
use airhand_link::files::RemoteOffer;
use airhand_proto::files::{FileKind, MAX_TREE};
use anyhow::Result;
use objc2_app_kit::NSPasteboard;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::oneshot;

const AUTO_STAGE_MAX_BYTES: u64 = 512 * 1024 * 1024;
const CACHE_TTL: Duration = Duration::from_secs(180);
const NO_SEQ: isize = -1;
static OUR_CHANGE_COUNT: AtomicIsize = AtomicIsize::new(NO_SEQ);
static STAGE_ROOT: OnceLock<PathBuf> = OnceLock::new();

pub(super) fn place(owner: &Arc<RemoteOffer>) {
    let Some(slot) = super::super::download::Active::acquire() else {
        return owner.unavailable();
    };
    let lease = Arc::downgrade(owner);
    let offer = owner.as_ref().clone();
    let sequence = pasteboard_change_count();
    let result = std::thread::Builder::new()
        .name("airhand-drop".into())
        .spawn(move || {
            let _slot = slot;
            let active = || {
                lease.strong_count() != 0
                    && offer.is_current()
                    && pasteboard_change_count() == sequence
            };
            if active()
                && let Ok(paths) = offer.runtime().block_on(stage_to_cache(offer.clone()))
                && paths.len() == offer.items().len()
                && !paths.is_empty()
                && active()
                && set_pasteboard_files(&paths).is_ok()
                && offer.is_current()
            {
                offer.ready();
            } else {
                offer.unavailable();
            }
        });
    if result.is_err() {
        owner.unavailable();
    }
}

fn pasteboard_change_count() -> isize {
    objc2::rc::autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount())
}

fn stage_root() -> io::Result<&'static PathBuf> {
    if let Some(p) = STAGE_ROOT.get() {
        return Ok(p);
    }
    let base =
        dirs::cache_dir().ok_or_else(|| io::Error::other("cannot locate macOS cache directory"))?;
    // Use a dedicated, private pasteboard cache outside the protected
    // application data/cache trees. The manual picker rejects those trees.
    let raw = base.join("Airhand File Drops");
    if !raw.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&raw)?;
    }
    let meta = raw.symlink_metadata()?;
    if !meta.is_dir()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.permissions().mode() & 0o077 != 0
    {
        return Err(io::Error::other("unsafe drop cache"));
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
    let storage = &UI
        .get()
        .ok_or_else(|| io::Error::other("desktop not initialized"))?
        .storage;
    let key = offer.key();
    let root = stage_root()?;
    clean_stage_cache();
    let dest = root.join(format!("clip-{key}-{:032x}", rand::random::<u128>()));
    fs::DirBuilder::new().mode(0o700).create(&dest)?;
    let (_tx, never_cancel) = oneshot::channel();
    let saved = staging::receive(storage, &dest, never_cancel, async |stage| {
        transfer::download(&offer, stage).await
    })
    .await;
    match saved {
        Ok(Some((n, 0))) if n > 0 => {}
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
        paths.push(path);
    }
    Ok(paths)
}

fn set_pasteboard_files(paths: &[PathBuf]) -> std::result::Result<(), arboard::Error> {
    let mut cb = arboard::Clipboard::new()?;
    cb.set().file_list(paths)?;
    OUR_CHANGE_COUNT.store(pasteboard_change_count(), Ordering::Release);
    Ok(())
}

fn cache_entry(name: &str) -> bool {
    let Some((key, nonce)) = name.strip_prefix("clip-").and_then(|s| s.split_once('-')) else {
        return false;
    };
    key.parse::<u64>().is_ok() && nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_hexdigit())
}

fn clean_stage_cache() {
    let Ok(root) = stage_root() else {
        return;
    };
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !cache_entry(&name_str) || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let expired = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > CACHE_TTL);
        if expired {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[test]
fn cache_cleanup_only_recognizes_owned_batch_names() {
    assert!(cache_entry("clip-1-01234567012345670123456701234567"));
    assert!(!cache_entry("clip-work"));
    assert!(!cache_entry(
        "clip-1-01234567012345670123456701234567-backup"
    ));
}
