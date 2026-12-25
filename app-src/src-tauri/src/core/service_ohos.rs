//! [鸿蒙化] `core::service` 的 OHOS 打桩实现（C 阶段）。
//!
//! 桌面端服务模式依赖特权后台服务（systemd / Windows Service / launchd）与
//! `clash_verge_service_ipc` 的凭据会话 API；鸿蒙沙箱内无对应能力，整模块打桩：
//! - 状态查询：IPC 路径恒为不存在、服务恒不可用（Unavailable）
//! - 操作类（安装/卸载/重装/修复/起停核心）：返回明确错误信息，不 panic
//! - 日志读取：返回空列表
//!
//! 公共 API 签名与桌面版保持一致，调用点无需改动。
//! 语义降级点已登记至 OHOS_MIGRATION_LOG.md。
// 打桩 API 保留桌面版全部签名/枚举变体，部分成员在 ohos 无调用方属预期
#![allow(dead_code)]

use anyhow::{Result, bail};
use clash_verge_logging::{Type, logging};
use compact_str::CompactString;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::sync::Notify;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceStatus {
    Ready,
    NeedsReinstall,
    InstallRequired,
    UninstallRequired,
    ReinstallRequired,
    ForceReinstallRequired,
    Unavailable(String),
}

pub struct ServiceManager {
    status: Mutex<ServiceStatus>,
    operation_running: AtomicBool,
    operation_done: Notify,
}

impl ServiceManager {
    pub const fn config() -> clash_verge_service_ipc::IpcConfig {
        clash_verge_service_ipc::IpcConfig {
            default_timeout: Duration::from_millis(150),
            retry_delay: Duration::from_millis(250),
            max_retries: 20,
        }
    }

    pub async fn init(&self) -> Result<()> {
        logging!(warn, Type::Service, "[OHOS stub] 服务模式在鸿蒙不可用，init 跳过");
        bail!("service mode is unavailable on HarmonyOS")
    }

    pub async fn current(&self) -> ServiceStatus {
        // 等待正在进行的操作结束（打桩实现中不会有操作，保持与桌面一致的语义）
        while self.operation_running.load(Ordering::Acquire) {
            self.operation_done.notified().await;
        }
        self.status.lock().clone()
    }

    pub async fn refresh(&self) -> Result<()> {
        logging!(warn, Type::Service, "[OHOS stub] 服务模式在鸿蒙不可用，refresh 跳过");
        *self.status.lock() = ServiceStatus::Unavailable("service mode is unavailable on HarmonyOS".into());
        Ok(())
    }

    pub async fn handle_service_status(&self, status: ServiceStatus) -> Result<()> {
        logging!(
            warn,
            Type::Service,
            "[OHOS stub] 服务模式在鸿蒙不可用，忽略操作请求: {status:?}"
        );
        bail!("service mode is unavailable on HarmonyOS")
    }
}

pub static SERVICE_MANAGER: Lazy<ServiceManager> = Lazy::new(|| ServiceManager {
    status: Mutex::new(ServiceStatus::Unavailable("Need Checks".into())),
    operation_running: AtomicBool::new(false),
    operation_done: Notify::new(),
});

/// 检查"服务"是否可用（OHOS 语义重载：TUN 可用性来源 = VPN Extension fd 注入链路）
///
/// 前端 use-system-state 以 `isAdminMode || isServiceOk` 判定 `isTunModeAvailable`；
/// 若此处恒 Err，前端会把 TUN 开关自动关闭并提示"需要服务模式"。Phase 3 已实证
/// fd 注入链路可用（VpnExtAbility → SCM_RIGHTS → StartConfigFileWithTunFd），
/// 故返回 Ok：让 TUN 开关保持可用。真正的"服务模式"（install_service 等）仍恒不可用。
pub async fn is_service_available() -> Result<()> {
    Ok(())
}

pub fn is_service_ipc_path_exists() -> bool {
    false
}

pub(super) async fn run_core_by_service(_config_file: &PathBuf) -> Result<()> {
    logging!(warn, Type::Service, "[OHOS stub] run_core_by_service 不可用");
    bail!("service mode is unavailable on HarmonyOS")
}

pub(super) async fn stop_core_by_service() -> Result<()> {
    logging!(warn, Type::Service, "[OHOS stub] stop_core_by_service 视为成功（无服务内核）");
    Ok(())
}

pub(super) async fn get_clash_logs_by_service() -> Result<Vec<CompactString>> {
    logging!(warn, Type::Service, "[OHOS stub] get_clash_logs_by_service 返回空列表");
    Ok(Vec::new())
}
