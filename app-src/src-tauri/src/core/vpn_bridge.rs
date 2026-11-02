//! [鸿蒙化] Phase 3（A 阶段）：VPN TUN fd 跨进程中继。
//!
//! 背景：OHOS 三方 VPN 只能在 `VpnExtensionAbility`（独立 Extension 进程）里
//! `vpnExtension.createVpnConnection().create()` 拿到 TUN fd；而 mihomo 内核以
//! 库模式（dlopen libmihomo_ohos.so）运行在本应用主进程。POC 已验证：
//! 2in1 三方 VPN 开放（授权弹窗仅首次）、SCM_RIGHTS 在应用沙箱可用，但
//! socket 文件必须建在 userdata 分区（/data/storage/el2/...，hmdfs 不支持 socket inode）。
//!
//! 架构：
//! - 主进程（本模块）监听多个候选 unix socket（v2：原双候选真机未命中——tauri
//!   BASE_PATH = UIAbility filesDir = **模块级** `el2/base/haps/<module>/files`，
//!   与 VPN Extension 的 context.filesDir 解析结果不同；现枚举全部标准根
//!   （模块级 + 应用级）× 三种命名，与 VpnExtAbility.ets 侧候选保证相交）：
//!   ① `{tauri config_dir}/vpn_bridge.sock`
//!   ② `{dirs::app_home_dir}/vpn_bridge.sock`
//!   ③+ 标准根全集（见 [`ohos_standard_roots`]）
//! - Extension 侧（VpnExtAbility.ets + libvpnbridge.so）create 拿到 tun fd 后 connect 并
//!   sendmsg：`'F'` + SCM_RIGHTS(fd)（TUN 建立）或 `'B'`（断开 bye）；主进程回 `'A'` ack。
//! - 收到 fd 变更（F/B）→ 防抖 500ms → `CoreManager::restart_core()`（仅在内核已启动后
//!   生效；启动期第一次 start 由 `state.rs::start_core_by_mihomo_lib` 经
//!   [`wait_for_tun_fd`] 主动等待，避免竞态/死锁）。
//! - `state.rs` 拿到 Some(fd) → `MihomoOhosStartConfigFileWithTunFd`（bridge 侧
//!   injectTunFd 注入 gvisor tun + dns-hijack any:53 + fake-ip DNS 兜底配置）；
//!   None → 普通模式 `start_config_file`。
//!
//! fd 所有权说明（v11 修订）：收到的 TUN fd 以 OwnedFd 保存于全局槽位（保证在等待/启动
//! 期间存活）。槽位退役（'F' 替换 / 'B' 断开 / restart 前清空）时经 [`retire_tun_fd`]
//! 收敛 close 责任：内核已不在用 → 立即 close；仍在用 → 入 stale 队列，待 mihomo 停止后
//! 由 `stop_core_inner` 尾部的 [`reap_stale_tun_fds`] 统一 close（另有延迟兜底）。
//!
//! 背景（verify-v9/v10 实测 + 三方源码实证，2203002 僵尸 VPN 根因）：主进程收到的 TUN fd
//! 在所有旧路径上无人 close——mihomo bridge 的 Stop/GracefulStop 只清 activeTunFd 状态位
//! 从不 close；sing-tun fd 模式的 Listener.Close 刻意跳过 tunStack/tunIf（"skip closing
//! fd-backed tun"）；本模块此前对退役 fd `mem::forget`。tun file 引用永不清零 → OHOS VPN
//! 框架视 VPN 会话 "exist already"，同应用任何新 create 均 2200003/2203002，唯 force-stop
//! 全进程死亡可解。close 的安全前提 = mihomo 已停（GracefulStop 排空 gvisor goroutine 后
//! caller 可安全 close——bridge main.go 注释原文）。

#![allow(dead_code)]

use std::io::Write as _;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Result, anyhow};
use clash_verge_logging::{Type, logging};
use parking_lot::Mutex;
use tokio::net::UnixListener;
use tokio::sync::Notify;

use crate::core::manager::{CoreManager, RunningMode};
use crate::process::AsyncHandler;

/// socket 文件名（双候选路径共用）
const SOCK_NAME: &str = "vpn_bridge.sock";
/// 子目录命名形态 ×3（与 VpnExtAbility.ets 的 BUNDLE_NAME / APP_ID_DASHED 一致）：
/// 直接放根目录 / 根/bundleName/ / 根/APP_ID(连字符)/
const BUNDLE_NAME: &str = "io.github.clash_verge_rev.clash_verge_rev";
const APP_ID_DASHED: &str = "io.github.clash-verge-rev.clash-verge-rev";
/// sun_path 上限（含 NUL）
const SUN_PATH_MAX: usize = 108;
/// fd 变更后重启内核的防抖窗口（快速重连抖动合并）
const RESTART_DEBOUNCE: Duration = Duration::from_millis(500);
/// 单次连接消息等待超时（accept 后对端不发消息的兜底）
const CONN_TIMEOUT: Duration = Duration::from_secs(5);

struct Bridge {
    /// 当前中继到的 TUN fd（OwnedFd 保活；退役经 [`retire_tun_fd`] 收敛 close 责任）
    tun_fd: Mutex<Option<OwnedFd>>,
    /// v11：退役但「内核仍在使用」的 TUN fd——等 mihomo 停止后由
    /// [`reap_stale_tun_fds`] 统一 close（释放系统 VPN 会话，治 2203002 僵尸）
    stale_tun_fds: Mutex<Vec<OwnedFd>>,
    /// fd 槽位变更通知（'F'/'B' 均触发）
    notify: Notify,
    /// Extension 是否已联系过（收到过任意 F/B 消息）。
    /// true 后 wait_for_tun_fd 不再空等超时——'B' 断开后的重启直接走普通模式。
    contacted: AtomicBool,
    /// 防抖代数：新事件使旧的重启任务作废
    restart_gen: AtomicU64,
    /// v7：内核最后一次成功启动所用的 TUN fd（-1 = 普通模式/未启动/失败）。
    /// schedule_restart 防抖后比对「槽位 fd == running_fd」→ 相同则跳过重启：
    /// 消灭启动期 Extension 对同一 fd 重复投递（sendFd 重试/轮询回环）引发的
    /// 冗余二次重启（迁移日志 Phase 3 遗留观察项 1；21:12:17 实锤 gen=1 双启动竞态）
    running_fd: AtomicI32,
}

static BRIDGE: std::sync::LazyLock<Bridge> = std::sync::LazyLock::new(|| Bridge {
    tun_fd: Mutex::new(None),
    stale_tun_fds: Mutex::new(Vec::new()),
    notify: Notify::new(),
    contacted: AtomicBool::new(false),
    restart_gen: AtomicU64::new(0),
    running_fd: AtomicI32::new(-1),
});

/// 初始化：枚举全部候选路径（标准根全集 × 三种命名 + v2 双候选兜底）bind unix
/// socket 并 spawn accept 循环。任一 bind 失败仅告警不致命（其他路径可能命中）；
/// 全部失败时 TUN 中继不可用，内核退回普通模式。应在内核首次启动
/// （wait_for_tun_fd）之前调用（lib.rs setup）。
pub async fn init(app: &tauri::AppHandle) {
    use tauri::Manager as _;

    let mut paths: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if !paths.contains(&p) {
            paths.push(p);
        }
    };

    // v2 双候选保留（兜底；标准根全集通常已覆盖这两个路径）
    match app.path().config_dir() {
        Ok(dir) => push(dir.join(SOCK_NAME)),
        Err(e) => logging!(warn, Type::Core, "vpn_bridge: tauri config_dir unavailable: {e}"),
    }
    match crate::utils::dirs::app_home_dir() {
        Ok(dir) => push(dir.join(SOCK_NAME)),
        Err(e) => logging!(warn, Type::Core, "vpn_bridge: app_home_dir unavailable: {e:#}"),
    }

    // v3：标准根全集 × 三种命名。VpnExtAbility.candidatePaths() 做对称枚举
    // （其 filesDir 本身 + 推导出的应用级/模块级根），两侧集合必然相交——
    // v2 断网根因即两侧路径集不相交（主进程模块级 bind vs Extension 连接
    // 另一层级），不再依赖对 Extension filesDir 具体值的猜测。
    for root in ohos_standard_roots() {
        for sub in ["", BUNDLE_NAME, APP_ID_DASHED] {
            let dir = if sub.is_empty() {
                root.clone()
            } else {
                root.join(sub)
            };
            push(dir.join(SOCK_NAME));
        }
    }

    logging!(
        info,
        Type::Core,
        "vpn_bridge: binding {} candidate socket paths",
        paths.len()
    );

    let mut bound = 0usize;
    for path in paths {
        match bind_listener(&path) {
            Ok(listener) => {
                bound += 1;
                logging!(info, Type::Core, "vpn_bridge: listening on {}", path.display());
                AsyncHandler::spawn(move || async move {
                    accept_loop(listener, path).await;
                });
            }
            // bind 失败仅告警：其他候选可能命中（如目录在 hmdfs 挂载点）
            Err(e) => logging!(
                warn,
                Type::Core,
                "vpn_bridge: bind {} failed (non-fatal): {e:#}",
                path.display()
            ),
        }
    }
    if bound == 0 {
        logging!(
            error,
            Type::Core,
            "vpn_bridge: no socket bound; TUN fd relay unavailable (core falls back to normal mode)"
        );
    }
}

/// OHOS 标准文件根全集（v3；真机证据：v2 模块级双候选与 Extension 连接集不相交）。
/// 不猜测 VPN Extension context.filesDir 的具体解析值（真机未确认，应用级/模块级
/// 皆有可能），改为枚举两侧都可达的标准根：
/// - 模块级：tauri BASE_PATH（主进程 UIAbility filesDir =
///   `el2/base/haps/<module>/files`，openharmony-ability ProcessInitializer 注入）
/// - 应用级：从 BASE_PATH 剥离 `/haps/<module>` 段得 `el2/base/files`；
///   Extension 侧对它的 filesDir 做对称推导，两侧推导集都含应用级根（必然交点）
fn ohos_standard_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let base = match tauri::ohos::BASE_PATH.get() {
        Some(Some(b)) if !b.is_empty() => b.clone(),
        _ => {
            logging!(
                warn,
                Type::Core,
                "vpn_bridge: tauri BASE_PATH not injected; standard roots unavailable"
            );
            return roots;
        }
    };

    let base_path = PathBuf::from(&base);
    if !roots.contains(&base_path) {
        roots.push(base_path.clone());
    }

    if let Some(idx) = base.find("/haps/") {
        // 模块级 → 应用级：`/data/storage/el2/base/haps/<m>/files` → `/data/storage/el2/base/files`
        let app_level = PathBuf::from(&base[..idx]).join("files");
        if !roots.contains(&app_level) {
            roots.push(app_level);
        }
    } else {
        // BASE_PATH 已是应用级（无 /haps/ 段）→ 补模块级
        if let Some(Some(module)) = tauri::ohos::MODULE_NAME.get() {
            let module_level = base_path.join("haps").join(module).join("files");
            if !roots.contains(&module_level) {
                roots.push(module_level);
            }
        }
    }
    roots
}

/// 启动期内核首次 start 前调用：等待 Extension 中继 TUN fd。
/// - 槽位已有 fd → 立即返回 Some；
/// - Extension 已联系过且已断开（'B'）→ 立即返回 None（防重启路径每次空等超时）；
/// - 尚无任何联系 → 等待至多 `timeout`。
pub async fn wait_for_tun_fd(timeout: Duration) -> Option<RawFd> {
    if let Some(fd) = current_tun_fd() {
        return Some(fd);
    }
    if BRIDGE.contacted.load(Ordering::SeqCst) {
        return None;
    }

    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    loop {
        // 先注册等待者再查状态，避免 check 与 wait 之间丢失 notify
        let notified = BRIDGE.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        if let Some(fd) = current_tun_fd() {
            return Some(fd);
        }
        if BRIDGE.contacted.load(Ordering::SeqCst) {
            return None;
        }

        tokio::select! {
            _ = notified => {}
            _ = &mut deadline => {
                logging!(debug, Type::Core, "vpn_bridge: wait_for_tun_fd timed out; no fd relayed yet");
                return None;
            }
        }
    }
}

/// 当前槽位中的 TUN fd 裸值（OwnedFd 仍由全局槽位持有保活）。
pub fn current_tun_fd() -> Option<RawFd> {
    BRIDGE.tun_fd.lock().as_ref().map(|fd| fd.as_raw_fd())
}

/// v5（Phase 3.5）：内核启动路径在 TUN 开关开启时调用——重新期待 Extension 的 fd。
/// 开关"关→开"场景下，拆除 VPN 时发出的 'B' 已把 contacted 置 true；不重置的话
/// `wait_for_tun_fd` 会立即返回 None，永远等不到 Extension 轮询感知后重新 create 的新 fd。
pub fn reset_contacted() {
    BRIDGE.contacted.store(false, Ordering::SeqCst);
}

/// v7：state.rs 在内核启动结束后调用，标记「内核当前持有并成功启动」的 fd。
/// - TUN 模式成功 → 传入该 fd；普通模式成功 / 启动失败 → 传 -1（语义复位）。
/// 之后 schedule_restart 若发现槽位 fd 与本值相同（重复投递同一 fd）则跳过重启。
pub fn mark_core_tun_fd(fd: RawFd) {
    BRIDGE.running_fd.store(fd, Ordering::SeqCst);
}

/// v11：TUN fd 从槽位退役（'F' 替换 / 'B' 断开 / restart 前清空）的统一入口。
///
/// 判定「内核是否还在使用该 fd」（running_fd 相等且内核运行中）：
/// - **不在用**（典型：关 TUN 后 bye 迟到，mihomo 已切普通模式 running_fd=-1）→
///   **立即 close**——此刻无任何 gvisor goroutine 引用，close 即把 tun file 引用
///   归零，OHOS VPN 框架随释放会话（治 2203002 僵尸的关键一步）；
/// - **仍在用**（典型：restart 前清槽位，mihomo TUN 会话还活着）→ 入 stale 队列，
///   由 `stop_core_inner` 尾部的 [`reap_stale_tun_fds`] 在 mihomo 停止后统一 close；
///   另排延迟兜底（bye 迟到且后续无 stop 的场景，如 schedule_restart 的 TUN-off
///   skip 分支），兜底轮次内跳过「内核又在用」的 fd（防误关活 fd 导致 SIGSEGV）。
///
/// close 安全前提（bridge main.go GracefulStop 注释）：mihomo 停止并排空 gvisor
/// goroutine 后，caller 方可安全 close——立即 close 分支已天然满足（内核不用它），
/// 队列分支由调用时机保证（mihomo 已停）。
fn retire_tun_fd(fd: OwnedFd, reason: &str) {
    let raw = fd.as_raw_fd();
    let mode = CoreManager::global().get_running_mode();
    let core_running =
        matches!(*mode, RunningMode::Sidecar | RunningMode::Service);
    let running = BRIDGE.running_fd.load(Ordering::SeqCst);
    if core_running && raw == running {
        BRIDGE.stale_tun_fds.lock().push(fd);
        logging!(
            info,
            Type::Core,
            "vpn_bridge: stale TUN fd={raw} queued ({reason}; still in use by core, will close after stop)"
        );
        // 延迟兜底：15s 后开始逐轮回收（跳过仍在用的 fd），至多 6 轮
        AsyncHandler::spawn(move || async move {
            for _ in 0..6 {
                tokio::time::sleep(Duration::from_secs(15)).await;
                if !reap_stale_fds_inner(true) {
                    return; // 队列已清空
                }
            }
            logging!(
                warn,
                Type::Core,
                "vpn_bridge: stale TUN fds still queued after deferred reap rounds; will close on next core stop"
            );
        });
    } else {
        logging!(
            info,
            Type::Core,
            "vpn_bridge: closing stale TUN fd={raw} now ({reason}; not in use — releasing system VPN session)"
        );
        drop(fd); // close：tun file 引用归零（Extension 侧副本已关时），系统释放会话
    }
}

/// v11：回收 stale 队列（真正 close）。`skip_running=true` 跳过「内核正在使用」的
/// fd（延迟兜底用）；返回队列是否仍有剩余。`skip_running=false` 全关——调用方须
/// 保证 mihomo 已停止（`stop_core_inner` 尾部 / pre-start stop 之后）。
fn reap_stale_fds_inner(skip_running: bool) -> bool {
    let mut stale = BRIDGE.stale_tun_fds.lock();
    if stale.is_empty() {
        return false;
    }
    let core_running = {
        let mode = CoreManager::global().get_running_mode();
        matches!(*mode, RunningMode::Sidecar | RunningMode::Service)
    };
    let running_fd = BRIDGE.running_fd.load(Ordering::SeqCst);
    let mut remaining: Vec<OwnedFd> = Vec::new();
    for fd in stale.drain(..) {
        let raw = fd.as_raw_fd();
        if skip_running && core_running && raw == running_fd {
            remaining.push(fd);
            continue;
        }
        logging!(
            info,
            Type::Core,
            "vpn_bridge: closing stale TUN fd={raw} (mihomo stopped; releasing system VPN session)"
        );
        drop(fd); // close
    }
    let non_empty = !remaining.is_empty();
    *stale = remaining;
    non_empty
}

/// v11：mihomo 停止后的统一回收点（lifecycle.rs `stop_core_inner` 尾部调用）。
/// 幂等：队列空则 no-op。
pub fn reap_stale_tun_fds() {
    reap_stale_fds_inner(false);
}

/// v8（v11 修订）：内核重启前的 fd 槽位交接（请求-投递模式，仅 restart_core 在 TUN
/// 开启时调用）。
///
/// 槽位旧 fd 在 stop 阶段 mihomo teardown 后成为无主引用（v11 实证：mihomo/sing-tun
/// 都不 close 注入 fd）；而 start 的 `wait_for_tun_fd` 见「槽位已有 fd」会立即取用
/// 注入 → 旧 fd 对新会话无效 → v7 防黑洞把 TUN 开关落盘关闭（路径 D，配置变更场景
/// 即触发）。因此在 stop 之前：
/// ① 清空槽位（旧 fd 经 [`retire_tun_fd`] 退役——此时刻内核通常仍在用 → 入 stale
///    队列，stop_core_inner 尾部的 [`reap_stale_tun_fds`] 在 mihomo 停止后 close）；
/// ② 写信号文件 `{app_home}/vpn_needfd` —— VPN Extension 2s 轮询发现即删除并重投
///    当前 TUN fd 的新副本（SCM_RIGHTS 每次投递主进程获得新 fd 号），start 的
///    wait（10s）内即可拿到活 fd。
///
/// 为什么不用盲目心跳（Extension 周期性重投）：主进程每次收到的都是**新 fd 号**，
/// `slot_fd == running_fd` 比对永不相等 → schedule_restart 反复重启内核。信号文件
/// 把重投时机收敛到「主进程真的需要 fd」的窗口内（Extension 侧见
/// VpnExtAbility.consumeNeedFdSignal）。
pub fn prepare_tun_fd_for_restart() {
    let old = BRIDGE.tun_fd.lock().take();
    if let Some(fd) = old {
        let raw = fd.as_raw_fd();
        logging!(info, Type::Core, "vpn_bridge: retiring TUN fd slot (fd={raw}) before restart");
        retire_tun_fd(fd, "prepare for restart");
    }
    match crate::utils::dirs::app_home_dir() {
        Ok(dir) => {
            let path = dir.join("vpn_needfd");
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            match std::fs::write(&path, format!("restart:{ts}")) {
                Ok(()) => logging!(
                    info,
                    Type::Core,
                    "vpn_bridge: wrote needfd signal to {} (extension will re-relay live fd)",
                    path.display()
                ),
                Err(e) => logging!(
                    warn,
                    Type::Core,
                    "vpn_bridge: write needfd signal failed: {e}; start will wait for extension poll"
                ),
            }
        }
        Err(e) => logging!(
            warn,
            Type::Core,
            "vpn_bridge: app_home_dir unavailable: {e:#}; needfd signal skipped"
        ),
    }
}

/// v8：内核启动成功后调用——删除残留的 vpn_needfd 信号文件。
/// 场景：T7「关 TUN → 开 TUN」时 restart 前写了信号，但 start 的 wait 实际消费的是
/// Extension 开关翻转后的**初投** fd；若不删信号，Extension 下轮轮询会再重投一份
/// 新副本（新 fd 号 ≠ running_fd）触发一轮多余的 restart（网络闪断）。删除后
/// Extension 轮询发现无信号即静默。竞态（Extension 恰在删除前已读到信号）最多
/// 引发一轮额外 restart，自然收敛。
pub fn clear_need_fd_signal() {
    if let Ok(dir) = crate::utils::dirs::app_home_dir() {
        let path = dir.join("vpn_needfd");
        match std::fs::remove_file(&path) {
            Ok(()) => logging!(info, Type::Core, "vpn_bridge: needfd signal cleared (core started)"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => logging!(warn, Type::Core, "vpn_bridge: remove needfd signal failed: {e}"),
        }
    }
}

fn bind_listener(path: &Path) -> Result<UnixListener> {
    let s = path
        .to_str()
        .ok_or_else(|| anyhow!("socket path is not valid utf-8: {}", path.display()))?;
    if s.len() >= SUN_PATH_MAX {
        return Err(anyhow!(
            "socket path too long ({} >= {SUN_PATH_MAX}): {s}",
            s.len()
        ));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("create_dir_all {} failed: {e}", parent.display()))?;
    }
    // bind 前 unlink 旧 socket 文件（进程被杀后残留；不存在则忽略）
    let _ = std::fs::remove_file(path);
    UnixListener::bind(path).map_err(|e| anyhow!("bind {s} failed: {e}"))
}

async fn accept_loop(listener: UnixListener, path: PathBuf) {
    loop {
        match listener.accept().await {
            Ok((stream, _addr)) => {
                // 记录来源监听点：真机上多候选并存，需可追溯 Extension 命中了哪个
                logging!(info, Type::Core, "vpn_bridge: connection accepted on {}", path.display());
                match stream.into_std() {
                Ok(std_stream) => {
                    let conn_path = path.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        handle_conn(std_stream, &conn_path);
                    });
                }
                Err(e) => logging!(warn, Type::Core, "vpn_bridge: into_std failed: {e}"),
                }
            },
            Err(e) => {
                logging!(
                    warn,
                    Type::Core,
                    "vpn_bridge: accept failed on {}: {e}; retrying in 200ms",
                    path.display()
                );
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

/// 单次连接处理：阻塞 recvmsg（带 SO_RCVTIMEO 超时）解析 1 字节 tag + SCM_RIGHTS。
/// 消息协议：'F' + cmsg(fd) = TUN 建立；'B'（无 cmsg）= 断开。处理完回 'A' ack。
fn handle_conn(mut stream: StdUnixStream, path: &Path) {
    let _ = stream.set_read_timeout(Some(CONN_TIMEOUT));
    let raw_sock = stream.as_raw_fd();

    let mut buf = [0u8; 1];
    // cmsg 缓冲区：size_t 对齐（避免 CMSG_DATA 未对齐访问），128B 足够携带多个 fd
    let mut cbuf = [0usize; 16];

    let (tag, received) = unsafe {
        let mut iov = libc::iovec {
            iov_base: buf.as_mut_ptr().cast::<libc::c_void>(),
            iov_len: 1,
        };
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr().cast::<libc::c_void>();
        msg.msg_controllen = std::mem::size_of_val(&cbuf) as _;

        // 参考 scm-test/receiver.c（真机已验证）；msg_flags 检查 MSG_CTRUNC 防截断
        let n = libc::recvmsg(raw_sock, &mut msg, 0);
        if n <= 0 {
            if n < 0 {
                let e = std::io::Error::last_os_error();
                logging!(
                    debug,
                    Type::Core,
                    "vpn_bridge: recvmsg on {} returned {n} ({e}); peer closed or timeout",
                    path.display()
                );
            }
            return;
        }
        if msg.msg_flags & libc::MSG_CTRUNC != 0 {
            logging!(warn, Type::Core, "vpn_bridge: SCM_RIGHTS truncated (MSG_CTRUNC)");
        }

        let mut received: Option<OwnedFd> = None;
        let mut cm = libc::CMSG_FIRSTHDR(&msg);
        while !cm.is_null() {
            if (*cm).cmsg_level == libc::SOL_SOCKET && (*cm).cmsg_type == libc::SCM_RIGHTS {
                let data = libc::CMSG_DATA(cm);
                let data_off = (data as usize) - (cm as usize);
                let payload = ((*cm).cmsg_len as usize).saturating_sub(data_off);
                let count = payload / std::mem::size_of::<RawFd>();
                for i in 0..count {
                    let fd = std::ptr::read_unaligned(data.add(i * std::mem::size_of::<RawFd>()).cast::<RawFd>());
                    if fd < 0 {
                        continue;
                    }
                    if received.is_none() {
                        received = Some(OwnedFd::from_raw_fd(fd));
                    } else {
                        // 协议只携带一个 fd；多余的立即 close 防泄漏
                        libc::close(fd);
                    }
                }
            }
            cm = libc::CMSG_NXTHDR(&msg, cm);
        }
        (buf[0], received)
    };

    match tag {
        b'F' => {
            match received {
                Some(fd) => {
                    let raw_fd = fd.as_raw_fd();
                    let old = {
                        let mut slot = BRIDGE.tun_fd.lock();
                        slot.replace(fd)
                    };
                    BRIDGE.contacted.store(true, Ordering::SeqCst);
                    BRIDGE.notify.notify_waiters();
                    let _ = stream.write_all(b"A");
                    logging!(
                        info,
                        Type::Core,
                        "vpn_bridge: received TUN fd={raw_fd} from VPN extension via {}",
                        path.display()
                    );
                    if let Some(old) = old {
                        // v11：旧 fd 退役 → 判定后立即 close 或入 stale 队列（不再泄漏）
                        retire_tun_fd(old, "superseded by new fd");
                    }
                    schedule_restart();
                }
                None => logging!(
                    warn,
                    Type::Core,
                    "vpn_bridge: got 'F' without SCM_RIGHTS fd; ignored"
                ),
            }
        }
        b'B' => {
            let old = BRIDGE.tun_fd.lock().take();
            BRIDGE.contacted.store(true, Ordering::SeqCst);
            BRIDGE.notify.notify_waiters();
            let _ = stream.write_all(b"A");
            if let Some(old) = old {
                // v11：bye 断开 → 旧 fd 退役（mihomo 已切普通模式则立即 close，
                // 否则入队等 stop 后回收——治 2203002 僵尸）
                retire_tun_fd(old, "extension bye");
            }
            logging!(info, Type::Core, "vpn_bridge: received bye; TUN fd cleared");
            schedule_restart();
        }
        other => logging!(
            warn,
            Type::Core,
            "vpn_bridge: unknown tag {other:#x} on {}; ignored",
            path.display()
        ),
    }
}

/// fd 变更 → 防抖 500ms → 重启内核。仅在内核已启动后生效：
/// 启动期（NotRunning）由 `state.rs` 的 `wait_for_tun_fd` 主动拾取 fd，
/// 此处跳过，避免 restart_core 与启动流程争 lifecycle_lock 或重复启动。
fn schedule_restart() {
    let rev_gen = BRIDGE.restart_gen.fetch_add(1, Ordering::SeqCst) + 1;
    AsyncHandler::spawn(move || async move {
        tokio::time::sleep(RESTART_DEBOUNCE).await;
        // 防抖：窗口内有更新的事件 → 本代作废
        if BRIDGE.restart_gen.load(Ordering::SeqCst) != rev_gen {
            return;
        }
        // v5（Phase 3.5）：TUN 开关已关 → fd 事件不触发内核重启切 TUN。
        // 覆盖竞态窗口：UI 关开关 → 内核已按普通模式重启，而 Extension 轮询
        //（≤2s）尚未拆除 VPN、迟到的 'F'/'B' 不应再把内核切回 TUN 或空转重启。
        if !crate::config::Config::verge()
            .await
            .latest_arc()
            .enable_tun_mode
            .unwrap_or(false)
        {
            logging!(
                info,
                Type::Core,
                "vpn_bridge: fd event while TUN switch off; skip core restart"
            );
            return;
        }
        let mode = CoreManager::global().get_running_mode();
        if matches!(*mode, RunningMode::NotRunning) {
            logging!(
                debug,
                Type::Core,
                "vpn_bridge: core not running yet; skip restart (startup path picks up fd itself)"
            );
            return;
        }
        // v7：fd 未变 → 跳过冗余重启。场景：启动期 Extension 对同一 VPN fd 重复
        // 投递（sendFd 重试命中 + v5 轮询回环），state.rs 已用该 fd 成功启动。
        // 'B'（槽位清空）与新 fd（Extension 重建 VPN）不在此列，正常走重启。
        if let Some(slot_fd) = current_tun_fd() {
            let running = BRIDGE.running_fd.load(Ordering::SeqCst);
            if slot_fd == running {
                logging!(
                    info,
                    Type::Core,
                    "vpn_bridge: fd event but slot fd={slot_fd} == core running fd; skip redundant restart"
                );
                return;
            }
        }
        logging!(info, Type::Core, "vpn_bridge: TUN fd changed (gen={rev_gen}); restarting core");
        if let Err(e) = CoreManager::global().restart_core().await {
            logging!(error, Type::Core, "vpn_bridge: restart_core failed: {e:#}");
        }
    });
}
