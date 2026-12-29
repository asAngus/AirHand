//! 首页设备卡片的文件直传。每个顶层项目先写进下载目录里的私有临时目录，完整后才发布。

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use airhand_proto::files::{CHUNK, FileEntry, FileError, FileKind, MAX_TREE, valid_path};

use super::{Source, local_name};

const MAX_DOWNLOADS: usize = 2;
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

pub(super) struct Active;

impl Active {
    pub(super) fn acquire() -> Option<Self> {
        ACTIVE
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_DOWNLOADS).then_some(n + 1)
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Release);
    }
}

pub(super) fn start(
    source: Arc<dyn Source>,
    downloads: PathBuf,
    accepted: impl FnOnce() + Send + 'static,
) -> bool {
    let Some(active) = Active::acquire() else {
        return false;
    };
    accepted();
    std::thread::Builder::new()
        .name("airhand-download".into())
        .spawn(move || {
            let _active = active;
            let result = receive(source.as_ref(), &downloads);
            if let Err(e) = &result {
                tracing::warn!("could not save dropped files: {e}");
            }
            source.placed(result.is_ok());
        })
        .is_ok()
}

fn receive(source: &dyn Source, downloads: &Path) -> io::Result<(usize, usize)> {
    fs::create_dir_all(downloads)?;
    let downloads = downloads.canonicalize()?;
    if !downloads.is_dir() {
        return Err(io::Error::other("the Downloads path is not a directory"));
    }
    let stage = Stage::create(&downloads)?;
    let result = save(source, &stage);
    let cleanup = stage.clean();
    result.and_then(|saved| cleanup.map(|()| saved))
}

fn save(source: &dyn Source, stage: &Stage) -> io::Result<(usize, usize)> {
    let mut saved = 0;
    let mut skipped = 0;
    for root in source.items() {
        if root.path.len() != 1 || !valid_path(&root.path) {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "invalid offered filename",
            ));
        }
        let root_name = local_name(root.name());
        match root.kind {
            FileKind::File => {
                let mut out = new_file(&stage.item)?;
                copy_file(source, &root.path, &root, &mut out)?;
            }
            FileKind::Dir => {
                private_dir(&stage.item)?;
                let entries = source.list(&root.path, true).map_err(remote_error)?;
                if entries.len() > MAX_TREE {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "directory listing too large",
                    ));
                }
                skipped += save_tree(source, &root, entries, &stage.item)?;
            }
            _ => {
                skipped += 1;
                continue;
            }
        }
        stage.publish(&root_name)?;
        saved += 1;
    }
    Ok((saved, skipped))
}

fn save_tree(
    source: &dyn Source,
    root: &FileEntry,
    entries: Vec<FileEntry>,
    dest: &Path,
) -> io::Result<usize> {
    let mut skipped = 0;
    let mut dirs = HashMap::from([(Vec::new(), dest.to_owned())]);
    let mut names: HashMap<Vec<String>, HashSet<String>> = HashMap::new();
    for entry in entries {
        if !valid_path(&entry.path) {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "invalid path in directory listing",
            ));
        }
        let (name, parents) = entry.path.split_last().expect("validated path");
        let Some(parent) = dirs.get(parents).cloned() else {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "missing parent directory",
            ));
        };
        let local = unique_name(
            names.entry(parents.to_vec()).or_default(),
            &local_name(name),
        );
        let path = parent.join(local);
        match entry.kind {
            FileKind::Dir => {
                private_dir(&path)?;
                if dirs.insert(entry.path, path).is_some() {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "duplicate directory",
                    ));
                }
            }
            FileKind::File => {
                let mut out = new_file(&path)?;
                let mut remote = root.path.clone();
                remote.extend_from_slice(&entry.path);
                copy_file(source, &remote, &entry, &mut out)?;
            }
            _ => skipped += 1,
        }
    }
    Ok(skipped)
}

fn copy_file(
    source: &dyn Source,
    path: &[String],
    entry: &FileEntry,
    out: &mut File,
) -> io::Result<()> {
    let mut input = source.open(path.to_vec(), entry.size, entry.mtime);
    let mut buf = vec![0; CHUNK];
    let mut remaining = entry.size;
    while remaining > 0 {
        let limit = buf.len().min(remaining as usize);
        let n = input.read(&mut buf[..limit]).map_err(remote_error)?;
        if n == 0 {
            return Err(io::Error::new(
                ErrorKind::UnexpectedEof,
                "incomplete remote file",
            ));
        }
        out.write_all(&buf[..n])?;
        remaining -= n as u64;
    }
    out.flush()?;
    Ok(())
}

fn remote_error(error: FileError) -> io::Error {
    io::Error::other(format!("remote file error: {error:?}"))
}

fn new_file(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

fn unique_name(taken: &mut HashSet<String>, name: &str) -> String {
    let key = name.to_lowercase();
    if taken.insert(key) {
        return name.to_owned();
    }
    let (stem, ext) = name
        .rfind('.')
        .filter(|&i| i > 0)
        .map_or((name, ""), |i| name.split_at(i));
    for n in 2.. {
        let candidate = format!("{stem} ({n}){ext}");
        if taken.insert(candidate.to_lowercase()) {
            return candidate;
        }
    }
    unreachable!()
}

struct Stage {
    dir: PathBuf,
    item: PathBuf,
}

impl Stage {
    fn create(dest: &Path) -> io::Result<Self> {
        for _ in 0..16 {
            let token = format!("{:032x}", rand::random::<u128>());
            let dir = dest.join(format!(".airhand-download-{token}"));
            match private_dir(&dir) {
                Ok(()) => {
                    return Ok(Self {
                        item: dir.join("item"),
                        dir,
                    });
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other(
            "cannot allocate a download staging directory",
        ))
    }

    fn publish(&self, name: &str) -> io::Result<()> {
        let dest = self.dir.parent().expect("staging directory has a parent");
        for n in 1u32.. {
            let path = numbered(dest, name, n);
            match rename_exclusive(&self.item, &path) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                result => return result,
            }
        }
        Err(io::Error::other("too many filename collisions"))
    }

    fn clean(self) -> io::Result<()> {
        match fs::symlink_metadata(&self.dir) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
                fs::remove_dir_all(self.dir)
            }
            Ok(_) => Err(io::Error::other("download staging directory was replaced")),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

fn numbered(parent: &Path, name: &str, n: u32) -> PathBuf {
    if n == 1 {
        return parent.join(name);
    }
    let (stem, ext) = name
        .rfind('.')
        .filter(|&i| i > 0)
        .map_or((name, ""), |i| name.split_at(i));
    parent.join(format!("{stem} ({n}){ext}"))
}

#[cfg(target_os = "macos")]
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    if unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } == 0
    {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::MoveFileW;
    use windows::core::HSTRING;
    // MoveFileW 要求目标不存在。标准库 rename 在 Windows 上允许替换已有文件。
    unsafe { MoveFileW(&HSTRING::from(from), &HSTRING::from(to)) }
        .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xffff))
}

#[cfg(test)]
mod tests;
