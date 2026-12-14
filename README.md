# ohos-clash-verge-rev

> **Clash Verge Rev 的 HarmonyOS / OpenHarmony 移植版（非官方）。**
> 本项目与 clash-verge-rev 上游团队无隶属关系，未获其背书。基于 v2.5.2 (`28f2efc`) 移植。
> 来源、版权分工与第三方组件：[NOTICE.md](NOTICE.md)；许可见 [LICENSE](LICENSE)。

把桌面端 Clash Verge Rev 的 React 界面与 Rust 后端搬到 HarmonyOS，把 mihomo 内核从
"独立进程" 改为**进程内 dlopen 共享库**，用 `VpnExtAbility` + fd 中继实现 TUN 接管。

## 验证状态

| 环节 | 状态 | 说明 |
|---|---|---|
| 前端构建 | ✅ 已验证 | pnpm 12 / node ≥20，Vite 产物约 19 s |
| Rust 交叉编译 | ✅ 已验证 | `aarch64-unknown-linux-ohos`，554 crates，约 7 分钟 |
| HAP 打包 | ✅ 已验证 | DevEco Command Line Tools 6.1.1 / hvigor 6.24.3 |
| 签名 | ⚠️ 需自备 | 本仓库**不含**任何证书；见 [docs/SIGNING.md](docs/SIGNING.md) |
| 安装 / 启动 / 内核冒烟 | ⚠️ 需自备签名材料 | 华为设备仅接受 AGC 签发并与本 bundle、本机 UDID 绑定的 Profile |

> 只想看代码？可以跳过签名直接构建出 `*-unsigned.hap`；想装机则必须准备自己的签名材料。

## 能力对照

| 能力 | 状态 | 实现方式 |
|---|---|---|
| mihomo 内核 | ✅ 进程内 | `dlopen("libmihomo_ohos.so")`，无 root、无系统服务 |
| TUN 虚拟网卡 | ✅ | `VpnExtAbility` + `SCM_RIGHTS` fd 中继 + 崩溃自动重启 |
| 系统代理 / PAC | ❌ 已禁用 | OHOS 无公开 API（`SET_PAC_URL` 为 system_basic ACL），界面引导改用 TUN |
| 开机自启 | ❌ 已禁用 | 无平台 API |
| 应用自动更新 | ❌ 已禁用 | 以 HAP 覆盖安装代替 |

## 快速开始

前置：DevEco Studio 6.1.1（或同版本 Command Line Tools）、Node ≥ 20、Rust 1.95.0（`rust-toolchain.toml` 已钉版本）、pnpm。

```bash
# 1. 还原 Tauri 的 OHOS 补丁（把 __REPO_ROOT__ 换成本机路径；会让工作树变脏，提交前记得还原）
sh tools/setup-ohdev-patch.sh

# 2. 前端依赖与产物
cd app-src
pnpm install --frozen-lockfile
pnpm web:build            # tsc --noEmit && vite build → app-src/dist

# 3. 交叉编译 Rust 动态库并拷入 DevEco 工程的 libs/（首次约 7 分钟）
#    这一步会自动探测 OHOS NDK（scripts/env-ohos.sh），无需手工 export
bash rebuild-so.sh release
cd ..

# 4. 打包 HAP（无签名配置，产出 *-unsigned.hap）
./scripts/build.sh

# 5. 用自己的证书签名并安装
./scripts/sign-hap.sh HarmonyOS/entry_desktop/build/default/outputs/default/entry_desktop-default-unsigned.hap
hdc install -r HarmonyOS/entry_desktop/build/default/outputs/default/entry_desktop-default-signed.hap
```

> **不要**用 `cargo build` 直接代替第 3 步：交叉编译需要 `CC_aarch64_unknown_linux_ohos`、
> `CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER`、`RUSTFLAGS` 等一整套环境，
> 缺了会在 `ring` 等含 C 代码的 crate 上失败（`cc: unknown target aarch64-unknown-linux-ohos`）。
> 手工构建时先 `source scripts/env-ohos.sh`。
>
> `pnpm run prebuild` 只用于下载**桌面端**的 mihomo sidecar 二进制（需要访问 GitHub Releases），
> 与鸿蒙构建无关，可跳过。

**关于 mihomo 内核库**：`libmihomo_ohos.so` 不入库。需要 OpenHarmony 版 Go 工具链，
按 [deps/mihomo-ohos/OHOS_BUILD.md](deps/mihomo-ohos/OHOS_BUILD.md) 自行构建后放入
`deps/mihomo-ohos/`，`rebuild-so.sh` 会自动同步进 HAP。缺少它时应用仍可启动并完成界面渲染，
但内核状态为 NotRunning（`dlopen` 失败按设计不 panic）。

## 目录结构

```
HarmonyOS/                     DevEco 入口工程（entry_desktop，deviceTypes: tablet / 2in1；entry_mobile 仅保留源码、不参与构建）
app-src/                       React 前端 + Rust 后端
  ├─ src/                      React/TS 源码
  ├─ src-tauri/                Rust（Tauri 2.x）源码
  └─ src-tauri/gen/ohos/       Tauri 生成的 OHOS 工程（与 HarmonyOS/ 同步）
deps/                          原生依赖与 mihomo OHOS 桥接
tauri-src/ohdev-workspace.git  Tauri OHOS fork 的只读镜像（构建期 patch 源）
tools/                         构建辅助脚本
scripts/                       构建与签名脚本
```

## 常见问题

| 现象 | 原因 / 处置 |
|---|---|
| `failed to read .../deps/xxx/Cargo.toml` | 未执行 `sh tools/setup-ohdev-patch.sh` |
| `E0463: target aarch64-unknown-linux-ohos may not be installed` | `rustup target add aarch64-unknown-linux-ohos --toolchain 1.95.0` |
| `spurious network error ... 127.0.0.1:xxxxx` | `~/.cargo/config` 里的代理失效，构建时加 `--config 'http.proxy=""'` |
| `install bundle failed: code 9568320` | 装的是 unsigned HAP，先签名 |
| `install bundle failed: code 9568257` | 设备不信任你的证书链，改走 AGC 自动签名 |
| `WARN: No signingConfig found` | 正常现象，`signingConfigs` 恒为空 |
| `ERR_PNPM_LOCKFILE_CONFIG_MISMATCH` | 缺少 `app-src/pnpm-workspace.yaml`（`overrides` 在里面），不要单独复制 package.json |
| `ERR_PNPM_IGNORED_BUILDS` | `pnpm-workspace.yaml` 的 `allowBuilds` 存在未填写的占位符，或用了更高的 pnpm 主版本 |
| `cc: unknown target aarch64-unknown-linux-ohos` | 没走 `rebuild-so.sh` / 没 `source scripts/env-ohos.sh` |
| 找不到 `~/.harmonybrew` | 该路径是 OpenHarmony PC 布局；macOS/Windows 用 DevEco SDK，`env-ohos.sh` 会自动探测 |

完整签名流程与报错表见 [docs/SIGNING.md](docs/SIGNING.md)。

## 许可与致谢

以 **GNU GPL v3** 发布，见 [LICENSE](LICENSE)；本移植新增部分 © 2026 smy，同样以 GPL-3.0 发布。
第三方组件、数据来源与版权分工逐项列于 [NOTICE.md](NOTICE.md)。

特别致谢 [clash-verge-rev](https://github.com/clash-verge-rev/clash-verge-rev)、
[MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo)、
[Tauri](https://github.com/tauri-apps/tauri) 及其 OpenHarmony fork。

## 免责声明

本项目仅供学习与研究网络代理技术。本仓库**不提供**任何节点、订阅或服务器，
也不含任何推广链接。使用者须自行确认所在地区的法律法规并承担使用后果。
作者不对因使用本项目造成的任何损失负责。
