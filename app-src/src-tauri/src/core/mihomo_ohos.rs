//! [鸿蒙化] Phase 2（B 阶段）：`dlopen` 动态绑定 `libmihomo_ohos.so`（mihomo 内核库模式）。
//!
//! ## 设计要点
//! - **dlopen 而非链接期依赖**：`libapp_lib.so` 链接期不依赖 libmihomo，运行时经
//!   `libloading`（依赖树已有 0.9，napi-sys-ohos 传递依赖）加载：
//!   1. `LIBMIHOMO_PATH` 环境变量指定的绝对路径（开发调试）；
//!   2. `dlopen("libmihomo_ohos.so")`——OHOS 应用 linker namespace 会从 HAP `libs/arm64-v8a`
//!      目录解析该 soname。
//! - **加载失败不 panic**：`lib()` 返回 `Err`，上层把内核状态标记为不可用
//!   （`get_running_mode`=NotRunning、start/stop 返回明确错误串），应用继续运行。
//! - **全局单例**：`OnceLock`（成功与失败都缓存，避免重复 dlopen）。函数指针与
//!   `Library` 句柄同结构体持有且进程生命周期内永不 Drop（不 dlclose），
//!   因此裸函数指针的存储是安全的。
//!
//! ## C API 返回值约定（openharmony_bridge/main.go 已确认）
//! - `int` 返回：**0 = 成功，负数 = 失败**（失败详情经 `MihomoOhosLastError` 读取；
//!   个别返回码有专属语义：GracefulStop `-2` = 重载超时（内部已置 stopped）、
//!   SelectProxy `-1..-5` = 参数/状态/组/选择错误、EnableProtectHook `-1` = 未设桥接
//!   函数、`-2` = 未运行或无 TUN fd）。
//! - `MihomoOhosPing` 恒返回 `404`（bridge 的存活标记，非错误码）。
//! - `MihomoOhosIsRunning` 返回 `1`（运行中）/ `0`（未运行）。
//! - `char*` 返回：调用方必须用 `MihomoOhosFreeCString` 释放（本模块 `owned_string` 统一处理）。
//!
//! 相关语义降级/风险登记见 OHOS_MIGRATION_LOG.md「Phase 2（B 阶段）Rust 集成」。

// 桥接层保留 libmihomo 完整 C API 的安全包装（ping/start_config/延迟测试/流量统计/
// protect hook 等部分成员 Phase 2 暂无调用方，属预期——Phase 3 TUN 与诊断功能使用）
#![allow(dead_code)]

use anyhow::{Result, anyhow};
use clash_verge_logging::{Type, logging};
use libloading::Library;
use std::ffi::{CStr, CString, OsString, c_char, c_int, c_void};
use std::sync::OnceLock;

/// 默认 soname：OHOS 应用 linker namespace 从 HAP libs 目录解析
const LIB_SONAME: &str = "libmihomo_ohos.so";
/// 开发调试用：绝对路径覆盖（如 hdc push 到沙箱后的路径）
const LIB_PATH_ENV: &str = "LIBMIHOMO_PATH";

// ============ C 函数指针类型别名（全部 cdecl） ============

type FnVersion = unsafe extern "C" fn() -> *mut c_char;
type FnPing = unsafe extern "C" fn() -> c_int;
type FnIsRunning = unsafe extern "C" fn() -> c_int;
type FnStartConfig = unsafe extern "C" fn(home: *const c_char, config: *const c_char, len: c_int) -> c_int;
type FnStartConfigFile = unsafe extern "C" fn(home: *const c_char, path: *const c_char) -> c_int;
type FnStartConfigFileWithTunFd = unsafe extern "C" fn(home: *const c_char, path: *const c_char, fd: c_int) -> c_int;
type FnStop = unsafe extern "C" fn() -> c_int;
type FnGracefulStop = unsafe extern "C" fn() -> c_int;
type FnSelectProxy = unsafe extern "C" fn(group: *const c_char, node: *const c_char) -> c_int;
type FnProxyDelay = unsafe extern "C" fn(node: *const c_char, url: *const c_char, timeout_ms: c_int) -> *mut c_char;
type FnGroupDelay = unsafe extern "C" fn(group: *const c_char, url: *const c_char, timeout_ms: c_int) -> *mut c_char;
type FnValidateConfig = unsafe extern "C" fn(content: *const c_char) -> *mut c_char;
type FnTrafficStats = unsafe extern "C" fn() -> *mut c_char;
type FnStartTrafficStatsWriter = unsafe extern "C" fn(path: *const c_char) -> c_int;
type FnStopTrafficStatsWriter = unsafe extern "C" fn() -> c_int;
type FnLastError = unsafe extern "C" fn() -> *mut c_char;
type FnTunStatus = unsafe extern "C" fn() -> *mut c_char;
type FnFreeCString = unsafe extern "C" fn(s: *mut c_char);
type FnSetProtectBridge = unsafe extern "C" fn(f: *mut c_void);
type FnEnableProtectHook = unsafe extern "C" fn() -> c_int;
type FnDisableProtectHook = unsafe extern "C" fn() -> c_int;

/// 已加载的 libmihomo_ohos.so 及其全部导出函数指针。
///
/// `_lib` 必须与函数指针同结构体持有且**永不 Drop**（全局单例、进程生命周期），
/// 否则 dlclose 后函数指针悬垂。
pub struct MihomoLib {
    _lib: Library,
    version: FnVersion,
    ping: FnPing,
    is_running: FnIsRunning,
    start_config: FnStartConfig,
    start_config_file: FnStartConfigFile,
    start_config_file_with_tun_fd: FnStartConfigFileWithTunFd,
    stop: FnStop,
    graceful_stop: FnGracefulStop,
    select_proxy: FnSelectProxy,
    proxy_delay: FnProxyDelay,
    group_delay: FnGroupDelay,
    validate_config: FnValidateConfig,
    traffic_stats: FnTrafficStats,
    start_traffic_stats_writer: FnStartTrafficStatsWriter,
    stop_traffic_stats_writer: FnStopTrafficStatsWriter,
    last_error: FnLastError,
    /// v7：可选符号（旧版 so 未导出时不致命，诊断降级为空串）
    tun_status: Option<FnTunStatus>,
    free_cstring: FnFreeCString,
    set_protect_bridge: FnSetProtectBridge,
    enable_protect_hook: FnEnableProtectHook,
    disable_protect_hook: FnDisableProtectHook,
}

// Library 是 Send+Sync（libloading 显式实现），裸函数指针亦 Send+Sync。
unsafe impl Send for MihomoLib {}
unsafe impl Sync for MihomoLib {}

macro_rules! load_sym {
    ($lib:expr, $name:literal) => {{
        // libloading 0.9 的 get 接受 &str 并自动补 NUL 终结符
        let sym = unsafe { $lib.get($name) }.map_err(|e| format!("symbol {} missing: {e}", $name))?;
        *sym
    }};
}

impl MihomoLib {
    fn load_from(lib: Library) -> Result<Self, String> {
        Ok(Self {
            version: load_sym!(lib, "MihomoOhosVersion"),
            ping: load_sym!(lib, "MihomoOhosPing"),
            is_running: load_sym!(lib, "MihomoOhosIsRunning"),
            start_config: load_sym!(lib, "MihomoOhosStartConfig"),
            start_config_file: load_sym!(lib, "MihomoOhosStartConfigFile"),
            start_config_file_with_tun_fd: load_sym!(lib, "MihomoOhosStartConfigFileWithTunFd"),
            stop: load_sym!(lib, "MihomoOhosStop"),
            graceful_stop: load_sym!(lib, "MihomoOhosGracefulStop"),
            select_proxy: load_sym!(lib, "MihomoOhosSelectProxy"),
            proxy_delay: load_sym!(lib, "MihomoOhosProxyDelay"),
            group_delay: load_sym!(lib, "MihomoOhosGroupDelay"),
            validate_config: load_sym!(lib, "MihomoOhosValidateConfig"),
            traffic_stats: load_sym!(lib, "MihomoOhosTrafficStats"),
            start_traffic_stats_writer: load_sym!(lib, "MihomoOhosStartTrafficStatsWriter"),
            stop_traffic_stats_writer: load_sym!(lib, "MihomoOhosStopTrafficStatsWriter"),
            last_error: load_sym!(lib, "MihomoOhosLastError"),
            // v7：可选符号 —— 旧 so 无导出 → None（tun_status() 返回空串，不影响加载）
            tun_status: unsafe { lib.get("MihomoOhosTunStatus").ok().map(|s| *s) },
            free_cstring: load_sym!(lib, "MihomoOhosFreeCString"),
            set_protect_bridge: load_sym!(lib, "MihomoOhosSetProtectBridge"),
            enable_protect_hook: load_sym!(lib, "MihomoOhosEnableProtectHook"),
            disable_protect_hook: load_sym!(lib, "MihomoOhosDisableProtectHook"),
            _lib: lib,
        })
    }

    /// 按顺序尝试加载：① `LIBMIHOMO_PATH`（开发调试绝对路径）→ ② soname（应用命名空间/HAP libs）。
    fn load() -> Result<Self, String> {
        let mut candidates: Vec<(String, OsString)> = Vec::new();
        match std::env::var(LIB_PATH_ENV) {
            Ok(path) if !path.is_empty() => {
                candidates.push((format!("env {LIB_PATH_ENV}={path}"), OsString::from(path)));
            }
            Ok(_) => {}
            Err(_) => {}
        }
        candidates.push((
            "application linker namespace (HAP libs dir)".into(),
            OsString::from(LIB_SONAME),
        ));

        let mut errors = Vec::new();
        for (desc, name) in candidates {
            match unsafe { Library::new(&name) } {
                Ok(lib) => match Self::load_from(lib) {
                    Ok(bound) => {
                        logging!(info, Type::Core, "[OHOS] libmihomo loaded via {desc}");
                        return Ok(bound);
                    }
                    Err(e) => errors.push(format!("{desc}: {e}")),
                },
                Err(e) => errors.push(format!("{desc}: dlopen failed: {e}")),
            }
        }
        Err(format!("failed to load {LIB_SONAME}: {}", errors.join("; ")))
    }

    // ============ 内部工具 ============

    /// 读取 bridge 返回的 C 字符串并用 `MihomoOhosFreeCString` 释放。
    unsafe fn owned_string(&self, ptr: *mut c_char) -> std::string::String {
        if ptr.is_null() {
            return std::string::String::new();
        }
        let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
        unsafe { (self.free_cstring)(ptr) };
        s
    }

    fn to_cstring(s: &str) -> Result<CString> {
        CString::new(s).map_err(|_| anyhow!("string contains interior NUL byte: {s:?}"))
    }

    /// int 返回值约定：0=成功；非 0=失败（附 LastError 详情）。
    fn check_code(&self, api: &str, code: c_int) -> Result<()> {
        if code == 0 {
            return Ok(());
        }
        let detail = self.last_error();
        if detail.is_empty() {
            Err(anyhow!("{api} failed with code {code}"))
        } else {
            Err(anyhow!("{api} failed (code {code}): {detail}"))
        }
    }

    // ============ 安全包装方法 ============

    /// 内核版本串（形如 `Mihomo/1.19.x`，进程级常量，未启动内核也可查询）。
    pub fn version(&self) -> Result<std::string::String> {
        let v = unsafe { self.owned_string((self.version)()) };
        if v.is_empty() {
            return Err(anyhow!("MihomoOhosVersion returned empty string"));
        }
        Ok(v)
    }

    /// 存活探测。bridge 恒返回 404 作为存活标记（见 main.go MihomoOhosPing）。
    pub fn ping(&self) -> Result<c_int> {
        let code = unsafe { (self.ping)() };
        if code == 404 {
            Ok(code)
        } else {
            Err(anyhow!("MihomoOhosPing unexpected code {code} (expected 404 alive marker)"))
        }
    }

    /// 内核是否运行中（`MihomoOhosIsRunning` == 1）。
    pub fn is_running(&self) -> bool {
        unsafe { (self.is_running)() == 1 }
    }

    /// 以内存配置字节启动（`MihomoOhosStartConfig`）。阻塞：内部 hub.Parse。
    pub fn start_config(&self, home_dir: &str, config: &[u8]) -> Result<()> {
        let home = Self::to_cstring(home_dir)?;
        if config.is_empty() {
            return Err(anyhow!("MihomoOhosStartConfig: empty config bytes"));
        }
        let code = unsafe {
            (self.start_config)(
                home.as_ptr(),
                config.as_ptr().cast::<c_char>(),
                config.len() as c_int,
            )
        };
        self.check_code("MihomoOhosStartConfig", code)
    }

    /// 以配置文件路径启动（`MihomoOhosStartConfigFile`）。阻塞：内部 hub.Parse，
    /// 首次启动可能因 geo 数据库下载而耗时数秒——调用方应放 spawn_blocking。
    pub fn start_config_file(&self, home_dir: &str, config_path: &str) -> Result<()> {
        let home = Self::to_cstring(home_dir)?;
        let path = Self::to_cstring(config_path)?;
        let code = unsafe { (self.start_config_file)(home.as_ptr(), path.as_ptr()) };
        self.check_code("MihomoOhosStartConfigFile", code)
    }

    /// [Phase 3 预留] 以配置文件 + TUN fd 启动（`MihomoOhosStartConfigFileWithTunFd`）。
    /// bridge 会注入 fd-backed gVisor TUN 配置并自动启用 protect hook。
    #[allow(dead_code)]
    pub fn start_config_file_with_tun_fd(&self, home_dir: &str, config_path: &str, tun_fd: c_int) -> Result<()> {
        let home = Self::to_cstring(home_dir)?;
        let path = Self::to_cstring(config_path)?;
        let code = unsafe { (self.start_config_file_with_tun_fd)(home.as_ptr(), path.as_ptr(), tun_fd) };
        self.check_code("MihomoOhosStartConfigFileWithTunFd", code)
    }

    /// 硬停止（`MihomoOhosStop`）：立即复位 bridge 状态。
    /// 注意：TUN 活跃时直接 Stop 有 SIGSEGV 风险（bridge 注释），库模式无 TUN 时安全。
    pub fn stop(&self) -> Result<()> {
        let code = unsafe { (self.stop)() };
        self.check_code("MihomoOhosStop", code)
    }

    /// 优雅停止（`MihomoOhosGracefulStop`）：重载 direct 空配置排空 goroutine。
    /// 可能阻塞至多 ~6s（protect 等待 3s + parse 超时 3s）；`-2`（超时）时内部已置 stopped。
    pub fn graceful_stop(&self) -> Result<()> {
        let code = unsafe { (self.graceful_stop)() };
        self.check_code("MihomoOhosGracefulStop", code)
    }

    /// 选择代理节点（`MihomoOhosSelectProxy`），成功时 bridge 同步写 cachefile。
    #[allow(dead_code)]
    pub fn select_proxy(&self, group: &str, node: &str) -> Result<()> {
        let group = Self::to_cstring(group)?;
        let node = Self::to_cstring(node)?;
        let code = unsafe { (self.select_proxy)(group.as_ptr(), node.as_ptr()) };
        self.check_code("MihomoOhosSelectProxy", code)
    }

    /// 单节点延迟测试（`MihomoOhosProxyDelay`），返回 JSON 串（delayResult）。
    #[allow(dead_code)]
    pub fn proxy_delay(&self, node: &str, url: &str, timeout_ms: c_int) -> Result<std::string::String> {
        let node = Self::to_cstring(node)?;
        let url = Self::to_cstring(url)?;
        let ptr = unsafe { (self.proxy_delay)(node.as_ptr(), url.as_ptr(), timeout_ms) };
        let json = unsafe { self.owned_string(ptr) };
        if json.is_empty() {
            return Err(anyhow!("MihomoOhosProxyDelay returned empty result"));
        }
        Ok(json)
    }

    /// 代理组批量延迟测试（`MihomoOhosGroupDelay`），返回 JSON 串（delayResult）。
    #[allow(dead_code)]
    pub fn group_delay(&self, group: &str, url: &str, timeout_ms: c_int) -> Result<std::string::String> {
        let group = Self::to_cstring(group)?;
        let url = Self::to_cstring(url)?;
        let ptr = unsafe { (self.group_delay)(group.as_ptr(), url.as_ptr(), timeout_ms) };
        let json = unsafe { self.owned_string(ptr) };
        if json.is_empty() {
            return Err(anyhow!("MihomoOhosGroupDelay returned empty result"));
        }
        Ok(json)
    }

    /// 纯解析校验配置（`MihomoOhosValidateConfig`，无副作用、内核未运行也可用），
    /// 返回 JSON 串 `{"ok":bool,"error":string}`。
    pub fn validate_config(&self, content: &str) -> Result<std::string::String> {
        let content = Self::to_cstring(content)?;
        let ptr = unsafe { (self.validate_config)(content.as_ptr()) };
        let json = unsafe { self.owned_string(ptr) };
        if json.is_empty() {
            return Err(anyhow!("MihomoOhosValidateConfig returned empty result"));
        }
        Ok(json)
    }

    /// 即时流量统计（`MihomoOhosTrafficStats`），返回 JSON 串（trafficStatsResult）。
    #[allow(dead_code)]
    pub fn traffic_stats(&self) -> Result<std::string::String> {
        let ptr = unsafe { (self.traffic_stats)() };
        let json = unsafe { self.owned_string(ptr) };
        if json.is_empty() {
            return Err(anyhow!("MihomoOhosTrafficStats returned empty result"));
        }
        Ok(json)
    }

    /// 启动流量统计落盘 writer（`MihomoOhosStartTrafficStatsWriter`，每秒原子写 JSON）。
    #[allow(dead_code)]
    pub fn start_traffic_stats_writer(&self, path: &str) -> Result<()> {
        let path = Self::to_cstring(path)?;
        let code = unsafe { (self.start_traffic_stats_writer)(path.as_ptr()) };
        self.check_code("MihomoOhosStartTrafficStatsWriter", code)
    }

    /// 停止流量统计 writer（`MihomoOhosStopTrafficStatsWriter`）。
    #[allow(dead_code)]
    pub fn stop_traffic_stats_writer(&self) -> Result<()> {
        let code = unsafe { (self.stop_traffic_stats_writer)() };
        self.check_code("MihomoOhosStopTrafficStatsWriter", code)
    }

    /// 最近一次失败详情（成功路径可能残留 tun 状态文本，仅在失败后读取有意义）。
    pub fn last_error(&self) -> std::string::String {
        unsafe { self.owned_string((self.last_error)()) }
    }

    /// v7：sing-tun 监听器实时状态快照（enable/fd/stack/dns-hijack/lastTunError）。
    /// 用于诊断「内核活着但 TUN 数据面死亡（黑洞）」——last_error 只是启动时快照，
    /// 本方法在任意时刻读 listener.GetTunConf()+GetTunError()。旧 so 无导出 → 空串。
    pub fn tun_status(&self) -> std::string::String {
        match self.tun_status {
            Some(f) => unsafe { self.owned_string(f()) },
            None => std::string::String::new(),
        }
    }

    /// [Phase 3 预留] 注册 socket protect 桥接函数（TUN 出站 fd 保护回调，
    /// 签名 `int (*)(int fd)`，0=成功）。
    #[allow(dead_code)]
    pub fn set_protect_bridge(&self, f: Option<unsafe extern "C" fn(fd: c_int) -> c_int>) {
        let ptr = match f {
            Some(func) => func as *mut c_void,
            None => std::ptr::null_mut(),
        };
        unsafe { (self.set_protect_bridge)(ptr) };
    }

    /// [Phase 3 预留] 启用 protect hook（-1=未设桥接函数，-2=未运行或无 TUN fd）。
    #[allow(dead_code)]
    pub fn enable_protect_hook(&self) -> Result<()> {
        let code = unsafe { (self.enable_protect_hook)() };
        self.check_code("MihomoOhosEnableProtectHook", code)
    }

    /// [Phase 3 预留] 禁用 protect hook（等待在途回调排空，超时返回 Err）。
    #[allow(dead_code)]
    pub fn disable_protect_hook(&self) -> Result<()> {
        let code = unsafe { (self.disable_protect_hook)() };
        self.check_code("MihomoOhosDisableProtectHook", code)
    }
}

// ============ 全局单例 ============

/// 成功与失败都缓存，避免重复 dlopen（失败缓存 = 内核能力本进程内不可用，
/// 上层命令返回明确错误串，应用继续运行）。
static INSTANCE: OnceLock<Result<MihomoLib, String>> = OnceLock::new();

/// 获取全局唯一的已加载 libmihomo 句柄；库缺失/符号不全时返回 `Err`（不 panic）。
pub fn lib() -> Result<&'static MihomoLib> {
    INSTANCE
        .get_or_init(|| match MihomoLib::load() {
            Ok(bound) => {
                match bound.version() {
                    Ok(v) => logging!(info, Type::Core, "[OHOS] libmihomo ready: {v}"),
                    Err(e) => logging!(warn, Type::Core, "[OHOS] libmihomo loaded but version query failed: {e:#}"),
                }
                Ok(bound)
            }
            Err(e) => {
                logging!(
                    error,
                    Type::Core,
                    "[OHOS] libmihomo_ohos.so 不可用，内核功能降级（应用继续运行）: {e}"
                );
                Err(e)
            }
        })
        .as_ref()
        .map_err(|e| anyhow!("libmihomo_ohos.so unavailable: {e}"))
}

/// 内核是否运行中；库未加载（不可用）时恒为 `false`。
/// `CoreManager::get_running_mode`（ohos 分支）以此为准。
pub fn is_core_running() -> bool {
    lib().map(|l| l.is_running()).unwrap_or(false)
}

// ============ 控制器通道同步（tauri-plugin-mihomo） ============

/// [鸿蒙化] 把 runtime 配置中真实的 `external-controller`（TCP）地址与 `secret`
/// 同步进 tauri-plugin-mihomo 的上下文。
///
/// 背景（判断依据见 OHOS_MIGRATION_LOG.md Phase 2）：
/// - 本地化插件 0.5.x **没有** LocalSocket→REST 回退（`MihomoContext` 协议固定，
///   `build_client` 按协议构建 unix_socket connector，连接失败直接报错）；
/// - mihomo `hub/route/server.go`：TCP 监听器挂 `authentication(secret)` 中间件
///   （Bearer token 必需），而 unix/pipe 监听器以 `secret=""` 建路由（跳过鉴权）；
/// - 因此 ohos 上插件初始化改为 TCP(127.0.0.1:9097) 优先（lib.rs），并在内核启动前
///   用本函数把 runtime 配置里实际生效的控制器地址与 secret 写入插件，
///   保证 REST/WS（WS 走 `?token=` 查询参数鉴权）通道可用。
///
/// runtime 配置在 ohos 上强制保留 TCP external-controller（enhance/mod.rs），
/// 同时 unix socket 双通道照常生成（库模式下是否生效待设备验证）。
pub async fn sync_plugin_controller_ctx() {
    use crate::{config::Config, core::handle::Handle};
    use std::net::SocketAddr;
    use std::str::FromStr as _;
    use tauri_plugin_mihomo::models::Protocol;

    let runtime = Config::runtime().await;
    let latest = runtime.latest_arc();
    let committed = runtime.data_arc();
    let Some(mapping) = latest.config.as_ref().or(committed.config.as_ref()) else {
        logging!(warn, Type::Core, "[OHOS] runtime 配置缺失，跳过 mihomo 插件控制器上下文同步");
        return;
    };

    let ctrl = mapping
        .get("external-controller")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let secret = mapping.get("secret").and_then(|v| v.as_str());

    let mihomo = Handle::mihomo().await;

    if ctrl.is_empty() {
        // ohos 上 enhance 强制保留 TCP 控制器，走到这里说明配置异常；
        // 插件维持初始化默认 127.0.0.1:9097。
        logging!(
            warn,
            Type::Core,
            "[OHOS] runtime 配置 external-controller 为空，插件保持默认 TCP 127.0.0.1:9097"
        );
    } else {
        match SocketAddr::from_str(ctrl) {
            Ok(addr) => {
                mihomo.update_external_host(Some(&addr.ip().to_string()));
                mihomo.update_external_port(Some(addr.port()));
            }
            Err(e) => logging!(
                warn,
                Type::Core,
                "[OHOS] external-controller {ctrl:?} 解析失败（{e}），插件保持默认 TCP 127.0.0.1:9097"
            ),
        }
    }
    mihomo.update_secret(secret);
    // 防御性确保 HTTP/TCP 协议（ohos 初始化即 Http；update_protocol 会重建 client）
    if let Err(e) = mihomo.update_protocol(Protocol::Http) {
        logging!(warn, Type::Core, "[OHOS] mihomo 插件切换 HTTP 协议失败: {e}");
    }
    logging!(
        info,
        Type::Core,
        "[OHOS] mihomo 插件控制器上下文已同步: ctrl={ctrl} secret={}",
        if secret.map(|s| !s.is_empty()).unwrap_or(false) { "set" } else { "empty" }
    );
}
