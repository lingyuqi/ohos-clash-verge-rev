pub mod autostart;
pub mod backup;
pub mod handle;
// [鸿蒙化] hotkey/service/tray/updater 依赖桌面专属能力（global-shortcut 插件、
// 特权系统服务、tray-icon、updater 插件），OHOS 侧整体替换为打桩模块（#[path] 换文件，
// 公共 API 签名不变，调用点零改动）。详见各 *_ohos.rs 文件头注释与 OHOS_MIGRATION_LOG.md。
#[cfg(not(target_env = "ohos"))]
pub mod hotkey;
#[cfg(target_env = "ohos")]
#[path = "hotkey_ohos.rs"]
pub mod hotkey;
pub mod logger;
pub mod manager;
// [鸿蒙化] Phase 2：dlopen 绑定 libmihomo_ohos.so（内核库模式，仅 ohos 编译）
#[cfg(target_env = "ohos")]
pub mod mihomo_ohos;
mod notification;
#[cfg(not(target_env = "ohos"))]
pub mod service;
#[cfg(target_env = "ohos")]
#[path = "service_ohos.rs"]
pub mod service;
pub mod sysopt;
pub mod timer;
#[cfg(not(target_env = "ohos"))]
pub mod tray;
#[cfg(target_env = "ohos")]
#[path = "tray_ohos.rs"]
pub mod tray;
#[cfg(not(target_env = "ohos"))]
pub mod updater;
#[cfg(target_env = "ohos")]
#[path = "updater_ohos.rs"]
pub mod updater;
pub mod validate;
// [鸿蒙化] Phase 3：VPN TUN fd 跨进程中继（unix socket + SCM_RIGHTS，仅 ohos 编译）
#[cfg(target_env = "ohos")]
pub mod vpn_bridge;
pub mod win_uwp;

pub use self::{manager::CoreManager, timer::Timer, updater::SilentUpdater};
