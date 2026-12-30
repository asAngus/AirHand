//! One opt-out automatic still per foreground desktop. Always recheck the
//! session, frame source, consent and saved host identity after async work.
use super::*;
use crate::workspace::previews::{key, thumbnail};

fn allowed(
    mode: ConnectionMode,
    privacy: Option<PrivacyState>,
    requested: bool,
    platform: Option<Platform>,
    windows_user_desktop: bool,
) -> bool {
    // Require a live Hello. Only peers reporting the ordinary user desktop
    // can enable Windows snapshots, including manual snapshots.
    match platform {
        Some(Platform::Mac | Platform::Linux | Platform::Android | Platform::Ios) => {}
        Some(Platform::Windows) if windows_user_desktop => {}
        _ => return false,
    }
    matches!(mode, ConnectionMode::Control | ConnectionMode::Watch)
        && !requested
        && matches!(
            privacy,
            None | Some(
                PrivacyState::Off
                    | PrivacyState::Failed
                    | PrivacyState::Unavailable
                    | PrivacyState::NotAllowed
            )
        )
}

impl Remote {
    pub(super) fn may_capture_preview(&self) -> bool {
        if self.connection.as_ref().is_some_and(|c| c.info.temporary) {
            return false;
        }
        allowed(
            self.launch.mode,
            self.privacy,
            self.launch.device.auto_privacy,
            self.platform,
            self.windows_user_desktop,
        )
    }

    fn preview_ready(
        &self,
        sid: u32,
        automatic: bool,
        revision: u64,
        window: &Window,
        cx: &App,
    ) -> bool {
        let state = self.workspace.read(cx);
        let d = &self.launch.device;
        self.sid() == Some(sid)
            && matches!(self.phase, Phase::Live)
            && self.visible
            && window.is_window_active()
            && self.may_capture_preview()
            && state.previews.revision == revision
            && state
                .previews
                .options
                .is_some_and(|opts| !automatic || opts.auto_snapshot)
            && state
                .profile
                .devices
                .iter()
                .any(|saved| d.same_target(saved) && saved.host_key == d.host_key)
    }

    pub(super) fn capture_preview(
        &mut self,
        sid: u32,
        automatic: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = key(&self.launch.device) else {
            return;
        };
        if !self.tab_active
            || self.sid() != Some(sid)
            || (automatic && self.captured)
            || !matches!(
                self.launch.mode,
                ConnectionMode::Control | ConnectionMode::Watch
            )
        {
            return;
        }
        let revision = self.workspace.read(cx).previews.revision;
        let attempts = if automatic { 5 } else { 1 };
        self.preview_job = Some(cx.spawn_in(window, async move |this, cx| {
            for _ in 0..attempts {
                if automatic {
                    cx.background_executor()
                        .timer(Duration::from_millis(1800))
                        .await;
                }
                let request = this.update_in(cx, |view, w, cx| {
                    if !view.preview_ready(sid, automatic, revision, w, cx) {
                        return None;
                    }
                    let surface = view.surfaces[0].as_ref()?;
                    surface.picture.as_ref()?;
                    let request = surface.request_preview();
                    // A static desktop may not send any more frames.
                    view.send(Command::Keyframe { sid, stream: 0 });
                    Some(request)
                });
                let Ok(Some((source, rx))) = request else {
                    continue;
                };
                let Ok(Ok(frame)) = tokio::time::timeout(Duration::from_secs(3), rx).await else {
                    continue;
                };
                let converted = cx.background_executor().spawn(async move { thumbnail(frame) });
                let Ok((data, image)) = converted.await else {
                    continue;
                };
                let _ = this.update_in(cx, |view, w, cx| {
                    if !view.preview_ready(sid, automatic, revision, w, cx)
                        || !view.surfaces[0].as_ref().is_some_and(|s| s.owns(&source))
                        || key(&view.launch.device).as_ref() != Some(&name)
                    {
                        return;
                    }
                    view.workspace.update(cx, |state, cx| {
                        state.previews.save(name, data, image, cx)
                    });
                    view.captured = true;
                    if !automatic {
                        view.notice = Some(tr("已更新设备快照", "Device snapshot updated").into());
                        cx.notify();
                    }
                });
                return;
            }
            if !automatic {
                let _ = this.update(cx, |view, cx| {
                    if view.sid() == Some(sid) {
                        view.notice = Some(tr(
                            "快照未保存，请确认设备已保存且画面可见。",
                            "Snapshot unavailable. Check that the device is saved and video is visible.",
                        ).into());
                        cx.notify();
                    }
                });
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{ConnectionMode, Platform, PrivacyState, allowed};
    #[test]
    fn only_saved_desktops_can_request_a_still_without_privacy() {
        use ConnectionMode::*;
        let mac = Some(Platform::Mac);
        assert!(allowed(Control, None, false, mac, true));
        assert!(allowed(Watch, None, false, mac, true));
        for mode in [Extend, Application, Terminal] {
            assert!(!allowed(mode, None, false, mac, false));
        }
        for user_desktop in [true, false] {
            assert!(!allowed(
                Control,
                Some(PrivacyState::Off),
                true,
                mac,
                user_desktop
            ));
            assert!(!allowed(
                Control,
                Some(PrivacyState::On),
                false,
                mac,
                user_desktop
            ));
            assert!(!allowed(
                Control,
                Some(PrivacyState::ScreenOnly),
                false,
                mac,
                user_desktop
            ));
        }
        assert!(!allowed(Control, None, false, None, true));
        let win = Some(Platform::Windows);
        for mode in [Watch, Control] {
            assert!(!allowed(mode, None, false, win, false));
            assert!(allowed(mode, None, false, win, true));
            assert!(!allowed(mode, Some(PrivacyState::On), false, win, true));
        }
    }
}
