//! File drops are bound to the device, authenticated session, and display hit
//! when the pointer was released. They never start a pairing or retry loop.
use super::*;
use airhand_link::controller::{ClipboardMode, SessionUi, UiClosed};
use airhand_link::files::LocalFs;
use airhand_profile::Device;
use std::path::PathBuf;
use tokio::sync::watch;

async fn provider(paths: Vec<PathBuf>) -> Option<Arc<LocalFs>> {
    tokio::task::spawn_blocking(move || {
        if paths.is_empty()
            || paths.len() > airhand_proto::files::MAX_OFFER
            || !paths.iter().all(|path| {
                path.is_absolute()
                    && path
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file() || m.is_dir())
            })
        {
            return None;
        }
        let files = LocalFs::new(&paths);
        (files.paths().count() == paths.len()).then(|| Arc::new(files))
    })
    .await
    .ok()
    .flatten()
}

fn paste_at(position: InputEvent, mac: bool) -> Vec<InputEvent> {
    use airhand_proto::session::MouseButton;
    let modifier = if mac { "MetaLeft" } else { "ControlLeft" };
    let key = |code: &str, down| InputEvent::Key {
        code: code.into(),
        down,
        caps_lock: None,
    };
    vec![
        position,
        InputEvent::MouseButton {
            button: MouseButton::Left,
            down: true,
        },
        InputEvent::MouseButton {
            button: MouseButton::Left,
            down: false,
        },
        key(modifier, true),
        key("KeyV", true),
        key("KeyV", false),
        key(modifier, false),
    ]
}

impl Remote {
    pub(super) fn drop_on_video(
        &mut self,
        paths: &ExternalPaths,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let point = w.mouse_position();
        let Some(position) = hit_test(&self.tiles, point) else {
            return;
        };
        if self.dock.blocks(point)
            || self.locked()
            || !self.interactive()
            || !self.access.control_ready(self.launch.mode)
            || !self.clipboard_wanted
        {
            self.notice = Some(
                tr(
                    "请在可控制的桌面开启剪贴板同步后再拖放。",
                    "Enable clipboard sync in a controllable desktop first.",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let Some(sid) = self.sid() else { return };
        w.activate_window();
        w.focus(&self.focus, cx);
        self.check_clipboard(w);
        let Some(c) = &self.connection else { return };
        if !c.clipboard.is_enabled() {
            self.notice = Some(
                tr(
                    "请先激活此窗口并开启剪贴板同步。",
                    "Activate this window and enable clipboard sync first.",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let files = paths.paths().to_vec();
        let controller = self.controller.clone();
        let bindings = self.screens.bindings.clone();
        let tiles = self.tiles;
        let mut task = OwnedTask(tokio::spawn(async move {
            let Some(provider) = provider(files).await else {
                return false;
            };
            controller
                .service
                .offer_files_ready(sid, provider, Duration::from_secs(90))
                .await
                .unwrap_or(false)
        }));
        self.file_drop = Some(cx.spawn_in(w, async move |this, cx| {
            let ready = (&mut task.0).await.unwrap_or(false);
            let _ = this.update_in(cx, |view, w, cx| {
                if view.sid() != Some(sid) { return; }
                if ready && w.is_window_active() && controls::focused(&view.focus, w)
                    && view.screens.bindings == bindings && view.tiles == tiles
                    && view.interactive() && view.access.control_ready(view.launch.mode)
                    && view.clipboard_wanted && view.connection.as_ref().is_some_and(|c| c.clipboard.is_enabled()) {
                    view.release();
                    view.input(paste_at(position, view.platform == Some(Platform::Mac)));
                } else {
                    view.notice = Some(tr("未自动粘贴。请确认对方版本支持拖放、剪贴板可用且窗口仍在前台。", "Paste cancelled. Check host drop support, clipboard access and window focus.").into());
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn drop_session(
        &self,
        device: &Device,
        controller: &Arc<Controller>,
    ) -> Option<u32> {
        if self.reusable(device, ConnectionMode::Control)
            && Arc::ptr_eq(&self.controller, controller)
            && self.clipboard_wanted
            && self.access.control_ready(self.launch.mode)
            && self.interactive()
        {
            self.sid()
        } else {
            None
        }
    }
}

// An Events adapter neither reads nor writes the local system clipboard.
struct TransferUi(watch::Sender<Option<bool>>);
impl SessionUi for TransferUi {
    fn packet(&self, _: Vec<u8>) -> Result<(), UiClosed> {
        Ok(())
    }
    fn event(&self, event: SessionEvent) -> Result<(), UiClosed> {
        match event {
            SessionEvent::Hello { .. } => {
                self.0.send_if_modified(|v| {
                    if v.is_none() {
                        *v = Some(true);
                        true
                    } else {
                        false
                    }
                });
            }
            SessionEvent::ViewOnly { on: true, .. }
            | SessionEvent::ViewOnly { locked: true, .. }
            | SessionEvent::Closed { .. } => {
                self.0.send_replace(Some(false));
            }
            _ => {}
        }
        Ok(())
    }
}

pub(crate) async fn send_to_device(
    controller: Arc<Controller>,
    launch: SessionLaunch,
    live: Option<u32>,
    paths: Vec<PathBuf>,
) -> bool {
    let Some(files) = provider(paths).await else {
        return false;
    };
    if let Some(sid) = live {
        return controller
            .service
            .save_to_downloads(sid, files)
            .await
            .unwrap_or(false);
    }
    let d = &launch.device;
    if !controller.ready()
        || !d.valid_target()
        || d.host_key.is_none()
        || (!d.is_lan() && d.resume.is_none())
    {
        return false;
    }
    let mut options = launch.options(None);
    options.automatic = true;
    options.settings.video_paused = true;
    options.audio = false;
    options.privacy = false;
    let (tx, mut status) = watch::channel(None);
    let session = controller.service.connect(
        &d.code,
        options,
        Arc::new(TransferUi(tx)),
        ClipboardMode::Events,
    );
    let Ok(Ok(info)) = tokio::time::timeout(Duration::from_secs(30), session).await else {
        return false;
    };
    struct Disconnect(Arc<Controller>, u32);
    impl Drop for Disconnect {
        fn drop(&mut self) {
            let _ = self.0.service.command(Command::Disconnect { sid: self.1 });
        }
    }
    let _disconnect = Disconnect(controller.clone(), info.sid);
    if launch::check_session(d, &info).is_err()
        || !matches!(
            tokio::time::timeout(Duration::from_secs(10), status.wait_for(Option::is_some)).await,
            Ok(Ok(v)) if *v == Some(true)
        )
    {
        return false;
    }
    controller
        .service
        .save_to_downloads(info.sid, files)
        .await
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::{InputEvent, paste_at, provider};
    #[test]
    fn paste_targets_the_dropped_stream_then_releases_every_key() {
        for (mac, expected) in [(true, "MetaLeft"), (false, "ControlLeft")] {
            let pos = InputEvent::MouseMove {
                x: 0.25,
                y: 0.5,
                stream: 2,
            };
            let actions = paste_at(pos.clone(), mac);
            assert_eq!(actions[0], pos);
            assert!(
                matches!(&actions[3], InputEvent::Key { code, down: true, .. } if code == expected)
            );
            assert!(
                matches!(&actions[6], InputEvent::Key { code, down: false, .. } if code == expected)
            );
        }
    }

    #[tokio::test]
    async fn incomplete_ambiguous_and_linked_drops_are_not_silently_truncated() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("note");
        std::fs::write(&file, b"test").unwrap();
        assert!(provider(vec![file.clone()]).await.is_some());
        assert!(provider(vec![file.clone(), file.clone()]).await.is_none());
        assert!(
            provider(vec![file.clone(), dir.path().join("missing")])
                .await
                .is_none()
        );
        #[cfg(unix)]
        {
            let alias = dir.path().join("alias");
            std::os::unix::fs::symlink(file, &alias).unwrap();
            assert!(provider(vec![alias]).await.is_none());
        }
    }
}
