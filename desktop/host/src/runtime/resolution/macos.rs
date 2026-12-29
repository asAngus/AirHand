use airhand_proto::session::DisplayInfo;
use anyhow::{Result, ensure};

#[derive(Clone)]
pub(super) struct Target(u32);

unsafe extern "C" {
    fn ah_resolution_current(display: u32, width: *mut u32, height: *mut u32) -> i32;
    fn ah_resolution_modes(display: u32, sizes: *mut u32, capacity: usize) -> usize;
    fn ah_resolution_set(display: u32, width: u32, height: u32) -> i32;
}

pub(super) fn snapshot(display: &DisplayInfo) -> Option<super::Snapshot> {
    let listed = super::super::macos::display_infos();
    if listed.get(display.index as usize)?.name != display.name {
        return None;
    }
    let id = super::super::macos::display(display.index).ok()?.id;
    let target = Target(id);
    let current = current(&target)?;
    let count = unsafe { ah_resolution_modes(id, std::ptr::null_mut(), 0) };
    if count == 0 {
        return None;
    }
    let mut raw = vec![0u32; count.saturating_mul(2)];
    let written = unsafe { ah_resolution_modes(id, raw.as_mut_ptr(), count) }.min(count);
    let modes = raw[..written * 2]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[w, h]| (w, h))
        .collect();
    Some((format!("mac:{id}"), target, current, modes))
}

pub(super) fn current(target: &Target) -> Option<(u32, u32)> {
    let mut width = 0;
    let mut height = 0;
    let ok = unsafe { ah_resolution_current(target.0, &mut width, &mut height) };
    (ok != 0 && width > 0 && height > 0).then_some((width, height))
}

pub(super) fn apply(target: &Target, size: (u32, u32)) -> Result<()> {
    let error = unsafe { ah_resolution_set(target.0, size.0, size.1) };
    ensure!(
        error == 0,
        "macOS rejected display resolution {}x{} ({error})",
        size.0,
        size.1
    );
    ensure!(
        current(target) == Some(size),
        "macOS did not apply display resolution {}x{}",
        size.0,
        size.1
    );
    Ok(())
}
