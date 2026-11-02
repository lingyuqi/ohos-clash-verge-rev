#[cfg(target_os = "windows")]
use crate::utils::schtasks;
use crate::config::Config;
// [鸿蒙化] Handle 仅被 windows / 桌面 unix 分支使用（ohos 打桩分支不引用）
#[cfg(not(target_env = "ohos"))]
use crate::core::handle::Handle;
use anyhow::Result;
// [鸿蒙化] OHOS 无开机自启能力（tauri-plugin-autostart 已裁剪），
// 原 not(windows) 分支收窄为 not(windows) && not(ohos)，并新增 ohos no-op 分支
#[cfg(all(not(target_os = "windows"), not(target_env = "ohos")))]
use clash_verge_logging::logging_error;
use clash_verge_logging::{Type, logging};
#[cfg(all(not(target_os = "windows"), not(target_env = "ohos")))]
use tauri_plugin_autostart::ManagerExt as _;
#[cfg(target_os = "windows")]
use tauri_plugin_clash_verge_sysinfo::is_current_app_handle_admin;

pub async fn update_launch() -> Result<()> {
    let enable_auto_launch = { Config::verge().await.latest_arc().enable_auto_launch };
    let is_enable = enable_auto_launch.unwrap_or(false);
    logging!(info, Type::System, "Setting auto-launch enabled state to: {is_enable}");

    #[cfg(target_os = "windows")]
    {
        let is_admin = is_current_app_handle_admin(Handle::app_handle());
        schtasks::set_auto_launch(is_enable, is_admin).await?;
    }

    #[cfg(all(not(target_os = "windows"), not(target_env = "ohos")))]
    {
        let app_handle = Handle::app_handle();
        let autostart_manager = app_handle.autolaunch();
        if is_enable {
            logging_error!(Type::System, "{:?}", autostart_manager.enable());
        } else {
            logging_error!(Type::System, "{:?}", autostart_manager.disable());
        }
    }

    // [鸿蒙化] OHOS 打桩：自启配置仅落盘，不产生系统级效果（语义降级点）
    #[cfg(target_env = "ohos")]
    {
        logging!(warn, Type::System, "[OHOS stub] 开机自启在鸿蒙不可用，仅记录配置: {is_enable}");
    }

    Ok(())
}

pub fn get_launch_status() -> Result<bool> {
    #[cfg(target_os = "windows")]
    {
        let enabled = schtasks::is_auto_launch_enabled();
        if let Ok(status) = enabled {
            logging!(info, Type::System, "Auto-launch status (scheduled task): {status}");
        }
        enabled
    }

    #[cfg(all(not(target_os = "windows"), not(target_env = "ohos")))]
    {
        let app_handle = Handle::app_handle();
        let autostart_manager = app_handle.autolaunch();
        match autostart_manager.is_enabled() {
            Ok(status) => {
                logging!(info, Type::System, "Auto-launch status: {status}");
                Ok(status)
            }
            Err(e) => {
                logging!(error, Type::System, "Failed to get auto-launch status: {e}");
                Err(anyhow::anyhow!("Failed to get auto-launch status: {}", e))
            }
        }
    }

    // [鸿蒙化] OHOS 打桩：自启状态恒为未启用
    #[cfg(target_env = "ohos")]
    {
        Ok(false)
    }
}
