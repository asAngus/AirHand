//! Saved desktop snapshots belong to one user, relay, device and host key.
//! No image data enters the relay, host service or portable device backups.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use airhand_paths::{DesktopPaths, ensure_private_dir, is_link, read_regular, write_atomic};
use airhand_profile::Device;
use anyhow::{Result, ensure};
use gpui_kit::{Context, RenderImage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::Workspace;
use crate::preferences::history_io;

const PREFS: &str = "device-history.json";
const IMAGES: &str = "device-previews";
const LIMIT: u64 = 192 * 1024;
const WIDTH: u32 = 480;
const HEIGHT: u32 = 270;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Options {
    pub cards: bool,
    pub auto_snapshot: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            cards: true,
            auto_snapshot: true,
        }
    }
}

#[derive(Default)]
pub(crate) struct History {
    pub options: Option<Options>,
    pub revision: u64,
    images: HashMap<String, Arc<RenderImage>>,
    pub failed: bool,
}

// Keep the exact 0.5.x JSON array encoding, including its UTF-8 escaping.
pub(crate) fn key(d: &Device) -> Option<String> {
    let host = d.host_key.as_deref().filter(|k| !k.is_empty())?;
    if d.server.is_empty() || d.code.is_empty() {
        return None;
    }
    let id = serde_json::to_vec(&[&d.server[..], &d.code, host]).ok()?;
    Some(format!("{:x}.jpg", Sha256::digest(id)))
}

fn read(path: &Path) -> Option<(Vec<u8>, image::RgbaImage)> {
    let data = read_regular(path, LIMIT).ok()??;
    // Validate dimensions before allocating a raster, even for a local file.
    let decoder =
        image::ImageReader::with_format(std::io::Cursor::new(&data), image::ImageFormat::Jpeg);
    let (w, h) = decoder.into_dimensions().ok()?;
    if !(1..=WIDTH).contains(&w) || !(1..=HEIGHT).contains(&h) {
        return None;
    }
    let image = image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg).ok()?;
    Some((data, image.into_rgba8()))
}

pub(crate) fn thumbnail(frame: airhand_player::Frame) -> Result<(Vec<u8>, image::RgbaImage)> {
    let rgba = image::RgbaImage::from_raw(frame.width, frame.height, frame.snapshot_rgba()?)
        .ok_or_else(|| anyhow::anyhow!("invalid preview frame"))?;
    let thumb = image::DynamicImage::ImageRgba8(rgba).thumbnail(WIDTH, HEIGHT);
    let mut data = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 72)
        .encode_image(&thumb.to_rgb8())?;
    ensure!(data.len() as u64 <= LIMIT, "preview too large");
    Ok((data, thumb.into_rgba8()))
}

fn legacy_dir(paths: &DesktopPaths) -> Option<PathBuf> {
    let parent = paths.preferences.parent()?;
    #[cfg(any(windows, target_os = "macos"))]
    let dir = parent.parent()?.join("app.airhand.client");
    #[cfg(target_os = "linux")]
    let dir = parent.to_path_buf();
    let meta = dir.symlink_metadata().ok()?;
    (meta.is_dir() && !is_link(&meta)).then_some(dir)
}

fn load(paths: &DesktopPaths, old: Option<&Path>, keys: Vec<String>) -> Result<History> {
    let dir = paths.controller.join(IMAGES);
    ensure_private_dir(&dir)?;
    let settings = paths.preferences.join(PREFS);
    let current = read_regular(&settings, 1024)?;
    // The new settings file doubles as a once-only migration marker. A cleared
    // picture cannot reappear on restart while 0.5.x is still installed.
    let first = current.is_none();
    let old = old.filter(|_| first);
    let values = match (current, old) {
        (None, Some(old)) => read_regular(&old.join(PREFS), 1024)?,
        (current, _) => current,
    };
    let options = match values {
        Some(data) => serde_json::from_slice(&data)?,
        None => Options::default(),
    };
    let legacy = old.map(|p| p.join(IMAGES)).filter(|p| {
        p.symlink_metadata()
            .is_ok_and(|m| m.is_dir() && !is_link(&m))
    });
    let mut images = HashMap::new();
    for key in keys {
        let path = dir.join(&key);
        let image = if let Some((_, image)) = read(&path) {
            image
        } else if let Some((data, image)) = legacy.as_ref().and_then(|old| read(&old.join(&key))) {
            airhand_paths::write_new(&path, &data)?;
            image
        } else {
            continue;
        };
        images.insert(key, crate::ui::render_image(image));
    }
    if first {
        airhand_paths::write_new(&settings, &serde_json::to_vec(&options)?)?;
    }
    Ok(History {
        options: Some(options),
        images,
        ..Default::default()
    })
}

impl History {
    pub(super) fn open(devices: &[Device], cx: &mut Context<Workspace>) -> Self {
        let keys = devices.iter().filter_map(key).collect();
        let isolated = crate::startup::storage().1.isolated;
        let task = history_io(cx, move |paths| {
            let old = if isolated { None } else { legacy_dir(paths) };
            load(paths, old.as_deref(), keys)
        });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |state, cx| {
                match loaded {
                    Ok(Ok(mut history)) => {
                        let keep: HashSet<_> =
                            state.profile.devices.iter().filter_map(key).collect();
                        history.images.retain(|k, _| keep.contains(k));
                        state.previews = history;
                    }
                    _ => state.previews.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
        Self::default()
    }

    pub fn image(&self, d: &Device) -> Option<Arc<RenderImage>> {
        self.images.get(&key(d)?).cloned()
    }

    pub fn set_options(&mut self, options: Options, cx: &mut Context<Workspace>) {
        self.options = Some(options);
        self.revision += 1;
        let save = history_io(cx, move |paths| {
            write_atomic(
                &paths.preferences.join(PREFS),
                &serde_json::to_vec(&options)?,
            )
        });
        Self::observe(save, cx);
        cx.notify();
    }

    fn observe(save: tokio::sync::oneshot::Receiver<Result<()>>, cx: &mut Context<Workspace>) {
        cx.spawn(async move |this, cx| {
            if !matches!(save.await, Ok(Ok(()))) {
                let _ = this.update(cx, |state, cx| {
                    state.previews.failed = true;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn save(
        &mut self,
        name: String,
        jpeg: Vec<u8>,
        image: image::RgbaImage,
        cx: &mut Context<Workspace>,
    ) {
        self.images
            .insert(name.clone(), crate::ui::render_image(image));
        let save = history_io(cx, move |paths| {
            let dir = paths.controller.join(IMAGES);
            ensure_private_dir(&dir)?;
            write_atomic(&dir.join(name), &jpeg)
        });
        Self::observe(save, cx);
        cx.notify();
    }

    pub fn clear(&mut self, name: String, cx: &mut Context<Workspace>) {
        self.revision += 1;
        self.images.remove(&name);
        let delete = history_io(cx, move |paths| {
            let dir = paths.controller.join(IMAGES);
            ensure_private_dir(&dir)?;
            match std::fs::remove_file(dir.join(name)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                result => Ok(result?),
            }
        });
        Self::observe(delete, cx);
        cx.notify();
    }

    pub(super) fn forget_removed(
        &mut self,
        before: &[Device],
        next: &[Device],
        cx: &mut Context<Workspace>,
    ) {
        let keep: HashSet<_> = next.iter().filter_map(key).collect();
        for name in before.iter().filter_map(key).filter(|k| !keep.contains(k)) {
            self.clear(name, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_images_and_untrusted_settings_never_enable_capture() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old = temp.path().join("prior");
        let path = old.join(IMAGES).join("test.jpg");
        let paths = DesktopPaths::isolated(temp.path())?;
        write_atomic(&path, &vec![1; LIMIT as usize + 1])?;
        assert!(read(&path).is_none());
        let mut invalid = vec![];
        image::codecs::jpeg::JpegEncoder::new(&mut invalid)
            .encode_image(&image::RgbImage::new(WIDTH + 1, HEIGHT))?;
        write_atomic(&path, &invalid)?;
        assert!(read(&path).is_none());
        write_atomic(&old.join(PREFS), b"not JSON")?;
        assert!(load(&paths, Some(&old), vec![]).is_err());
        assert!(!paths.preferences.join(PREFS).exists());
        Ok(())
    }

    #[test]
    fn paired_devices_are_isolated_and_cleared_previews_stay_deleted() -> Result<()> {
        let mut device = Device {
            server: "relay:4433".into(),
            code: "101458".into(),
            ..Default::default()
        };
        assert!(key(&device).is_none());
        device.host_key = Some("ab".repeat(32));
        let name = key(&device).unwrap();
        // Generated by 0.5.x JSON.stringify([server, code, hostKey]).
        assert_eq!(
            name,
            "c401bc9c844193efdca3b745198bbf9f2e166f0defe60a82f9d4666889de0fc6.jpg"
        );
        device.server = "other:4433".into();
        assert_ne!(key(&device).unwrap(), name);
        device.server = "relay:4433".into();
        device.host_key = Some("cd".repeat(32));
        assert_ne!(key(&device).unwrap(), name);
        let temp = tempfile::tempdir()?;
        let old = temp.path().join("prior");
        let paths = DesktopPaths::isolated(temp.path())?;
        let options = br#"{"cards":false,"autoSnapshot":false}"#;
        write_atomic(&old.join(PREFS), options)?;
        let legacy = old.join(IMAGES).join(&name);
        let (data, pic) = thumbnail(airhand_player::Frame::from_rgba(
            960,
            540,
            vec![200; 960 * 540 * 4],
        )?)?;
        assert_eq!(pic.dimensions(), (480, 270));
        write_atomic(&legacy, &data)?;
        let loaded = load(&paths, Some(&old), vec![name.clone()])?;
        assert!(loaded.images.contains_key(&name));
        let opts = loaded.options.unwrap();
        assert!(!opts.auto_snapshot && !opts.cards);
        std::fs::remove_file(paths.controller.join(IMAGES).join(&name))?;
        assert!(load(&paths, Some(&old), vec![name])?.images.is_empty());
        assert_eq!(std::fs::read(legacy)?, data);
        Ok(())
    }
}
