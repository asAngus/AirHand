//! Temporary physical-display resolution changes owned by a remote session.
//!
//! Multiple controller sessions may target the same display.  The last request wins; when it
//! ends, the preceding live request (or the mode that predated remote control) is restored.  An
//! external display change always wins: if the display no longer has the mode we applied, drop
//! leaves it alone.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use airhand_proto::session::DisplayInfo;
use anyhow::{Result, ensure};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
use windows as platform;

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::*;

    #[derive(Clone)]
    pub(super) struct Target;

    pub(super) fn snapshot(_: &DisplayInfo) -> Option<super::Snapshot> {
        None
    }

    pub(super) fn current(_: &Target) -> Option<(u32, u32)> {
        None
    }

    pub(super) fn apply(_: &Target, _: (u32, u32)) -> Result<()> {
        anyhow::bail!("changing the physical display resolution is not supported on this platform")
    }
}

type Size = (u32, u32);
type Snapshot = (String, platform::Target, Size, Vec<Size>);

#[derive(Clone)]
struct Request {
    owner: u64,
    size: Size,
    target: platform::Target,
}

struct DisplayState {
    original: Size,
    requests: Vec<Request>,
}

fn release_plan(
    entries: &[(u64, Size)],
    owner: u64,
    current: Option<Size>,
    original: Size,
) -> Option<(usize, Option<Size>)> {
    let index = entries
        .iter()
        .position(|&(candidate, _)| candidate == owner)?;
    let restore = (index + 1 == entries.len() && Some(entries[index].1) == current).then(|| {
        entries
            .get(index.wrapping_sub(1))
            .map(|&(_, size)| size)
            .unwrap_or(original)
    });
    Some((index, restore))
}

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
static DISPLAYS: OnceLock<Mutex<HashMap<String, DisplayState>>> = OnceLock::new();

fn displays() -> &'static Mutex<HashMap<String, DisplayState>> {
    DISPLAYS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Resolution changes made by one remote desktop session.
pub(super) struct ResolutionSession {
    owner: u64,
    displays: HashMap<String, Size>,
    observed: HashMap<(u8, String), String>,
}

impl Default for ResolutionSession {
    fn default() -> Self {
        Self {
            owner: NEXT_OWNER.fetch_add(1, Ordering::Relaxed),
            displays: HashMap::new(),
            observed: HashMap::new(),
        }
    }
}

impl ResolutionSession {
    /// Current desktop size and the sizes the OS reports as usable for this physical display.
    pub(super) fn modes(&mut self, display: &DisplayInfo) -> Option<(Size, Vec<Size>)> {
        let (key, _, current, mut modes) = platform::snapshot(display)?;
        self.observed
            .insert((display.index, display.name.clone()), key);
        modes.retain(|&(w, h)| w > 0 && h > 0);
        modes.push(current);
        modes.sort_unstable_by_key(|&(w, h)| (w as u64 * h as u64, w, h));
        modes.dedup();
        Some((current, modes))
    }

    /// Apply a mode advertised by [`Self::modes`]. The change is restored when this owner drops.
    pub(super) fn apply(&mut self, display: &DisplayInfo, width: u32, height: u32) -> Result<()> {
        ensure!(width > 0 && height > 0, "invalid display resolution");
        let wanted = (width, height);
        let (key, target, snapshot_current, modes) =
            platform::snapshot(display).ok_or_else(|| {
                anyhow::anyhow!("changing this display's resolution is not supported")
            })?;
        ensure!(
            self.observed.get(&(display.index, display.name.clone())) == Some(&key),
            "the display list changed; refresh the available resolutions"
        );
        ensure!(
            modes.contains(&wanted) || snapshot_current == wanted,
            "unsupported display resolution {width}x{height}"
        );

        // Keep the OS call under the same lock as ownership changes. Resolution changes are rare
        // and synchronous; serialization prevents two sessions from applying out of order.
        let mut all = displays().lock().unwrap_or_else(|e| e.into_inner());
        let current = platform::current(&target)
            .ok_or_else(|| anyhow::anyhow!("display is no longer available"))?;
        if all
            .get(&key)
            .and_then(|state| state.requests.last())
            .is_some_and(|top| top.size != current)
        {
            all.remove(&key);
        }
        let state = all.entry(key.clone()).or_insert_with(|| DisplayState {
            original: current,
            requests: Vec::new(),
        });
        let old = state
            .requests
            .iter()
            .position(|r| r.owner == self.owner)
            .map(|i| (i, state.requests.remove(i)));
        state.requests.push(Request {
            owner: self.owner,
            size: wanted,
            target: target.clone(),
        });
        if current != wanted
            && let Err(error) = platform::apply(&target, wanted)
        {
            state.requests.pop();
            if let Some((index, request)) = old {
                state.requests.insert(index, request);
            }
            if state.requests.is_empty() {
                all.remove(&key);
            }
            return Err(error);
        }
        self.displays.insert(key, wanted);
        Ok(())
    }
}

impl Drop for ResolutionSession {
    fn drop(&mut self) {
        let mut all = displays().lock().unwrap_or_else(|e| e.into_inner());
        for (key, applied) in self.displays.drain() {
            let Some(state) = all.get_mut(&key) else {
                continue;
            };
            let entries: Vec<_> = state.requests.iter().map(|r| (r.owner, r.size)).collect();
            let current = state
                .requests
                .iter()
                .find(|r| r.owner == self.owner)
                .and_then(|r| platform::current(&r.target));
            let Some((index, restore_size)) =
                release_plan(&entries, self.owner, current, state.original)
            else {
                continue;
            };
            let request = state.requests.remove(index);
            if let Some(restore_size) = restore_size
                && restore_size != applied
            {
                debug_assert_eq!(applied, entries[index].1);
                let restore_target = state
                    .requests
                    .last()
                    .map(|r| r.target.clone())
                    .unwrap_or(request.target);
                if let Err(error) = platform::apply(&restore_target, restore_size) {
                    tracing::warn!(display = key, "can't restore display resolution: {error:#}");
                }
            }
            if state.requests.is_empty() {
                all.remove(&key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_owner_restores_previous_request() {
        let entries = [(1, (1920, 1080)), (2, (1280, 720))];
        assert_eq!(
            release_plan(&entries, 2, Some((1280, 720)), (2560, 1440)),
            Some((1, Some((1920, 1080))))
        );
    }

    #[test]
    fn external_change_is_never_overwritten() {
        let entries = [(1, (1920, 1080))];
        assert_eq!(
            release_plan(&entries, 1, Some((1600, 900)), (2560, 1440)),
            Some((0, None))
        );
    }

    #[test]
    fn non_top_owner_does_not_change_the_display() {
        let entries = [(1, (1920, 1080)), (2, (1280, 720))];
        assert_eq!(
            release_plan(&entries, 1, Some((1280, 720)), (2560, 1440)),
            Some((0, None))
        );
    }

    #[test]
    fn disconnected_display_is_forgotten_without_restore() {
        let entries = [(1, (1920, 1080))];
        assert_eq!(
            release_plan(&entries, 1, None, (2560, 1440)),
            Some((0, None))
        );
    }
}
