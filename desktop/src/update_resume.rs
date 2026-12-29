//! A user-confirmed macOS update may bring back the same saved desktop windows.
//! Only hashes of public target metadata cross the restart. The installed app
//! must obtain its existing credentials and relay trust from its own profile.
use std::{fs, os::unix::fs::MetadataExt, path::Path, time::Duration};

use airhand_paths::{ensure_private_dir, read_regular, write_atomic};
use airhand_profile::{Device, Profile};
use airhand_updater::{Release, UpdateState};
use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    sessions,
    shell::Shell,
    startup::{self, Installation, StartupMode},
};

const FILE: &str = "desktop-update-resume.json";
const MAX_AGE: Duration = Duration::from_secs(300);
const MAX_WINDOWS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Target {
    id: [u8; 32],
    pub watch: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    marker: String,
    version: String,
    targets: Vec<Target>,
}

struct Intent {
    release: Release,
    live: Vec<(u32, Target)>,
}
impl Global for Intent {}

impl Target {
    pub fn from_saved(profile: &Profile, device: &Device, watch: bool) -> Option<Self> {
        let relay = profile.relays.iter().find(|r| r.server == device.server)?;
        let pin = if profile.server == device.server {
            &profile.fingerprint
        } else {
            &relay.fingerprint
        };
        let host = device.host_key.as_deref()?;
        if device.is_lan()
            || !device.valid_target()
            || device.resume.is_none()
            || device.last_used <= 0
            || host.len() != 64
            || !host.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        let metadata = serde_json::to_vec(&(
            profile.identity.public(),
            &device.server,
            pin,
            &device.code,
            host,
            device.last_used,
            watch,
        ))
        .ok()?;
        Some(Self {
            id: Sha256::digest(metadata).into(),
            watch,
        })
    }

    pub fn find(self, profile: &Profile) -> Option<Device> {
        let mut matching = profile
            .devices
            .iter()
            .filter(|d| Self::from_saved(profile, d, self.watch) == Some(self));
        let device = matching.next()?;
        matching.next().is_none().then(|| device.clone())
    }
}

/// Called only by an explicit installation action, never a periodic check.
pub fn confirm(release: &Release, cx: &mut App) {
    let live = sessions::live_desktops(cx);
    cx.set_global(Intent {
        release: release.clone(),
        live,
    });
}

fn still_live(before: &[(u32, Target)], now: &[(u32, Target)]) -> Vec<Target> {
    let mut targets = Vec::new();
    for entry in before {
        if now.contains(entry) && !targets.contains(&entry.1) {
            targets.push(entry.1);
            if targets.len() == MAX_WINDOWS {
                break;
            }
        }
    }
    targets
}

/// Only the updater's successful app exchange requests this exit. A closed,
/// disconnected, re-paired or downgraded session no longer qualifies.
pub fn save_before_restart(cx: &App) {
    let Some(intent) = cx.try_global::<Intent>() else {
        return;
    };
    let Some(shell) = Shell::get(cx) else { return };
    if !matches!(&shell.updates.borrow().state, UpdateState::Installing { release } if release == &intent.release)
    {
        return;
    }
    let targets = still_live(&intent.live, &sessions::live_desktops(cx));
    if targets.is_empty() {
        return;
    }
    let record = Handoff {
        marker: airhand_updater::update_restart_argument().into(),
        version: intent.release.version.clone(),
        targets,
    };
    let dir = &startup::paths().preferences;
    if let Ok(data) = serde_json::to_vec(&record)
        && ensure_private_dir(dir).is_ok()
    {
        let _ = write_atomic(&dir.join(FILE), &data);
    }
}

fn consume(dir: &Path, marker: Option<&str>, version: &str) -> Option<Vec<Target>> {
    let path = dir.join(FILE);
    let meta = path.symlink_metadata().ok()?;
    ensure_private_dir(dir).ok()?;
    let eligible = marker
        .and_then(|arg| arg.strip_prefix("--airhand-updated="))
        .is_some_and(|nonce| nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_hexdigit()))
        && meta.is_file()
        && meta.mode() & 0o077 == 0
        && meta.uid() == dir.metadata().ok()?.uid()
        && meta.nlink() == 1
        && meta
            .modified()
            .ok()
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age < MAX_AGE);
    let data = eligible
        .then(|| read_regular(&path, 65536).ok().flatten())
        .flatten();
    // A normal start, malformed data, or a failed version check consumes it too.
    fs::remove_file(path).ok()?;
    let record: Handoff = serde_json::from_slice(&data?).ok()?;
    (record.version == version && record.marker == marker? && record.targets.len() <= MAX_WINDOWS)
        .then_some(record.targets)
}

pub fn startup(mode: StartupMode) -> Vec<Target> {
    if mode.isolated || !mode.share || mode.install != Installation::SystemPackage {
        return Vec::new();
    }
    let marker = std::env::args()
        .skip(1)
        .find(|arg| arg.starts_with("--airhand-updated="));
    consume(
        &startup::paths().preferences,
        marker.as_deref(),
        env!("CARGO_PKG_VERSION"),
    )
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    const ARG: &str = "--airhand-updated=0123456789abcdef0123456789abcdef";

    fn desktop(watch: bool) -> Target {
        Target { id: [9; 32], watch }
    }

    #[test]
    fn only_sessions_still_live_in_the_same_role_are_eligible() {
        let control = (1, desktop(false));
        let watch = (2, desktop(true));
        assert!(still_live(&[control], &[]).is_empty());
        assert!(still_live(&[watch], &[(2, desktop(false))]).is_empty());
        assert!(still_live(&[control], &[(12, desktop(false))]).is_empty());
        assert_eq!(
            still_live(&[watch, watch], &[control, watch]),
            vec![watch.1]
        );
    }

    #[test]
    fn updates_cannot_cross_relay_host_user_grant_or_view_only_boundaries() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let server = "127.0.0.1:4433";
        let mut profile = Profile::isolated(root.path().join("a"), server)?;
        profile.relays = vec![airhand_profile::Relay::new("First", server, "")?];
        let saved = Device {
            server: server.into(),
            code: "123456".into(),
            host_key: Some("ab".repeat(32)),
            resume: Some([17; 16]),
            last_used: 123456789,
            ..Default::default()
        };
        profile.devices = vec![saved.clone()];
        let target = Target::from_saved(&profile, &saved, true).unwrap();
        assert!(target.find(&profile).is_some());
        let mut tampered = target;
        tampered.watch = false;
        assert!(tampered.find(&profile).is_none());
        let mut other = Profile::isolated(root.path().join("b"), server)?;
        other.relays.clone_from(&profile.relays);
        other.devices.clone_from(&profile.devices);
        assert!(target.find(&other).is_none());
        for update in [
            Device {
                server: "127.0.0.1:5432".into(),
                ..saved.clone()
            },
            Device {
                code: "123457".into(),
                ..saved.clone()
            },
            Device {
                host_key: Some("cd".repeat(32)),
                ..saved.clone()
            },
            Device {
                resume: None,
                ..saved.clone()
            },
            Device {
                last_used: 42,
                ..saved.clone()
            },
        ] {
            profile.devices = vec![update];
            assert!(target.find(&profile).is_none());
        }
        profile.devices = vec![saved.clone(), saved];
        assert!(target.find(&profile).is_none());
        profile.devices.truncate(1);
        profile.fingerprint = "01".repeat(32);
        assert!(target.find(&profile).is_none());
        Ok(())
    }

    #[test]
    fn handoff_is_private_fresh_single_use_and_version_bound() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("preferences");
        ensure_private_dir(&dir)?;
        let path = dir.join(FILE);
        let record = Handoff {
            marker: ARG.into(),
            version: "0.6.1".into(),
            targets: vec![desktop(true)],
        };
        let bytes = serde_json::to_vec(&record)?;
        for (arg, version) in [
            (Some(ARG), "0.6.0"),
            (Some("other"), "0.6.1"),
            (None, "0.6.1"),
        ] {
            write_atomic(&path, &bytes)?;
            assert!(consume(&dir, arg, version).is_none());
            assert!(!path.exists());
        }
        write_atomic(&path, &bytes)?;
        fs::File::open(&path)?.set_modified(SystemTime::now() - MAX_AGE)?;
        assert!(consume(&dir, Some(ARG), "0.6.1").is_none());
        write_atomic(&path, &bytes)?;
        assert_eq!(consume(&dir, Some(ARG), "0.6.1"), Some(record.targets));
        assert!(consume(&dir, Some(ARG), "0.6.1").is_none());
        Ok(())
    }
}
