//! Private inbound connection history. Independent of the controller identity,
//! optional exported backups and the host service's authorization database.
use crate::{legacy, storage, timestamp};
use airhand_paths::{DesktopPaths, lock_directory, write_atomic, write_new};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;
use toml_edit::{DocumentMut, Item};

pub const LIMIT: usize = 100;
const FILE: &str = "incoming-visits.dat";
#[cfg(windows)]
const ENTROPY: &[u8] = b"airhand inbound visits v1";

/// Allowlist only. Do not serialize the controller's session ID, public key,
/// safety number, pairing code or any live object from the host.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Visit {
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub name: String,
    pub os: String,
    pub ip: String,
    pub server: String,
    pub terminal: bool,
    pub view_only: bool,
    pub application: bool,
    pub extension: bool,
    pub used_pairing: bool,
}

fn clean(value: &str, limit: usize) -> String {
    value
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
}

impl Visit {
    pub fn bounded(mut self) -> Self {
        self.name = clean(&self.name, 128);
        self.os = clean(&self.os, 128);
        self.ip = clean(&self.ip, 64);
        self.server = clean(&self.server, 128);
        self
    }
}

fn parse_time(value: Option<&Item>) -> Option<i64> {
    let value = value?;
    let ms = value
        .as_integer()
        .or_else(|| timestamp::to_unix_millis(value.as_datetime()?))?;
    (1..=253_402_300_799_999).contains(&ms).then_some(ms)
}

fn parse(doc: &DocumentMut) -> Vec<Visit> {
    let Some(records) = doc.get("visit").and_then(Item::as_array_of_tables) else {
        return Vec::new();
    };
    let mut out = records
        .iter()
        .filter_map(|t| {
            let field = |k: &str| {
                t.get(k)
                    .and_then(Item::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            let yes = |k: &str| t.get(k).and_then(Item::as_bool) == Some(true);
            let started_at = parse_time(t.get("started_at"))?;
            Some(
                Visit {
                    started_at,
                    ended_at: parse_time(t.get("ended_at")).filter(|v| *v >= started_at),
                    name: field("name"),
                    os: field("os"),
                    ip: field("ip"),
                    server: field("server"),
                    terminal: yes("terminal"),
                    used_pairing: yes("newly_paired"),
                    ..Default::default()
                }
                .bounded(),
            )
        })
        .collect::<Vec<_>>();
    out.sort_by_key(|v| std::cmp::Reverse(v.started_at));
    out.truncate(LIMIT);
    out
}

fn encode(rows: &[Visit]) -> Result<Vec<u8>> {
    ensure!(rows.len() <= LIMIT, "too many visits");
    let data = serde_json::to_vec(rows)?;
    #[cfg(windows)]
    let data = crate::dpapi::protect(&data, ENTROPY)?;
    ensure!(data.len() <= storage::MAX_BYTES, "visit history too large");
    Ok(data)
}

fn open_at(dir: &Path, old: Option<&Path>) -> Result<Vec<Visit>> {
    let _guard = lock_directory(dir)?;
    let path = dir.join(FILE);
    if storage::entry_exists(&path)? {
        let bytes = storage::read_file(&path, true)?;
        #[cfg(windows)]
        let bytes = crate::dpapi::unprotect(&bytes, ENTROPY)?;
        let rows: Vec<Visit> = serde_json::from_slice(&bytes)?;
        ensure!(rows.len() <= LIMIT, "too many visits");
        return Ok(rows.into_iter().map(Visit::bounded).collect());
    }
    let rows = if let Some(old) = old
        && storage::entry_exists(old)?
    {
        parse(&legacy::document(old)?)
    } else {
        Vec::new()
    };
    // Even an empty list is a durable migration marker. Clearing the history
    // must not cause the original 0.5 records to reappear on the next launch.
    write_new(&path, &encode(&rows)?)?;
    Ok(rows)
}

pub fn open(paths: &DesktopPaths) -> Result<Vec<Visit>> {
    open_at(&paths.controller, legacy::location(paths).as_deref())
}

pub fn save(paths: &DesktopPaths, rows: &[Visit]) -> Result<()> {
    let _guard = lock_directory(&paths.controller)?;
    write_atomic(&paths.controller.join(FILE), &encode(rows)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_is_bounded_and_has_no_identity_or_security_material() {
        let mut doc = String::new();
        for n in 1..=125 {
            doc.push_str(&format!(
                "[[visit]]\nstarted_at = {n}\nkey = 'do-not-copy'\nsafety = 'also-private'\n"
            ));
        }
        doc.push_str("[[visit]]\nstarted_at = 2026-05-01T10:20:00Z\nended_at = 2026-05-01T10:21:00Z\nname = 'guest'\nterminal = true\nnewly_paired = true\n");
        let rows = parse(&doc.parse().unwrap());
        assert_eq!(rows.len(), LIMIT);
        assert!(rows[0].terminal && rows[0].used_pairing);
        assert_eq!(rows[0].ended_at.unwrap() - rows[0].started_at, 60_000);
        assert_eq!(rows[1].started_at, 125);
        let data = serde_json::to_string(&rows).unwrap();
        assert!(!data.contains("do-not-copy") && !data.contains("also-private"));
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "set AIRHAND_TEST_LEGACY_COPY to a private 0.5 config.toml copy"]
    fn verify_local_visit_copy() {
        let path = std::path::PathBuf::from(std::env::var_os("AIRHAND_TEST_LEGACY_COPY").unwrap());
        let root = tempfile::tempdir().unwrap();
        let paths = DesktopPaths::isolated(root.path()).unwrap();
        let original = storage::read_file(&path, true).unwrap();
        let doc = legacy::document(&path).unwrap();
        let count = doc
            .get("visit")
            .and_then(Item::as_array_of_tables)
            .map_or(0, |v| v.len().min(LIMIT));
        let rows = open_at(&paths.controller, Some(&path)).unwrap();
        assert_eq!(rows.len(), count);
        assert!(rows == open_at(&paths.controller, None).unwrap());
        save(&paths, &[]).unwrap();
        assert!(open_at(&paths.controller, Some(&path)).unwrap().is_empty());
        assert!(storage::read_file(&path, true).unwrap().as_slice() == original.as_slice());
        eprintln!("Verified {count} incoming visits in the offline copy.");
    }

    #[test]
    fn clear_does_not_reimport_the_original_file() {
        let root = tempfile::tempdir().unwrap();
        let paths = DesktopPaths::isolated(root.path()).unwrap();
        let old = root.path().join("config.toml");
        let raw = b"[[visit]]\nstarted_at = 123\nname = 'local test'\n";
        write_new(&old, raw).unwrap();
        assert_eq!(open_at(&paths.controller, Some(&old)).unwrap().len(), 1);
        save(&paths, &[]).unwrap();
        assert!(open_at(&paths.controller, Some(&old)).unwrap().is_empty());
        assert_eq!(std::fs::read(old).unwrap(), raw);
    }
}
