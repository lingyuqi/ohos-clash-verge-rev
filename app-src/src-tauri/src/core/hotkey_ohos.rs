//! [鸿蒙化] `core::hotkey` 的 OHOS 打桩实现（C 阶段）。
//!
//! 全局热键依赖 tauri-plugin-global-shortcut（桌面窗口系统能力），鸿蒙端该插件
//! 已被裁剪，整模块打桩：init/update/reset 均为 no-op 并返回成功，
//! 调用点（utils/resolve::init_hotkey、feat/config、lib.rs 事件处理）签名不变。
//!
//! 语义降级点已登记至 OHOS_MIGRATION_LOG.md：鸿蒙上全局热键不可用，
//! 前端热键设置保存的配置不生效。
// 打桩 API 保留桌面版全部签名，部分成员在 ohos 无调用方属预期
#![allow(dead_code)]

use crate::singleton;
use anyhow::Result;
use clash_verge_logging::{Type, logging};
use smartstring::alias::String;

pub struct Hotkey;

impl Hotkey {
    fn new() -> Self {
        Self
    }

    pub async fn init(&self, _skip: bool) -> Result<()> {
        logging!(warn, Type::Hotkey, "[OHOS stub] 鸿蒙无全局热键能力，init 跳过");
        Ok(())
    }

    pub fn reset(&self) -> Result<()> {
        Ok(())
    }

    pub async fn register(&self, _hotkey: &str, _func: &str) -> Result<()> {
        Ok(())
    }

    pub fn unregister(&self, _hotkey: &str) -> Result<()> {
        Ok(())
    }

    /// 仅接受配置，不注册任何系统热键（no-op）
    pub async fn update(&self, _new_hotkeys: Vec<String>) -> Result<()> {
        logging!(warn, Type::Hotkey, "[OHOS stub] 鸿蒙无全局热键能力，update 跳过");
        Ok(())
    }
}

singleton!(Hotkey, INSTANCE);
