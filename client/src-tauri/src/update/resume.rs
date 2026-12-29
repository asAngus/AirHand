//! 仅在 macOS 更新成功后把当前桌面交给新进程。临时交接单中没有控制码、配对码或重连凭证。
//! 只有设备列表仍有同一条记录时，控制台才能用它原来保存的凭证重连。
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};

const ARG: &str = "--airhand-updated=";
const MAX_AGE: Duration = Duration::from_secs(300);
static LIVE: Mutex<Vec<Desktop>> = Mutex::new(Vec::new());
static PENDING: Mutex<Vec<Desktop>> = Mutex::new(Vec::new());

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Desktop {
    server: String,
    host_key: String,
    last_used: i64,
    view_only: bool,
}

#[derive(Serialize, Deserialize)]
struct Handoff {
    nonce: String,
    version: String,
    desktops: Vec<Desktop>,
}

pub fn clear() {
    LIVE.lock().unwrap().clear();
    PENDING.lock().unwrap().clear();
}

#[tauri::command]
pub fn update_resume_snapshot(window: tauri::WebviewWindow, desktops: Vec<Desktop>) {
    if window.label() == crate::CONSOLE {
        *LIVE.lock().unwrap() = desktops
            .into_iter()
            .filter(|d| {
                !d.server.is_empty()
                    && d.server.len() <= 512
                    && !d.host_key.is_empty()
                    && d.host_key.len() <= 256
                    && d.last_used > 0
            })
            .take(crate::devices::MAX)
            .collect();
    }
}

#[tauri::command]
pub fn update_resume_take(window: tauri::WebviewWindow) -> Vec<Desktop> {
    if window.label() != crate::CONSOLE {
        return Vec::new();
    }
    std::mem::take(&mut *PENDING.lock().unwrap())
}

fn path() -> Option<std::path::PathBuf> {
    Some(crate::config::path()?.with_file_name("update-resume.json"))
}

fn save(path: &Path, handoff: &Handoff) -> io::Result<()> {
    let bytes = serde_json::to_vec(handoff)?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(&bytes)
}

pub(super) fn restart_arg(version: &str) -> String {
    let nonce = format!("{:032x}", rand::random::<u128>());
    let desktops = LIVE.lock().unwrap().clone();
    if !desktops.is_empty()
        && let Some(path) = path()
    {
        let handoff = Handoff {
            nonce: nonce.clone(),
            version: version.into(),
            desktops,
        };
        if let Err(e) = save(&path, &handoff) {
            tracing::warn!("can't save desktops for update: {e}");
        }
    }
    format!("{ARG}{nonce}")
}

// 先消费再交给控制台。普通启动、更新失败、过期、版本或随机标记不符均不恢复。
fn take(path: &Path, nonce: Option<&str>, version: &str) -> Option<Vec<Desktop>> {
    let meta = path.symlink_metadata().ok()?;
    let data = if nonce.is_some()
        && meta.is_file()
        && meta.len() <= 65536
        && meta
            .modified()
            .ok()
            .and_then(|mtime| mtime.elapsed().ok())
            .is_some_and(|age| age < MAX_AGE)
    {
        fs::read(path).ok()
    } else {
        None
    };
    fs::remove_file(path).ok()?;
    let handoff: Handoff = serde_json::from_slice(&data?).ok()?;
    (handoff.nonce == nonce? && handoff.version == version).then_some(handoff.desktops)
}

pub fn startup() -> bool {
    let nonce = std::env::args().find_map(|s| {
        s.strip_prefix(ARG)
            .filter(|v| v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned)
    });
    if let Some(desktops) = path().and_then(|p| take(&p, nonce.as_deref(), crate::config::VERSION))
    {
        *PENDING.lock().unwrap() = desktops;
    }
    nonce.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_handoff_is_one_shot_and_bound_to_update() {
        let path =
            std::env::temp_dir().join(format!("airhand-handoff-{:032x}", rand::random::<u128>()));
        let h = Handoff {
            nonce: "session".into(),
            version: "1.2.3".into(),
            desktops: vec![Desktop {
                server: "relay".into(),
                host_key: "public".into(),
                last_used: 100,
                view_only: true,
            }],
        };
        for (nonce, version) in [
            (None, "1.2.3"),
            (Some("other"), "1.2.3"),
            (Some("session"), "1.2.4"),
        ] {
            save(&path, &h).unwrap();
            assert!(take(&path, nonce, version).is_none());
            assert!(!path.exists());
        }
        save(&path, &h).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(std::time::SystemTime::now() - MAX_AGE)
            .unwrap();
        assert!(take(&path, Some("session"), "1.2.3").is_none());
        assert!(!path.exists());
        save(&path, &h).unwrap();
        assert_eq!(take(&path, Some("session"), "1.2.3"), Some(h.desktops));
        assert!(take(&path, Some("session"), "1.2.3").is_none());
    }
}
