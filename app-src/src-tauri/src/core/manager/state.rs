use super::{CoreManager, RunningMode};
use crate::{
    AsyncHandler,
    config::{Config, IClashTemp},
    core::{handle, logger::Logger, manager::CLASH_LOGGER, service},
    logging,
    utils::dirs,
};
use anyhow::Result;
use clash_verge_logging::{Type, logging_error};
use compact_str::CompactString;
use log::Level;
use scopeguard::defer;
use tauri_plugin_shell::ShellExt as _;

#[cfg(target_os = "windows")]
use {
    std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle},
    windows_sys::Win32::{
        Foundation::HANDLE,
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
            },
            Threading::{OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE},
        },
    },
};

impl CoreManager {
    pub async fn get_clash_logs(&self) -> Result<Vec<CompactString>> {
        match *self.get_running_mode() {
            RunningMode::Service => service::get_clash_logs_by_service().await,
            RunningMode::Sidecar => Ok(CLASH_LOGGER.get_logs().await),
            RunningMode::NotRunning => Ok(Vec::new()),
        }
    }

    pub(super) async fn start_core_by_sidecar(&self) -> Result<()> {
        // [鸿蒙化] Phase 2（B 阶段）：sidecar 进程模式在鸿蒙不可用（tauri-plugin-shell
        // sidecar 无内核二进制）→ 改为 dlopen libmihomo_ohos.so 以**库模式**启动内核。
        // RunningMode::Sidecar 语义保留（前端不感知进程形态差异）。
        // 库加载失败/启动失败时返回 Err（含 MihomoOhosLastError 详情，前端可显示），
        // start_core_inner 会把模式回滚为 NotRunning，应用继续运行。
        #[cfg(target_env = "ohos")]
        {
            return self.start_core_by_mihomo_lib().await;
        }

        #[allow(unreachable_code)]
        {
        logging!(info, Type::Core, "Starting core in sidecar mode");

        let config_file = Config::generate_file(crate::config::ConfigType::Run).await?;
        let app_handle = handle::Handle::app_handle();
        let clash_core = Config::verge().await.latest_arc().get_valid_clash_core();
        let config_dir = dirs::app_home_dir()?;

        #[cfg(unix)]
        let previous_mask = unsafe { tauri_plugin_clash_verge_sysinfo::libc::umask(0o007) };
        let (mut rx, child) = app_handle
            .shell()
            .sidecar(clash_core.as_str())?
            .args([
                "-d",
                dirs::path_to_str(&config_dir)?,
                "-f",
                dirs::path_to_str(&config_file)?,
                if cfg!(windows) {
                    "-ext-ctl-pipe"
                } else {
                    "-ext-ctl-unix"
                },
                &IClashTemp::guard_external_controller_ipc(),
            ])
            .spawn()?;
        #[cfg(target_os = "windows")]
        {
            let job = match create_and_assign_sidecar_job(child.pid()) {
                Ok(job) => job,
                Err(job_error) => {
                    let pid = child.pid();

                    let error = match child.kill() {
                        Ok(()) => job_error,
                        Err(kill_error) => anyhow::anyhow!(
                            "failed to configure Job Object for sidecar PID {pid}: \
                            {job_error:#}; failed to terminate child: {kill_error:#}"
                        ),
                    };

                    logging!(error, Type::Core, "Failed to start sidecar: {error:#}");
                    return Err(error);
                }
            };
            self.set_job_handle(Some(job));
        }

        #[cfg(unix)]
        unsafe {
            tauri_plugin_clash_verge_sysinfo::libc::umask(previous_mask)
        };

        let pid = child.pid();
        logging!(trace, Type::Core, "Sidecar started with PID: {}", pid);

        self.set_running_child_sidecar(child);
        self.set_running_mode(RunningMode::Sidecar);

        AsyncHandler::spawn(|| async move {
            while let Some(event) = rx.recv().await {
                match event {
                    tauri_plugin_shell::process::CommandEvent::Stdout(line)
                    | tauri_plugin_shell::process::CommandEvent::Stderr(line) => {
                        let message = CompactString::from(&*String::from_utf8_lossy(&line));
                        Logger::global().writer_sidecar_log(Level::Error, &message);
                        CLASH_LOGGER.append_log(message).await;
                    }
                    tauri_plugin_shell::process::CommandEvent::Terminated(term) => {
                        let message = if let Some(code) = term.code {
                            CompactString::from(format!("Process terminated with code: {}", code))
                        } else if let Some(signal) = term.signal {
                            CompactString::from(format!("Process terminated by signal: {}", signal))
                        } else {
                            CompactString::from("Process terminated")
                        };
                        Logger::global().writer_sidecar_log(Level::Info, &message);
                        CLASH_LOGGER.clear_logs().await;
                        break;
                    }
                    _ => {}
                }
            }
        });

        Ok(())
        }
    }

    pub(super) fn stop_core_by_sidecar(&self) {
        // [鸿蒙化] Phase 2：库模式停止。优先 GracefulStop（bridge 重载 direct 空配置，
        // 自然排空 TUN/DNS/dialer goroutine），失败/超时回退硬 Stop。
        // GracefulStop 内部至多阻塞 ~6s（protect 等待 3s + parse 超时 3s），
        // 本函数为同步函数、由 async stop_core_inner 调用——仅停止/退出路径，可接受。
        #[cfg(target_env = "ohos")]
        {
            logging!(info, Type::Core, "Stopping libmihomo (library mode)");
            defer! {
                self.set_running_mode(RunningMode::NotRunning);
            }
            match crate::core::mihomo_ohos::lib() {
                Ok(lib) => {
                    if !lib.is_running() {
                        logging!(debug, Type::Core, "libmihomo not running; nothing to stop");
                        return;
                    }
                    let result = lib.graceful_stop().or_else(|graceful_err| {
                        logging!(
                            warn,
                            Type::Core,
                            "graceful stop failed ({graceful_err:#}), falling back to hard stop"
                        );
                        lib.stop()
                    });
                    if let Err(e) = result {
                        logging!(error, Type::Core, "failed to stop libmihomo: {e:#}");
                    }
                }
                Err(e) => {
                    logging!(warn, Type::Core, "libmihomo unavailable, skip stop: {e:#}");
                }
            }
            return;
        }

        #[allow(unreachable_code)]
        {
        logging!(info, Type::Core, "Stopping sidecar");
        defer! {
            self.set_running_mode(RunningMode::NotRunning);
        }
        if let Some(child) = self.take_child_sidecar() {
            let pid = child.pid();

            #[cfg(target_os = "windows")]
            {
                // Setting the job handle to None clears the stored handle and
                // closes the previous Windows job handle in `set_job_handle`.
                self.set_job_handle(None);
                logging!(
                    trace,
                    Type::Core,
                    "Closed job handle for sidecar process (PID: {})",
                    pid
                );
            }

            let result = child.kill();
            logging!(
                trace,
                Type::Core,
                "Sidecar stopped (PID: {:?}, Result: {:?})",
                pid,
                result
            );
        }
        }
    }

    pub(super) async fn start_core_by_service(&self) -> Result<()> {
        logging!(info, Type::Core, "Starting core in service mode");
        let config_file = Config::generate_file(crate::config::ConfigType::Run).await?;

        // 交接时等待 sidecar 释放 ext-controller 通道。
        #[cfg(target_os = "windows")]
        {
            use crate::constants::timing;
            let mut last_err = None;
            for attempt in 0..timing::SERVICE_START_RETRIES {
                match service::run_core_by_service(&config_file).await {
                    Ok(()) => {
                        self.set_running_mode(RunningMode::Service);
                        return Ok(());
                    }
                    Err(e) => {
                        logging!(
                            warn,
                            Type::Core,
                            "service start attempt {}/{} failed: {}",
                            attempt + 1,
                            timing::SERVICE_START_RETRIES,
                            e
                        );
                        last_err = Some(e);
                        tokio::time::sleep(timing::SERVICE_START_RETRY_DELAY).await;
                    }
                }
            }
            Err(last_err.unwrap_or_else(|| anyhow::anyhow!("service start failed")))
        }

        #[cfg(not(target_os = "windows"))]
        {
            service::run_core_by_service(&config_file).await?;
            self.set_running_mode(RunningMode::Service);
            Ok(())
        }
    }

    pub(super) async fn stop_core_by_service(&self) -> Result<()> {
        logging!(info, Type::Core, "Stopping service");
        defer! {
            self.set_running_mode(RunningMode::NotRunning);
        }
        service::stop_core_by_service().await?;
        Ok(())
    }
}

// [鸿蒙化] 把 run 配置里 tun 段的 enable 值压回 false（无 fd 的普通模式启动时防
// mihomo 自建 TUN 失败）。仅做文本级替换 "enable: true" → "enable: false"（tun 段内）。
#[cfg(target_env = "ohos")]
pub(crate) fn strip_tun_enable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tun = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("tun:") {
            in_tun = true;
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if in_tun {
            // 离开 tun 段：非缩进行（顶格 key）或新顶层 key
            if !trimmed.is_empty() && !line.starts_with(' ') && !line.starts_with('\t') {
                in_tun = false;
            } else if let Some(rest) = trimmed.strip_prefix("enable:") {
                let val = rest.trim();
                if val == "true" {
                    let indent = &line[..line.len() - trimmed.len()];
                    out.push_str(indent);
                    out.push_str("enable: false");
                    out.push('\n');
                    continue;
                }
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

// [鸿蒙化] Phase 2（B 阶段）：dlopen libmihomo_ohos.so 的库模式内核管理。
// 沿用桌面配置生成管线（Config::generate_file(Run) → verge 数据目录 clash-verge.yaml），
// homeDir/configPath 全部位于应用沙箱数据目录（utils/dirs.rs 经 tauri path API）。
#[cfg(target_env = "ohos")]
impl CoreManager {
    async fn start_core_by_mihomo_lib(&self) -> Result<()> {
        use crate::core::mihomo_ohos;

        logging!(info, Type::Core, "Starting core in library mode (dlopen libmihomo_ohos.so)");

        // 库加载失败 → Err（内核标记不可用；应用继续运行，前端得到明确错误串）
        let lib = mihomo_ohos::lib()?;

        // 沿用现有配置生成管线：runtime 配置写入 verge 数据目录（app_home_dir/clash-verge.yaml）
        let config_file = Config::generate_file(crate::config::ConfigType::Run).await?;
        let home_dir = dirs::app_home_dir()?;
        let home_str = dirs::path_to_str(&home_dir)?.to_owned();
        let config_str = dirs::path_to_str(&config_file)?.to_owned();

        // [鸿蒙化] geo 数据库预置：设备侧 GitHub 不可达，避免 hub.Parse 因 GEOIP/GEOSITE
        // 规则触发在线下载而卡死/失败。首启从 HAP 资源目录复制到内核工作目录（已存在则跳过）。
        // ohdev 未自动打包 bundle.resources，geo 文件由构建脚本放入 entry rawfile；
        // 运行时按候选路径探测（fork 的 assets 约定 / 标准 rawfile 沙箱视图）。
        {
            let mut candidates: Vec<std::path::PathBuf> = Vec::new();
            if let Ok(res_dir) = dirs::app_resources_dir() {
                candidates.push(res_dir);
            }
            for module in ["entry_desktop", "entry"] {
                candidates.push(
                    std::path::PathBuf::from("/data/storage/el1/base/haps")
                        .join(module)
                        .join("resources")
                        .join("rawfile"),
                );
            }
            for name in ["country.mmdb", "geoip.dat", "geosite.dat"] {
                let dst = home_dir.join(name);
                if dst.exists() {
                    continue;
                }
                for dir in &candidates {
                    let src = dir.join(name);
                    if src.exists() {
                        match std::fs::copy(&src, &dst) {
                            Ok(_) => {
                                logging!(info, Type::Core, "geo file {name} seeded from {}", src.display());
                                break;
                            }
                            Err(e) => logging!(warn, Type::Core, "copy geo file {name} failed: {e}"),
                        }
                    }
                }
            }
        }

        // TCP 控制器上下文同步（地址/secret）→ 插件 REST 与 WS 通道与内核一致。
        // 依据：插件 0.5.x LocalSocket 无 REST 回退；mihomo TCP 监听器强制 Bearer secret
        // 鉴权（unix 监听器跳过鉴权），详见 mihomo_ohos::sync_plugin_controller_ctx。
        mihomo_ohos::sync_plugin_controller_ctx().await;

        // 幂等保护：bridge 内已有内核运行时先优雅停止，确保 hub.Parse 可重入
        if lib.is_running() {
            logging!(warn, Type::Core, "libmihomo already running before start; stopping it first");
            if let Err(e) = lib.graceful_stop().or_else(|_| lib.stop()) {
                logging!(warn, Type::Core, "pre-start stop failed: {e:#}");
            }
            // v11：mihomo 已停 → 顺手回收 stale TUN fd（真正 close，释放系统 VPN 会话；
            // 治 2203002 僵尸——mihomo/sing-tun 都不 close 注入 fd，见 vpn_bridge.rs 模块头）
            crate::core::vpn_bridge::reap_stale_tun_fds();
        }

        logging!(
            info,
            Type::Core,
            "starting libmihomo: homeDir={home_str} configPath={config_str}"
        );

        // [鸿蒙化] Phase 3：TUN fd 中继 —— 等待 VPN Extension 经 SCM_RIGHTS 发来的 TUN fd
        //（至多 10s；槽位已有 fd 立即返回 Some；Extension 已联系过并断开（'B'）立即 None，
        // 避免 VPN 关闭后的每次重启空等超时。详见 core/vpn_bridge.rs）
        // [鸿蒙化] Phase 3.5（v5）：TUN 开关联动 —— enable_tun_mode 未开启时不等 fd，
        // 直接普通模式。Extension 侧（VpnExtAbility）2s 轮询 verge.yaml 对称联动：
        // UI 切换 → patch_verge 落盘 → Rust 走内核重启读配置、Extension 走轮询各自感知。
        let tun_enabled = Config::verge().await.latest_arc().enable_tun_mode.unwrap_or(false);
        let tun_fd = if tun_enabled {
            // 重置 contacted：开关"关→开"场景下，此前的 'B' 已把 contacted 置 true，
            // 不重置的话 wait_for_tun_fd 会立即放弃、等不到 Extension 重新 create 的新 fd
            crate::core::vpn_bridge::reset_contacted();
            crate::core::vpn_bridge::wait_for_tun_fd(std::time::Duration::from_secs(10)).await
        } else {
            logging!(info, Type::Core, "TUN switch off; skip fd wait, starting in normal mode");
            None
        };

        // hub.Parse 可能较慢（首次启动 geo 数据库下载等），放 spawn_blocking 避免卡住 worker
        // v7：Option<RawFd> 是 Copy，先留存（fd 将被下方 if-let 消费）供启动结果处理用
        let tun_attempted_fd = tun_fd;
        let start_result = if let Some(fd) = tun_fd {
            // TUN 模式：bridge 侧 injectTunFd 注入 gvisor tun(file-descriptor=fd) +
            // dns-hijack any:53 + fake-ip DNS 兜底配置
            logging!(info, Type::Core, "starting libmihomo in TUN mode with relayed fd={fd}");
            tokio::task::spawn_blocking(move || lib.start_config_file_with_tun_fd(&home_str, &config_str, fd))
                .await
                .map_err(|e| anyhow::anyhow!("libmihomo start task join failed: {e}"))?
        } else {
            // [鸿蒙化] 无 fd 的普通模式：配置里若残留 tun.enable=true（用户开了 TUN
            // 但 VPN 未授权/未连接），mihomo 会尝试自建 /dev/net/tun 而失败——
            // 落盘前把 run 配置的 tun.enable 压回 false（bridge 仅在有 fd 时接管 tun 段）。
            if let Ok(text) = tokio::fs::read_to_string(&config_str).await {
                if text.contains("tun:") || text.contains("tun\n") {
                    let patched = crate::core::manager::state::strip_tun_enable(&text);
                    if patched != text {
                        let _ = tokio::fs::write(&config_str, &patched).await;
                        logging!(info, Type::Core, "no TUN fd; tun.enable stripped from run config");
                    }
                }
            }
            logging!(info, Type::Core, "no TUN fd relayed; starting libmihomo in normal (non-TUN) mode");
            tokio::task::spawn_blocking(move || lib.start_config_file(&home_str, &config_str))
                .await
                .map_err(|e| anyhow::anyhow!("libmihomo start task join failed: {e}"))?
        };

        if let Err(e) = start_result {
            logging!(error, Type::Core, "failed to start libmihomo: {e:#}");
            // [鸿蒙化] v7 防黑洞：TUN 模式启动失败时，Extension 侧 VPN 与 table 98
            // 劫持路由仍然存活，而内核没有 TUN 监听器 → 整机流量黑洞（单点故障源）。
            // 落盘关闭 TUN 开关：借 v5 Extension 2s 轮询拆除 VPN + 路由，
            // 下次启动走普通模式自愈。直接编辑 verge 草稿落盘（不走 feat::patch_verge，
            // 避免其内核重启联动在失败路径里递归）。
            if tun_attempted_fd.is_some() {
                // v7：语义复位（本次启动未成功持 fd）+ 抓库侧 TUN 快照
                crate::core::vpn_bridge::mark_core_tun_fd(-1);
                let ts = lib.tun_status();
                if !ts.is_empty() {
                    logging!(error, Type::Core, "[OHOS][v7] tun status on start failure: {ts}");
                }
                logging!(
                    error,
                    Type::Core,
                    "[OHOS][v7] TUN start failed; disabling enable_tun_mode so Extension tears down VPN (avoid network blackhole)"
                );
                let verge = Config::verge().await;
                verge.edit_draft(|d| {
                    d.enable_tun_mode = Some(false);
                });
                verge.apply();
                let verge_data = Config::verge().await.latest_arc();
                logging_error!(Type::Core, verge_data.save_file().await);
            }
            return Err(e);
        }

        // 前端语义不变：库模式对外仍呈现 Sidecar
        self.set_running_mode(RunningMode::Sidecar);
        match lib.version() {
            Ok(v) => logging!(info, Type::Core, "libmihomo core started: {v}"),
            Err(_) => logging!(info, Type::Core, "libmihomo core started"),
        }
        // v7：标记内核当前在用 fd（TUN 成功 → fd；普通模式 → -1），
        // 供 vpn_bridge::schedule_restart 识别「同一 fd 重复投递」跳过冗余重启
        crate::core::vpn_bridge::mark_core_tun_fd(tun_attempted_fd.unwrap_or(-1));
        // [鸿蒙化] v8：TUN 启动成功 → 清掉 restart 前写的 vpn_needfd 残留信号，
        // 防 Extension 下轮轮询重投新 fd 副本引发冗余 restart。普通模式成功则**保留**
        // 信号：enable_tun_mode=true 却 10s 无投递（Extension 卡死）属异常场景，若
        // Extension 恢复，残留信号会让它重投 → schedule_restart 自动切回 TUN 自愈。
        if tun_attempted_fd.is_some() {
            crate::core::vpn_bridge::clear_need_fd_signal();
        }
        // [鸿蒙化] v7：TUN 模式启动成功后记录库侧 sing-tun 实时状态（enable/fd/
        // stack/dns-hijack/lastTunError），消灭「内核活着但 TUN 数据面死亡」的诊断盲区
        if let Some(fd) = tun_attempted_fd {
            let ts = lib.tun_status();
            if !ts.is_empty() {
                logging!(info, Type::Core, "[OHOS][v7] tun status after start (fd={fd}): {ts}");
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn create_and_assign_sidecar_job(child_pid: u32) -> Result<OwnedHandle> {
    unsafe {
        let raw_job: HANDLE = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw_job.is_null() {
            return Err(last_win32_error("CreateJobObjectW failed"));
        }
        let job = OwnedHandle::from_raw_handle(raw_job);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        let set_info_result = SetInformationJobObject(
            job.as_raw_handle() as HANDLE,
            JobObjectExtendedLimitInformation,
            &mut info as *mut _ as *mut _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if set_info_result == 0 {
            return Err(last_win32_error("SetInformationJobObject failed"));
        }

        let raw_process_handle = OpenProcess(
            PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_QUERY_INFORMATION,
            0,
            child_pid,
        );
        if raw_process_handle.is_null() {
            return Err(last_win32_error("OpenProcess failed"));
        }
        let process_handle = OwnedHandle::from_raw_handle(raw_process_handle);

        let assign_result = AssignProcessToJobObject(job.as_raw_handle(), process_handle.as_raw_handle());
        if assign_result == 0 {
            return Err(last_win32_error("AssignProcessToJobObject failed"));
        }

        Ok(job)
    }
}

#[cfg(target_os = "windows")]
fn last_win32_error(operation: &'static str) -> anyhow::Error {
    anyhow::Error::new(std::io::Error::last_os_error()).context(operation)
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::create_and_assign_sidecar_job;
    use anyhow::Result;
    use std::{
        process::{Child, Command, Stdio},
        thread::sleep,
        time::{Duration, Instant},
    };

    // 起一个长命子进程用于验证 Job Object 的生命周期绑定。
    // 直接使用 System32 下的 ping.exe，避免 cmd 中间层。
    fn spawn_long_lived() -> Result<Child> {
        let child = Command::new("ping")
            .args(["-n", "999", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(child)
    }

    // 在超时内轮询子进程是否退出，返回是否已退出。
    fn wait_until_exited(child: &mut Child, timeout: Duration) -> Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            if child.try_wait()?.is_some() {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            sleep(Duration::from_millis(50));
        }
    }

    // 成功路径：进程被分配进 Job Object 后仍存活；drop Job 句柄触发
    // KILL_ON_JOB_CLOSE，进程应在超时内被 OS 终止。
    #[test]
    fn job_kills_child_on_handle_drop() -> Result<()> {
        let mut child = spawn_long_lived()?;

        let job = create_and_assign_sidecar_job(child.id())?;

        // 分配后进程应仍在运行。
        assert!(
            child.try_wait()?.is_none(),
            "child should still be running after being assigned to the job"
        );

        // 关闭 Job 句柄，OS 应连带终止其成员进程。
        drop(job);

        assert!(
            wait_until_exited(&mut child, Duration::from_secs(5))?,
            "child should be terminated after the job handle is dropped"
        );

        Ok(())
    }

    // 失败路径：对一个不存在的 PID 调用时 OpenProcess 应失败，函数返回 Err。
    #[test]
    fn returns_err_for_invalid_pid() {
        // PID 必须为 4 的倍数且极不可能存在；0xFFFF_FFFC 对应不到真实进程。
        let result = create_and_assign_sidecar_job(0xFFFF_FFFC);
        assert!(result.is_err(), "expected Err for a non-existent PID");
    }
}
