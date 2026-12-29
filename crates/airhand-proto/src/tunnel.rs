//! 端口映射 / 端口转发：在控制端本地监听 TCP 端口，经加密会话转发到被控端可访问的目标主机与端口。
//!
//! 每条代理连接用控制端分配的 `id: u32` 区分，带 [`WINDOW`] 字节滑动流量控制窗口。
//! 所有控制、数据与关闭消息都走控制通道，保证单连接内严格的创建/数据/关闭顺序，并在直连通着时自动走直连。

use minicbor::{Decode, Encode};

use crate::cbor::open_enum;

/// 单个会话最多同时打开的转发连接数
pub const MAX_TUNNELS: usize = 64;
/// 单条 [`TunnelRequest::Data`] / [`TunnelEvent::Data`] 的最大负载（32 KiB，远小于控制通道单帧上限）
pub const CHUNK: usize = 32 * 1024;
/// 单条连接的单向流控窗口（256 KiB）
pub const WINDOW: u32 = 256 * 1024;

open_enum! {
    /// 远端建连失败的原因
    pub enum TunnelError {
        /// 被控端未允许端口映射 / 远程功能被关闭
        Unavailable = 0 => "unavailable",
        /// 目标主机名或端口无效
        InvalidTarget = 1 => "invalidTarget",
        /// 同时打开的连接数已达 [`MAX_TUNNELS`]
        TooMany = 2 => "tooMany",
        /// 目标端口拒绝连接（目标服务未启动等）
        Refused = 3 => "refused",
        /// 连接目标端口超时
        TimedOut = 4 => "timedOut",
        /// 目标主机不可达或域名解析失败
        Unreachable = 5 => "unreachable",
        /// 其它网络 I/O 错误
        Io = 6 => "io",
    }
}

/// 控制端 → 被控端（包在 [`crate::session::ControllerMsg::Tunnel`] 里）。编号稳定，不能复用
#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub enum TunnelRequest {
    /// 请求被控端连往 `host:port`
    #[n(0)]
    Open {
        #[n(0)]
        id: u32,
        #[n(1)]
        host: String,
        #[n(2)]
        port: u16,
    },
    /// 本地读取到的数据块（最多 [`CHUNK`] 字节）
    #[n(1)]
    Data {
        #[n(0)]
        id: u32,
        #[cbor(n(1), with = "minicbor::bytes")]
        data: Vec<u8>,
    },
    /// 控制端已把 `bytes` 字节写进本地 TCP socket，补充发送额度
    #[n(2)]
    Ack {
        #[n(0)]
        id: u32,
        #[n(1)]
        bytes: u32,
    },
    /// 控制端关掉了本地 socket 或移除了映射规则
    #[n(3)]
    Close {
        #[n(0)]
        id: u32,
    },
}

/// 被控端 → 控制端（包在 [`crate::session::HostMsg::Tunnel`] 里）。编号稳定，不能复用
#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub enum TunnelEvent {
    /// 被控端成功连上 `host:port`
    #[n(0)]
    Opened {
        #[n(0)]
        id: u32,
    },
    /// 被控端连不上目标地址
    #[n(1)]
    Failed {
        #[n(0)]
        id: u32,
        #[n(1)]
        error: TunnelError,
        #[n(2)]
        detail: Option<String>,
    },
    /// 远端服务返回的数据块（最多 [`CHUNK`] 字节）
    #[n(2)]
    Data {
        #[n(0)]
        id: u32,
        #[cbor(n(1), with = "minicbor::bytes")]
        data: Vec<u8>,
    },
    /// 被控端已把 `bytes` 字节写进目标 TCP socket，补充发送额度
    #[n(3)]
    Ack {
        #[n(0)]
        id: u32,
        #[n(1)]
        bytes: u32,
    },
    /// 远端 socket 到达 EOF 或断开
    #[n(4)]
    Closed {
        #[n(0)]
        id: u32,
        #[n(1)]
        detail: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{ControllerMsg, HostMsg};

    #[test]
    fn tunnel_messages_roundtrip() {
        let reqs = [
            TunnelRequest::Open {
                id: 1,
                host: "127.0.0.1".into(),
                port: 5900,
            },
            TunnelRequest::Data {
                id: 1,
                data: b"RFB 003.008\n".to_vec(),
            },
            TunnelRequest::Ack { id: 1, bytes: 12 },
            TunnelRequest::Close { id: 1 },
        ];
        for r in reqs {
            let msg = ControllerMsg::Tunnel(Some(r.clone()));
            let enc = minicbor::to_vec(&msg).unwrap();
            let dec: ControllerMsg = minicbor::decode(&enc).unwrap();
            match dec {
                ControllerMsg::Tunnel(Some(got)) => assert_eq!(got, r),
                other => panic!("unexpected: {other:?}"),
            }
        }

        let evs = [
            TunnelEvent::Opened { id: 2 },
            TunnelEvent::Failed {
                id: 3,
                error: TunnelError::Refused,
                detail: Some("connection refused".into()),
            },
            TunnelEvent::Data {
                id: 2,
                data: vec![1, 2, 3, 4],
            },
            TunnelEvent::Ack { id: 2, bytes: 4 },
            TunnelEvent::Closed {
                id: 2,
                detail: None,
            },
        ];
        for e in evs {
            let msg = HostMsg::Tunnel(Some(e.clone()));
            let enc = minicbor::to_vec(&msg).unwrap();
            let dec: HostMsg = minicbor::decode(&enc).unwrap();
            match dec {
                HostMsg::Tunnel(Some(got)) => assert_eq!(got, e),
                other => panic!("unexpected: {other:?}"),
            }
        }
    }
}
