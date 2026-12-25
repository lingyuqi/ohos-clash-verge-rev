# NOTICE — 第三方组件与数据来源

本项目是 **clash-verge-rev v2.5.2**（commit `28f2efc504059b1dc75c793618b775c8e1b2a5f1`）的
HarmonyOS / OpenHarmony 移植，整体以 **GNU GPL v3** 发布。以下逐项列明其来源与许可。

## 版权分工

| 范围 | 版权 | 许可 |
|---|---|---|
| 上游 clash-verge-rev | 上游团队及其贡献者 | GPL-3.0 |
| 本移植新增部分（`HarmonyOS/` 入口工程、`deps/mihomo-ohos/` 进程内 dlopen 桥接与 syscall shim、`VpnExtAbility` TUN 实现、`scripts/`、`docs/`） | © 2026 smy | GPL-3.0 |

GPL-3.0 的许可证正文不允许修改（"changing it is not allowed"），所以版权声明不写进
`LICENSE`，而是在本文件与源码中声明。

## 1. 上游项目

| 组件 | 版本 / 提交 | 许可 | 地址 |
|---|---|---|---|
| clash-verge-rev | v2.5.2 (`28f2efc`) | GPL-3.0 | https://github.com/clash-verge-rev/clash-verge-rev |
| mihomo（内核） | Alpha 快照（见 `deps/mihomo-ohos/`） | GPL-3.0 | https://github.com/MetaCubeX/mihomo |

本移植对上游的修改：新增 `HarmonyOS/` 入口工程、`deps/mihomo-ohos/` 进程内 dlopen 桥接与
OpenHarmony 系统调用 shim、`VpnExtAbility` TUN 实现；禁用系统代理、自动更新、开机自启
（无对应平台 API）。修改部分同样以 GPL-3.0 发布。

## 2. 构建期依赖

| 组件 | 许可 | 备注 |
|---|---|---|
| Tauri 2.10.3（ohdev workspace 镜像，rev `3032e2a`，含 wry / tao / muda / tray-icon / window-vibrancy / openharmony-ability / plugins-workspace / cargo-mobile2） | MIT OR Apache-2.0 | `tauri-src/ohdev-workspace.git` |
| @ohos-rs/ability | MIT OR Apache-2.0 | `HarmonyOS/ohosrsability/`，作者 richerfu |
| clash-verge-logger、clash-verge-service-ipc | GPL-3.0 | `deps/` |
| sysproxy-rs | MIT | `deps/` |
| dark-light | MIT OR Apache-2.0 | `deps/`（上游未附 LICENSE 文件） |
| tauri-plugin-mihomo | 随本项目 GPL-3.0 | `deps/`（上游未声明 license 字段） |
| gvisor（shim） | Apache-2.0 | `deps/mihomo-ohos/openharmony_shims/modules/gvisor/` |
| mieru（shim） | GPL-3.0 | 同上 |
| go-krypto（shim） | MIT | 同上 |
| cpuid（shim） | MIT | 同上 |
| @ohos/hypium 1.0.21、@ohos/hamock 1.0.0 | Apache-2.0 | 测试框架 |

前端依赖（React、Vite、Ant Design、Monaco Editor、i18next 等）均为 MIT / Apache-2.0，
完整清单见 `app-src/package.json` 与 `app-src/pnpm-lock.yaml`。

## 3. 数据与静态资源

| 资源 | 来源 | 许可 | 说明 |
|---|---|---|---|
| `rawfile/geoip.dat`、`geosite.dat` | MetaCubeX meta-rules-dat | 见上游仓库声明 | GeoIP/GeoSite 规则数据 |
| `rawfile/country.mmdb` | MaxMind GeoLite2 | CC BY-SA 4.0 | 需保留署名；本项目未修改数据库内容 |
| `Twemoji.Mozilla.ttf` | Mozilla 基于 Twitter Twemoji 构建 | 图形 CC-BY 4.0 | 仅用于 emoji 字形渲染 |
| `app-src/src-tauri/icons/*` | 继承自上游 clash-verge-rev | GPL-3.0 | 项目图标 |

**已移除**：`app-src/src-tauri/assets/fonts/SF-Pro.ttf`（Apple 专有字体，不允许再分发；
代码中无任何引用，移除不影响构建与运行）。

## 4. 本项目不包含

- 任何机场订阅链接、节点配置、服务端程序或推广内容；
- 任何签名证书、Profile、密钥库或口令；
- 任何与上游官方存在隶属关系的暗示。

## 5. 免责声明

本项目仅供学习与研究网络代理技术使用。使用者应自行确认所在国家/地区的法律法规，
并自行承担使用后果。作者不对任何因使用本项目产生的直接或间接损失负责。
