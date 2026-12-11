//! 被控端的端口映射（协议见 `airhand_proto::tunnel`）：接受控制端的建连请求，连往本机或内网的目标
//! `host:port`，并在 TCP socket 与会话控制通道之间双向带流控地转发数据。

use std::collections::HashMap;
use std::io::ErrorKind;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_proto::session::HostMsg;
use airhand_proto::tunnel::{CHUNK, MAX_TUNNELS, TunnelError, TunnelEvent, TunnelRequest, WINDOW};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc};
use tokio::task::AbortHandle;
use tracing::{debug, info, warn};

use super::queue::{Outbox, SendError};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const FULL_RETRY: Duration = Duration::from_millis(20);
const WRITE_QUEUE: usize = 64;

struct HostConn {
    tx: mpsc::Sender<Vec<u8>>,
    credit: Arc<AtomicU32>,
    credit_notify: Arc<Notify>,
    task: AbortHandle,
}

/// 单个被控端会话里的端口转发管理器。会话结束或中止时 [`Drop`] 自动清理所有代理连接。
pub(crate) struct SessionTunnels {
    session_id: u64,
    out: Outbox,
    allowed: bool,
    closed: Arc<AtomicBool>,
    conns: Arc<Mutex<HashMap<u32, HostConn>>>,
}

impl SessionTunnels {
    pub(crate) fn new(session_id: u64, out: Outbox, allowed: bool) -> Self {
        Self {
            session_id,
            out,
            allowed,
            closed: Arc::new(AtomicBool::new(false)),
            conns: Arc::default(),
        }
    }

    pub(crate) async fn handle(&mut self, req: TunnelRequest) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        match req {
            TunnelRequest::Open { id, host, port } => self.open(id, host, port).await,
            TunnelRequest::Data { id, data } => {
                let tx = self.conns.lock().unwrap().get(&id).map(|c| c.tx.clone());
                if let Some(tx) = tx
                    && tx.try_send(data).is_err()
                {
                    warn!(session_id = self.session_id, id, "tunnel write queue overflow/closed");
                    self.remove_conn(id);
                }
            }
            TunnelRequest::Ack { id, bytes } => {
                if let Some(c) = self.conns.lock().unwrap().get(&id) {
                    let _ = c.credit.fetch_update(Ordering::Release, Ordering::Acquire, |cur| {
                        Some(cur.saturating_add(bytes).min(WINDOW))
                    });
                    c.credit_notify.notify_one();
                }
            }
            TunnelRequest::Close { id } => {
                self.remove_conn(id);
            }
        }
    }

    pub(crate) fn close(&mut self) {
        self.closed.store(true, Ordering::Release);
        let drained: Vec<HostConn> = self.conns.lock().unwrap().drain().map(|(_, c)| c).collect();
        for c in drained {
            c.task.abort();
        }
    }

    fn remove_conn(&self, id: u32) {
        if let Some(c) = self.conns.lock().unwrap().remove(&id) {
            c.task.abort();
        }
    }

    async fn open(&mut self, id: u32, raw_host: String, port: u16) {
        if !self.allowed {
            let _ = send_event(
                &self.out,
                &self.closed,
                TunnelEvent::Failed {
                    id,
                    error: TunnelError::Unavailable,
                    detail: Some("port forwarding is disabled on this host".into()),
                },
            )
            .await;
            return;
        }
        let host = normalize_target_host(&raw_host);
        if port == 0 || host.is_none() {
            let _ = send_event(
                &self.out,
                &self.closed,
                TunnelEvent::Failed {
                    id,
                    error: TunnelError::InvalidTarget,
                    detail: Some(format!("invalid target {raw_host:?}:{port}")),
                },
            )
            .await;
            return;
        }
        let host = host.unwrap();

        let (tx, rx) = mpsc::channel(WRITE_QUEUE);
        let credit = Arc::new(AtomicU32::new(WINDOW));
        let credit_notify = Arc::new(Notify::new());

        let err = {
            let mut conns = self.conns.lock().unwrap();
            if conns.len() >= MAX_TUNNELS {
                Some(TunnelError::TooMany)
            } else if conns.contains_key(&id) {
                Some(TunnelError::InvalidTarget)
            } else {
                let out = self.out.clone();
                let closed = self.closed.clone();
                let conns_ref = self.conns.clone();
                let credit_r = credit.clone();
                let notify_r = credit_notify.clone();
                let session_id = self.session_id;
                let host_clone = host.clone();

                let handle = tokio::spawn(async move {
                    run_conn(
                        session_id,
                        id,
                        host_clone,
                        port,
                        out,
                        closed,
                        conns_ref,
                        rx,
                        credit_r,
                        notify_r,
                    )
                    .await;
                });

                conns.insert(
                    id,
                    HostConn {
                        tx,
                        credit,
                        credit_notify,
                        task: handle.abort_handle(),
                    },
                );
                None
            }
        };
        if let Some(error) = err {
            let _ = send_event(
                &self.out,
                &self.closed,
                TunnelEvent::Failed {
                    id,
                    error,
                    detail: None,
                },
            )
            .await;
        }
    }
}

impl Drop for SessionTunnels {
    fn drop(&mut self) {
        self.close();
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_conn(
    session_id: u64,
    id: u32,
    host: String,
    port: u16,
    out: Outbox,
    closed: Arc<AtomicBool>,
    conns: Arc<Mutex<HashMap<u32, HostConn>>>,
    mut rx: mpsc::Receiver<Vec<u8>>,
    credit: Arc<AtomicU32>,
    credit_notify: Arc<Notify>,
) {
    let stream = match tokio::time::timeout(
        CONNECT_TIMEOUT,
        TcpStream::connect((host.as_str(), port)),
    )
    .await
    {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            conns.lock().unwrap().remove(&id);
            let error = map_connect_error(&e);
            debug!(session_id, id, %host, port, "tunnel connect failed: {e}");
            let _ = send_event(
                &out,
                &closed,
                TunnelEvent::Failed {
                    id,
                    error,
                    detail: Some(e.to_string()),
                },
            )
            .await;
            return;
        }
        Err(_) => {
            conns.lock().unwrap().remove(&id);
            debug!(session_id, id, %host, port, "tunnel connect timed out");
            let _ = send_event(
                &out,
                &closed,
                TunnelEvent::Failed {
                    id,
                    error: TunnelError::TimedOut,
                    detail: Some("connect timed out".into()),
                },
            )
            .await;
            return;
        }
    };

    let _ = stream.set_nodelay(true);
    info!(session_id, id, %host, port, "tunnel connected");
    if !send_event(&out, &closed, TunnelEvent::Opened { id }).await {
        conns.lock().unwrap().remove(&id);
        return;
    }

    let (mut rd, mut wr) = tokio::io::split(stream);
    let out_rd = out.clone();
    let closed_rd = closed.clone();

    let read_fut = async move {
        let mut buf = vec![0u8; CHUNK];
        loop {
            let avail = loop {
                if closed_rd.load(Ordering::Acquire) {
                    return None;
                }
                let c = credit.load(Ordering::Acquire);
                if c > 0 {
                    break c.min(CHUNK as u32) as usize;
                }
                credit_notify.notified().await;
            };
            match rd.read(&mut buf[..avail]).await {
                Ok(0) => return None,
                Ok(n) => {
                    credit.fetch_sub(n as u32, Ordering::Release);
                    if !send_event(
                        &out_rd,
                        &closed_rd,
                        TunnelEvent::Data {
                            id,
                            data: buf[..n].to_vec(),
                        },
                    )
                    .await
                    {
                        return None;
                    }
                }
                Err(e) => return Some(e.to_string()),
            }
        }
    };

    let out_wr = out.clone();
    let closed_wr = closed.clone();
    let write_fut = async move {
        while let Some(chunk) = rx.recv().await {
            let len = chunk.len();
            if let Err(e) = wr.write_all(&chunk).await {
                return Some(e.to_string());
            }
            if len > 0
                && !send_event(
                    &out_wr,
                    &closed_wr,
                    TunnelEvent::Ack {
                        id,
                        bytes: len as u32,
                    },
                )
                .await
            {
                return None;
            }
        }
        let _ = wr.shutdown().await;
        None
    };

    let detail = tokio::select! {
        r = read_fut => r,
        w = write_fut => w,
    };

    let still_tracked = conns.lock().unwrap().remove(&id).is_some();
    if still_tracked && !closed.load(Ordering::Acquire) {
        let _ = send_event(&out, &closed, TunnelEvent::Closed { id, detail }).await;
    }
}

async fn send_event(out: &Outbox, closed: &AtomicBool, ev: TunnelEvent) -> bool {
    let msg = HostMsg::Tunnel(Some(ev));
    for _ in 0..250 {
        if closed.load(Ordering::Acquire) {
            return false;
        }
        match out.send(&msg) {
            Ok(()) => return true,
            Err(SendError::Full) => tokio::time::sleep(FULL_RETRY).await,
            Err(_) => return false,
        }
    }
    false
}

fn normalize_target_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some("127.0.0.1".into());
    }
    if trimmed.len() > 255 || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    Some(trimmed.to_owned())
}

fn map_connect_error(e: &std::io::Error) -> TunnelError {
    match e.kind() {
        ErrorKind::ConnectionRefused => TunnelError::Refused,
        ErrorKind::TimedOut => TunnelError::TimedOut,
        ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable | ErrorKind::AddrNotAvailable => {
            TunnelError::Unreachable
        }
        _ => TunnelError::Io,
    }
}
