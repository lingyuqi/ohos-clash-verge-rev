//! [鸿蒙化] `core::tray` 的 OHOS 打桩实现（C 阶段）。
//!
//! 鸿蒙端 tauri 未启用 tray-icon 能力（无系统托盘），整模块打桩：
//! 所有菜单/图标/提示/速率任务更新均为 no-op 并返回成功，保证调用点
//! （feat/config、cmd/profile、cmd/proxy、module/lightweight、utils/resolve 等）
//! 签名不变、可编译、调用不 panic。
//!
//! 语义降级点已登记至 OHOS_MIGRATION_LOG.md：托盘菜单、托盘图标、托盘速率显示
//! 在鸿蒙上全部不可见（前端如依赖托盘状态展示需自行降级）。
// 打桩 API 保留桌面版全部签名，部分成员在 ohos 无调用方属预期
#![allow(dead_code)]

use crate::{config::IVerge, singleton};
use anyhow::Result;
use clash_verge_logging::{Type, logging};

pub struct Tray;

impl Tray {
    fn new() -> Self {
        Self
    }

    pub async fn init(&self) -> Result<()> {
        logging!(warn, Type::Tray, "[OHOS stub] 鸿蒙无系统托盘，跳过托盘初始化");
        Ok(())
    }

    pub async fn update_click_behavior(&self) -> Result<()> {
        Ok(())
    }

    pub async fn update_menu(&self) -> Result<()> {
        Ok(())
    }

    pub async fn update_icon(&self, _verge: &IVerge) -> Result<()> {
        Ok(())
    }

    pub async fn update_tooltip(&self) -> Result<()> {
        Ok(())
    }

    pub async fn update_part(&self) -> Result<()> {
        Ok(())
    }

    pub async fn update_menu_and_icon(&self) {
        // no-op
    }

    pub fn update_speed_task(&self, _enable_tray_speed: bool) {
        // no-op：鸿蒙无托盘速率显示
    }
}

singleton!(Tray, TRAY);
