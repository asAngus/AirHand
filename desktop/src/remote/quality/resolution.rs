//! A fixed stream cap is local to this connection. Only a second, explicit
//! choice from the host's advertised OS modes may change its desktop.
use super::*;
use gpui_kit::component::{Disableable, switch::Switch};

type Mode = (u32, u32);

#[derive(Default)]
pub(super) struct Modes {
    display: u8,
    generation: u32,
    current: Mode,
    sizes: Vec<Mode>,
    enabled: bool,
    sequence: u32,
    pending: Option<(u32, Mode)>,
}

impl Modes {
    fn clear(&mut self) {
        *self = Self {
            sequence: self.sequence,
            ..Self::default()
        };
    }

    fn available(&self, shown: &[DisplayInfo]) -> bool {
        self.generation != 0
            && !self.sizes.is_empty()
            && matches!(shown, [d] if d.index == self.display)
    }

    fn begin(&mut self, mode: Mode) -> Option<u32> {
        if !self.enabled
            || self.generation == 0
            || self.pending.is_some()
            || !self.sizes.contains(&mode)
        {
            return None;
        }
        self.sequence = self.sequence.wrapping_add(1).max(1);
        self.pending = Some((self.sequence, mode));
        Some(self.sequence)
    }

    fn finish(&mut self, request: u32) -> Option<Mode> {
        if self.pending?.0 != request {
            return None;
        }
        self.pending.take().map(|(_, size)| size)
    }
}

// GPUI window sizes and the visible work area are logical pixels. Keep the
// original aspect ratio on HiDPI screens and leave room for the title bar.
fn fit_window(
    [width, height]: [u32; 2],
    cap: u16,
    [work_w, work_h]: [f32; 2],
    scale: f32,
    caption: f32,
) -> Option<[f32; 2]> {
    if width == 0 || height == 0 || work_w <= 0. || work_h <= caption || scale <= 0. {
        return None;
    }
    let (w, h) = (width as f32, height as f32);
    let cap_scale = if cap == 0 {
        1.
    } else {
        (cap as f32 / w.min(h)).min(1.)
    };
    let minimum = (850. / w).max((540. - caption) / h);
    let factor = (cap_scale / scale)
        .max(minimum)
        .min(work_w / w)
        .min((work_h - caption) / h);
    Some([
        (w * factor).round().max(850.).min(work_w),
        (h * factor + caption).round().max(540.).min(work_h),
    ])
}

impl Remote {
    fn resize_for_stream(&self, image: [u32; 2], cap: u16, w: &mut Window, cx: &App) {
        if !self.visible || !w.is_window_active() || w.is_fullscreen() || w.is_maximized() {
            return;
        }
        let Some(display) = w.display(cx) else { return };
        let area = display.visible_bounds().size;
        if let Some([width, height]) = fit_window(
            image,
            cap,
            [area.width.as_f32(), area.height.as_f32()],
            w.scale_factor(),
            caption_height(w),
        ) {
            w.resize(size(px(width), px(height)));
        }
    }

    pub(super) fn fit_selected_stream(&self, resolution: Resolution, w: &mut Window, cx: &App) {
        if !resolution.auto
            && let Some(image) = window_target(self.launch.mode, &self.screens.shown)
        {
            self.resize_for_stream(image, resolution.cap, w, cx);
        }
    }

    pub(in crate::remote) fn clear_resolution_modes(&mut self) {
        self.fit_stream.modes.clear();
    }

    fn can_set_mode(&self) -> bool {
        self.in_control_mode()
            && self.access.desktop_control(self.launch.mode, self.platform)
            && !matches!(
                self.privacy,
                Some(PrivacyState::Starting | PrivacyState::On | PrivacyState::ScreenOnly)
            )
            && self.fit_stream.modes.available(&self.screens.shown)
    }

    fn mode_failure(&mut self) {
        self.notice = Some(
            tr(
                "远端分辨率切换失败，请重新选择。",
                "Could not change the remote resolution. Select a mode again.",
            )
            .into(),
        );
    }

    pub(in crate::remote) fn receive_modes(
        &mut self,
        event: SessionEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SessionEvent::DisplayModes {
            display,
            current,
            mut modes,
            generation,
            request,
            failed,
        } = event
        else {
            return;
        };
        if !self.in_control_mode()
            || !matches!(self.screens.shown.as_slice(), [d] if d.index == display)
        {
            return;
        }
        let state = &mut self.fit_stream.modes;
        let requested = if request == 0 {
            None
        } else if state.display == display
            && let Some(expected) = state.finish(request)
        {
            Some(expected)
        } else {
            return;
        };
        modes.retain(|&(w, h)| w > 0 && h > 0);
        if generation == 0 || modes.is_empty() || !modes.contains(&current) {
            let interrupted = requested.is_some() || state.pending.is_some();
            state.clear();
            if interrupted {
                self.mode_failure();
            }
            return;
        }
        // The control lane is bounded, but a remote peer should not be able
        // to create thousands of native buttons inside a single flyout.
        modes.truncate(128);
        state.display = display;
        state.generation = generation;
        state.current = current;
        state.sizes = modes;
        let Some(expected) = requested else { return };
        if failed || current != expected || !self.can_set_mode() {
            self.mode_failure();
            return;
        }

        // The stream and window follow a matching acknowledgement only.
        let (width, height) = current;
        let before = self.stream_settings();
        let edit = QualityEdit::Resolution(Resolution {
            auto: false,
            cap: width.min(height).min(2160) as u16,
        });
        self.settings = change(self.settings, edit);
        let device = &mut self.launch.device;
        edit.select(
            device.quality.get_or_insert_default(),
            &mut device.connection.auto_resolution,
        );
        self.sync_stream_settings(before, w);
        self.resize_for_stream([width, height], 0, w, cx);
    }

    fn request_mode(
        &mut self,
        sid: u32,
        generation: u32,
        mode: Mode,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sid() != Some(sid)
            || self.dock.panel != Some(Panel::Quality)
            || !self.can_set_mode()
            || self.fit_stream.modes.generation != generation
            || !w.is_window_active()
        {
            return;
        }
        let state = &mut self.fit_stream.modes;
        let Some(request) = state.begin(mode) else {
            return;
        };
        let display = state.display;
        self.send(Command::SetResolution {
            sid,
            display,
            width: mode.0,
            height: mode.1,
            generation,
            request,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(12))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.sid() == Some(sid) && this.fit_stream.modes.finish(request).is_some() {
                    this.mode_failure();
                    cx.notify();
                }
            });
        })
        .detach();
        w.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn resolution_controls(&self, sid: u32, stream: Div, cx: &Context<Self>) -> Div {
        if !self.in_control_mode() || self.screens.shown.len() != 1 {
            return stream;
        }
        let state = &self.fit_stream.modes;
        let available = self.can_set_mode();
        let enabled = available && state.enabled;
        let pending = state.pending.is_some();
        let generation = state.generation;
        let label = tr(
            "同时修改远端系统分辨率",
            "Also change remote display resolution",
        );
        let hint = if !available {
            tr("对方暂不支持", "Unavailable")
        } else if pending {
            tr("切换中…", "Applying…")
        } else if enabled {
            tr("断开后恢复", "Restored on exit")
        } else {
            ""
        };
        let toggle_row = setting_row()
            .child(
                Switch::new("remote-resolution")
                    .accessibility_label(label)
                    .checked(enabled)
                    .disabled(!available || pending)
                    .on_change(cx.listener(move |this, on: &bool, w, cx| {
                        if this.sid() == Some(sid)
                            && this.dock.panel == Some(Panel::Quality)
                            && this.can_set_mode()
                            && this.fit_stream.modes.pending.is_none()
                        {
                            this.fit_stream.modes.enabled = *on;
                            w.focus(&this.focus, cx);
                            cx.notify();
                        }
                    })),
            )
            .child(label)
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(shade(MUTED))
                    .child(hint),
            );
        let panel = column().w_full().flex_none().gap_1();
        if !enabled {
            return panel.child(stream).child(toggle_row);
        }
        let mut grid = tools::grid(3);
        for (i, &mode) in state.sizes.iter().enumerate() {
            grid = grid.child(
                toggle(
                    cx,
                    ("remote-mode", i),
                    format!("{} × {}", mode.0, mode.1),
                    mode == state.current,
                )
                .w_full()
                .disabled(pending)
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.request_mode(sid, generation, mode, w, cx);
                })),
            );
        }
        panel.child(toggle_row).child(grid)
    }
}

#[cfg(test)]
mod tests {
    use super::{DisplayInfo, Modes, fit_window};

    #[test]
    fn stream_cap_and_retina_scale_are_each_applied_once() {
        let screen = [2304., 1500.];
        assert_eq!(
            fit_window([3840, 2160], 720, screen, 1., 32.),
            Some([1280., 752.])
        );
        assert_eq!(
            fit_window([3840, 2160], 0, screen, 2., 32.),
            Some([1920., 1112.])
        );
        assert_eq!(
            fit_window([1920, 1080], 2160, screen, 1., 32.),
            Some([1920., 1112.])
        );
    }

    #[test]
    fn resize_respects_caption_minimum_size_and_work_area() {
        assert_eq!(
            fit_window([3840, 2160], 0, [1920., 932.], 1., 32.),
            Some([1600., 932.])
        );
        assert_eq!(
            fit_window([1080, 1920], 0, [1920., 932.], 1., 32.),
            Some([850., 932.])
        );
        assert_eq!(fit_window([0, 1080], 0, [1920., 932.], 1., 32.), None);
        assert_eq!(fit_window([1920, 1080], 0, [1920., 32.], 1., 32.), None);
    }

    #[test]
    fn host_capability_must_match_one_confirmed_display() {
        let screen = |index| DisplayInfo {
            index,
            name: format!("Screen {index}"),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: index == 0,
        };
        let mut offer = Modes {
            display: 1,
            sizes: vec![(1920, 1080)],
            ..Default::default()
        };
        assert!(!offer.available(&[screen(1)]));
        offer.generation = 3;
        assert!(!offer.available(&[]));
        assert!(!offer.available(&[screen(0)]));
        assert!(!offer.available(&[screen(0), screen(1)]));
        assert!(offer.available(&[screen(1)]));
        offer.clear();
        assert!(!offer.available(&[screen(1)]));
    }

    #[test]
    fn only_an_explicit_offered_mode_can_start_one_request_at_a_time() {
        let original = (1920, 1080);
        let smaller = (1280, 720);
        let mut modes = Modes {
            generation: 9,
            current: original,
            sizes: vec![original, smaller],
            ..Default::default()
        };
        assert_eq!(modes.begin(smaller), None);
        modes.enabled = true;
        assert_eq!(modes.begin((640, 480)), None);
        let first = modes.begin(smaller).unwrap();
        assert_eq!(modes.current, original);
        assert_eq!(modes.begin(original), None);
        assert_eq!(modes.finish(first + 1), None);
        assert_eq!(modes.finish(first), Some(smaller));
        assert_eq!(modes.finish(first), None);
        let second = modes.begin(original).unwrap();
        modes.clear();
        assert!(!modes.enabled);
        assert!(modes.sizes.is_empty());
        assert_eq!(modes.finish(second), None);
    }
}
