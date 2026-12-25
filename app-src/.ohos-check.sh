#!/usr/bin/env bash
# 鸿蒙交叉编译包装：准备 OHOS 交叉编译 env 后执行传入的命令
#   用法： bash .ohos-check.sh cargo build --target aarch64-unknown-linux-ohos ...
#
# env 来源优先级：
#   1) scripts/env-ohos.sh —— 跨平台自动探测（macOS / Windows / OpenHarmony PC）
#   2) tauri-src/ohos-local-env.sh —— OpenHarmony 2in1 PC (harmonybrew) 实证布局
#   3) 已由外部导出的 OHOS_NDK_HOME 等变量
ROOT=$(cd "$(dirname "$0")" && pwd)
cd "$ROOT" || exit 9

if [ -f "$ROOT/../scripts/env-ohos.sh" ] && source "$ROOT/../scripts/env-ohos.sh"; then
  :
elif [ -f "$ROOT/../tauri-src/ohos-local-env.sh" ]; then
  # shellcheck disable=SC1091
  source "$ROOT/../tauri-src/ohos-local-env.sh" >/dev/null 2>&1
fi

if [ -z "${OHOS_NDK_HOME:-}" ] || [ ! -d "$OHOS_NDK_HOME" ]; then
  echo "[ohos-check] 未定位 OHOS NDK：请 source scripts/env-ohos.sh 或导出 OHOS_NDK_HOME" >&2
  exit 2
fi

# aws-lc-sys 等 cmake 构建脚本按 $OHOS_NDK_HOME/native/... 找 toolchain（harmonybrew 布局少一层）
export CMAKE_TOOLCHAIN_FILE_aarch64_unknown_linux_ohos="$OHOS_NDK_HOME/build/cmake/ohos.toolchain.cmake"
export CMAKE_TOOLCHAIN_FILE="$OHOS_NDK_HOME/build/cmake/ohos.toolchain.cmake"
# tauri-build 按 $OHOS_NDK_HOME/native/... 发 link-search，追加 sysroot 库路径保证 -lace_napi.z 可解析
case "${RUSTFLAGS:-}" in
  *"-L$OHOS_NDK_HOME/sysroot"*) ;;
  *) export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-L$OHOS_NDK_HOME/sysroot/usr/lib/aarch64-linux-ohos" ;;
esac
exec "$@"
