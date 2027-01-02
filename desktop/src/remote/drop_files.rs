//! File drops are bound to the device, authenticated session, and display hit
//! when the pointer was released. They never start a pairing or retry loop.
use super::*;
use airhand_clipboard::clipboard::{LocalPaste, PasteKind};
use airhand_link::controller::{ClipboardMode, SessionUi, UiClosed};
use airhand_link::files::{LocalFs, RemoteOffer};
use airhand_profile::Device;
use std::path::PathBuf;
use tokio::sync::watch;
use tools::SessionCopy;

enum Selection {
    Paths(Vec<PathBuf>),
    Clipboard(LocalPaste),
    Forward(RemoteOffer),
}

async fn provider(selection: Selection) -> Option<Arc<LocalFs>> {
    tokio::task::spawn_blocking(move || {
        let paths = match selection {
            Selection::Paths(paths) => paths,
            Selection::Clipboard(copy) => copy.paths()?,
            // Never read a remote filename or a staged copy as a local path.
            Selection::Forward(_) => return None,
        };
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

const FOCUS_SETTLE: Duration = Duration::from_millis(80);

fn click_at(position: InputEvent) -> Vec<InputEvent> {
    use airhand_proto::session::MouseButton;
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
    ]
}

fn paste_keys(mac: bool) -> Vec<InputEvent> {
    input::mapping::chord(&[if mac { "MetaLeft" } else { "ControlLeft" }, "KeyV"])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipboardKey {
    CopyOrCut,
    Paste,
}

fn clipboard_key(
    key: &Keystroke,
    mac: bool,
    options: input::KeyOptions<'_>,
) -> Option<ClipboardKey> {
    let source = input::mapping::Chord::capture(key)?;
    let binding = options
        .bindings
        .iter()
        .find(|b| b.enabled && b.source == Some(source));
    let (chord, cmd) = match binding {
        Some(b) => (b.target, mac),
        None => (source, mac != options.swap),
    };
    match chord.clipboard_key(cmd)? {
        "KeyC" | "KeyX" => Some(ClipboardKey::CopyOrCut),
        "KeyV" => Some(ClipboardKey::Paste),
        _ => None,
    }
}

// Text input is independent of the remote pasteboard. Never synthesize an
// Enter or Tab for a multiline paste into a terminal, editor or form.
fn direct_text(text: &str) -> bool {
    !text.is_empty() && text.len() <= 32 * 1024 && !text.chars().any(char::is_control)
}

impl Remote {
    #[cfg(any(windows, test))]
    pub(super) fn captured_clipboard(
        &mut self,
        mut events: Vec<InputEvent>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<InputEvent> {
        let mac = self.platform == Some(Platform::Mac);
        let allowed = self.launch.session.clipboard_sync
            && self.access.control_ready(self.launch.mode)
            && !self.settings.video_paused
            && !self.locked()
            && self.syncing();
        let clipboard = self.connection.as_ref().map(|c| &c.clipboard);
        let mut pending = None;
        self.keyboard
            .captured_paste
            .filter(&mut events, mac, |key| {
                // As on the GPUI path, a fresh key changes the paste target.
                self.file_drop = None;
                pending = None;
                match key {
                    Some("KeyC" | "KeyX") => {
                        SessionCopy::cancel(cx);
                        if let Some(c) = clipboard {
                            c.remote_copy();
                        }
                    }
                    Some("KeyV") if allowed => {
                        pending = clipboard
                            .and_then(|c| c.local_paste())
                            .filter(|copy| copy.kind == PasteKind::Files);
                    }
                    _ => {}
                }
                pending.is_some()
            });
        if let Some(copy) = pending {
            // Keep the native grab. Its matching V-up and any repeats must
            // still be consumed, while Ctrl/Command retain their real edges.
            self.paste_selection(Selection::Clipboard(copy), None, w, cx);
        }
        events
    }

    pub(super) fn clipboard_shortcut(
        &mut self,
        key: &Keystroke,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.access.control_ready(self.launch.mode)
            || self.settings.video_paused
            || self.locked()
        {
            return false;
        }
        let mac = self.platform == Some(Platform::Mac);
        let Some(action) = clipboard_key(key, mac, self.key_options(w, &self.keymaps)) else {
            return false;
        };
        if action == ClipboardKey::CopyOrCut {
            SessionCopy::cancel(cx);
            #[cfg(target_os = "macos")]
            if let Some(connection) = &self.connection {
                connection.clipboard.remote_copy();
            }
            return false;
        }
        if !self.launch.session.clipboard_sync {
            return false;
        }
        self.check_clipboard(w);
        let Some(connection) = self.connection.as_ref() else {
            return false;
        };
        if let Some(copy) = SessionCopy::for_paste(self, cx) {
            self.release();
            self.paste_selection(Selection::Forward(copy), None, w, cx);
            return true;
        }
        let Some(copy) = connection.clipboard.local_paste() else {
            return false;
        };
        self.release();
        match copy.kind {
            PasteKind::Files => self.paste_selection(Selection::Clipboard(copy), None, w, cx),
            PasteKind::Text => self.paste_text(copy, mac, w, cx),
        }
        true
    }

    fn paste_text(&mut self, copy: LocalPaste, mac: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(sid) = self.sid() else { return };
        self.file_drop = Some(cx.spawn_in(w, async move |this, cx| {
            let mut read = OwnedTask(tokio::spawn({
                let copy = copy.clone();
                async move { copy.text().await }
            }));
            let text = (&mut read.0).await.ok().flatten();
            let valid = |view: &Remote, w: &Window| {
                view.sid() == Some(sid)
                    && view.tab_active
                    && controls::focused(&view.focus, w)
                    && !view.locked()
                    && view.keyboard_ready()
                    && !view.settings.video_paused
                    && view.access.control_ready(view.launch.mode)
                    && view.launch.session.clipboard_sync
                    && view.syncing()
                    && copy.current()
            };
            let native = this.update_in(cx, |view, w, cx| {
                if !valid(view, w) {
                    return false;
                }
                let Some(text) = text else {
                    view.notice = Some(
                        tr(
                            "读取剪贴板失败，请重新复制后再粘贴。",
                            "Could not read the clipboard. Copy again to retry.",
                        )
                        .into(),
                    );
                    cx.notify();
                    return false;
                };
                if direct_text(&text) {
                    view.input(vec![InputEvent::Text { text }]);
                    false
                } else {
                    view.send(Command::Clipboard { sid, text });
                    true
                }
            });
            if matches!(native, Ok(true)) {
                // Legacy hosts do not acknowledge text clipboard writes. Give
                // the bulk lane time to deliver before forwarding native Paste.
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
                let _ = this.update_in(cx, |view, w, _| {
                    if valid(view, w) {
                        view.input(paste_keys(mac));
                    }
                });
            }
        }));
    }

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
            || !self.launch.session.clipboard_sync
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
        w.activate_window();
        w.focus(&self.focus, cx);
        self.paste_selection(
            Selection::Paths(paths.paths().to_vec()),
            Some(position),
            w,
            cx,
        );
    }

    fn paste_selection(
        &mut self,
        selection: Selection,
        position: Option<InputEvent>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sid) = self.sid() else { return };
        let controller = self.controller.clone();
        let bindings = self.screens.bindings.clone();
        let tiles = self.tiles;
        let (copy, expected) = match &selection {
            Selection::Clipboard(copy) => (Some(copy.clone()), None),
            Selection::Forward(copy) => (None, Some(copy.clone())),
            Selection::Paths(_) => (None, None),
        };
        let forwarding = expected.is_some();
        let valid = move |view: &Remote, w: &Window, cx: &Context<Remote>| {
            view.sid() == Some(sid)
                && view.tab_active
                && controls::focused(&view.focus, w)
                && view.screens.bindings == bindings
                && view.tiles == tiles
                && !view.locked()
                && view.keyboard_ready()
                && !view.settings.video_paused
                && view.access.control_ready(view.launch.mode)
                && view.launch.session.clipboard_sync
                && view.syncing()
                && copy.as_ref().is_none_or(LocalPaste::current)
                && expected
                    .as_ref()
                    .is_none_or(|offer| SessionCopy::for_paste(view, cx).as_ref() == Some(offer))
        };
        let cancel = move |view: &mut Remote, cx: &mut Context<Self>| {
            if view.sid() == Some(sid) {
                let message = if forwarding {
                    tr(
                        "跨设备粘贴失败，请保持两台设备连接并确认目标端支持文件拖放。",
                        "Keep both devices connected and check that the destination supports file drops.",
                    )
                } else {
                    tr(
                        "文件未粘贴。请检查剪贴板同步、目标窗口和文件大小。",
                        "Files were not pasted. Check clipboard sync, focus and file size.",
                    )
                };
                view.notice = Some(message.into());
                cx.notify();
            }
        };
        self.file_drop = Some(cx.spawn_in(w, async move |this, cx| {
            // macOS makes the drop destination key asynchronously, after GPUI
            // delivers on_drop. Wait for activation *before* taking the lease.
            for attempt in 0..=30 {
                let proceed = this.update_in(cx, |view, w, cx| {
                    if position.is_some()
                        && !w.is_window_active()
                        && attempt < 30
                        && view.sid() == Some(sid)
                    {
                        return None;
                    }
                    view.check_clipboard(w);
                    let ok = valid(view, w, cx);
                    if !ok {
                        cancel(view, cx);
                    }
                    Some(ok)
                });
                match proceed {
                    Ok(Some(true)) => break,
                    Ok(None) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(20))
                            .await
                    }
                    _ => return,
                }
            }
            let wait = Duration::from_secs(90);
            let mut task = if let Selection::Forward(offer) = selection {
                OwnedTask(tokio::spawn(async move {
                    controller
                        .service
                        .forward_clipboard_files_ready(sid, offer, wait)
                        .await
                        .unwrap_or(false)
                }))
            } else {
                let mut prepare = OwnedTask(tokio::spawn(provider(selection)));
                let files = (&mut prepare.0).await.ok().flatten();
                let Some(files) = files.filter(|_| {
                    this.update_in(cx, |view, w, cx| valid(view, w, cx))
                        .unwrap_or(false)
                }) else {
                    let _ = this.update_in(cx, |view, _, cx| cancel(view, cx));
                    return;
                };
                OwnedTask(tokio::spawn(async move {
                    controller
                        .service
                        .offer_files_ready(sid, files, wait)
                        .await
                        .unwrap_or(false)
                }))
            };
            let ready = (&mut task.0).await.unwrap_or(false);
            if let Some(position) = position {
                let clicked = this.update_in(cx, |view, w, cx| {
                    if !ready || !valid(view, w, cx) {
                        cancel(view, cx);
                        return false;
                    }
                    view.release();
                    view.input(click_at(position));
                    true
                });
                if !matches!(clicked, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(FOCUS_SETTLE).await;
            }
            let _ = this.update_in(cx, |view, w, cx| {
                if ready && valid(view, w, cx) {
                    if forwarding {
                        SessionCopy::sent(cx);
                        // Repeat Paste now targets the destination's clipboard,
                        // even if the source was detached before local staging.
                        if let Some(c) = &view.connection {
                            c.clipboard.remote_copy();
                        }
                    }
                    let mac = view.platform == Some(Platform::Mac);
                    #[cfg(any(windows, test))]
                    if cfg!(windows) && view.keyboard.locked() {
                        if let Some(keys) = view.keyboard.captured_paste.paste_keys(mac) {
                            view.input(keys);
                        } else {
                            cancel(view, cx);
                        }
                        return;
                    }
                    view.input(paste_keys(mac));
                } else {
                    cancel(view, cx);
                }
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
    let Some(files) = provider(Selection::Paths(paths)).await else {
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
    use super::{
        Arc, ClipboardKey, Duration, FOCUS_SETTLE, InputEvent, Keystroke, LocalFs, PathBuf,
        Selection, click_at, clipboard_key, direct_text, input, paste_keys,
    };
    async fn provider(paths: Vec<PathBuf>) -> Option<Arc<LocalFs>> {
        super::provider(Selection::Paths(paths)).await
    }

    fn paste_shortcut(key: &Keystroke, mac: bool, options: input::KeyOptions<'_>) -> bool {
        clipboard_key(key, mac, options) == Some(ClipboardKey::Paste)
    }

    #[test]
    fn explicit_paste_never_types_return_or_tab() {
        assert!(direct_text("中文 test 😄"));
        for text in ["", "a\nb", "a\rb", "a\tb", &"a".repeat(32769)] {
            assert!(!direct_text(text));
        }
    }

    #[test]
    fn remote_copy_and_cut_supersede_a_local_paste_without_swallowing_other_chords() {
        for name in ["cmd-c", "cmd-x"] {
            assert_eq!(
                clipboard_key(&Keystroke::parse(name).unwrap(), true, Default::default()),
                Some(ClipboardKey::CopyOrCut)
            );
        }
        for name in ["cmd-shift-c", "ctrl-c", "cmd-s", "cmd-alt-v"] {
            assert_eq!(
                clipboard_key(&Keystroke::parse(name).unwrap(), true, Default::default()),
                None
            );
        }
    }

    #[test]
    fn file_paste_respects_host_modifier_swap_and_custom_bindings() {
        let key = |key| Keystroke::parse(key).unwrap();
        let normal = input::KeyOptions::default();
        let swap = input::KeyOptions {
            swap: true,
            ..normal
        };
        assert!(paste_shortcut(&key("cmd-v"), true, normal));
        assert!(paste_shortcut(&key("ctrl-v"), false, normal));
        assert!(paste_shortcut(&key("cmd-v"), false, swap));
        assert!(paste_shortcut(&key("ctrl-v"), true, swap));
        for other in ["v", "cmd-c", "cmd-shift-v", "ctrl-v", "tab"] {
            assert!(!paste_shortcut(&key(other), true, normal));
        }
        let rule = input::mapping::Binding {
            name: "test".into(),
            source: input::mapping::Chord::parse("Cmd+V"),
            target: input::mapping::Chord::parse("Tab").unwrap(),
            enabled: true,
            pinned: false,
        };
        assert!(!paste_shortcut(
            &key("cmd-v"),
            true,
            input::KeyOptions {
                bindings: &[rule],
                ..normal
            }
        ));
    }

    #[test]
    fn paste_targets_the_dropped_stream_then_releases_every_key() {
        for (mac, expected) in [(true, "MetaLeft"), (false, "ControlLeft")] {
            let pos = InputEvent::MouseMove {
                x: 0.25,
                y: 0.5,
                stream: 2,
            };
            let click = click_at(pos.clone());
            assert_eq!(click[0], pos);
            assert_eq!(click.len(), 3);
            assert!(matches!(
                click[2],
                InputEvent::MouseButton { down: false, .. }
            ));
            assert_eq!(FOCUS_SETTLE, Duration::from_millis(80));
            let actions = paste_keys(mac);
            assert_eq!(actions.len(), 4);
            assert!(
                matches!(&actions[1], InputEvent::Key { code, down: true, .. } if code == "KeyV")
            );
            assert!(
                matches!(&actions[2], InputEvent::Key { code, down: false, .. } if code == "KeyV")
            );
            assert!(
                matches!(&actions[0], InputEvent::Key { code, down: true, .. } if code == expected)
            );
            assert!(
                matches!(&actions[3], InputEvent::Key { code, down: false, .. } if code == expected)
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
