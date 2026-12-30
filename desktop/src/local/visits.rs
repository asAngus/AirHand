//! Per-user history lives for the entire shell lifetime, including tray-only
//! operation. Only authenticated controllers from the host's local status
//! channel are observed. The persisted type has no fields for session secrets.
use super::*;
use airhand_host::status::{Controller as Peer, StatusHub};
use airhand_profile::{
    timestamp,
    visits::{self, Visit},
};
use std::{
    collections::HashSet,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, watch};

type Session = (String, u64, i64);
#[derive(Clone)]
struct Row {
    session: Option<Session>,
    entry: Visit,
}

#[derive(Default)]
struct Log {
    active: HashSet<Session>,
    rows: Vec<Row>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl Log {
    fn observe(&mut self, controllers: &[Peer], at: i64) -> bool {
        let mut current = HashSet::new();
        for peer in controllers {
            let session = (peer.relay.clone(), peer.session_id, peer.admitted_ms);
            if !current.insert(session.clone()) || self.active.contains(&session) {
                continue;
            }
            // A tray can restart while the service still owns the same session.
            if peer.admitted_ms > 0
                && let Some(row) = self.rows.iter_mut().find(|row| {
                    row.session.is_none()
                        && row.entry.ended_at.is_none()
                        && row.entry.started_at == peer.admitted_ms
                        && row.entry.server == peer.relay
                        && row.entry.ip == peer.peer.ip.to_string()
                        && row.entry.name == peer.peer.name
                })
            {
                row.session = Some(session);
                continue;
            }
            self.rows.insert(
                0,
                Row {
                    session: Some(session),
                    entry: Visit {
                        started_at: if peer.admitted_ms > 0 {
                            peer.admitted_ms
                        } else {
                            at
                        },
                        name: peer.peer.name.clone(),
                        ip: peer.peer.ip.to_string(),
                        os: peer.os.clone(),
                        server: peer.relay.clone(),
                        terminal: peer.terminal,
                        application: peer.application,
                        extension: peer.extension,
                        view_only: peer.view_only,
                        used_pairing: peer.used_pairing,
                        ended_at: None,
                    }
                    .bounded(),
                },
            );
        }
        if self.active == current {
            return false;
        }
        self.active = current;
        self.rows.truncate(visits::LIMIT);
        for row in &mut self.rows {
            if row
                .session
                .as_ref()
                .is_some_and(|k| !self.active.contains(k))
            {
                row.session = None;
                row.entry.ended_at = Some(at.max(row.entry.started_at));
            }
        }
        true
    }

    fn clear(&mut self) {
        // Existing sessions remain in active until their actual disconnect.
        // A status update must not restore an entry that was just erased.
        self.rows.clear();
    }
}

#[derive(Clone, Default)]
struct Snapshot {
    rows: Arc<[Row]>,
    failed: bool,
    loading: bool,
}

struct History {
    updates: watch::Receiver<Snapshot>,
    clear: mpsc::Sender<()>,
}
impl Global for History {}

pub(crate) fn start(hub: &StatusHub, cx: &mut App) {
    let paths = crate::startup::paths();
    let (writer, updates) = watch::channel(Snapshot {
        loading: true,
        ..Default::default()
    });
    let (clear, mut requests) = mpsc::channel(1);
    cx.set_global(History { updates, clear });
    let mut status = hub.subscribe();
    tokio::spawn(async move {
        let initial = tokio::task::spawn_blocking(move || visits::open(paths)).await;
        let mut log = Log::default();
        // Do not overwrite an unreadable file. An explicit clear may replace it.
        let mut writable = false;
        if let Ok(Ok(rows)) = initial {
            writable = true;
            log.rows = rows
                .into_iter()
                .map(|entry| Row {
                    entry,
                    session: None,
                })
                .collect();
        }
        let mut first = true;
        let mut clearing = false;
        loop {
            let changed = log.observe(&status.borrow_and_update().host.controllers, now());
            if changed || first || clearing {
                let mut saved = writable;
                if clearing || (changed && writable) {
                    let entries: Vec<_> = if clearing {
                        vec![]
                    } else {
                        log.rows.iter().map(|r| r.entry.clone()).collect()
                    };
                    saved = matches!(
                        tokio::task::spawn_blocking(move || visits::save(paths, &entries)).await,
                        Ok(Ok(()))
                    );
                    if clearing && saved {
                        writable = true;
                        log.clear();
                    }
                }
                first = false;
                writer.send_replace(Snapshot {
                    rows: log.rows.clone().into(),
                    failed: !saved,
                    loading: false,
                });
            }
            clearing = tokio::select! {
                next = status.changed() => if next.is_ok() { false } else { break },
                clear = requests.recv() => if clear.is_some() { true } else { break },
            };
        }
    });
}

pub(super) fn watch_history(cx: &mut Context<Local>) -> Option<Task<()>> {
    let mut updates = cx.try_global::<History>()?.updates.clone();
    Some(cx.spawn(async move |this, cx| {
        while updates.changed().await.is_ok() {
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }
    }))
}

fn time(ms: i64) -> String {
    timestamp::from_unix_millis(ms)
        .map(|d| d.to_string().replace('T', " ").replace('Z', " UTC"))
        .unwrap_or_else(|| "—".to_owned())
}

fn visit(record: &Row) -> Div {
    let v = &record.entry;
    let mode = if v.terminal {
        tr("终端", "Terminal")
    } else if v.application {
        tr("应用", "Application")
    } else if v.extension {
        tr("扩展屏", "Extension")
    } else if v.view_only {
        tr("仅观看", "View only")
    } else {
        tr("远程桌面", "Desktop")
    };
    let end = match (record.session.is_some(), v.ended_at) {
        (true, _) => tr("连接中", "Connected").to_owned(),
        (_, Some(end)) => time(end),
        _ => tr("未记录结束时间", "End not recorded").to_owned(),
    };
    let name = if v.name.is_empty() {
        tr("未知设备", "Unknown device")
    } else {
        &v.name
    };
    let mut details = vec![mode, &v.os, &v.ip, &v.server];
    if v.used_pairing {
        details.push(tr("使用配对码", "Pairing code used"));
    }
    details.retain(|s| !s.is_empty());
    column()
        .gap_1()
        .p_3()
        .rounded_lg()
        .bg(wash())
        .child(
            row()
                .w_full()
                .flex_wrap()
                .child(div().font_weight(FontWeight::MEDIUM).child(name.to_owned()))
                .child(note(format!("{} → {end}", time(v.started_at)))),
        )
        .child(note(details.join(" · ")))
}

impl Local {
    pub(super) fn visits(&self, cx: &mut Context<Self>) -> Div {
        let Some(history) = cx.try_global::<History>() else {
            return column();
        };
        let data = history.updates.borrow().clone();
        let mut body = column().gap_2();
        if data.loading {
            return body.child(note(tr("正在读取记录…", "Loading history…")));
        }
        let clear = Button::new("clear-visits")
            .small()
            .label(if self.confirm_clear {
                tr("确认清空", "Confirm clear")
            } else {
                tr("清空记录", "Clear history")
            })
            .on_click(cx.listener(|this, _, _, cx| {
                if this.confirm_clear {
                    let _ = cx.global::<History>().clear.try_send(());
                }
                this.confirm_clear = !this.confirm_clear;
                cx.notify();
            }));
        let header = row()
            .w_full()
            .flex_wrap()
            .child(description(
                tr("被连接历史", "Incoming connections"),
                tr(
                    "仅保存在本机，最多保留 100 条。",
                    "Stored only on this computer, up to 100 entries.",
                ),
            ))
            .when(self.confirm_clear, |h| {
                h.child(
                    Button::new("cancel-clear-visits")
                        .small()
                        .ghost()
                        .label(tr("取消", "Cancel"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_clear = false;
                            cx.notify();
                        })),
                )
            })
            .when(data.failed || !data.rows.is_empty(), |h| h.child(clear));
        body = body.child(header);
        if data.failed {
            body = body.child(warning(tr(
                "无法读取或保存本机记录。",
                "Cannot read or save local history.",
            )));
        } else if data.rows.is_empty() {
            body = body.child(note(tr(
                "还没有被其他设备连接过。",
                "No incoming connections yet.",
            )));
        }
        body.children(data.rows.iter().map(visit))
    }
}

#[cfg(test)]
mod tests {
    use super::{Log, Peer, Row};

    fn peer(relay: &str, id: u64, at: i64) -> Peer {
        Peer {
            relay: relay.to_owned(),
            session_id: id,
            admitted_ms: at,
            os: "test".into(),
            used_pairing: true,
            temporary: false,
            peer: airhand_proto::signal::Peer {
                name: "guest".into(),
                ip: [127, 0, 0, 1].into(),
            },
            safety: Some("excluded".into()),
            terminal: false,
            view_only: false,
            application: false,
            extension: false,
        }
    }

    #[test]
    fn relays_are_independent_and_clearing_suppresses_existing_sessions() {
        let mut log = Log::default();
        let one = peer("one", 1, 10);
        let two = peer("two", 1, 11);
        assert!(log.observe(&[one.clone(), two.clone()], 20));
        assert_eq!(log.rows.len(), 2);
        assert!(!log.observe(&[two.clone(), one.clone()], 21));
        assert!(log.observe(std::slice::from_ref(&two), 22));
        assert_eq!(log.rows[1].entry.ended_at, Some(22));
        assert!(log.rows[0].session.is_some());
        assert!(log.rows[0].entry.used_pairing);
        log.clear();
        assert!(!log.observe(&[two], 23));
        assert!(log.rows.is_empty());
        assert!(log.observe(&[one], 24));
        assert_eq!(log.rows.len(), 1);
    }

    #[test]
    fn restarts_do_not_duplicate_a_live_session_or_invent_an_end_time() {
        let mut log = Log::default();
        let session = peer("one", 2, 10);
        log.observe(std::slice::from_ref(&session), 20);
        let mut reopened = Log {
            rows: vec![Row {
                entry: log.rows[0].entry.clone(),
                session: None,
            }],
            ..Default::default()
        };
        assert!(reopened.observe(&[session], 30));
        assert_eq!(reopened.rows.len(), 1);
        assert!(reopened.rows[0].entry.ended_at.is_none());
        for id in 3..=152 {
            reopened.observe(&[peer("one", id, id as i64 * 100)], id as i64 * 100);
        }
        assert_eq!(reopened.rows.len(), 100);
        assert!(reopened.rows[0].entry.ended_at.is_none());
    }
}
