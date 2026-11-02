//! [鸿蒙化] `core::updater`（SilentUpdater）的 OHOS 打桩实现（C 阶段）。
//!
//! 应用自更新依赖 tauri-plugin-updater（桌面安装包替换/重启机制），鸿蒙端走
//! 应用市场更新，插件已裁剪，整模块打桩：
//! - `try_install_on_startup` 恒为 false（无缓存更新可安装）
//! - `start_background_check` no-op（不检查、不下载）
//!
//! 语义降级点已登记至 OHOS_MIGRATION_LOG.md：鸿蒙上应用内静默更新不可用。
// 打桩 API 保留桌面版全部签名，部分成员在 ohos 无调用方属预期
#![allow(dead_code)]

use crate::singleton;
use clash_verge_logging::{Type, logging};

pub struct SilentUpdater;

impl SilentUpdater {
    fn new() -> Self {
        Self
    }

    pub fn is_update_ready(&self) -> bool {
        false
    }

    pub async fn try_install_on_startup(&self, _app_handle: &tauri::AppHandle) -> bool {
        logging!(warn, Type::Setup, "[OHOS stub] 鸿蒙无应用内更新器，跳过启动期更新安装");
        false
    }

    pub async fn start_background_check(&self, _app_handle: tauri::AppHandle) {
        logging!(warn, Type::Setup, "[OHOS stub] 鸿蒙无应用内更新器，跳过后台更新检查");
    }
}

singleton!(SilentUpdater, SILENT_UPDATER);
