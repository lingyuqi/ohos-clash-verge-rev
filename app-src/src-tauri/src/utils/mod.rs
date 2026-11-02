#[cfg(target_os = "macos")]
pub mod connections_stream;
pub mod dirs;
pub mod help;
pub mod init;
// [鸿蒙化] OHOS 匹配 target_os="linux"，但 linux/ 下为桌面专属逻辑
// （NVIDIA dmabuf / Wayland WEBKIT 环境变量、xdg-mime mimeapps 写入）→ 排除 ohos
// （KB: build-fail-ohos-matches-linux-unix-cfg）
#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
pub mod linux;
pub mod network;
pub mod notification;
pub mod resolve;
#[cfg(target_os = "windows")]
pub mod schtasks;
pub mod server;
pub mod singleton;
pub mod speed;
// [鸿蒙化] OHOS 无系统代理 API → sysproxy crate 的打桩垫片（见模块文档）
#[cfg(target_env = "ohos")]
pub mod sysproxy_ohos;
pub mod tmpl;
#[cfg(target_os = "macos")]
pub mod tray_speed;
pub mod window_manager;
pub mod yaml_emitter;
