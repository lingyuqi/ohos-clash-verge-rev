use std::time::Duration;

pub use mihomo::{Mihomo, MihomoContext};
use tauri::{
    Manager, Runtime,
    plugin::{Builder as PluginBuilder, TauriPlugin},
};

mod commands;
mod error;
mod mihomo;
pub mod models;
mod stream;

pub use error::{Error, Result};

use crate::models::Protocol;

/// Extensions to [`tauri::App`], [`tauri::AppHandle`] and [`tauri::Window`] to access the mihomo APIs.
pub trait MihomoExt<R: Runtime> {
    fn mihomo(&self) -> &Mihomo;
}

impl<R: Runtime, T: Manager<R>> crate::MihomoExt<R> for T {
    fn mihomo(&self) -> &Mihomo {
        self.state::<Mihomo>().inner()
    }
}

const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const DOWNLOAD_FILE_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug)]
pub struct Builder {
    protocol: Protocol,
    external_host: Option<String>,
    external_port: Option<u16>,
    secret: Option<String>,
    socket_path: Option<String>,
    request_timeout: Option<Duration>,
    pool_config: Option<IpcPoolConfig>,
}

impl Default for Builder {
    fn default() -> Self {
        Self {
            protocol: Protocol::Http,
            external_host: Some(String::from("127.0.0.1")),
            external_port: Some(9090),
            secret: None,
            socket_path: None,
            request_timeout: Some(DEFAULT_REQUEST_TIMEOUT),
            pool_config: None,
        }
    }
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn protocol(mut self, protocol: Protocol) -> Self {
        self.protocol = protocol;
        self
    }

    pub fn external_host<S: Into<String>>(mut self, external_host: S) -> Self {
        self.external_host = Some(external_host.into());
        self
    }

    pub fn external_port(mut self, external_port: u16) -> Self {
        self.external_port = Some(external_port);
        self
    }

    pub fn secret<S: Into<String>>(mut self, secret: S) -> Self {
        self.secret = Some(secret.into());
        self
    }

    pub fn socket_path<S: Into<String>>(mut self, socket_path: S) -> Self {
        self.socket_path = Some(socket_path.into());
        self
    }

    /// 设置请求超时时间
    ///
    /// 部分需要下载文件的更新/升级 API 方法固定超时时间为 60 秒。 例如更新 geo、更新 ui、升级内核方法
    pub fn request_timeout(mut self, request_timeout: Duration) -> Self {
        self.request_timeout = Some(request_timeout);
        self
    }

    /// [鸿蒙化兼容层] 设置 IPC 连接池配置
    ///
    /// 上游 clash-verge v2.5.2 使用了带 IPC 连接池的新版插件 API（`pool_config`/
    /// `IpcPoolConfigBuilder`/`RejectPolicy`）。本地化的 0.5.x 插件为单一持久
    /// `reqwest::Client`（内部已有连接复用），无独立连接池实现。此处接收并记录配置
    /// 但行为等价于单客户端，保证主应用 API 兼容、可编译、语义安全。
    pub fn pool_config(mut self, pool_config: IpcPoolConfig) -> Self {
        self.pool_config = Some(pool_config);
        self
    }

    pub fn build<R: Runtime>(self) -> TauriPlugin<R> {
        let protocol = self.protocol;
        let external_host = self.external_host;
        let external_port = self.external_port;
        let secret = self.secret;
        let socket_path = self.socket_path;
        let request_timeout = self.request_timeout.unwrap_or(DEFAULT_REQUEST_TIMEOUT);
        // [鸿蒙化兼容层] pool_config 仅记录不生效（单客户端已内建连接复用）
        if let Some(pool) = self.pool_config {
            log::debug!("IpcPoolConfig received but ignored (single-client backend): {pool:?}");
        }

        PluginBuilder::new("mihomo")
            .invoke_handler(tauri::generate_handler![
                commands::update_controller,
                commands::update_secret,
                commands::get_version,
                commands::flush_fakeip,
                commands::flush_dns,
                // connections
                commands::get_connections,
                commands::close_all_connections,
                commands::close_connection,
                // groups
                commands::get_groups,
                commands::get_group_by_name,
                commands::delay_group,
                // providers
                commands::get_proxy_providers,
                commands::get_proxy_provider_by_name,
                commands::update_proxy_provider,
                commands::healthcheck_proxy_provider,
                commands::healthcheck_node_in_provider,
                // proxies
                commands::get_proxies,
                commands::get_proxy_by_name,
                commands::select_node_for_group,
                commands::unfixed_proxy,
                commands::delay_proxy_by_name,
                // rules
                commands::get_rules,
                commands::get_rule_providers,
                commands::update_rule_provider,
                // runtime config
                commands::get_base_config,
                commands::reload_config,
                commands::patch_base_config,
                commands::update_geo,
                commands::restart,
                // upgrade
                commands::upgrade_core,
                commands::upgrade_ui,
                commands::upgrade_geo,
                // ws
                commands::ws_traffic,
                commands::ws_memory,
                commands::ws_connections,
                commands::ws_logs,
                commands::ws_disconnect,
                commands::clear_all_ws_connections,
            ])
            .setup(move |app, _api| {
                let client = MihomoContext::build_client(&protocol, socket_path.as_deref())?;
                let ctx = MihomoContext::new(
                    protocol,
                    external_host,
                    external_port,
                    secret,
                    socket_path,
                    request_timeout,
                    client,
                );
                let mihomo = Mihomo::new(ctx);
                mihomo.start_ws_connections_watcher();

                app.manage(mihomo);

                Ok(())
            })
            .build()
    }
}

// ===================== [鸿蒙化兼容层] IPC 连接池 API =====================
// 上游 clash-verge v2.5.2 引用了新版插件的 IPC 连接池类型；本地化 0.5.x 无池实现，
// 以下为类型级兼容垫片：配置被接收/记录但不改变单客户端行为（语义降级点，已记录到
// 主工程 OHOS_MIGRATION_LOG.md）。

/// IPC 连接池满载时的拒绝策略（兼容占位，当前实现无池、不生效）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RejectPolicy {
    /// 等待空闲连接
    #[default]
    Wait,
    /// 直接丢弃请求
    Drop,
    /// 直接返回错误
    Fail,
}

/// IPC 连接池配置（兼容占位）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcPoolConfig {
    pub min_connections: u32,
    pub max_connections: u32,
    pub idle_timeout: Duration,
    pub health_check_interval: Duration,
    pub reject_policy: RejectPolicy,
}

impl Default for IpcPoolConfig {
    fn default() -> Self {
        Self {
            min_connections: 1,
            max_connections: 8,
            idle_timeout: Duration::from_secs(60),
            health_check_interval: Duration::from_secs(60),
            reject_policy: RejectPolicy::default(),
        }
    }
}

/// [`IpcPoolConfig`] 构建器（兼容占位）
#[derive(Debug, Clone, Default)]
pub struct IpcPoolConfigBuilder {
    config: IpcPoolConfig,
}

impl IpcPoolConfigBuilder {
    pub fn new() -> Self {
        Self {
            config: IpcPoolConfig::default(),
        }
    }

    pub fn min_connections(mut self, min_connections: u32) -> Self {
        self.config.min_connections = min_connections;
        self
    }

    pub fn max_connections(mut self, max_connections: u32) -> Self {
        self.config.max_connections = max_connections;
        self
    }

    pub fn idle_timeout(mut self, idle_timeout: Duration) -> Self {
        self.config.idle_timeout = idle_timeout;
        self
    }

    pub fn health_check_interval(mut self, health_check_interval: Duration) -> Self {
        self.config.health_check_interval = health_check_interval;
        self
    }

    pub fn reject_policy(mut self, reject_policy: RejectPolicy) -> Self {
        self.config.reject_policy = reject_policy;
        self
    }

    pub fn build(self) -> IpcPoolConfig {
        self.config
    }
}
