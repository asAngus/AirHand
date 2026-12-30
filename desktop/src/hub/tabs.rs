//! The main window owns every session. Only its selected child is rendered.
//! Home keeps the existing Hub form, device selection and settings intact.
use super::*;
use crate::remote::TabEvent;
use gpui_kit::component::TitleBar;
use gpui_kit::component::tooltip::Tooltip;

const HOME_ICON: &str = "house";

#[derive(Default)]
pub(super) struct Tabs {
    views: Vec<Entity<Remote>>,
    active: Option<EntityId>,
    scroll: ScrollHandle,
    confirming: bool,
}

impl Tabs {
    pub(super) fn home(&self) -> bool {
        self.active.is_none()
    }
    pub(super) fn is_empty(&self) -> bool {
        self.views.is_empty()
    }
    pub(super) fn selected(&self) -> Option<Entity<Remote>> {
        let id = self.active?;
        self.views.iter().find(|v| v.entity_id() == id).cloned()
    }
    fn reveal(&self) {
        if let Some(index) = self
            .views
            .iter()
            .position(|v| Some(v.entity_id()) == self.active)
        {
            self.scroll.scroll_to_item(index);
        }
    }
}

/// Prefer the neighbor on the right, then the left, then the permanent home tab.
fn neighbor(index: usize, remaining: usize) -> Option<usize> {
    remaining.checked_sub(1).map(|last| index.min(last))
}

// An asynchronous guest admission must not clear a different draft or the
// same number entered for a different relay while the tab was connecting.
fn matches_draft(selected: &str, raw: &str, server: &str, code: &str) -> bool {
    launch::manual_key(selected, raw).is_some_and(|(s, c)| s == server && c == code)
}

impl Hub {
    pub(super) fn open_desktop(
        &mut self,
        launch: SessionLaunch,
        controller: Arc<Controller>,
        after_update: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = sessions::find(&launch.device, launch.mode, cx) {
            self.select_tab(Some(id), w, cx);
            return;
        }
        self.leave_tab(w, cx);
        let workspace = self.workspace.clone();
        let view =
            cx.new(|cx| Remote::new(launch.clone(), controller, workspace, after_update, w, cx));
        sessions::register(
            &launch.device,
            launch.mode,
            w.window_handle().window_id(),
            &view,
            cx,
        );
        cx.subscribe_in(&view, w, |this, view, event: &TabEvent, w, cx| {
            let id = view.entity_id();
            match event {
                TabEvent::Close => this.close_session(id, w, cx),
                TabEvent::Activate => this.select_tab(Some(id), w, cx),
                TabEvent::GuestConnected { server, code } => {
                    if matches_draft(&this.quick_key.0, &this.code.read(cx).value(), server, code) {
                        this.code.update(cx, |input, cx| input.set_value("", w, cx));
                        this.code_error = false;
                        cx.notify();
                    }
                }
                TabEvent::Changed => {
                    if this.tabs.active == Some(id) {
                        this.sync_tab_title(w, cx);
                    }
                    cx.notify();
                }
            }
        })
        .detach();
        self.tabs.active = Some(view.entity_id());
        self.tabs.views.push(view);
        self.sync_tab_title(w, cx);
        cx.notify();
    }

    fn leave_tab(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(current) = self.tabs.selected() {
            current.update(cx, |tab, cx| tab.set_tab_active(false, w, cx));
        } else if let Some(local) = &self.local {
            local.update(cx, |view, cx| {
                view.conceal();
                cx.notify();
            });
        }
    }

    fn sync_tab_title(&self, w: &mut Window, cx: &App) {
        if let Some(view) = self.tabs.selected() {
            w.set_window_title(&format!("{} — Airhand", view.read(cx).tab_title()));
            self.tabs.reveal();
        } else {
            w.set_window_title("Airhand");
        }
    }

    pub(super) fn select_tab(
        &mut self,
        id: Option<EntityId>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.applying
            || self.tabs.active == id
            || id.is_some_and(|id| !self.tabs.views.iter().any(|v| v.entity_id() == id))
        {
            return;
        }
        self.leave_tab(w, cx);
        self.tabs.active = id;
        self.enter_tab(w, cx);
    }

    fn enter_tab(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(next) = self.tabs.selected() {
            next.update(cx, |tab, cx| tab.set_tab_active(true, w, cx));
        } else {
            w.set_background_appearance(WindowBackgroundAppearance::Blurred);
            w.blur(cx);
            if self.page == Page::Quick {
                cx.focus_view(&self.code, w);
            }
        }
        self.sync_tab_title(w, cx);
        cx.notify();
    }

    fn close_session(&mut self, id: EntityId, w: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.views.iter().position(|v| v.entity_id() == id) else {
            return;
        };
        let removed = self.tabs.views.remove(index);
        sessions::forget(id, cx);
        removed.update(cx, |tab, _| tab.close_tab(w));
        if self.tabs.active == Some(id) {
            self.tabs.active =
                neighbor(index, self.tabs.views.len()).map(|i| self.tabs.views[i].entity_id());
            self.enter_tab(w, cx);
        } else {
            self.tabs.reveal();
            cx.notify();
        }
    }

    fn new_connection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.settings.applying {
            return;
        }
        self.navigate(Destination::Quick, w, cx);
        self.code.update(cx, |input, cx| input.select_all(w, cx));
    }

    pub(super) fn allow_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.settings.applying || self.tabs.confirming {
            return false;
        }
        if self.tabs.is_empty() {
            return true;
        }
        self.tabs.confirming = true;
        let open = self
            .tabs
            .views
            .iter()
            .map(Entity::entity_id)
            .collect::<Vec<_>>();
        let count = open.len();
        let question = if airhand_host::i18n::is_zh() {
            format!("关闭窗口并断开全部 {count} 个会话？")
        } else {
            format!("Close the window and disconnect all {count} sessions?")
        };
        let answer = w.prompt(
            PromptLevel::Warning,
            &question,
            Some(tr(
                "只关闭某个连接，请点对应标签上的 ×。",
                "To close just one connection, click × on its tab.",
            )),
            &[
                PromptButton::cancel(tr("取消", "Cancel")),
                PromptButton::new(tr("全部断开", "Disconnect all")),
            ],
            cx,
        );
        cx.spawn_in(w, async move |this, cx| {
            let confirmed = matches!(answer.await, Ok(1));
            let _ = this.update_in(cx, |this, w, cx| {
                this.tabs.confirming = false;
                if confirmed
                    && !this.settings.applying
                    && this
                        .tabs
                        .views
                        .iter()
                        .all(|v| open.contains(&v.entity_id()))
                {
                    w.remove_window();
                }
                cx.notify();
            });
        })
        .detach();
        false
    }

    fn tab_strip(&self, cx: &mut Context<Self>) -> Div {
        let home = self.tabs.home();
        let label = tr("主页", "Home");
        let home_button = row()
            .id("home-tab")
            .occlude()
            .flex_none()
            .h(px(26.))
            .gap(px(5.))
            .px(px(10.))
            .rounded(px(7.))
            .text_size(px(13.))
            .cursor_pointer()
            .role(Role::Tab)
            .aria_label(label)
            .aria_selected(home)
            .when(home, |t| {
                t.bg(shade(BLUE).opacity(0.13))
                    .text_color(shade(BLUE))
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!home, |t| t.hover(|s| s.bg(wash())))
            .child(icon(HOME_ICON, 14.))
            .child(label)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, w, cx| this.select_tab(None, w, cx)));

        let mut list = row()
            .id("session-tabs")
            .min_w_0()
            .gap(px(3.))
            .overflow_x_scroll()
            .track_scroll(&self.tabs.scroll)
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let delta = event.delta.pixel_delta(px(32.));
                if delta.y.abs() > delta.x.abs() {
                    let scroll = &this.tabs.scroll;
                    let x = (scroll.offset().x + delta.y).clamp(-scroll.max_offset().x, px(0.));
                    scroll.set_offset(point(x, px(0.)));
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        for view in &self.tabs.views {
            let title = view.read(cx).tab_title();
            let id = view.entity_id();
            let active = self.tabs.active == Some(id);
            let tip = title.clone();
            let body = row()
                .id(("tab-select", id))
                .min_w_0()
                .flex_1()
                .h_full()
                .gap(px(6.))
                .pl(px(9.))
                .cursor_pointer()
                .role(Role::Tab)
                .aria_label(title.clone())
                .aria_selected(active)
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .child(icon("monitor", 14.))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .on_click(cx.listener(move |this, _, w, cx| this.select_tab(Some(id), w, cx)));
            let close = tr("关闭连接", "Close connection");
            list = list.child(
                row()
                    .id(("session-tab", id))
                    .occlude()
                    .flex_none()
                    .h(px(27.))
                    .w(px(168.))
                    .rounded(px(7.))
                    .gap(px(2.))
                    .pr(px(3.))
                    .text_size(px(12.5))
                    .when(active, |t| {
                        t.bg(shade(BLUE).opacity(0.14))
                            .text_color(shade(BLUE))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!active, |t| t.hover(|s| s.bg(wash())))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.close_session(id, w, cx);
                        }),
                    )
                    .child(body)
                    .child(
                        Button::new(("tab-close", id))
                            .ghost()
                            .xsmall()
                            .icon(icon("x", 13.))
                            .accessibility_label(close)
                            .tooltip(close)
                            .on_click(
                                cx.listener(move |this, _, w, cx| this.close_session(id, w, cx)),
                            ),
                    ),
            );
        }
        let add = tr("新建连接", "New connection");
        row()
            .gap(px(4.))
            .min_w_0()
            .child(home_button)
            .when(!self.tabs.is_empty(), |el| el.child(list))
            .child(
                div().occlude().flex_none().child(
                    Button::new("add-connection-tab")
                        .ghost()
                        .small()
                        .accessibility_label(add)
                        .tooltip(add)
                        .icon(icon("plus", 16.))
                        .on_click(cx.listener(|this, _, w, cx| this.new_connection(w, cx))),
                ),
            )
    }

    pub(super) fn title_bar(&self, w: &Window, cx: &mut Context<Self>) -> TitleBar {
        let home = self.tabs.home();
        let (glyph, tip) = if self.collapsed {
            ("panel-left-open", tr("展开侧栏", "Expand sidebar"))
        } else {
            ("panel-left-close", tr("收起侧栏", "Collapse sidebar"))
        };
        let content = row()
            .gap(px(6.))
            .min_w_0()
            .when(home, |r| {
                r.child(
                    div().occlude().flex_none().child(
                        Button::new("toggle-sidebar")
                            .ghost()
                            .small()
                            .accessibility_label(tip)
                            .tooltip(tip)
                            .icon(icon(glyph, 16.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.collapsed = !this.collapsed;
                                cx.notify();
                            })),
                    ),
                )
            })
            .child(self.tab_strip(cx))
            .child(div().flex_1().min_w(px(20.)))
            .when(home, |r| {
                r.child(
                    row()
                        .mr(px(10.))
                        .pr_3()
                        .border_r_1()
                        .border_color(shade(LINE))
                        .child(self.relay_indicator(cx)),
                )
            });
        caption(w, content)
            .when(!home, |bar| bar.bg(session_material()))
            .on_close_window(cx.listener(|this, _, w, cx| {
                if this.allow_close(w, cx) {
                    w.remove_window();
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{matches_draft, neighbor};

    #[test]
    fn tab_icons_are_in_the_desktop_asset_bundle() {
        use gpui_kit::{AssetSource, assets::AllAssets};

        for name in [
            super::HOME_ICON,
            "monitor",
            "x",
            "plus",
            "panel-left-open",
            "panel-left-close",
        ] {
            let path = format!("icons/{name}.svg");
            assert!(AllAssets.load(&path).unwrap().is_some(), "{path}");
        }
    }

    #[test]
    fn clear_only_the_guest_draft_on_its_own_relay() {
        let guest = |server, raw| matches_draft(server, raw, "home:4433", "123456");
        assert!(guest("home:4433", "123 456"));
        assert!(!guest("work:4433", "123456"));
        assert!(!guest("home:4433", "654321"));
        assert!(!guest("home:4433", "123"));
        assert!(!guest("home:4433", "192.0.2.1:4433"));
    }

    #[test]
    fn close_prefers_right_then_left_then_home() {
        assert_eq!(neighbor(0, 2), Some(0));
        assert_eq!(neighbor(1, 2), Some(1));
        assert_eq!(neighbor(2, 2), Some(1));
        assert_eq!(neighbor(0, 0), None);
    }
}
