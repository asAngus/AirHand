//! `--agent`：系统服务在控制台会话里以 SYSTEM 身份启动的被控端（见 [`super::service`]）。
//!
//! 和直接运行时进程内的被控端是同一套代码（[`HostService`]），区别只是没有托盘：
//! 状态和命令经命名管道交给各个托盘（[`super::ipc`]）。服务通过全局命名事件通知它退出；
//! 服务进程意外退出时它也退出。

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tracing::{info, warn};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_FAILED,
};
use windows::Win32::System::Threading::{
    CreateMutexW, INFINITE, OpenEventW, OpenProcess, PROCESS_SYNCHRONIZE,
    SYNCHRONIZATION_SYNCHRONIZE, WaitForMultipleObjects,
};
use windows::core::w;

use crate::host::{HostCode, HostService};
use crate::{config, status};

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn open_stop_event(id: u128) -> windows::core::Result<HANDLE> {
    unsafe {
        OpenEventW(
            SYNCHRONIZATION_SYNCHRONIZE,
            false,
            &super::agent_stop_event(id),
        )
    }
}

pub fn run(args: &[String]) -> i32 {
    super::init_debug_logging();
    crate::enable_dpi_awareness();
    // 双显卡电脑上桌面复制要找对显卡：在用到 DXGI 之前
    crate::host::capture::ignore_gpu_preference();

    // 同一时刻只能有一个被控端（服务保证这一点；这里防止手动运行的 --agent 和服务里的同时注册）
    let _single = unsafe {
        match CreateMutexW(None, true, w!("Global\\Airhand.Host")) {
            Ok(h) if GetLastError() != ERROR_ALREADY_EXISTS => h,
            _ => {
                warn!("another Airhand host is already running");
                return 1;
            }
        }
    };

    // 服务给的退出事件、服务进程本身：任何一个有信号就退出
    let mut handles: Vec<HANDLE> = Vec::new();
    if let Some(value) = arg(args, "--stop-id") {
        let Ok(id) = u128::from_str_radix(value, 16) else {
            warn!("invalid service stop event ID");
            return 1;
        };
        match open_stop_event(id) {
            Ok(h) => handles.push(h),
            Err(e) => {
                warn!("can't open the service stop event ({e}), exiting");
                return 1;
            }
        }
    }
    if let Some(pid) = arg(args, "--parent").and_then(|v| v.parse::<u32>().ok()) {
        match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
            Ok(h) => handles.push(h),
            Err(e) => {
                warn!("the service process is gone ({e}), exiting");
                return 1;
            }
        }
    }

    info!(version = config::VERSION, "host started");
    // 安装版的配置文件由这里维护：不存在时按默认配置生成，运行中被删掉了也会重新生成（控制码、我的设备不丢）
    if let Err(e) = config::ensure_file() {
        warn!("can't create config.toml: {e:#}");
    }
    config::keep_file();
    let hub = status::new_hub();
    let host = HostService::start(hub.clone(), HostCode::default());
    let agent = super::ipc::Agent {
        cmds: host.commands(),
        targeted_new_code: Some(host.targeted_new_code()),
        autostart: Arc::new(watch::Sender::new(config::settings().autostart)),
        gate: host.gate().clone(),
    };
    tauri::async_runtime::spawn(super::ipc::serve(hub, agent));
    // 剪贴板里的文件交给托盘（见 super::clip）
    tauri::async_runtime::spawn(super::clip::serve());

    if handles.is_empty() {
        // 手动运行（调试）：一直运行到进程被结束
        loop {
            std::thread::park();
        }
    }
    if unsafe { WaitForMultipleObjects(&handles, false, INFINITE) } == WAIT_FAILED {
        warn!(
            "can't wait for the service stop signal: {}",
            std::io::Error::last_os_error()
        );
    }
    info!("stopping the host");
    // 中止被控端：断开所有会话、关闭到服务器的连接（给 QUIC 一点时间把关闭帧发出去）
    drop(host);
    // 还有远程控制（连着的、断线了在等的）就当它结束了：先锁屏，再恢复本机的显示器（见 host::ending）
    crate::host::ending::shutdown();
    // 虚拟显示器恢复原样：停用它，防窥撤下的本机显示器放回去（服务最多等 5 秒，这里最多等 5 秒）
    crate::host::virtual_display::shutdown();
    std::thread::sleep(Duration::from_millis(300));
    for h in handles {
        unsafe {
            let _ = CloseHandle(h);
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};

    #[test]
    fn agent_stop_signal_is_scoped_to_one_launch_and_can_arrive_before_open() {
        let id = rand::random::<u128>();
        unsafe {
            let service =
                CreateEventW(None, true, false, &super::super::agent_stop_event(id)).unwrap();
            let agent = open_stop_event(id).unwrap();
            assert_eq!(WaitForSingleObject(agent, 0), WAIT_TIMEOUT);
            assert!(open_stop_event(id ^ 1).is_err());
            assert!(SetEvent(agent).is_err());
            SetEvent(service).unwrap();
            let late = open_stop_event(id).unwrap();
            assert_eq!(WaitForSingleObject(agent, 0), WAIT_OBJECT_0);
            assert_eq!(WaitForSingleObject(late, 0), WAIT_OBJECT_0);
            for h in [agent, late, service] {
                CloseHandle(h).unwrap();
            }
        }
    }
}
