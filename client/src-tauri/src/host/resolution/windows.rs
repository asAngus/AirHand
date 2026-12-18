use std::mem::{size_of, zeroed};

use super::super::virtual_display::physical_monitor_id;

use airhand_proto::session::DisplayInfo;
use anyhow::{Result, ensure};
use windows::Win32::Graphics::Gdi::{
    CDS_FULLSCREEN, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
    ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_FLAGS, ENUM_DISPLAY_SETTINGS_MODE,
    EnumDisplaySettingsExW,
};
use windows::core::{HSTRING, PCWSTR};

#[derive(Clone)]
pub(super) struct Target {
    device: String,
    monitor: String,
}

impl Target {
    fn name(&self) -> Option<HSTRING> {
        (physical_monitor_id(&self.device)? == self.monitor).then(|| HSTRING::from(&self.device))
    }
}

fn device_name(display: &DisplayInfo) -> String {
    if display.name.starts_with(r"\\.\") {
        display.name.clone()
    } else {
        format!(r"\\.\{}", display.name)
    }
}

fn read_mode(name: &HSTRING, index: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut mode: DEVMODEW = unsafe { zeroed() };
    mode.dmSize = size_of::<DEVMODEW>() as u16;
    unsafe {
        EnumDisplaySettingsExW(
            PCWSTR::from_raw(name.as_ptr()),
            index,
            &mut mode,
            ENUM_DISPLAY_SETTINGS_FLAGS(0),
        )
    }
    .as_bool()
    .then_some(mode)
}

pub(super) fn snapshot(display: &DisplayInfo) -> Option<super::Snapshot> {
    let listed = super::super::capture::try_displays()?;
    if listed.get(display.index as usize)?.name != display.name {
        return None;
    }
    let device = device_name(display);
    let monitor = physical_monitor_id(&device)?;
    let name = HSTRING::from(&device);
    let now = read_mode(&name, ENUM_CURRENT_SETTINGS)?;
    let current = (now.dmPelsWidth, now.dmPelsHeight);
    let target = Target { device, monitor };
    let mut modes = Vec::new();
    for index in 0.. {
        let Some(mode) = read_mode(&name, ENUM_DISPLAY_SETTINGS_MODE(index)) else {
            break;
        };
        modes.push((mode.dmPelsWidth, mode.dmPelsHeight));
    }
    modes.sort_unstable();
    modes.dedup();
    (!modes.is_empty()).then(|| {
        (
            format!("windows:{}:{}", target.device, target.monitor),
            target,
            current,
            modes,
        )
    })
}

pub(super) fn current(target: &Target) -> Option<(u32, u32)> {
    let name = target.name()?;
    let mode = read_mode(&name, ENUM_CURRENT_SETTINGS)?;
    Some((mode.dmPelsWidth, mode.dmPelsHeight))
}

pub(super) fn apply(target: &Target, size: (u32, u32)) -> Result<()> {
    let name = target
        .name()
        .ok_or_else(|| anyhow::anyhow!("the monitor changed"))?;
    let current_mode = read_mode(&name, ENUM_CURRENT_SETTINGS)
        .ok_or_else(|| anyhow::anyhow!("display is no longer available"))?;
    let mut best = None;
    for index in 0.. {
        let Some(mode) = read_mode(&name, ENUM_DISPLAY_SETTINGS_MODE(index)) else {
            break;
        };
        if (mode.dmPelsWidth, mode.dmPelsHeight) != size {
            continue;
        }
        let score = current_mode
            .dmDisplayFrequency
            .abs_diff(mode.dmDisplayFrequency) as u64
            * 1000
            + current_mode.dmBitsPerPel.abs_diff(mode.dmBitsPerPel) as u64;
        if best.as_ref().is_none_or(|(old, _)| score < *old) {
            best = Some((score, mode));
        }
    }
    let mode = best
        .map(|(_, mode)| mode)
        .ok_or_else(|| anyhow::anyhow!("unsupported display resolution {}x{}", size.0, size.1))?;
    let result = unsafe {
        ChangeDisplaySettingsExW(
            PCWSTR::from_raw(name.as_ptr()),
            Some(&mode),
            None,
            CDS_FULLSCREEN,
            None,
        )
    };
    ensure!(
        result == DISP_CHANGE_SUCCESSFUL,
        "Windows rejected display resolution {}x{} ({})",
        size.0,
        size.1,
        result.0
    );
    ensure!(
        current(target) == Some(size),
        "Windows did not apply display resolution {}x{}",
        size.0,
        size.1
    );
    Ok(())
}
