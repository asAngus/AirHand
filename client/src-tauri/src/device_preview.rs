//! 登录用户自己的设备预览。仅主控制台可以取已解码的远端画面。
//! 缩略图与设备列表分开存放，不把图片交给 Windows 服务或中转。
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use airhand_link::Problem;
use anyhow::{Result, ensure};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::Manager;

const PREFERENCES: &str = "device-history.json";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preferences {
    cards: bool,
    auto_snapshot: bool,
}

pub(crate) fn initial(app: &tauri::AppHandle) -> Preferences {
    use std::io::Read;
    crate::user_file(app, PREFERENCES)
        .ok()
        .and_then(|p| fs::File::open(p).ok())
        .and_then(|f| serde_json::from_reader(f.take(256)).ok())
        .unwrap_or(Preferences {
            cards: true,
            auto_snapshot: true,
        })
}

#[tauri::command]
pub(crate) async fn device_history_save(
    window: tauri::WebviewWindow,
    history: Preferences,
) -> Result<(), Problem> {
    if window.label() != crate::CONSOLE {
        return Err(Problem::NoSession);
    }
    let file = crate::user_file(window.app_handle(), PREFERENCES)?;
    let data = serde_json::to_vec(&history).map_err(Problem::failed)?;
    tauri::async_runtime::spawn_blocking(move || crate::config::write_atomic(&file, &data))
        .await
        .map_err(Problem::failed)?
        .map_err(Problem::failed)
}

const LIMIT: usize = 192 * 1024;
// 同一文件的覆盖和删除串行化，write_atomic 使用同名临时文件。
static WRITE: Mutex<()> = Mutex::new(());

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    jpeg: String,
    captured_at: u64,
}

fn image_path(dir: &Path, key: &str) -> Result<PathBuf> {
    ensure!(
        !key.is_empty() && key.len() <= 4096,
        "invalid device identity"
    );
    Ok(dir.join(format!("{:x}.jpg", Sha256::digest(key.as_bytes()))))
}

fn path(window: &tauri::WebviewWindow, key: &str) -> Result<PathBuf, Problem> {
    if window.label() != crate::CONSOLE {
        return Err(Problem::NoSession);
    }
    let dir = crate::user_file(window.app_handle(), "device-previews")?;
    image_path(&dir, key).map_err(Problem::failed)
}

fn valid(data: &[u8]) -> bool {
    data.len() <= LIMIT && data.starts_with(&[0xff, 0xd8, 0xff]) && data.ends_with(&[0xff, 0xd9])
}

fn load(path: &Path) -> Option<Preview> {
    use std::io::Read;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return None;
    }
    let captured_at = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis() as u64;
    let mut data = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .ok()?;
    valid(&data).then(|| Preview {
        jpeg: STANDARD.encode(data),
        captured_at,
    })
}

fn save(path: &Path, jpeg: Option<String>) -> Result<()> {
    let _guard = WRITE.lock().unwrap();
    if let Some(encoded) = jpeg {
        ensure!(encoded.len() <= LIMIT * 4 / 3, "oversized preview");
        let bytes = STANDARD.decode(encoded)?;
        ensure!(valid(&bytes), "invalid preview");
        crate::config::write_atomic(path, &bytes)
    } else {
        match fs::remove_file(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => Ok(result?),
        }
    }
}

#[tauri::command]
pub(crate) async fn device_preview_load(
    window: tauri::WebviewWindow,
    key: String,
) -> Result<Option<Preview>, Problem> {
    let file = path(&window, &key)?;
    tauri::async_runtime::spawn_blocking(move || load(&file))
        .await
        .map_err(Problem::failed)
}

#[tauri::command]
pub(crate) async fn device_preview_save(
    window: tauri::WebviewWindow,
    key: String,
    jpeg: Option<String>,
) -> Result<(), Problem> {
    let file = path(&window, &key)?;
    tauri::async_runtime::spawn_blocking(move || save(&file, jpeg))
        .await
        .map_err(Problem::failed)?
        .map_err(Problem::failed)
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub(crate) async fn device_preview_metal(
    window: tauri::WebviewWindow,
    ch: u32,
    generation: u32,
) -> Result<Option<String>, Problem> {
    if window.label() != crate::CONSOLE {
        return Err(Problem::NoSession);
    }
    tauri::async_runtime::spawn_blocking(move || {
        crate::metal::snapshot(ch, generation)
            .filter(|b| valid(b))
            .map(|b| STANDARD.encode(b))
    })
    .await
    .map_err(Problem::failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_thumbnails_are_bounded_isolated_and_removable() {
        let dir = std::env::temp_dir().join(format!("ah-preview-{:016x}", rand::random::<u64>()));
        let a = image_path(&dir, "../../relay-a/host").unwrap();
        let b = image_path(&dir, "../../relay-b/host").unwrap();
        assert_eq!(a.parent(), Some(dir.as_path()));
        assert!(!a.file_name().unwrap().to_string_lossy().contains("host"));
        assert_ne!(a, b);
        assert!(image_path(&dir, "").is_err());
        let jpeg = STANDARD.encode([255, 216, 255, 1, 2, 3, 255, 217]);
        save(&a, Some(jpeg.clone())).unwrap();
        assert!(load(&b).is_none());
        assert!(save(&a, Some(STANDARD.encode("not an image"))).is_err());
        assert!(save(&a, Some(STANDARD.encode(vec![0; LIMIT + 1]))).is_err());
        let old = load(&a).unwrap();
        assert_eq!(old.jpeg, jpeg);
        assert!(old.captured_at > 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(a.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        save(&a, None).unwrap();
        save(&a, None).unwrap();
        assert!(load(&a).is_none());
        fs::remove_dir(dir).unwrap();
    }
}
