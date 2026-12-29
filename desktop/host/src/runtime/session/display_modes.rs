//! Only advertise the OS modes of a single, controllable physical desktop.
//! The generation ties each request to an offer, even when display indices are reused.
use super::super::resolution::ResolutionSession;
use super::{Desktop, DisplayInfo, HostMsg, Result, virtual_display};

type Size = (u32, u32);

#[derive(Default)]
pub(super) struct DisplayModes {
    pub(super) lease: Option<ResolutionSession>,
    pub(super) target: Option<DisplayInfo>,
    pub(super) generation: u32,
    pub(super) modes: Vec<Size>,
    current: Size,
}

impl DisplayModes {
    pub(super) fn accepts(
        &self,
        target: Option<&DisplayInfo>,
        display: u8,
        size: Size,
        generation: u32,
    ) -> bool {
        generation != 0
            && generation == self.generation
            && target.is_some_and(|d| d.index == display && Some(d) == self.target.as_ref())
            && self.modes.contains(&size)
    }

    fn message(&self, display: u8, request: u32, failed: bool) -> HostMsg {
        let available =
            !self.modes.is_empty() && self.target.as_ref().is_some_and(|d| d.index == display);
        HostMsg::DisplayModes {
            display,
            request,
            failed,
            current: if available { self.current } else { (0, 0) },
            modes: if available {
                self.modes.clone()
            } else {
                vec![]
            },
            generation: if available { self.generation } else { 0 },
        }
    }

    async fn probe(&mut self, target: Option<DisplayInfo>) -> Result<()> {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.target = target.clone();
        self.modes.clear();
        if let Some(display) = target {
            let mut lease = self.lease.take().unwrap_or_default();
            let (lease, result) = tokio::task::spawn_blocking(move || {
                let screen = virtual_display::virtual_screen();
                let modes = if [screen.fill_in, screen.extension]
                    .iter()
                    .flatten()
                    .any(|name| name == &display.name)
                {
                    None
                } else {
                    lease.modes(&display)
                };
                (lease, modes)
            })
            .await?;
            self.lease = Some(lease);
            if let Some((current, modes)) = result {
                self.current = current;
                self.modes = modes;
            }
        }
        Ok(())
    }
}

impl Desktop {
    fn resolution_target(&self) -> Option<&DisplayInfo> {
        if self.view.len() != 1 || self.missing.1 || !self.ordinary_desktop() {
            return None;
        }
        self.displays.get(self.view.first()?.display as usize)
    }

    pub(super) async fn sync_display_modes(&mut self) -> Result<()> {
        let target = self.resolution_target();
        if target == self.display_modes.target.as_ref() {
            return Ok(());
        }
        let previous = self.display_modes.target.as_ref().map(|d| d.index);
        let offered = !self.display_modes.modes.is_empty();
        let target = target.cloned();
        self.display_modes.probe(target).await?;
        if let Some(current) = self
            .display_modes
            .target
            .as_ref()
            .filter(|_| !self.display_modes.modes.is_empty())
        {
            self.out
                .send(&self.display_modes.message(current.index, 0, false))?;
        } else if offered && let Some(display) = previous {
            self.out
                .send(&self.display_modes.message(display, 0, false))?;
        }
        Ok(())
    }

    pub(super) async fn set_resolution(
        &mut self,
        display: u8,
        size: Size,
        generation: u32,
        request: u32,
    ) -> Result<()> {
        if request == 0 {
            return Ok(());
        }
        let target = self.resolution_target();
        if !self
            .display_modes
            .accepts(target, display, size, generation)
        {
            self.sync_display_modes().await?;
            self.out
                .send(&self.display_modes.message(display, request, true))?;
            return Ok(());
        }
        let Some(target) = target.cloned() else {
            return Ok(());
        };
        let mut lease = self.display_modes.lease.take().unwrap_or_default();
        let (lease, applied) = tokio::task::spawn_blocking(move || {
            let applied = lease.apply(&target, size.0, size.1);
            (lease, applied)
        })
        .await?;
        self.display_modes.lease = Some(lease);
        // Rebuild capture and input mappings from the OS, then acknowledge the actual mode.
        self.refresh_displays().await?;
        self.display_modes
            .probe(self.resolution_target().cloned())
            .await?;
        let failed = applied.is_err()
            || self
                .display_modes
                .target
                .as_ref()
                .is_none_or(|d| d.index != display)
            || self.display_modes.modes.is_empty()
            || self.display_modes.current != size;
        self.out
            .send(&self.display_modes.message(display, request, failed))?;
        if let Some(current) = self
            .display_modes
            .target
            .as_ref()
            .filter(|d| d.index != display && !self.display_modes.modes.is_empty())
        {
            self.out
                .send(&self.display_modes.message(current.index, 0, false))?;
        }
        Ok(())
    }
}
