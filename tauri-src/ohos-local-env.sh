#!/data/app/bin/bash
# sourced — 本机（OpenHarmony 2in1）Tauri 鸿蒙化构建 env
# 注意: 本文件为 OpenHarmony PC(harmonybrew) 实证布局模板; 其他平台(mac/win DevEco)请按注释自行准备等价 env
# 用法：source ohos-local-env.sh
#
# 库注入策略（2026-09-04 实证最终版）：
# - 全局不导出 LD_LIBRARY_PATH（brew libxml2.so.16 损坏，注入即破坏 SDK lld；SDK 目录注入则破坏系统 node）
# - 按工具经 ~/env/shims 精确注入（见下方注释块）

HB="$HOME/.harmonybrew"
export PATH="$HOME/env/shims:$HOME/.cargo/bin:$HB/opt/node@24/bin:$HB/bin:/data/storage/el2/base/files/interpreters/npm-global/bin:$PATH"

# OpenDesk 运行时的 --jitless 会禁掉 WebAssembly（undici fetch 依赖），必须清空（已验证：裁剪版 /data/app/bin/node 清空后 V8 崩溃，故配合同时切到 brew 完整 node）
export NODE_OPTIONS=""

# 库注入策略（2026-09-05 实证最终版）：
# - **必须掩码基础 LD_LIBRARY_PATH**：OpenDesk 基础环境导出含 /data/storage/el1/bundle/libs/arm64，
#   该目录的 libc++_shared.so 与 brew rustc 不兼容（实测：含该目录→符号解析失败；掩码后正常）。
#   此处导出 /lib 掩码，加载器随后走 /etc/ld-musl-aarch64.path 默认路径（/system 只读分区，稳定）
# - 仅两个例外经 ~/env/shims 追加 .harmonybrew/lib：cargo-tauri、ohrs（需要系统没有的 libbz2/liblzma）
# - node 不受影响（掩码值无害）；系统裁剪版 node 另有 --jitless 问题，见 ENV.local.md
export LD_LIBRARY_PATH="/lib"

# **关键**：RUSTC 必须指向真实 ELF 路径，不能用 .harmonybrew/bin/rustc 符号链接
# （实证：经符号链接时，cargo 拉起的 rustc 100% 加载失败；直指 Cellar 真实路径则正常）
export RUSTC="$HB/Cellar/rust/1.98.0/bin/rustc"
export JAVA_HOME="$HB/opt/openjdk@17"

# --- OHOS SDK/NDK（API 26，harmonybrew）---
export OHOS_HOME="$HB/opt/ohos-sdk"
export OHOS_NDK_HOME="$OHOS_HOME/native"

# --- ① NDK 工具链（同 KB build-env.sh）---
export CC_aarch64_unknown_linux_ohos="$OHOS_NDK_HOME/llvm/bin/clang"
export CXX_aarch64_unknown_linux_ohos="$OHOS_NDK_HOME/llvm/bin/clang++"
export AR_aarch64_unknown_linux_ohos="$OHOS_NDK_HOME/llvm/bin/llvm-ar"
export RANLIB_aarch64_unknown_linux_ohos="$OHOS_NDK_HOME/llvm/bin/llvm-ranlib"

# --- ② Rust 链接器 ---
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER="$OHOS_NDK_HOME/llvm/bin/clang"
# 注意：走 `cargo tauri ohos build`(ohrs) 前须 unset RUSTFLAGS（KB: build-fail-ohrs-rustflags-link-arg-conflict）
export RUSTFLAGS="-C link-arg=--target=aarch64-linux-ohos -C link-arg=-fuse-ld=lld"

# --- ③ 桌面模式 + 跳过 hvigor tauriPlugin 重入（同 KB）---
export OHOS_DEVICE_TYPE=desktop
export TAURI_OHOS_SKIP_DEVECO_SCRIPT=1

# --- ohdev 镜像（决策 D6）---
# OHDEV_ROOT: 本机 tauri 工具链开发布局变量(归档仓构建不依赖)
# OHDEV_GIT: 如需指向本归档仓 mirror: file://<repo>/tauri-src/ohdev-workspace.git

echo "[ohos-local-env] rustc=$(rustc --version 2>/dev/null) | node=$(node --version 2>/dev/null) | NDK=$OHOS_NDK_HOME | desktop"
