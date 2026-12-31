//! Materialize synchronized Finder copies and explicit drops in a private cache.
use super::{UI, staging, transfer};
use airhand_link::files::RemoteOffer;
use anyhow::Result;
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{NSPasteboard, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSURL};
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

/// Only the newest clipboard copy is useful. Explicit drops take priority over
/// background copies and never compete with them for a download slot.
#[derive(Default)]
pub(super) struct Queue {
    worker: Option<std::thread::JoinHandle<()>>,
    pending: Option<Placement>,
    running: Option<Running>,
    // The same offer may still be staging at tab switch, or may already
    // own Finder's pasteboard. Never accept a change made by another app.
    selection: Option<(u64, isize)>,
}

struct Running {
    key: u64,
    explicit: bool,
    _cancel: oneshot::Sender<()>,
}

struct Placement {
    offer: RemoteOffer,
    owner: std::sync::Weak<RemoteOffer>,
    sequence: isize,
}

impl Queue {
    fn forwarding_sequence(&self, key: u64, current: isize) -> Option<u32> {
        (self.selection == Some((key, current))).then_some(current as u32)
    }

    pub(super) fn place(&mut self, owner: &Arc<RemoteOffer>) {
        if self
            .pending
            .as_ref()
            .is_some_and(|next| next.offer.is_drop() && next.offer.is_current() && !owner.is_drop())
        {
            return owner.unavailable();
        }
        if self.worker.is_none() {
            let Ok(worker) = std::thread::Builder::new()
                .name("airhand-clip-stage".into())
                .spawn(Self::run)
            else {
                return owner.unavailable();
            };
            self.worker = Some(worker);
        }
        self.preempt(owner.is_drop());
        let sequence = pasteboard_change_count();
        self.selection = Some((owner.key(), sequence));
        if let Some(old) = self.pending.replace(Placement {
            offer: owner.as_ref().clone(),
            owner: Arc::downgrade(owner),
            sequence,
        }) {
            old.offer.unavailable();
        }
    }

    fn preempt(&mut self, explicit: bool) {
        if self
            .running
            .as_ref()
            .is_some_and(|job| !job.explicit || explicit)
        {
            self.running.take();
        }
    }

    pub(super) fn withdraw(&mut self, key: u64) {
        if self.selection.is_some_and(|(id, _)| id == key) {
            self.selection = None;
        }
        if self.running.as_ref().is_some_and(|job| job.key == key) {
            self.running.take();
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|next| next.offer.key() == key)
            && let Some(next) = self.pending.take()
        {
            next.offer.unavailable();
        }
    }

    pub(super) fn stop(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.selection = None;
        self.running.take();
        if let Some(next) = self.pending.take() {
            next.offer.unavailable();
        }
        self.worker.take()
    }

    fn run() {
        loop {
            let (work, cancel) = {
                let mut state = super::inbox().lock().unwrap();
                let queue = &mut state.pasteboard;
                let Some(work) = queue.pending.take() else {
                    queue.worker.take();
                    return;
                };
                let (tx, rx) = oneshot::channel();
                queue.running = Some(Running {
                    key: work.offer.key(),
                    explicit: work.offer.is_drop(),
                    _cancel: tx,
                });
                (work, rx)
            };
            let staged = work.prepare(cancel);
            let urls = staged.as_ref().and_then(|batch| file_urls(&batch.paths));
            // Serialize publication with withdrawal and new offers. Never hold
            // this lock across directory enumeration or network operations.
            let mut state = super::inbox().lock().unwrap();
            let current = state.pasteboard.running.take().is_some() && !state.stopped;
            let placed = urls.as_ref().is_some_and(|urls| {
                current
                    && work.current()
                    && set_pasteboard_files(urls, work.sequence)
                    && work.offer.is_current()
                    && is_ours()
            });
            if placed {
                state.pasteboard.selection =
                    Some((work.offer.key(), OUR_CHANGE_COUNT.load(Ordering::Acquire)));
            }
            drop(state);
            if placed {
                work.offer.ready();
            } else {
                work.offer.unavailable();
                if let Some(batch) = staged {
                    let _ = fs::remove_dir_all(batch.dest);
                }
            }
        }
    }
}

struct Batch {
    dest: PathBuf,
    paths: Vec<PathBuf>,
}

impl Placement {
    fn current(&self) -> bool {
        self.owner.strong_count() != 0
            && self.offer.is_current()
            && pasteboard_change_count() == self.sequence
    }

    fn prepare(&self, cancel: oneshot::Receiver<()>) -> Option<Batch> {
        if !self.current() {
            return None;
        }
        let _slot = super::super::download::Active::acquire()?;
        self.offer
            .runtime()
            .block_on(stage_to_cache(&self.offer, cancel))
            .ok()
            .flatten()
    }
}

fn pasteboard_change_count() -> isize {
    objc2::rc::autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount())
}

pub(crate) fn forwarding_sequence(key: u64) -> Option<u32> {
    let state = super::inbox().lock().unwrap();
    state
        .pasteboard
        .forwarding_sequence(key, pasteboard_change_count())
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

async fn stage_to_cache(
    offer: &RemoteOffer,
    cancel: oneshot::Receiver<()>,
) -> Result<Option<Batch>> {
    let storage = &UI
        .get()
        .ok_or_else(|| io::Error::other("desktop not initialized"))?
        .storage;
    let key = offer.key();
    let root = stage_root()?;
    clean_stage_cache();
    let dest = root.join(format!("clip-{key}-{:032x}", rand::random::<u128>()));
    fs::DirBuilder::new().mode(0o700).create(&dest)?;
    let result = staging::receive(storage, &dest, cancel, async |stage| {
        transfer::download(offer, stage, Some(AUTO_STAGE_MAX_BYTES)).await
    })
    .await
    .and_then(|saved| {
        if saved != Some((offer.items().len(), 0)) {
            return Ok(None);
        }
        let paths = fs::read_dir(&dest)?
            .map(|entry| entry.map(|e| e.path()))
            .collect::<io::Result<Vec<_>>>()?;
        Ok((!paths.is_empty() && paths.len() == offer.items().len()).then_some(paths))
    });
    if !matches!(result, Ok(Some(_))) {
        let _ = fs::remove_dir_all(&dest);
    }
    Ok(result?.map(|paths| Batch { dest, paths }))
}

type FileUrls = NSArray<ProtocolObject<dyn NSPasteboardWriting>>;

// Prepare every URL before touching the pasteboard. A partial list must never
// clear a more recent local copy or acknowledge a partially delivered drop.
fn file_urls(paths: &[PathBuf]) -> Option<Retained<FileUrls>> {
    if paths.is_empty() {
        return None;
    }
    let mut urls = Vec::with_capacity(paths.len());
    for path in paths {
        let kind = path.symlink_metadata().ok()?.file_type();
        let url = if kind.is_dir() {
            NSURL::from_directory_path(path)?
        } else if kind.is_file() {
            NSURL::from_file_path(path)?
        } else {
            return None;
        };
        urls.push(ProtocolObject::from_retained(url));
    }
    Some(NSArray::from_retained_slice(&urls))
}

fn set_pasteboard_files(urls: &FileUrls, expected: isize) -> bool {
    objc2::rc::autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        if pb.changeCount() != expected {
            return false;
        }
        pb.clearContents();
        if !pb.writeObjects(urls) {
            return false;
        }
        OUR_CHANGE_COUNT.store(pb.changeCount(), Ordering::Release);
        true
    })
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

#[test]
fn finder_urls_require_a_complete_batch_without_links() {
    let cache = tempfile::tempdir().unwrap();
    let file = cache.path().join("备忘 #1.txt");
    let folder = cache.path().join("empty");
    let link = cache.path().join("link");
    fs::write(&file, b"contents").unwrap();
    fs::create_dir(&folder).unwrap();
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(file_urls(&[]).is_none());
    assert_eq!(file_urls(&[file.clone(), folder.clone()]).unwrap().len(), 2);
    assert!(file_urls(&[file.clone(), link]).is_none());
    fs::remove_dir(&folder).unwrap();
    assert!(file_urls(&[file, folder]).is_none());
}

#[test]
fn handoff_matches_the_exact_pending_or_placed_selection() {
    let mut queue = Queue {
        selection: Some((11, 42)),
        ..Default::default()
    };
    assert_eq!(queue.forwarding_sequence(11, 42), Some(42));
    assert_eq!(queue.forwarding_sequence(12, 42), None);
    assert_eq!(queue.forwarding_sequence(11, 43), None);
    queue.selection = Some((11, 44));
    queue.withdraw(12);
    assert_eq!(queue.forwarding_sequence(11, 44), Some(44));
    queue.withdraw(11);
    assert_eq!(queue.forwarding_sequence(11, 44), None);
}

#[test]
fn staging_prioritizes_drops_and_cancels_only_the_affected_copy() {
    use oneshot::error::TryRecvError::{Closed, Empty};
    let mut queue = Queue::default();
    for (running_drop, incoming_drop, preempt) in [
        (false, false, true),
        (false, true, true),
        (true, false, false),
        (true, true, true),
    ] {
        let (tx, mut cancelled) = oneshot::channel();
        queue.running = Some(Running {
            key: 100,
            explicit: running_drop,
            _cancel: tx,
        });
        queue.withdraw(101);
        assert_eq!(cancelled.try_recv(), Err(Empty));
        queue.preempt(incoming_drop);
        assert_eq!(
            cancelled.try_recv(),
            Err(if preempt { Closed } else { Empty })
        );
        if !preempt {
            queue.withdraw(100);
            assert_eq!(cancelled.try_recv(), Err(Closed));
        }
    }
}

#[test]
fn finder_paste_round_trips_a_file_and_folder_on_an_isolated_pasteboard() {
    use objc2::ClassType;
    let cache = tempfile::tempdir().unwrap();
    let path = cache.path().canonicalize().unwrap();
    let file = path.join("验收 #1 中文.txt");
    let folder = path.join("空文件夹");
    fs::write(&file, b"contents").unwrap();
    fs::create_dir(&folder).unwrap();
    let paths = vec![file, folder];
    let urls = file_urls(&paths).unwrap();
    objc2::rc::autoreleasepool(|_| {
        // A named pasteboard never changes the user's general pasteboard.
        let pb = NSPasteboard::pasteboardWithUniqueName();
        pb.clearContents();
        assert!(pb.writeObjects(&urls));
        assert!(
            pb.types()
                .unwrap()
                .iter()
                .any(|t| *t == *objc2_foundation::ns_string!("public.file-url"))
        );
        let classes = NSArray::from_slice(&[NSURL::class()]);
        // SAFETY: NSURL implements NSPasteboardReading. No options or other
        // classes are supplied and every returned object is downcast below.
        let result = unsafe { pb.readObjectsForClasses_options(&classes, None) }.unwrap();
        let actual = result
            .iter()
            .map(|o| o.downcast::<NSURL>().unwrap().to_file_path().unwrap())
            .collect::<Vec<_>>();
        pb.clearContents();
        assert_eq!(actual, paths);
    });
}
