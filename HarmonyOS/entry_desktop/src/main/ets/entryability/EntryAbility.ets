import {
  NativeAbility,
  LazyPlugin,
  AccessibilityPlugin,
  AccountPlugin,
  AppControlPlugin,
  AutostartPlugin,
  ClipboardPlugin,
  DeepLinkPlugin,
  FilesPlugin,
  // Alias to avoid name collision with the JS-layer GlobalShortcutPlugin from
  // '@tauri/plugin-global-shortcut' (a Tauri Plugin), which is imported below by the
  // plugins loop and used in STATIC_PLUGINS. The bridge plugin id is declared in
  // Rust (ApplicationLifecycle.bridgePlugins), so renaming the ArkTS import is safe.
  GlobalShortcutPlugin as GlobalShortcutBridgePlugin,
  MenuPlugin,
  PermissionPlugin,
  ResourcePlugin,
  StatusbarPlugin,
  UpdaterPlugin,
  UrlPlugin,
  WebviewPlugin,
  WindowPlugin,
} from '@ohos-rs/ability'
import Want from '@ohos.app.ability.Want'
import { AbilityConstant } from '@kit.AbilityKit';
import window from '@ohos.window';
import { PluginManager, Plugin } from '@tauri/app';
import app_lib from 'libapp_lib.so';
import { deviceInfo, BusinessError } from '@kit.BasicServicesKit';
// [鸿蒙化] Phase 3: 启动/停止 VPN Extension（TUN fd 经 SCM_RIGHTS 中继给 Rust 主进程）
// [鸿蒙化] v12(最小验证): socket = PAC mini server; connection = 系统 PAC 设置 API
import { vpnExtension, socket, connection } from '@kit.NetworkKit';
// [鸿蒙化] v9: VPN Extension 判活轮询（心跳/墓碑文件读取）
import { fileIo } from '@kit.CoreFileKit';

// [鸿蒙化] Phase 3: VPN Extension 常量（bundleName 见 AppScope/app.json5）
const VPN_EXT_BUNDLE: string = 'io.github.clash_verge_rev.clash_verge_rev';
const VPN_EXT_ABILITY: string = 'VpnExtAbility';
// [鸿蒙化] v9: 判活常量（与 VpnExtAbility.ets 的墓碑/心跳/needfd 约定配套）
// app_home 子目录双命名（Rust app_home_dir 与 Extension 候选枚举对称）
const VPN_APP_ID_DASHED: string = 'io.github.clash-verge-rev.clash-verge-rev';
// 心跳距今超过该值视为 Extension 已死（Extension 2s 写一次，5 个周期余量）
const VPN_EXT_HEARTBEAT_STALE_MS: number = 10000;
// 拉起冷却：stop 杀僵尸后至少隔一个轮询周期再拉起（让系统完成进程回收）
const VPN_EXT_RESPAWN_COOLDOWN_MS: number = 15000;
// 连续两次 stop 的最小间隔（防 stop 风暴）
const VPN_EXT_STOP_SETTLE_MS: number = 2000;
// 判活轮询周期（与 Extension pollSwitch 一致）
const VPN_EXT_POLL_INTERVAL_MS: number = 2000;
// [鸿蒙化] v12(最小验证): 系统代理 = 系统 PAC（OHOS 三方唯一系统级路径
// connection.setPacFileUrl, API 20+ 且 PC/2in1 支持解析启用）。PAC server 由本
// Ability 内置 TCPSocketServer 提供；PAC 内容全走 mihomo mixed-port 7897，
// DIRECT 兜底（mihomo 死/端口关 → 系统自动回直连，无黑洞风险）。
// 联动开关 = verge.yaml enable_system_proxy（UI"系统代理"开关落盘字段）。
const PAC_SERVER_PORT: number = 9099;
const PAC_URL: string = 'http://127.0.0.1:9099/proxy.pac';
const PAC_HTTP_BODY: string = 'function FindProxyForURL(url, host) { return "PROXY 127.0.0.1:7897; DIRECT"; }';

interface TauriNativeModule {
  tauri_init_plugins?: (manager: PluginManager) => string;
  tauriInitPlugins?: (manager: PluginManager) => string;
  tauri_handle_plugin_response?: (id: number, success: boolean, payload: string) => void;
  tauriHandlePluginResponse?: (id: number, success: boolean, payload: string) => void;
  tauri_send_channel_data?: (channelId: number, data: string) => void;
  tauriSendChannelData?: (channelId: number, data: string) => void;
}

interface PluginConfig {
  name: string;
  identifier: string;
  className: string;
  config: string;
}

const nativeModule: TauriNativeModule = app_lib;

const STATIC_PLUGINS: Map<string, Plugin> = new Map();

export default class EntryAbility extends NativeAbility {
  public moduleName: string = "app_lib"
  public defaultPage: boolean = true
  public mode: 'xcomponent' | 'webview' = 'webview'
  // Stored for handleNotificationAction to dispatch action-click events.
  private pluginManager: PluginManager | null = null;
  // [鸿蒙化] v9: VPN Extension 判活轮询状态
  private vpnExtPollTimer: number = -1;
  private lastExtSpawnAt: number = 0;
  private lastExtStopAt: number = 0;
  // [鸿蒙化] v12(最小验证): PAC server 与系统 PAC 状态
  private pacServer: socket.TCPSocketServer | null = null;
  private pacServerReady: boolean = false;
  private pacApplied: boolean = false;
  // v12搁置: 无 SET_PAC_URL ACL 时 setPacFileUrl 恒 201, 停试防 hilog 刷屏
  private pacDenied: boolean = false;
  // ArkTS-side BridgePlugin factories. These match the Rust-declared plugin ids in the
  // native module's ApplicationLifecycle.bridgePlugins; BridgeHostRegistry.prepare installs
  // them into every module host for this Ability session. Separate from the Tauri JS-layer
  // plugins below (PluginManager), which are a different transport (Rust<->JS).
  public bridgePlugins = [
    new LazyPlugin(() => new AccessibilityPlugin()),
    new LazyPlugin(() => new PermissionPlugin()),
    new LazyPlugin(() => new AppControlPlugin()),
    new LazyPlugin(() => new FilesPlugin()),
    new LazyPlugin(() => new ResourcePlugin()),
    new LazyPlugin(() => new WindowPlugin()),
    new LazyPlugin(() => new WebviewPlugin()),
    new LazyPlugin(() => new UrlPlugin()),
    new LazyPlugin(() => new ClipboardPlugin()),
    new LazyPlugin(() => new GlobalShortcutBridgePlugin()),
    new LazyPlugin(() => new DeepLinkPlugin()),
    new LazyPlugin(() => new AutostartPlugin()),
    new LazyPlugin(() => new MenuPlugin()),
    new LazyPlugin(() => new StatusbarPlugin()),
    new LazyPlugin(() => new AccountPlugin()),
    new LazyPlugin(() => new UpdaterPlugin()),
  ]

  async onCreate(want: Want, launchParam: AbilityConstant.LaunchParam): Promise<void> {
    console.info('[Tauri] ===== EntryAbility onCreate =====');
    await super.onCreate(want, launchParam);
    console.info('[Tauri] ===== super.onCreate done =====');
    await this.initTauriPlugins();
    this.handleNotificationAction(want);
    // [鸿蒙化] v13: 首次启动把 HAP rawfile 内置的 GeoIP/GeoSite 库释放到 mihomo
    // home 目录（早于任何内核启动/订阅激活）。背景：mihomo hub.Parse 解析
    // GEOIP/GEOSITE 规则时（geodata InitGeoIP/InitGeoSite）home 无对应文件会从
    // GitHub 下载（downloadToPath 90s 超时）——设备直连 GitHub 被墙 →
    // "can't download MMDB: context deadline exceeded" → 内核启动失败，且 90s
    // 卡顿期间配置验证互斥锁被占 → "Configuration validation is already
    // running"。预置文件后内核离线可启动。文件名与 mihomo constant/path.go
    // 探测约定兼容（MMDB 接受 Country.mmdb/geoip.db/geoip.metadb；GeoIP/
    // GeoSite 接受 geoip.dat/geosite.dat，均 EqualFold）。
    this.seedGeodata();
    // [鸿蒙化] v9: 按需拉起 VPN Extension（判活见 ensureVpnExt）+ 2s 轮询维护。
    // v3-v8 为无条件 startVpnExtensionAbility —— 运行中"关 TUN→开 TUN"后 create 撞
    // 2203002 僵尸 VPN（diagnose15 实锤：进程内 destroy 半销毁，唯进程死亡可解）。
    // v9 改为进程级生命周期：Extension 关 TUN 时写墓碑待死，本类发现即杀+重拉全新进程。
    this.ensureVpnExt();
    this.ensurePac();
    this.vpnExtPollTimer = setInterval(() => {
      this.ensureVpnExt();
      this.ensurePac();
    }, VPN_EXT_POLL_INTERVAL_MS);
  }

  async onDestroy(): Promise<void> {
    // [鸿蒙化] v12(最小验证): 退出前清系统 PAC（尽力而为；PAC 自带 DIRECT
    // 兜底，即使未清也不黑洞，仅回直连）
    if (this.pacApplied) {
      this.clearPac();
    }
    // [鸿蒙化] v9/v10: 停判活轮询 + 停止 VPN Extension（其 onDestroy 只 sendBye +
    // close fd，不 destroy —— 主进程与 Extension 双双进程死亡，系统随之强制回收
    // VPN 实例/接口/劫持路由，无 2203002 残骸）；顺带清理墓碑防下次冷启动误判
    if (this.vpnExtPollTimer >= 0) {
      clearInterval(this.vpnExtPollTimer);
      this.vpnExtPollTimer = -1;
    }
    this.stopVpnExtAndClearTombstone();
    await super.onDestroy();
  }

  private startVpnExt(): void {
    const want: Want = {
      bundleName: VPN_EXT_BUNDLE,
      abilityName: VPN_EXT_ABILITY
    };
    try {
      vpnExtension.startVpnExtensionAbility(want).then(() => {
        console.info('[Tauri] startVpnExtensionAbility ok');
      }).catch((err: BusinessError) => {
        console.warn('[Tauri] startVpnExtensionAbility failed: code=' + err.code + ' ' + err.message);
      });
    } catch (e) {
      console.warn('[Tauri] startVpnExtensionAbility threw: ' + (e as BusinessError).message);
    }
  }

  // [鸿蒙化] v9/v10: VPN Extension 判活与进程级生命周期维护（onCreate 后每 2s 轮询）。
  // 判据（与 VpnExtAbility.ets 文件头 v9/v10 段配套）：
  //   墓碑存在（{filesDir}/vpn_ext_dead，Extension 写）→ 无条件 stop 杀进程
  //     （v10: 不依赖 TUN 开关态 —— Extension 关 TUN 后 fd 已关而劫持路由仍在，
  //      只有进程死亡触发系统回收才能收口，否则断网窗口悬置；stop 成功后才删墓碑，
  //      失败保留下轮重试）
  //   need = verge.yaml enable_tun_mode=true OR {app_home}/vpn_needfd 信号存在
  //     （needfd 是 UI 开 TUN 后 restart_core 立即写的拉起信号，比 verge.yaml
  //      落盘更早 —— 见 feat/config.rs patch_verge 的落盘时序）
  //   无墓碑 + 心跳新鲜（{filesDir}/vpn_ext_heartbeat 距今 ≤10s）→ 活着，不动
  //   无墓碑 + 心跳停跳/缺失（系统杀死/崩溃/待死态停跳）+ need → 拉起（冷却节流）
  // v10 语义修正（verify-v9 实锤）：destroy() 会在系统侧留下应用级残骸（2203002
  // 僵尸），Extension 进程换代也清不掉，唯全部进程死亡可清 —— 故 Extension 侧
  // 已全面去 destroy 化（abandonVpnSafely），本类的 stop 杀进程 = 让系统在进程
  // 死亡时强制回收 VPN 实例（T3 回归实证：接口/路由立即清）。
  private ensureVpnExt(): void {
    // v10: 墓碑无条件处理（优先于 need 判定）
    if (this.vpnExtTombstoneExists()) {
      // 待死/已死 Extension：杀进程（系统随之回收 VPN 实例与劫持路由），
      // 下一轮再按 need 决定是否拉起。settle 间隔防 stop 风暴。
      if (Date.now() - this.lastExtStopAt < VPN_EXT_STOP_SETTLE_MS) {
        return;
      }
      this.lastExtStopAt = Date.now();
      console.warn('[Tauri] vpn ext tombstone found -> stopping extension (system reaps VPN on process death)');
      this.stopVpnExtAndClearTombstone();
      return;
    }
    const need: boolean = this.readTunSwitch() || this.needFdSignalExists();
    if (!need) {
      return;
    }
    if (this.vpnExtHeartbeatFresh()) {
      return;
    }
    if (Date.now() - this.lastExtSpawnAt < VPN_EXT_RESPAWN_COOLDOWN_MS) {
      return;
    }
    this.lastExtSpawnAt = Date.now();
    this.startVpnExt();
  }

  // v10: 杀待死 Extension —— stop 成功才删墓碑（失败保留，下轮重试；
  // 重生 Extension 的 onCreate 自删墓碑为双保险）
  private stopVpnExtAndClearTombstone(): void {
    const want: Want = {
      bundleName: VPN_EXT_BUNDLE,
      abilityName: VPN_EXT_ABILITY
    };
    try {
      vpnExtension.stopVpnExtensionAbility(want).then(() => {
        console.info('[Tauri] stopVpnExtensionAbility ok; tombstone cleared');
        this.removeVpnExtTombstone();
      }).catch((err: BusinessError) => {
        console.warn('[Tauri] stopVpnExtensionAbility failed: code=' + err.code + ' ' + err.message +
          ' (tombstone kept for retry)');
      });
    } catch (e) {
      console.warn('[Tauri] stopVpnExtensionAbility threw: ' + (e as BusinessError).message +
        ' (tombstone kept for retry)');
    }
  }

  // v9: 候选目录枚举（与 VpnExtAbility 的 readTunSwitch/candidatePaths 同源）——
  // filesDir 本身 + 推导出的对侧层级根（模块级 ↔ 应用级），布局变化时仍可命中
  private vpnExtDirCandidates(): string[] {
    const base: string = this.context.filesDir;
    const roots: string[] = [base];
    const idx: number = base.indexOf('/haps/');
    if (idx >= 0) {
      const prefix: string = base.substring(0, idx);
      if (prefix + '/files' !== base) {
        roots.push(prefix + '/files');
      }
    }
    return roots;
  }

  // v9: 读 verge.yaml 的 enable_tun_mode（true 之外的一切值视为关闭）。
  // 权威位置 = 主进程 app_home = {filesDir}/APP_ID_DASHED/，对称枚举双命名。
  private readTunSwitch(): boolean {
    for (const r of this.vpnExtDirCandidates()) {
      for (const sub of [VPN_APP_ID_DASHED, VPN_EXT_BUNDLE]) {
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

  // v9: needfd 信号存在性（只读不删 —— 消费归 Extension 的 consumeNeedFdSignal）
  private needFdSignalExists(): boolean {
    for (const r of this.vpnExtDirCandidates()) {
      for (const sub of [VPN_APP_ID_DASHED, VPN_EXT_BUNDLE]) {
        try {
          if (fileIo.accessSync(r + '/' + sub + '/vpn_needfd')) {
            return true;
          }
        } catch (_e) {
          // 不存在 → 下一候选
        }
      }
    }
    return false;
  }

  // v9: 墓碑存在性
  private vpnExtTombstoneExists(): boolean {
    for (const r of this.vpnExtDirCandidates()) {
      try {
        if (fileIo.accessSync(r + '/vpn_ext_dead')) {
          return true;
        }
      } catch (_e) {
        // 不存在 → 下一候选
      }
    }
    return false;
  }

  // v9: 删除墓碑（Extension 重生时也会自删，双保险）
  private removeVpnExtTombstone(): void {
    for (const r of this.vpnExtDirCandidates()) {
      try {
        fileIo.unlinkSync(r + '/vpn_ext_dead');
      } catch (_e) {
        // 不存在 → 下一候选
      }
    }
  }

  // v9: 心跳新鲜度（任一候选根下有 ≤10s 的心跳即视为活）
  private vpnExtHeartbeatFresh(): boolean {
    for (const r of this.vpnExtDirCandidates()) {
      try {
        const ts: number = parseInt(fileIo.readTextSync(r + '/vpn_ext_heartbeat'), 10);
        if (!isNaN(ts) && Date.now() - ts < VPN_EXT_HEARTBEAT_STALE_MS) {
          return true;
        }
      } catch (_e) {
        // 无心跳文件 → 下一候选
      }
    }
    return false;
  }

  // ============ [鸿蒙化] v12(最小验证): 系统代理 PAC 联动 ============

  // 读 verge.yaml 的 enable_system_proxy（UI"系统代理"开关落盘字段；仿 readTunSwitch）
  private readSysproxySwitch(): boolean {
    for (const r of this.vpnExtDirCandidates()) {
      for (const sub of [VPN_APP_ID_DASHED, VPN_EXT_BUNDLE]) {
        const p: string = r + '/' + sub + '/verge.yaml';
        try {
          const text: string = fileIo.readTextSync(p);
          const lines: string[] = text.split('\n');
          for (const line of lines) {
            if (line.startsWith('enable_system_proxy:')) {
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

  // 内置 PAC mini server：任何请求都回 PAC 脚本（HTTP/1.1 200, Connection: close）
  private startPacServer(): void {
    if (this.pacServer != null) {
      return;
    }
    const srv: socket.TCPSocketServer = socket.constructTCPSocketServerInstance();
    srv.on('connect', (client: socket.TCPSocketConnection) => {
      client.on('message', (info: socket.SocketMessageInfo) => {
        const resp: string = 'HTTP/1.1 200 OK\r\n' +
          'Content-Type: application/x-ns-proxy-autoconfig\r\n' +
          'Content-Length: ' + PAC_HTTP_BODY.length.toString() + '\r\n' +
          'Connection: close\r\n\r\n' + PAC_HTTP_BODY;
        const opt: socket.TCPSendOptions = { data: resp };
        client.send(opt).then(() => {
          console.info('[PAC] served pac to ' + info.remoteInfo.address + ':' + info.remoteInfo.port.toString());
          client.close().catch((_err: BusinessError) => {});
        }).catch((err: BusinessError) => {
          console.warn('[PAC] send failed: ' + err.code.toString() + ' ' + err.message);
        });
      });
      client.on('error', (err: BusinessError) => {
        console.warn('[PAC] client error: ' + err.code.toString() + ' ' + err.message);
      });
    });
    const listenAddr: socket.NetAddress = { address: '127.0.0.1', port: PAC_SERVER_PORT };
    srv.listen(listenAddr).then(() => {
      this.pacServerReady = true;
      console.info('[PAC] server listening 127.0.0.1:' + PAC_SERVER_PORT.toString());
    }).catch((err: BusinessError) => {
      console.warn('[PAC] listen failed: ' + err.code.toString() + ' ' + err.message);
      this.pacServer = null; // 失败释放，下轮重试
    });
    this.pacServer = srv;
  }

  // 设置系统 PAC（生效动作：其他遵守系统代理的应用按 PAC 走 mihomo 7897）
  private applyPac(): void {
    try {
      connection.setPacFileUrl(PAC_URL);
      this.pacApplied = true;
      console.info('[PAC] setPacFileUrl ok: ' + PAC_URL);
      connection.getDefaultHttpProxy().then((proxy: connection.HttpProxy) => {
        console.info('[PAC] getDefaultHttpProxy: ' + JSON.stringify(proxy));
      }).catch((err: BusinessError) => {
        console.warn('[PAC] getDefaultHttpProxy failed: ' + err.code.toString() + ' ' + err.message);
      });
    } catch (e) {
      const be: BusinessError = e as BusinessError;
      console.warn('[PAC] setPacFileUrl threw: ' + be.code.toString() + ' ' + be.message);
      if (be.code === 201) {
        // v12搁置: profile 无 SET_PAC_URL ACL（9568289 场景外的运行时表现），
        // 停止重试；将来拿到带 ACL 的 profile 后此标志随进程重启复位
        this.pacDenied = true;
        console.warn('[PAC] permission denied (201) — PAC disabled this session (no ACL in profile)');
      }
    }
  }

  // 清除系统 PAC（传空串；清除语义待实测，失败日志可见）
  private clearPac(): void {
    try {
      connection.setPacFileUrl('');
      console.info('[PAC] setPacFileUrl cleared (empty url)');
    } catch (e) {
      console.warn('[PAC] clear setPacFileUrl threw: ' + (e as BusinessError).code.toString() + ' ' + (e as BusinessError).message);
    }
    this.pacApplied = false;
  }

  // 轮询联动：enable_system_proxy=true → 起 server + setPacFileUrl；false → 清除
  private ensurePac(): void {
    if (this.pacDenied) {
      return; // v12搁置: 无 ACL 权限, 本会话停试
    }
    const on: boolean = this.readSysproxySwitch();
    if (on && !this.pacApplied) {
      this.startPacServer();
      if (!this.pacServerReady) {
        return; // listen 异步未就绪，下一轮（2s 后）再 apply
      }
      this.applyPac();
    } else if (!on && this.pacApplied) {
      this.clearPac();
    }
  }

  // ============ [鸿蒙化] v13: GeoIP/GeoSite 内置库释放 ============

  // 把 HAP rawfile 内置的 geodata 文件释放到 mihomo home（Rust app_home_dir =
  // data_dir/APP_ID = {filesDir}/VPN_APP_ID_DASHED/）。目标文件已存在则跳过
  // （不覆盖内核/REST 更新过的版本）；读取或写入失败只记日志，不阻断启动。
  private seedGeodata(): void {
    const homeDir: string = this.context.filesDir + '/' + VPN_APP_ID_DASHED;
    const geoFiles: string[] = ['country.mmdb', 'geoip.dat', 'geosite.dat'];
    try {
      fileIo.mkdirSync(homeDir, true);
    } catch (_e) {
      // 已存在或创建失败：单文件写入阶段自然暴露
    }
    for (const name of geoFiles) {
      const target: string = homeDir + '/' + name;
      let exists: boolean = false;
      try {
        exists = fileIo.accessSync(target);
      } catch (_e) {
        // 不存在（accessSync 抛 ENOENT）→ 需要释放
      }
      if (exists) {
        continue;
      }
      try {
        this.context.resourceManager.getRawFileContent(name).then((data: Uint8Array) => {
          const file: fileIo.File = fileIo.openSync(target,
            fileIo.OpenMode.READ_WRITE | fileIo.OpenMode.CREATE | fileIo.OpenMode.TRUNC);
          fileIo.writeSync(file.fd, data.buffer);
          fileIo.closeSync(file.fd);
          console.info('[GEO] seeded ' + name + ' (' + data.byteLength.toString() +
            ' bytes) -> ' + homeDir);
        }).catch((e: BusinessError) => {
          console.warn('[GEO] seed ' + name + ' failed: ' + e.message);
        });
      } catch (e) {
        console.warn('[GEO] seed ' + name + ' failed: ' + (e as BusinessError).message);
      }
    }
  }

  onNewWant(want: Want, launchParam: AbilityConstant.LaunchParam): void {
    super.onNewWant(want, launchParam);
    this.handleNotificationAction(want);
  }

  onForeground(): void {
    console.info('[Tauri] ===== EntryAbility onForeground =====');
    this.pluginManager?.notifyForeground();
  }

  onBackground(): void {
    console.info('[Tauri] ===== EntryAbility onBackground =====');
  }

  /**
   * Dispatches notification action button clicks (from WantAgent) to the
   * NotificationPlugin instance. On cold start the webview may not be ready,
   * so emit failures are caught and logged.
   */
  private handleNotificationAction(want: Want): void {
    try {
      const params = want.parameters ?? {};
      const actionId = params['_tauriActionId'];
      const notificationIdStr = params['_tauriNotificationId'];
      const actionTypeId = params['_tauriActionTypeId'];
      if (actionId == null || notificationIdStr == null) {
        return;
      }
      const notificationId = parseInt(String(notificationIdStr), 10);
      if (isNaN(notificationId)) {
        return;
      }
      console.info('[Tauri] Notification action: id=' + notificationId + ', actionId=' + String(actionId));
      const plugin = this.pluginManager?.getPlugin('notification');
      if (plugin != null) {
        plugin.onNotificationAction(notificationId, String(actionId), String(actionTypeId ?? ''));
      }
    } catch (e) {
      console.warn('[Tauri] handleNotificationAction failed: ' + (e as Error).message);
    }
  }

  private async initTauriPlugins(): Promise<void> {
    console.info('[Tauri] ===== initTauriPlugins =====');

    const pluginManager: PluginManager = new PluginManager();
    console.info('[Tauri] PluginManager created');

    pluginManager.handlePluginResponse = (id: number, success: number, payload: string): void => {
      const handler = nativeModule?.tauri_handle_plugin_response ?? nativeModule?.tauriHandlePluginResponse;
      if (handler != null) {
        handler(id, success === 1, payload);
      }
    };

    pluginManager.setResponseHandler(pluginManager.handlePluginResponse);
    pluginManager.setContext(this.context);

    // Bridge ArkTS Plugin.emit(channelId, payload) to Rust NAPI tauri_send_channel_data.
    Plugin.setEmitHandler((channelId: number, data: string): void => {
      const emitFn = nativeModule?.tauri_send_channel_data ?? nativeModule?.tauriSendChannelData;
      if (emitFn != null) {
        emitFn(channelId, data);
      } else {
        console.error('[Tauri] tauri_send_channel_data not found in native module');
      }
    });

    this.pluginManager = pluginManager;

    console.info('[Tauri] Native module loaded (static import)');
    console.info('[Tauri] Module keys: ' + Object.keys(nativeModule).join(', '));

    try {
      if (nativeModule?.tauri_init_plugins != null || nativeModule?.tauriInitPlugins != null) {
        const initPlugins = nativeModule.tauri_init_plugins ?? nativeModule.tauriInitPlugins;
        if (initPlugins != null) {
          console.info('[Tauri] Calling initPlugins');
          const pluginsJson = initPlugins(pluginManager);
          const plugins: PluginConfig[] = JSON.parse(pluginsJson) as PluginConfig[];

          console.info('[Tauri] Loading ' + plugins.length + ' plugins');

          for (const plugin of plugins) {
            const staticPlugin: Plugin | undefined = STATIC_PLUGINS.get(plugin.name);
            if (staticPlugin != null) {
              pluginManager.load(plugin.name, staticPlugin, plugin.config);
              console.info('[Tauri] Plugin loaded: ' + plugin.name);
            } else {
              console.error('[Tauri] Plugin not in static registry: ' + plugin.name);
            }
          }
          console.info('[Tauri] All plugins loaded');
        }
      } else {
        console.warn('[Tauri] initPlugins not found in module');
      }
    } catch (e) {
      const err = e as Error;
      console.error('[Tauri] Error: ' + err.message);
      console.error('[Tauri] Stack: ' + err.stack);
    }
  }

  async onWindowStageCreate(windowStage: window.WindowStage): Promise<void> {
    console.info('[Tauri] ===== onWindowStageCreate =====');
    const win = windowStage.getMainWindowSync();
    await win.setWindowLayoutFullScreen(true);
    await super.onWindowStageCreate(windowStage);
    console.info('[Tauri] ===== super.onWindowStageCreate done =====');

    // Set window background AFTER super.onWindowStageCreate to avoid being overwritten
    // by loadContentByName. OHOS default window background is black.
    // NOTE: OHOS requires #AARRGGBB format (8-digit hex), not #RRGGBB.
    try {
      await win.setWindowBackgroundColor('#FFFFFFFF');
      // On API 20+, also set container color to cover the container layer default black
      if (deviceInfo.sdkApiVersion >= 20) {
        try {
          await win.setWindowContainerColor('#FFFFFFFF', '#FFFFFFFF');
        } catch (e) {
          console.warn('[Tauri] setWindowContainerColor failed (expected on non-2in1): ' + JSON.stringify(e));
        }
      }
      await win.setWindowSystemBarProperties({
        statusBarColor: '#00000000',
        statusBarContentColor: '#FF000000',
        navigationBarColor: '#00000000',
        navigationBarContentColor: '#FF000000'
      });
      console.info('[Tauri] Window background and system bar set to white');
    } catch (e) {
      console.error('[Tauri] Failed to set window background: ' + JSON.stringify(e));
    }
  }
}
