use std::collections::HashMap;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use airhand_proto::files::{FileEntry, FileError, FileKind};

use super::*;
use crate::clipfiles::SourceFile;

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "airhand-download-test-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct TestSource {
    items: Vec<FileEntry>,
    trees: HashMap<Vec<String>, Vec<FileEntry>>,
    files: HashMap<Vec<String>, Vec<u8>>,
    placed: Mutex<Vec<bool>>,
}

struct TestFile {
    name: String,
    data: Cursor<Vec<u8>>,
}

impl SourceFile for TestFile {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, FileError> {
        self.data.read(buf).map_err(|_| FileError::Io)
    }
    fn seek(&mut self, pos: u64) {
        let _ = self.data.seek(SeekFrom::Start(pos));
    }
    fn position(&self) -> u64 {
        self.data.position()
    }
    fn size(&self) -> u64 {
        self.data.get_ref().len() as u64
    }
    fn name(&self) -> String {
        self.name.clone()
    }
}

impl Source for TestSource {
    fn items(&self) -> Vec<FileEntry> {
        self.items.clone()
    }
    fn list(&self, path: &[String], _: bool) -> Result<Vec<FileEntry>, FileError> {
        self.trees.get(path).cloned().ok_or(FileError::NotFound)
    }
    fn open(&self, path: Vec<String>, _: u64, _: Option<u64>) -> Box<dyn SourceFile> {
        Box::new(TestFile {
            name: path.last().cloned().unwrap_or_default(),
            data: Cursor::new(self.files[&path].clone()),
        })
    }
    fn placed(&self, success: bool) {
        self.placed.lock().unwrap().push(success);
    }
    fn key(&self) -> u64 {
        1
    }
}

fn entry(path: &[&str], kind: FileKind, size: u64) -> FileEntry {
    FileEntry {
        path: path.iter().map(|s| (*s).into()).collect(),
        kind,
        size,
        mtime: None,
        target: None,
    }
}

#[test]
fn saves_files_and_folders_without_overwriting_or_links() {
    let dest = TestDir::new();
    std::fs::write(dest.path().join("note.txt"), b"keep").unwrap();
    let source = TestSource {
        items: vec![
            entry(&["note.txt"], FileKind::File, 3),
            entry(&["folder"], FileKind::Dir, 0),
        ],
        trees: HashMap::from([(
            vec!["folder".into()],
            vec![
                entry(&["sub"], FileKind::Dir, 0),
                entry(&["sub", "a:b"], FileKind::File, 4),
                entry(&["link"], FileKind::Link, 0),
            ],
        )]),
        files: HashMap::from([
            (vec!["note.txt".into()], b"new".to_vec()),
            (
                vec!["folder".into(), "sub".into(), "a:b".into()],
                b"data".to_vec(),
            ),
        ]),
        placed: Mutex::new(Vec::new()),
    };
    assert_eq!(receive(&source, dest.path()).unwrap(), (2, 1));
    assert_eq!(
        std::fs::read(dest.path().join("note.txt")).unwrap(),
        b"keep"
    );
    assert_eq!(
        std::fs::read(dest.path().join("note (2).txt")).unwrap(),
        b"new"
    );
    assert_eq!(
        std::fs::read(dest.path().join("folder/sub/a_b")).unwrap(),
        b"data"
    );
    assert!(!dest.path().join("folder/link").exists());
    assert!(!dest.path().read_dir().unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".airhand-download-")
    }));
}

#[test]
fn invalid_or_incomplete_input_leaves_no_partial_item() {
    let dest = TestDir::new();
    let source = TestSource {
        items: vec![entry(&["short.bin"], FileKind::File, 9)],
        trees: HashMap::new(),
        files: HashMap::from([(vec!["short.bin".into()], b"tiny".to_vec())]),
        placed: Mutex::new(Vec::new()),
    };
    assert!(receive(&source, dest.path()).is_err());
    assert_eq!(dest.path().read_dir().unwrap().count(), 0);
}

#[test]
fn traversal_in_a_listing_is_rejected_and_cleaned() {
    let dest = TestDir::new();
    let source = TestSource {
        items: vec![entry(&["folder"], FileKind::Dir, 0)],
        trees: HashMap::from([(
            vec!["folder".into()],
            vec![entry(&["..", "outside"], FileKind::File, 1)],
        )]),
        files: HashMap::new(),
        placed: Mutex::new(Vec::new()),
    };
    assert!(receive(&source, dest.path()).is_err());
    assert_eq!(dest.path().read_dir().unwrap().count(), 0);
}
