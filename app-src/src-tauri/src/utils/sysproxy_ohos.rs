//! [鸿蒙化] `sysproxy` crate 的 OHOS 打桩垫片。
//!
//! 鸿蒙沙箱内无系统代理设置 API（桌面 sysproxy 走 gsettings/WinINET/SCPreferences）。
//! 本垫片提供与 sysproxy-rs 同名同形的类型与方法，引用点（core/sysopt.rs、
//! cmd/network.rs、utils/network.rs）通过
//! `#[cfg(target_env = "ohos")] use crate::utils::sysproxy_ohos as sysproxy;`
//! 无缝替换，桌面代码路径不变。
//!
//! # v6 修正（2026-09-11 真机问题："系统代理开关点击后自动关闭"）
//!
//! v1 打桩：set 视为成功（no-op）、get 恒返回"未启用"。但前端系统代理开关显示的是
//! OS 实际状态 indicator（`use-system-proxy-state.ts`：`sysproxy?.enable` 且
//! `server === host:port`），patch 成功后 revalidate 读回 false → 开关弹回"关"。
//!
//! v6：**进程内镜像** —— set 记录到 static，get 返回镜像：
//! - UI 开 → update_sysproxy → set(enable=true) 记录 → 前端读回 true → 开关保持亮
//! - UI 关 → set(enable=false) 记录 → 读回 false → 正常关闭
//! - 应用重启 → `resolve::init_system_proxy()` 按 verge 配置重放 set → 镜像恢复
//! - `utils/network.rs` 的 `ProxyType::System` 同步恢复正确语义
//!   （enable=true 时订阅更新等应用请求经 127.0.0.1:7897）
//!
//! 语义不变（已登记 OHOS_MIGRATION_LOG.md 降级点）：OHOS 上该开关**不产生系统级
//! 代理效果**（无 OS API），仅为应用内状态；整机代理请用 TUN 模式。

use anyhow::Result;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Sysproxy {
    pub host: String,
    pub bypass: String,
    pub port: u16,
    pub enable: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Autoproxy {
    pub url: String,
    pub enable: bool,
}

/// 进程内镜像：最后一次 set 的状态（应用启动时由 init_system_proxy 重放恢复）
static LAST_SYSPROXY: Mutex<Option<Sysproxy>> = Mutex::new(None);
static LAST_AUTOPROXY: Mutex<Option<Autoproxy>> = Mutex::new(None);

impl Sysproxy {
    /// OHOS：返回进程内镜像（未 set 过 → 未启用默认值）
    pub fn get_system_proxy() -> Result<Sysproxy> {
        Ok(LAST_SYSPROXY
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_default())
    }

    /// OHOS：无系统代理 API，记录到进程内镜像（见模块头 v6 说明）
    pub fn set_system_proxy(&self) -> Result<()> {
        log::warn!(
            "[OHOS stub] set_system_proxy recorded (enable={}, {}:{}) — no OS-level effect",
            self.enable,
            self.host,
            self.port
        );
        *LAST_SYSPROXY.lock().unwrap() = Some(self.clone());
        Ok(())
    }
}

impl Autoproxy {
    /// OHOS：返回进程内镜像（未 set 过 → 未启用默认值）
    pub fn get_auto_proxy() -> Result<Autoproxy> {
        Ok(LAST_AUTOPROXY
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_default())
    }

    /// OHOS：无 PAC API，记录到进程内镜像
    pub fn set_auto_proxy(&self) -> Result<()> {
        log::warn!(
            "[OHOS stub] set_auto_proxy recorded (enable={}, {}) — no OS-level effect",
            self.enable,
            self.url
        );
        *LAST_AUTOPROXY.lock().unwrap() = Some(self.clone());
        Ok(())
    }
}

#[derive(Debug, PartialEq, Clone)]
pub enum GuardType {
    None,
    Sysproxy(Sysproxy),
    Autoproxy(Autoproxy),
}

/// 代理守护监控（OHOS：no-op，不启动后台线程）
pub struct GuardMonitor {
    guard_type: GuardType,
    interval: Duration,
}

impl GuardMonitor {
    pub fn new(guard_type: GuardType, interval: Duration) -> Self {
        Self { guard_type, interval }
    }

    pub fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    pub fn set_guard_type(&mut self, guard_type: GuardType) {
        self.guard_type = guard_type;
    }

    pub fn start(&self) -> bool {
        log::warn!("[OHOS stub] GuardMonitor::start no-op（interval={:?}）", self.interval);
        false
    }

    pub fn stop(&self) {
        // no-op
    }
}
