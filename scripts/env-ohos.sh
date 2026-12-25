#!/usr/bin/env bash
# env-ohos.sh — 跨平台自动探测 HarmonyOS/OpenHarmony 交叉编译环境（供 .ohos-check.sh / 手工构建使用）
#
# 用法：  source scripts/env-ohos.sh
#         bash app-src/rebuild-so.sh release
#
# 探测顺序（NDK）：$OHOS_NDK_HOME → $DEVECO_SDK_HOME/default/openharmony/native
#                → 命令行工具默认安装位置 → DevEco Studio 内置 SDK → harmonybrew 布局
#
# 兼容两类主机：
#   * macOS / Windows（DevEco Studio + Command Line Tools）
#   * OpenHarmony 2in1 PC（harmonybrew，见 tauri-src/ohos-local-env.sh）
set -u

_env_log() { printf '\033[36m[env-ohos]\033[0m %s\n' "$*"; }

# ---------- 1. 定位 SDK / NDK ----------
_candidates=(
  "${OHOS_NDK_HOME:-}"
  "${DEVECO_SDK_HOME:-}/default/openharmony/native"
  "$HOME/Documents/WorkSpace/cmdlt/command-line-tools/sdk/default/openharmony/native"
  "$HOME/cmdlt/command-line-tools/sdk/default/openharmony/native"
  "/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/native"
  "$HOME/Library/Huawei/Sdk/default/openharmony/native"
  "$HOME/AppData/Local/Huawei/Sdk/default/openharmony/native"
  "$HOME/.harmonybrew/opt/ohos-sdk/native"
)

NDK_FOUND=""
for c in "${_candidates[@]}"; do
  [ -n "$c" ] || continue
  if [ -x "$c/llvm/bin/clang" ]; then NDK_FOUND="$c"; break; fi
done

if [ -z "$NDK_FOUND" ]; then
  # 最后尝试用 hvigorw 反推（<clt>/bin/hvigorw → <clt>/sdk）
  if command -v hvigorw >/dev/null 2>&1; then
    _clt=$(cd "$(dirname "$(command -v hvigorw)")/.." && pwd)
    for c in "$_clt"/sdk/default/openharmony/native "$_clt"/../sdk/default/openharmony/native; do
      [ -x "$c/llvm/bin/clang" ] && { NDK_FOUND="$c"; break; }
    done
  fi
fi

if [ -z "$NDK_FOUND" ]; then
  echo "[env-ohos] 未找到 OHOS NDK。请设置 OHOS_NDK_HOME 或 DEVECO_SDK_HOME 后重试。" >&2
  echo "[env-ohos] 已尝试：${_candidates[*]}" >&2
  return 1 2>/dev/null || exit 1
fi

export OHOS_NDK_HOME="$NDK_FOUND"
export OHOS_HOME="$(cd "$NDK_FOUND/.." && pwd)"
_env_log "NDK = $OHOS_NDK_HOME"

# ---------- 2. 工具链 ----------
export CC_aarch64_unknown_linux_ohos="$OHOS_NDK_HOME/llvm/bin/clang"
export CXX_aarch64_unknown_linux_ohos="$OHOS_NDK_HOME/llvm/bin/clang++"
export AR_aarch64_unknown_linux_ohos="$OHOS_NDK_HOME/llvm/bin/llvm-ar"
export RANLIB_aarch64_unknown_linux_ohos="$OHOS_NDK_HOME/llvm/bin/llvm-ranlib"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER="$OHOS_NDK_HOME/llvm/bin/clang"

# aws-lc-sys 等 cmake 构建脚本按 $OHOS_NDK_HOME/... 找 toolchain
export CMAKE_TOOLCHAIN_FILE="$OHOS_NDK_HOME/build/cmake/ohos.toolchain.cmake"
export CMAKE_TOOLCHAIN_FILE_aarch64_unknown_linux_ohos="$CMAKE_TOOLCHAIN_FILE"

# tauri-build 按 $OHOS_NDK_HOME/native/... 发 link-search，补上 sysroot 库路径保证 -lace_napi.z 可解析
export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=--target=aarch64-linux-ohos -C link-arg=-fuse-ld=lld -C link-arg=-L$OHOS_NDK_HOME/sysroot/usr/lib/aarch64-linux-ohos"

# ---------- 3. 主机相关 ----------
case "$(uname -s)" in
  Darwin)
    export OHOS_DEVICE_TYPE="${OHOS_DEVICE_TYPE:-desktop}"
    ;;
  Linux)
    # OpenHarmony PC：保持 harmonybrew 的库掩码策略（不注入 LD_LIBRARY_PATH，仅 /lib）
    if [ -d "$HOME/.harmonybrew" ] && [ -z "${LD_LIBRARY_PATH:-}" ]; then
      export LD_LIBRARY_PATH="/lib"
    fi
    # rustc 必须指向真实 ELF 路径（经符号链接 100% 加载失败）
    if [ -z "${RUSTC:-}" ] && [ -d "$HOME/.harmonybrew/Cellar/rust" ]; then
      _r=$(ls -d "$HOME"/.harmonybrew/Cellar/rust/*/bin/rustc 2>/dev/null | tail -1)
      [ -n "$_r" ] && export RUSTC="$_r"
    fi
    export OHOS_DEVICE_TYPE="${OHOS_DEVICE_TYPE:-desktop}"
    ;;
  *)
    export OHOS_DEVICE_TYPE="${OHOS_DEVICE_TYPE:-desktop}"
    ;;
esac

# 跳过 hvigor 里 tauriPlugin 的重入（DevEco 工程由我们手工驱动）
export TAURI_OHOS_SKIP_DEVECO_SCRIPT="${TAURI_OHOS_SKIP_DEVECO_SCRIPT:-1}"

# ---------- 4. strip 工具 ----------
export OHOS_STRIP="$OHOS_NDK_HOME/llvm/bin/llvm-strip"

_env_log "CC=$CC_aarch64_unknown_linux_ohos"
_env_log "STRIP=$OHOS_STRIP"
_env_log "rustc=$(rustc --version 2>/dev/null || echo '未找到')"
