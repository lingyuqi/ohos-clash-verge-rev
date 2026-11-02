// [鸿蒙化] Phase 3: VPN Extension —— create TUN 后经 SCM_RIGHTS 把 fd 中继给主进程 Rust(libapp_lib.so)
// 移植自已真机验证的 POC: workspace/demos/vpn-poc/.../VpnPocExtAbility.ets
// 协议: 每次连接一发 —— 'F' + SCM_RIGHTS(tun fd)（TUN 建立）/ 'B'（断开 bye）；Rust 回 'A' ack。
// v3 候选路径（真机证据：v2 三候选与 Rust 监听集不相交导致断网）：
//   候选根 = {本 context.filesDir} + 推导出的对侧层级根
//     - filesDir 含 /haps/（模块级）→ 补 {前缀}/files（应用级）+ {前缀}/haps/entry_desktop/files（主进程模块）
//     - filesDir 不含 /haps/（应用级）→ 补 {filesDir}/haps/entry_desktop/files（主进程模块）
//   每根 × 3 命名：根直接放 sock / 根/bundleName/ / 根/APP_ID(连字符)/
//   Rust 侧 vpn_bridge::ohos_standard_roots() 对称监听全部标准根 → 两侧集合必然相交。
// v4 重试 + 自毁（真机证据 2026-09-11 12:00：路径集已完全对齐（6=6，filesDir 与主进程
//   BASE_PATH 相同），但 6 次 sendFd 全部 ENOENT —— sendFd 全部发生在主进程 bind
//   （12:00:21.05）之前，fd 发完即弃无重试 → 中继永久丢失 → TUN 劫持流量无人读 → 断网）：
//   ① sendFd 失败每 500ms 重试全部候选，最多 40 轮（20s，覆盖任何 bind 延迟；
//      主进程 fd 迟到时 Rust 侧 schedule_restart 会自动切 TUN 模式）
//   ② 20s 后仍无监听 → 主动 destroy VPN：宁可 TUN 不工作，不能整机断网
//   ③ vpn_debug.log 全部行加时间戳（本轮定位时序全靠它）
//   另：Extension 的 hilog 真机抓不到（buffer 被系统日志冲刷），关键观测落盘 {filesDir}/vpn_debug.log。
// v5 开关联动（真机证据 2026-09-11 15:02 T5：verge.yaml enable_tun_mode=false 时
//   tun.enable=true/路由劫持=1/接口=1/sendFd=1 —— EntryAbility 无条件拉起 + 本类无条件
//   create+sendFd + Rust wait_for_tun_fd 无条件收 fd，三处叠加导致"UI 关 TUN 无效"）：
//   ① onCreate 不再无条件 create，改为 2s 轮询 verge.yaml 的 enable_tun_mode：
//     true → create VPN + sendFd；false → sendBye（清 Rust fd 槽位）+ destroy VPN
//    （释放 vpn-tun 路由劫持，防止"内核已普通模式但接口仍劫持"的黑洞断网）
//   ② create 失败 / relay 20s 失败 → 30s 冷却（防 2s 轮询 × 系统拒绝 的 create 风暴）
//   ③ Rust 侧对称改动：state.rs enable=false 跳过 wait_for_tun_fd；vpn_bridge
//     schedule_restart 增加 enable 防御 + reset_contacted()（详见对应文件）
//   联动语义：UI 切换 → patch_verge 落盘 verge.yaml → 内核重启（Rust 读配置）+
//   本类轮询（≤2s 感知）各自收敛，无需新增 IPC 通道。
// v8 destroy 半销毁修复 + 内核重启 fd 重投（真机证据 2026-09-12 verify-func T7 +
//   diagnose14：运行中"关 TUN → 开 TUN"后 create 持续 2200003/2203002 失败 8 分钟+，
//   vpn-tun 接口残留而劫持路由已清——destroy promise ok 但系统侧半销毁；且本类从未
//   close create 返回的 tun fd，fd 引用泄漏）：
//   ① destroyVpnSafely 统一负责 close tunFd + 置 -1（switch-off/relay-failed/
//      onDestroy 不再外部置 -1）；close 的仅是本进程引用，主进程 SCM_RIGHTS
//      副本不受影响（FAQ faqs-local-file-manager-21：fd 双方各自管理）
//   ② create 连续失败计数 ≥5 → 落盘提示需重启应用（框架侧实例卡死无进程内自愈）
//   ③ 内核重启（配置变更等）会 close 主进程侧 fd 副本并清槽位，重启前写信号文件
//      {app_home}/vpn_needfd；本类轮询发现 → 删除 → 重投当前 fd（请求-投递模式。
//      不用盲目心跳：SCM_RIGHTS 每次投递主进程都拿到新 fd 号，盲目心跳会让
//      vpn_bridge 的同 fd 比对永不相等 → 内核被反复重启）
// v9 进程级生命周期（真机证据 2026-09-12 diagnose15：v8 的 close fd 已生效——
//   `closed tunFd=32` 落盘，但 16s 后二次 create 仍 2200003/2203002 死循环 8 分钟+。
//   2203002 = "VPN exist already, please execute destroy first"：进程内 destroy()
//   promise ok 但系统侧 VPN 实例半销毁（僵尸），同进程再 create 永久失败。
//   唯一可靠恢复 = Extension 进程死亡 → 系统强制回收 VPN 实例（16:09 force-stop
//   → 16:10 新进程 create ok 实锤）。而 VpnExtensionContext 无 terminateSelf
//   （SDK d.ts 实证：空类，ExtensionContext 也无），Extension 无法自杀 →：
//   ① 墓碑：switch-off / relay 最终失败 / create 连续失败≥5 → 写
//      {filesDir}/vpn_ext_dead 后进入待死态（dying=true：停写心跳 + pollSwitch
//      直接 return，不再 create/destroy/relay——防快速开关循环时待死进程抢跑
//      create 再撞僵尸）
//   ② 心跳：每轮 pollSwitch 覆写 {filesDir}/vpn_ext_heartbeat（内容=Date.now() 毫秒）
//   ③ 主进程 EntryAbility 2s 轮询判活（详见 EntryAbility.ets）：need 且墓碑 →
//      stopVpnExtensionAbility 杀本进程（系统随之回收 VPN 实例，解除僵尸）→
//      下一轮拉起全新进程；need 且心跳停跳 >10s（系统杀死/崩溃）→ 直接拉起
//   ④ onCreate 删上一代墓碑残留（EntryAbility 拉起前也删，双保险）
// v10 去 destroy 化（真机证据 2026-09-12 verify-v9：v9 墓碑+换代机制全部按设计工作
//   —— 墓碑落盘/心跳停跳/进程换代/墓碑清理 4 项 PASS，但换代后的新进程 create 仍
//   2200003/2203002 失败：16:46:10 与 16:48:24 两代新进程均撞墙；唯一成功点是
//   16:49:21 whole-app force-stop 后的 16:49:32。且 16:51:36→16:52:34 存在 58s
//   无尝试安静期仍失败——"等系统慢慢回收"不成立。结论修正 v9：僵尸不是"进程内
//   destroy 半销毁"，而是 destroy() 本身在系统侧留下的**应用级**残骸——Extension
//   进程死亡清不掉，只有全部进程死亡（force-stop）才清得掉。而 T3 回归（kill
//   :vpn 进程、从不 destroy）接口/路由立即回收——进程死亡才是系统期望的 VPN
//   生命周期终点。故 v10 所有路径不再调用 conn.destroy()：
//   ① switch-off / relay 最终失败 / onDestroy：close fd + 置引用 null
//      （abandonVpnSafely），VPN 实例留给进程死亡时系统强制回收
//   ② 主进程 EntryAbility 对墓碑无条件响应（不再依赖 TUN 开关态）——fd 已关而
//      劫持路由未收的窗口必须靠"尽快 stop 本进程"收口，否则断网窗口悬置
//   ③ 代价：关 TUN 后有 ~2-6s 流量黑洞（fd 已关、路由等进程死亡回收）——
//      用户主动关 TUN 的短暂切换代价，可接受（对比 v5 时代的永久劫持黑洞）
import { VpnExtensionAbility, vpnExtension, connection } from '@kit.NetworkKit';
import { Want } from '@kit.AbilityKit';
import { BusinessError } from '@kit.BasicServicesKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { fileIo } from '@kit.CoreFileKit';
import vpnbridge from 'libvpnbridge.so';

const TAG: string = 'VpnExtAbility';
const DOMAIN: number = 0x0000;
const BUNDLE_NAME: string = 'io.github.clash_verge_rev.clash_verge_rev';
const APP_ID_DASHED: string = 'io.github.clash-verge-rev.clash-verge-rev';
const SOCK_NAME: string = '/vpn_bridge.sock';
const RELAY_RETRY_MAX: number = 40;
const RELAY_RETRY_INTERVAL_MS: number = 500;
const BYE_RETRY_MAX: number = 3;
// v5: 开关轮询周期 与 create/relay 失败冷却
const SWITCH_POLL_INTERVAL_MS: number = 2000;
const ATTEMPT_COOLDOWN_MS: number = 30000;
// v9: 墓碑/心跳文件（EntryAbility 判活用；见文件头 v9 段）
const HEARTBEAT_FILE: string = '/vpn_ext_heartbeat';
const TOMBSTONE_FILE: string = '/vpn_ext_dead';

export default class VpnExtAbility extends VpnExtensionAbility {
  private vpnConnection: vpnExtension.VpnConnection | null = null;
  private tunFd: number = -1;
  private pollTimer: number = -1;
  private lastSwitch: boolean = false;
  // 上次 create/relay 尝试失败时间戳（0=无失败）；冷却内不再尝试 create
  private lastAttemptFailAt: number = 0;
  // v8: create 连续失败计数（持续失败=框架侧 VPN 实例卡死，提示需重启应用）
  private createFailCount: number = 0;
  // v9: 待死态（墓碑已写，等主进程 stop 杀本进程）—— 见文件头 v9 段
  private dying: boolean = false;

  onCreate(want: Want): void {
    hilog.info(DOMAIN, TAG, 'onCreate: VPN Extension started (auth granted)');
    // Extension 的 hilog 真机抓不到，filesDir 具体值也从未在真机确认过 —— 落盘留证
    this.debugLog(this.nowStr() + ' === VpnExtAbility onCreate; filesDir=' +
      this.context.filesDir + ' ===');
    // v9: 重生清理上一代墓碑残留（EntryAbility 拉起前也删，双保险）
    this.removeTombstoneOnBirth();
    // v5: 轮询 verge.yaml 开关决定 create/destroy（首轮立即执行，后续每 2s）
    this.pollSwitch();
    this.pollTimer = setInterval(() => {
      this.pollSwitch();
    }, SWITCH_POLL_INTERVAL_MS);
  }

  // v5: 开关轮询 —— enable_tun_mode=true 且当前无 VPN → create+relay；
  // false 且 VPN 存在 → bye + destroy（释放路由，防内核普通模式下的劫持黑洞）
  private pollSwitch(): void {
    // v9: 待死态直接返回 —— 停写心跳（主进程判死依据）且不再 create/destroy/relay
    //（防快速开关循环时待死进程抢跑 create 再撞 2203002 僵尸）
    if (this.dying) {
      return;
    }
    // v9: 心跳（覆写毫秒时间戳）—— 主进程 EntryAbility 据此判活
    this.writeHeartbeat();
    const enabled: boolean = this.readTunSwitch();
    if (enabled !== this.lastSwitch) {
      this.debugLog(this.nowStr() + ' [switch] enable_tun_mode=' + enabled);
      this.lastSwitch = enabled;
    }
    if (enabled) {
      const inCooldown: boolean =
        this.lastAttemptFailAt > 0 && Date.now() - this.lastAttemptFailAt < ATTEMPT_COOLDOWN_MS;
      if (this.vpnConnection === null && !inCooldown) {
        this.createVpnAndRelay();
      } else if (this.vpnConnection !== null && this.tunFd >= 0) {
        // v8: 主进程重启内核会 close 其持有的 fd 副本并清空槽位，之后写信号文件
        // {app_home}/vpn_needfd 请求新副本。轮询发现信号 → 删除（先删后投）→ 重投。
        if (this.consumeNeedFdSignal()) {
          this.debugLog(this.nowStr() + ' [needfd] signal consumed; re-relaying tunFd=' + this.tunFd);
          this.relayFd(this.tunFd);
        }
      }
    } else if (this.vpnConnection !== null) {
      // 先通知主进程清 fd 槽位。v10: 不再调用 destroy()（详见文件头 v10 段）——
      // close 本进程 fd 副本 + 墓碑待死，劫持路由/接口留给系统在进程死亡时强制回收
      //（主进程见墓碑即 stop 本进程，断网窗口 ~2-6s）
      this.debugLog(this.nowStr() + ' [switch-off] closing fd + tombstone (no destroy; system reaps on process death)');
      this.sendByeBestEffort();
      this.abandonVpnSafely('switch-off');
      // v9: 写墓碑进入待死态，主进程见墓碑会 stop 本进程并在下轮拉起全新实例
      this.markDying('switch-off');
    }
  }

  // v5: 读主进程维护的 verge.yaml 中 enable_tun_mode（true 之外的一切值——
  // false/null/字段缺失/文件不存在（首次安装尚未生成）—— 均视为关闭）。
  // 权威位置 = 主进程 app_home_dir = {filesDir}/APP_ID_DASHED/（真机 S6 证据）；
  // 对称枚举双命名 + 应用级根，布局变化时仍可命中。
  private readTunSwitch(): boolean {
    const base: string = this.context.filesDir;
    const roots: string[] = [base];
    const idx: number = base.indexOf('/haps/');
    if (idx >= 0) {
      const prefix: string = base.substring(0, idx);
      if (prefix + '/files' !== base) {
        roots.push(prefix + '/files');
      }
    }
    for (const r of roots) {
      for (const sub of [APP_ID_DASHED, BUNDLE_NAME]) {
        const p: string = r + '/' + sub + '/verge.yaml';
        try {
          const text: string = fileIo.readTextSync(p);
          const lines: string[] = text.split('\n');
          for (const line of lines) {
            if (line.startsWith('enable_tun_mode:')) {
              return line.indexOf('true') >= 0;
            }
          }
          // 文件存在但无该字段 → 视为关闭
          return false;
        } catch (_e) {
          // 文件不存在 → 尝试下一候选
        }
      }
    }
    return false;
  }

  // v5: 原 onCreate 的 create 流程抽出，由轮询按需调用（幂等入口：仅 vpnConnection 为空时调用）
  private createVpnAndRelay(): void {
    try {
      this.vpnConnection = vpnExtension.createVpnConnection(this.context);
    } catch (e) {
      const err: BusinessError = e as BusinessError;
      hilog.error(DOMAIN, TAG, 'createVpnConnection failed: code=%{public}d msg=%{public}s',
        err.code, err.message);
      this.debugLog(this.nowStr() + ' [create] createVpnConnection failed code=' + err.code);
      this.lastAttemptFailAt = Date.now();
      return;
    }

    const tunAddr: connection.NetAddress = {
      address: '10.233.0.1',
      family: 1,
      port: 0
    };
    const linkAddr: connection.LinkAddress = {
      address: tunAddr,
      prefixLength: 24
    };
    const config: vpnExtension.VpnConfig = {
      addresses: [linkAddr],
      mtu: 1400,
      dnsAddresses: ['223.5.5.5'],
      // 防环路：本应用自身流量不走 VPN（mihomo 与 UI 同进程/同应用）
      blockedApplications: [BUNDLE_NAME]
    };

    this.vpnConnection.create(config).then((fd: number) => {
      this.tunFd = fd;
      this.createFailCount = 0;
      hilog.info(DOMAIN, TAG, 'VPN create ok, tun fd=%{public}d', fd);
      this.debugLog(this.nowStr() + ' [create] VPN create ok tunFd=' + fd);
      this.relayFd(fd);
    }).catch((err: BusinessError) => {
      hilog.error(DOMAIN, TAG, 'VPN create failed: code=%{public}d msg=%{public}s',
        err.code, err.message);
      this.createFailCount++;
      this.debugLog(this.nowStr() + ' [create] VPN create failed code=' + err.code +
        ' (cooldown ' + (ATTEMPT_COOLDOWN_MS / 1000) + 's, consecutive fails=' + this.createFailCount + ')');
      if (this.createFailCount >= 5) {
        // v9: 持续失败≈框架侧 VPN 实例半销毁卡死（2203002 僵尸族），进程内已无法
        // 自愈 → 写墓碑待死。主进程见墓碑 → stop 杀本进程（系统强制回收 VPN 实例）
        // → 拉起全新进程重试（进程级自愈，替代 v8 的"提示用户手动重启应用"）
        this.debugLog(this.nowStr() + ' [create] ' + this.createFailCount +
          ' consecutive failures — writing tombstone; main process will stop & respawn this extension');
        this.markDying('create-failed');
      }
      this.vpnConnection = null;
      this.lastAttemptFailAt = Date.now();
    });
  }

  // v3 对称枚举：候选根 = filesDir 本身 + 推导出的对侧层级根，每根 × 3 命名（见文件头注释）
  private candidatePaths(): string[] {
    const base: string = this.context.filesDir;
    const roots: string[] = [base];
    const idx: number = base.indexOf('/haps/');
    if (idx >= 0) {
      // filesDir 为模块级 → 补应用级 + 主进程模块级（tauri BASE_PATH = entry_desktop 模块）
      const prefix: string = base.substring(0, idx);
      this.pushUnique(roots, prefix + '/files');
      this.pushUnique(roots, prefix + '/haps/entry_desktop/files');
    } else {
      // filesDir 为应用级 → 补主进程模块级
      this.pushUnique(roots, base + '/haps/entry_desktop/files');
    }
    const paths: string[] = [];
    for (const r of roots) {
      paths.push(r + SOCK_NAME);
      paths.push(r + '/' + BUNDLE_NAME + SOCK_NAME);
      paths.push(r + '/' + APP_ID_DASHED + SOCK_NAME);
    }
    return paths;
  }

  private pushUnique(arr: string[], v: string): void {
    if (arr.indexOf(v) < 0) {
      arr.push(v);
    }
  }

  // 本地时间 HH:MM:SS（vpn_debug.log 每行时间戳，定位时序用）
  private nowStr(): string {
    const d: Date = new Date();
    const h: string = d.getHours() < 10 ? '0' + d.getHours() : '' + d.getHours();
    const m: string = d.getMinutes() < 10 ? '0' + d.getMinutes() : '' + d.getMinutes();
    const s: string = d.getSeconds() < 10 ? '0' + d.getSeconds() : '' + d.getSeconds();
    return h + ':' + m + ':' + s;
  }

  // 关键观测落盘（hilog 抓不到本 Extension 日志；append 到 {filesDir}/vpn_debug.log）
  private debugLog(msg: string): void {
    try {
      const logPath: string = this.context.filesDir + '/vpn_debug.log';
      const f: fileIo.File = fileIo.openSync(logPath,
        fileIo.OpenMode.READ_WRITE | fileIo.OpenMode.CREATE | fileIo.OpenMode.APPEND);
      fileIo.writeSync(f.fd, msg + '\n');
      fileIo.closeSync(f);
    } catch (_e) {
      // 落盘失败只能忽略（不能因观测手段拖垮中继主流程）
    }
  }

  // v9: 覆写式小文件写入（fs 无 writeTextSync，用 openSync(TRUNC)+writeSync 组合）
  private writeSmallFile(path: string, content: string): void {
    const f: fileIo.File = fileIo.openSync(path,
      fileIo.OpenMode.READ_WRITE | fileIo.OpenMode.CREATE | fileIo.OpenMode.TRUNC);
    fileIo.writeSync(f.fd, content);
    fileIo.closeSync(f);
  }

  // v9: 心跳 —— 每轮 pollSwitch 覆写 {filesDir}/vpn_ext_heartbeat（毫秒时间戳）。
  // 主进程 EntryAbility 轮询读取：距今 >10s 视为 Extension 已死（待死态主动停跳）。
  private writeHeartbeat(): void {
    try {
      this.writeSmallFile(this.context.filesDir + HEARTBEAT_FILE, '' + Date.now());
    } catch (_e) {
      // 心跳写失败只能忽略；主进程还有墓碑等判据兜底
    }
  }

  // v9: 墓碑 + 待死态 —— 幂等（重复调用只生效一次）。
  // 写 {filesDir}/vpn_ext_dead（reason:毫秒）供主进程发现后 stop 本进程；
  // 进程死亡触发系统强制回收 VPN 实例（2203002 僵尸唯一可靠解药，diagnose15 实锤）。
  private markDying(reason: string): void {
    if (this.dying) {
      return;
    }
    this.dying = true;
    try {
      this.writeSmallFile(this.context.filesDir + TOMBSTONE_FILE, reason + ':' + Date.now());
    } catch (_e) {
      // 墓碑写失败也进入待死态（停心跳本身就是判死信号）
    }
    this.debugLog(this.nowStr() + ' [dying] tombstone written (reason=' + reason +
      '); heartbeat halted, waiting for main process to stop this extension');
  }

  // v9: onCreate 重生清理 —— 删除上一代墓碑（ENOENT 属正常）
  private removeTombstoneOnBirth(): void {
    try {
      fileIo.unlinkSync(this.context.filesDir + TOMBSTONE_FILE);
      this.debugLog(this.nowStr() + ' [dying] stale tombstone removed on rebirth');
    } catch (_e) {
      // 无墓碑残留（正常路径）
    }
  }

  // v4: sendFd 带重试 —— 真机证据表明 Extension 拿到 fd 可能早于主进程 bind（v3 及之前
  // 发完即弃导致 fd 永久丢失、整机断网）。每轮尝试全部候选，500ms 间隔最多 40 轮（20s）。
  private relayFd(fd: number): void {
    this.relayFdAttempt(fd, 0);
  }

  // v8: 主进程内核重启的 fd 重投信号（请求-投递模式）。
  // 主进程 restart_core 前会清 fd 槽位并在 {app_home}/vpn_needfd 落一个信号文件；
  // 本方法轮询时发现信号 → 删除（先删后投：删除失败不投，避免重复投递循环重启）
  // → 返回 true 由调用方重投当前 fd。
  // 为什么不用盲目心跳：SCM_RIGHTS 每次投递主进程都获得**新 fd 号**，心跳会令
  // vpn_bridge 的 slot_fd == running_fd 比对永不相等 → 内核被反复重启。
  private consumeNeedFdSignal(): boolean {
    const base: string = this.context.filesDir;
    const roots: string[] = [base];
    const idx: number = base.indexOf('/haps/');
    if (idx >= 0) {
      const prefix: string = base.substring(0, idx);
      if (prefix + '/files' !== base) {
        roots.push(prefix + '/files');
      }
    }
    for (const r of roots) {
      for (const sub of [APP_ID_DASHED, BUNDLE_NAME]) {
        const p: string = r + '/' + sub + '/vpn_needfd';
        // accessSync 对不存在文件的行为跨 SDK 版本不一（返回 false / 抛 ENOENT），两种都兼容
        let exists: boolean = false;
        try {
          exists = fileIo.accessSync(p);
        } catch (_e) {
          exists = false;
        }
        if (!exists) {
          continue;
        }
        try {
          fileIo.unlinkSync(p);
          return true;
        } catch (_e) {
          this.debugLog(this.nowStr() + ' [needfd] unlink failed: ' + p + ' (retry next round)');
          return false;
        }
      }
    }
    return false;
  }

  private relayFdAttempt(fd: number, attempt: number): void {
    // 重试期间被销毁/更换（onDestroy / switch-off 置 tunFd=-1）则放弃
    if (this.tunFd !== fd) {
      this.debugLog(this.nowStr() + ' [relay] abandoned at round=' + attempt + ' (tun fd changed/destroyed)');
      return;
    }
    const paths: string[] = this.candidatePaths();
    const lines: string[] = [];
    if (attempt === 0) {
      lines.push(this.nowStr() + ' [relay] filesDir=' + this.context.filesDir + ' tunFd=' + fd +
        ' candidates=' + paths.length);
    }
    for (const p of paths) {
      const rc: number = vpnbridge.sendFd(p, fd);
      if (rc === 0) {
        hilog.info(DOMAIN, TAG, 'sendFd ok via %{public}s (tun fd=%{public}d, round=%{public}d)',
          p, fd, attempt);
        lines.push(this.nowStr() + ' sendFd OK round=' + attempt + ' path=' + p);
        this.debugLog(lines.join('\n'));
        return;
      }
      if (attempt === 0) {
        lines.push('sendFd rc=' + rc + ' path=' + p);
      }
    }
    if (attempt + 1 < RELAY_RETRY_MAX) {
      if (attempt === 0) {
        lines.push(this.nowStr() + ' all candidates ENOENT on round 0 (listener not bound yet?); ' +
          'retry every ' + RELAY_RETRY_INTERVAL_MS + 'ms x ' + RELAY_RETRY_MAX + ' rounds');
        this.debugLog(lines.join('\n'));
      } else if (attempt % 10 === 9) {
        this.debugLog(this.nowStr() + ' [relay] round=' + (attempt + 1) + '/' + RELAY_RETRY_MAX +
          ' still no listener');
      }
      setTimeout(() => {
        this.relayFdAttempt(fd, attempt + 1);
      }, RELAY_RETRY_INTERVAL_MS);
      return;
    }
    // 最终失败：主进程 20 秒无监听（未启动/已退出）。v10: 不 destroy ——
    // close fd + 墓碑待死（主进程 stop 本进程 → 进程死亡 → 系统回收劫持路由，
    // 恢复网络；宁可 TUN 暂不工作，不能让 vpn-tun 劫持流量无人读导致整机断网）。
    this.debugLog(this.nowStr() + ' [relay] FAILED after ' + RELAY_RETRY_MAX + ' rounds (~' +
      (RELAY_RETRY_MAX * RELAY_RETRY_INTERVAL_MS / 1000) + 's); closing fd + tombstone (no destroy)');
    hilog.error(DOMAIN, TAG, 'relayFd failed after all retries; tombstone + waiting for process death');
    this.lastAttemptFailAt = Date.now();
    // tunFd 的 close + 置 -1 统一由 abandonVpnSafely 负责（终止 relay 重试循环）
    this.abandonVpnSafely('relay-failed');
    // v9: 主进程长期无监听多半意味着本 Extension 已是上一代残留（应用重启过），
    // 墓碑待死等主进程按需重新拉起全新实例
    this.markDying('relay-failed');
  }

  private sendByeBestEffort(): void {
    this.sendByeAttempt(0);
  }

  private sendByeAttempt(attempt: number): void {
    const paths: string[] = this.candidatePaths();
    for (const p of paths) {
      const rc: number = vpnbridge.sendBye(p);
      if (rc === 0) {
        this.debugLog(this.nowStr() + ' [sendBye] ok via ' + p + ' round=' + attempt);
        return;
      }
    }
    if (attempt + 1 < BYE_RETRY_MAX) {
      setTimeout(() => {
        this.sendByeAttempt(attempt + 1);
      }, RELAY_RETRY_INTERVAL_MS);
      return;
    }
    this.debugLog(this.nowStr() + ' [sendBye] failed on all candidates x' + BYE_RETRY_MAX);
    hilog.warn(DOMAIN, TAG, 'sendBye failed on all candidate paths (ignored)');
  }

  // v10: 关闭本进程 tun fd 并放弃 VpnConnection 引用 —— 刻意不调用 conn.destroy()。
  // 真机证据三角互证（verify-v9 + diagnose15 + T3）：
  //   ① destroy() promise ok 但系统侧留下应用级残骸 → 同应用后续 create 持续
  //      2200003/2203002；Extension 进程换代无效（两代新进程照常失败），唯
  //      whole-app force-stop 后恢复 —— 残骸只有全部进程死亡才被清除
  //   ② 从不 destroy 而直接杀进程（T3 回归）：接口=0 路由=0 立即回收 ——
  //      进程死亡才是系统期望的 VPN 生命周期终点
  //   ③ v8 的 fd close 修复保留（防泄漏 + 终止 relay 重试循环）；close 的仅是
  //      本进程引用，主进程 SCM_RIGHTS 副本不受影响（FAQ faqs-local-file-manager-21）
  // 主进程 EntryAbility 见墓碑即 stop 本进程（无论 TUN 开关状态）——fd 已关而
  // 劫持路由未收的断网窗口靠进程死亡收口（~2-6s）。
  private abandonVpnSafely(reason: string): void {
    if (this.tunFd >= 0) {
      try {
        fileIo.closeSync(this.tunFd);
        this.debugLog(this.nowStr() + ' [abandon] closed tunFd=' + this.tunFd);
      } catch (_e) {
        this.debugLog(this.nowStr() + ' [abandon] close tunFd=' + this.tunFd + ' failed (already closed?)');
      }
      this.tunFd = -1;
    }
    if (this.vpnConnection !== null) {
      this.vpnConnection = null;
      this.debugLog(this.nowStr() + ' [abandon] vpnConnection released (reason=' + reason +
        '; no destroy — system reaps on process death)');
    }
  }

  onDestroy(): void {
    hilog.info(DOMAIN, TAG, 'onDestroy: notifying main process and closing tun fd');
    this.debugLog(this.nowStr() + ' === VpnExtAbility onDestroy ===');
    if (this.pollTimer >= 0) {
      clearInterval(this.pollTimer);
      this.pollTimer = -1;
    }
    this.sendByeBestEffort();
    // v10: 只 close fd（终止 relay 重试循环）—— 不 destroy，本进程即将死亡，
    // VPN 实例由系统在进程死亡时强制回收
    this.abandonVpnSafely('onDestroy');
  }
}
