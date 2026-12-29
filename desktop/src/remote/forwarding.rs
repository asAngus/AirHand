//! Forwarding belongs to one explicitly opened terminal session. Never restore
//! listeners from a profile or reopen them on reconnect.
use super::*;
use gpui_kit::component::{Disableable, Sizable};

pub(super) struct Form {
    local: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    error: Option<String>,
    pending: Option<u32>,
}

fn port(value: &str) -> Option<u16> {
    value.trim().parse::<u16>().ok().filter(|&v| v != 0)
}

impl Remote {
    fn toggle_forwarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.forwarding.take().is_some() {
            window.focus(&self.focus, cx);
        } else {
            self.forwarding = Some(Form {
                local: field(tr("本地端口", "Local port"), "", window, cx),
                host: field(tr("远端主机", "Remote host"), "127.0.0.1", window, cx),
                port: field(tr("远端端口", "Remote port"), "", window, cx),
                error: None,
                pending: None,
            });
        }
        cx.notify();
    }

    fn add_forwarding(&mut self, sid: u32, cx: &mut Context<Self>) {
        if self.sid() != Some(sid) || self.view_only {
            return;
        }
        let Some(form) = &mut self.forwarding else {
            return;
        };
        if form.pending == Some(sid) {
            return;
        }
        let (Some(local), Some(remote)) = (
            port(&form.local.read(cx).value()),
            port(&form.port.read(cx).value()),
        ) else {
            form.error = Some(tr("端口范围为 1–65535", "Ports must be between 1 and 65535").into());
            cx.notify();
            return;
        };
        let host = form.host.read(cx).value().trim().to_string();
        let controller = self.controller.clone();
        form.pending = Some(sid);
        form.error = None;
        cx.notify();
        let task = tokio::spawn(async move {
            controller
                .service
                .tunnel_add(sid, None, local, host, remote)
                .await
        });
        cx.spawn(async move |view, cx| {
            let error = match task.await {
                Ok(Ok(_)) => None,
                Ok(Err(e)) => Some(e.to_string()),
                Err(e) => Some(e.to_string()),
            };
            let _ = view.update(cx, |this, cx| {
                if this.sid() == Some(sid) {
                    if let Some(form) = &mut this.forwarding {
                        form.pending = None;
                        form.error = error;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn forwarding_panel(&self, sid: u32, cx: &Context<Self>) -> Div {
        let rules = self.controller.service.tunnel_list(sid).unwrap_or_default();
        let mut header = row().flex_none().child(
            Button::new("ports-toggle")
                .small()
                .label(format!(
                    "{} ({})",
                    tr("端口映射", "Port forwarding"),
                    rules.len()
                ))
                .on_click(cx.listener(|this, _, w, cx| this.toggle_forwarding(w, cx))),
        );
        let mut panel = column().px_3().py_1().gap_1().flex_none().bg(rgb(0x192438));
        let Some(form) = &self.forwarding else {
            return panel.child(header);
        };
        let input = |state: &Entity<InputState>, label: &'static str| {
            div()
                .min_w_0()
                .flex_1()
                .child(Input::new(state).small().aria_label(label))
        };
        header = header
            .child(input(&form.local, tr("本地端口", "Local port")))
            .child("→")
            .child(input(&form.host, tr("远端主机", "Remote host")))
            .child(input(&form.port, tr("远端端口", "Remote port")))
            .child(
                Button::new("ports-add")
                    .primary()
                    .small()
                    .label(tr("添加", "Add"))
                    .disabled(self.view_only || form.pending == Some(sid))
                    .on_click(cx.listener(move |this, _, _, cx| this.add_forwarding(sid, cx))),
            );
        panel = panel.child(header).children(form.error.clone().map(note));
        let mut list = column()
            .id("forwarded-ports")
            .max_h(px(118.))
            .overflow_y_scroll()
            .gap_1();
        for rule in rules {
            let id = rule.id;
            let label = format!(
                "{}:{}  →  {}:{}   {}",
                rule.local_host,
                rule.local_port,
                rule.remote_host,
                rule.remote_port,
                rule.last_error.unwrap_or_default()
            );
            list = list.child(
                row()
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(
                        Button::new(("ports-stop", id as usize))
                            .small()
                            .label(tr("停止", "Stop"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.sid() == Some(sid) {
                                    let _ = this.controller.service.tunnel_remove(sid, id);
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        panel.child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::port;
    #[test]
    fn only_explicit_tcp_ports() {
        assert_eq!(port(" 65535 "), Some(65535));
        assert_eq!(port("1"), Some(1));
        for s in ["", "-1", "0", "65536", "host:80"] {
            assert_eq!(port(s), None);
        }
    }
}
