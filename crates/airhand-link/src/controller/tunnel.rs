//! 控制端的端口映射（协议见 `airhand_proto::tunnel`）：在本机绑定 TCP 监听端口，
//! 将来自本机客户端（如 VNC、SSH、数据库客户端）的 TCP 连接通过端到端加密的会话隧道转发到被控端。

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_proto::session::ControllerMsg;
use airhand_proto::tunnel::{CHUNK, MAX_TUNNELS, TunnelError, TunnelEvent, TunnelRequest, WINDOW};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::AbortHandle;
use tracing::{debug, info};

use super::queue;
use crate::Problem;

const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_QUEUE: usize = 64;

/// 界面显示的端口映射规则与实时流量状态
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelRuleStatus {
    pub id: u32,
    pub local_host: String,
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
    pub active: u32,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    pub last_error: Option<String>,
}

struct RuleEntry {
    id: u32,
    local_host: String,
    local_port: u16,
    remote_host: String,
    remote_port: u16,
    active: AtomicU32,
    tx_bytes: AtomicU64,
    rx_bytes: AtomicU64,
    last_error: Mutex<Option<String>>,
    listener_task: Mutex<Option<AbortHandle>>,
}

impl RuleEntry {
    fn snapshot(&self) -> TunnelRuleStatus {
        TunnelRuleStatus {
            id: self.id,
            local_host: self.local_host.clone(),
            local_port: self.local_port,
            remote_host: self.remote_host.clone(),
            remote_port: self.remote_port,
            active: self.active.load(Ordering::Relaxed),
            tx_bytes: self.tx_bytes.load(Ordering::Relaxed),
            rx_bytes: self.rx_bytes.load(Ordering::Relaxed),
            last_error: self.last_error.lock().unwrap().clone(),
        }
    }
}

struct ControllerConn {
    rule_id: u32,
    open_tx: Option<oneshot::Sender<Result<(), String>>>,
    tx: mpsc::Sender<Vec<u8>>,
    credit: Arc<AtomicU32>,
    credit_notify: Arc<Notify>,
    task: AbortHandle,
}

/// 控制端单个会话的端口转发控制器。
pub struct SessionTunnels {
    next_rule_id: AtomicU32,
    next_conn_id: AtomicU32,
    tx: queue::Sender,
    rules: Mutex<HashMap<u32, Arc<RuleEntry>>>,
    conns: Mutex<HashMap<u32, ControllerConn>>,
    closed: AtomicBool,
}

impl SessionTunnels {
    pub fn new(tx: queue::Sender) -> Arc<Self> {
        Arc::new(Self {
            next_rule_id: AtomicU32::new(1),
            next_conn_id: AtomicU32::new(1),
            tx,
            rules: Mutex::default(),
            conns: Mutex::default(),
            closed: AtomicBool::new(false),
        })
    }

    pub async fn add_rule(
        self: &Arc<Self>,
        local_host: Option<String>,
        local_port: u16,
        remote_host: String,
        remote_port: u16,
    ) -> Result<TunnelRuleStatus, Problem> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Problem::SessionEnded);
        }
        let bind_ip: IpAddr = local_host
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("127.0.0.1")
            .parse()
            .map_err(|_| Problem::failed("invalid local bind address"))?;
        if !bind_ip.is_loopback() {
            return Err(Problem::failed("only loopback listeners are supported"));
        }
        let remote_host = normalize_target(&remote_host)
            .ok_or_else(|| Problem::failed("invalid remote target host"))?;
        if remote_port == 0 {
            return Err(Problem::failed("remote port must be 1..65535"));
        }

        let listener = TcpListener::bind((bind_ip, local_port))
            .await
            .map_err(|e| Problem::failed(format!("cannot bind {bind_ip}:{local_port}: {e}")))?;
        let bound_port = listener
            .local_addr()
            .map_err(|e| Problem::failed(e.to_string()))?
            .port();

        let rule_id = self.next_rule_id.fetch_add(1, Ordering::Relaxed);
        let entry = Arc::new(RuleEntry {
            id: rule_id,
            local_host: bind_ip.to_string(),
            local_port: bound_port,
            remote_host,
            remote_port,
            active: AtomicU32::new(0),
            tx_bytes: AtomicU64::new(0),
            rx_bytes: AtomicU64::new(0),
            last_error: Mutex::default(),
            listener_task: Mutex::default(),
        });

        let snapshot = entry.snapshot();
        {
            let mut rules = self.rules.lock().unwrap();
            if self.closed.load(Ordering::Acquire) {
                return Err(Problem::SessionEnded);
            }
            let this = self.clone();
            let entry_task = entry.clone();
            let handle = tokio::spawn(async move {
                this.accept_loop(listener, entry_task).await;
            });
            *entry.listener_task.lock().unwrap() = Some(handle.abort_handle());
            rules.insert(rule_id, entry.clone());
        }

        info!(
            rule_id,
            local = %format!("{bind_ip}:{bound_port}"),
            remote = %format!("{}:{remote_port}", entry.remote_host),
            "port forward listening"
        );
        Ok(snapshot)
    }

    pub fn remove_rule(&self, rule_id: u32) -> bool {
        let removed = self.rules.lock().unwrap().remove(&rule_id);
        let Some(entry) = removed else {
            return false;
        };
        if let Some(h) = entry.listener_task.lock().unwrap().take() {
            h.abort();
        }
        let matching_conns: Vec<(u32, ControllerConn)> = {
            let mut conns = self.conns.lock().unwrap();
            let ids: Vec<u32> = conns
                .iter()
                .filter(|(_, c)| c.rule_id == rule_id)
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter()
                .filter_map(|id| conns.remove(&id).map(|c| (id, c)))
                .collect()
        };
        for (id, conn) in matching_conns {
            conn.task.abort();
            let _ = self
                .tx
                .send(ControllerMsg::Tunnel(Some(TunnelRequest::Close { id })));
        }
        true
    }

    pub fn list_rules(&self) -> Vec<TunnelRuleStatus> {
        let mut out: Vec<TunnelRuleStatus> = self
            .rules
            .lock()
            .unwrap()
            .values()
            .map(|r| r.snapshot())
            .collect();
        out.sort_by_key(|r| r.id);
        out
    }

    pub fn handle_event(&self, ev: TunnelEvent) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        match ev {
            TunnelEvent::Opened { id } => {
                if let Some(c) = self.conns.lock().unwrap().get_mut(&id)
                    && let Some(tx) = c.open_tx.take()
                {
                    let _ = tx.send(Ok(()));
                }
            }
            TunnelEvent::Failed { id, error, detail } => {
                let msg = format_error(error, detail);
                if let Some(c) = self.conns.lock().unwrap().get_mut(&id)
                    && let Some(tx) = c.open_tx.take()
                {
                    let _ = tx.send(Err(msg));
                }
            }
            TunnelEvent::Data { id, data } => {
                let tx = self.conns.lock().unwrap().get(&id).map(|c| c.tx.clone());
                if let Some(tx) = tx
                    && tx.try_send(data).is_err()
                {
                    self.drop_conn(id, true);
                }
            }
            TunnelEvent::Ack { id, bytes } => {
                if let Some(c) = self.conns.lock().unwrap().get(&id) {
                    let _ = c
                        .credit
                        .try_update(Ordering::Release, Ordering::Acquire, |cur| {
                            Some(cur.saturating_add(bytes).min(WINDOW))
                        });
                    c.credit_notify.notify_one();
                }
            }
            TunnelEvent::Closed { id, detail } => {
                if let Some(d) = detail {
                    debug!(id, detail = %d, "remote tunnel closed");
                }
                self.drop_conn(id, false);
            }
        }
    }

    pub fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let rules: Vec<Arc<RuleEntry>> =
            self.rules.lock().unwrap().drain().map(|(_, r)| r).collect();
        for r in rules {
            if let Some(h) = r.listener_task.lock().unwrap().take() {
                h.abort();
            }
        }
        let conns: Vec<ControllerConn> =
            self.conns.lock().unwrap().drain().map(|(_, c)| c).collect();
        for c in conns {
            c.task.abort();
        }
    }

    async fn accept_loop(self: Arc<Self>, listener: TcpListener, entry: Arc<RuleEntry>) {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            if self.closed.load(Ordering::Acquire) {
                break;
            }
            let _ = socket.set_nodelay(true);
            let conn_id = self.next_conn_id.fetch_add(1, Ordering::Relaxed);
            let (open_tx, open_rx) = oneshot::channel();
            let (tx, rx) = mpsc::channel(WRITE_QUEUE);
            let credit = Arc::new(AtomicU32::new(WINDOW));
            let credit_notify = Arc::new(Notify::new());

            {
                // remove_rule / close revoke the rule before draining connections.
                // Never insert a connection accepted concurrently with that drain.
                let mut conns = self.conns.lock().unwrap();
                if self.closed.load(Ordering::Acquire)
                    || !self.rules.lock().unwrap().contains_key(&entry.id)
                {
                    break;
                }
                if conns.len() >= MAX_TUNNELS {
                    *entry.last_error.lock().unwrap() = Some("too many active connections".into());
                    drop(conns);
                    continue;
                }
                let this = self.clone();
                let entry_c = entry.clone();
                let credit_c = credit.clone();
                let notify_c = credit_notify.clone();
                let handle = tokio::spawn(async move {
                    this.run_conn(conn_id, entry_c, socket, open_rx, rx, credit_c, notify_c)
                        .await;
                });
                conns.insert(
                    conn_id,
                    ControllerConn {
                        rule_id: entry.id,
                        open_tx: Some(open_tx),
                        tx,
                        credit,
                        credit_notify,
                        task: handle.abort_handle(),
                    },
                );
            }

            if self
                .tx
                .send(ControllerMsg::Tunnel(Some(TunnelRequest::Open {
                    id: conn_id,
                    host: entry.remote_host.clone(),
                    port: entry.remote_port,
                })))
                .is_err()
            {
                self.drop_conn(conn_id, false);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_conn(
        self: Arc<Self>,
        id: u32,
        entry: Arc<RuleEntry>,
        socket: TcpStream,
        open_rx: oneshot::Receiver<Result<(), String>>,
        mut rx: mpsc::Receiver<Vec<u8>>,
        credit: Arc<AtomicU32>,
        credit_notify: Arc<Notify>,
    ) {
        match tokio::time::timeout(OPEN_TIMEOUT, open_rx).await {
            Ok(Ok(Ok(()))) => {
                *entry.last_error.lock().unwrap() = None;
            }
            Ok(Ok(Err(err))) => {
                *entry.last_error.lock().unwrap() = Some(err);
                self.drop_conn(id, false);
                return;
            }
            Ok(Err(_)) => {
                self.drop_conn(id, false);
                return;
            }
            Err(_) => {
                *entry.last_error.lock().unwrap() =
                    Some("timed out (host too old or unreachable)".into());
                self.drop_conn(id, true);
                return;
            }
        }

        entry.active.fetch_add(1, Ordering::Relaxed);

        let (mut rd, mut wr) = tokio::io::split(socket);
        let this_rd = self.clone();
        let entry_rd = entry.clone();
        let tx_rd = self.tx.clone();

        let read_fut = async move {
            let mut buf = vec![0u8; CHUNK];
            loop {
                let avail = loop {
                    if this_rd.closed.load(Ordering::Acquire) {
                        return false;
                    }
                    let c = credit.load(Ordering::Acquire);
                    if c > 0 {
                        break c.min(CHUNK as u32) as usize;
                    }
                    credit_notify.notified().await;
                };
                match rd.read(&mut buf[..avail]).await {
                    Ok(0) => return true,
                    Ok(n) => {
                        credit.fetch_sub(n as u32, Ordering::Release);
                        if tx_rd
                            .send(ControllerMsg::Tunnel(Some(TunnelRequest::Data {
                                id,
                                data: buf[..n].to_vec(),
                            })))
                            .is_err()
                        {
                            return false;
                        }
                        entry_rd.tx_bytes.fetch_add(n as u64, Ordering::Relaxed);
                    }
                    Err(_) => return true,
                }
            }
        };

        let entry_wr = entry.clone();
        let tx_wr = self.tx.clone();
        let write_fut = async move {
            while let Some(chunk) = rx.recv().await {
                let len = chunk.len();
                if wr.write_all(&chunk).await.is_err() {
                    return true;
                }
                entry_wr.rx_bytes.fetch_add(len as u64, Ordering::Relaxed);
                if len > 0
                    && tx_wr
                        .send(ControllerMsg::Tunnel(Some(TunnelRequest::Ack {
                            id,
                            bytes: len as u32,
                        })))
                        .is_err()
                {
                    return false;
                }
            }
            let _ = wr.shutdown().await;
            false
        };

        let notify_remote = tokio::select! {
            r = read_fut => r,
            w = write_fut => w,
        };

        entry.active.fetch_sub(1, Ordering::Relaxed);
        let removed = self.conns.lock().unwrap().remove(&id).is_some();
        if notify_remote && removed && !self.closed.load(Ordering::Acquire) {
            let _ = self
                .tx
                .send(ControllerMsg::Tunnel(Some(TunnelRequest::Close { id })));
        }
    }

    fn drop_conn(&self, id: u32, notify_remote: bool) {
        if let Some(c) = self.conns.lock().unwrap().remove(&id) {
            if notify_remote && !self.closed.load(Ordering::Acquire) {
                let _ = self
                    .tx
                    .send(ControllerMsg::Tunnel(Some(TunnelRequest::Close { id })));
            }
            // Close writer channel first when remote ended, abort only if still waiting on open
            if c.open_tx.is_some() {
                c.task.abort();
            }
        }
    }
}

impl Drop for SessionTunnels {
    fn drop(&mut self) {
        self.close();
    }
}

fn normalize_target(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some("127.0.0.1".into());
    }
    if trimmed.len() > 255 || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    Some(trimmed.to_owned())
}

fn format_error(error: TunnelError, detail: Option<String>) -> String {
    let base = match error {
        TunnelError::Unavailable => "port forwarding is disabled on remote host",
        TunnelError::InvalidTarget => "invalid remote host or port",
        TunnelError::TooMany => "too many concurrent tunnel connections",
        TunnelError::Refused => "connection refused by remote service",
        TunnelError::TimedOut => "remote connection timed out",
        TunnelError::Unreachable => "remote host unreachable",
        _ => "tunnel I/O error",
    };
    match detail {
        Some(d) if !d.is_empty() => format!("{base}: {d}"),
        _ => base.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn listeners_are_local_and_expire_with_the_session() {
        let (tx, _rx) = queue::channel();
        let tunnels = SessionTunnels::new(tx);
        assert!(
            tunnels
                .add_rule(Some("0.0.0.0".into()), 0, String::new(), 42)
                .await
                .is_err()
        );
        assert!(tunnels.add_rule(None, 0, String::new(), 0).await.is_err());
        let added = tunnels.add_rule(None, 0, String::new(), 42).await.unwrap();
        assert_eq!(added.local_host, "127.0.0.1");
        assert_eq!(tunnels.list_rules().len(), 1);
        assert!(tunnels.remove_rule(added.id));
        assert!(!tunnels.remove_rule(added.id));
        let second = tunnels.add_rule(None, 0, String::new(), 42).await.unwrap();
        tunnels.close();
        tokio::task::yield_now().await;
        assert!(tunnels.list_rules().is_empty());
        assert!(tunnels.add_rule(None, 0, String::new(), 42).await.is_err());
        TcpListener::bind(("127.0.0.1", second.local_port))
            .await
            .unwrap();
    }
}
