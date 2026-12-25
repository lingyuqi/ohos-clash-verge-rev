#!/usr/bin/env bash
# rebuild-so.sh — 改动 Rust 代码后，重编 libapp_lib.so 并拷入 DevEco 工程的 libs/
# 用法: bash rebuild-so.sh [release|fast-release]   (默认 release)
set -e
PROFILE="${1:-release}"
ROOT=$(cd "$(dirname "$0")" && pwd)
GEN=$ROOT/src-tauri/gen/ohos

# 未显式提供 NDK 时，用跨平台探测脚本（macOS DevEco / Windows / OpenHarmony PC 均可）
if [ -z "${OHOS_NDK_HOME:-}" ] && [ -f "$ROOT/../scripts/env-ohos.sh" ]; then
  # shellcheck disable=SC1091
  source "$ROOT/../scripts/env-ohos.sh" >/dev/null 2>&1 || true
fi
DEFAULT_STRIP="$HOME/.harmonybrew/opt/ohos-sdk/native/llvm/bin/llvm-strip"
STRIP="${OHOS_STRIP:-${OHOS_NDK_HOME:+$OHOS_NDK_HOME/llvm/bin/llvm-strip}}"
STRIP="${STRIP:-$DEFAULT_STRIP}"

cd "$ROOT"
echo "[rebuild] cargo build --profile $PROFILE ..."
bash .ohos-check.sh cargo build --target aarch64-unknown-linux-ohos --profile "$PROFILE" --lib -p clash-verge

SO="$ROOT/target/aarch64-unknown-linux-ohos/$PROFILE/libapp_lib.so"
[ -f "$SO" ] || { echo "[rebuild] 未找到产物 $SO"; exit 1; }
mkdir -p "$GEN/entry_desktop/libs/arm64-v8a"
if [ "$PROFILE" = "release" ]; then
  echo "[rebuild] strip --strip-debug ..."
  "$STRIP" --strip-debug "$SO" -o "$GEN/entry_desktop/libs/arm64-v8a/libapp_lib.so"
else
  cp "$SO" "$GEN/entry_desktop/libs/arm64-v8a/libapp_lib.so"
fi
ls -lh "$GEN/entry_desktop/libs/arm64-v8a/libapp_lib.so"

# tauri 生成的 gen/ohos 与仓库内 HarmonyOS/ 是两份同构工程；hvigor 实际构建 HarmonyOS/，
# 因此这里同步过去，避免"编好了但打包时缺 .so"的静默坏包。
ENTRY_LIB="$ROOT/../HarmonyOS/entry_desktop/libs/arm64-v8a"
if [ -d "$ROOT/../HarmonyOS" ]; then
  mkdir -p "$ENTRY_LIB"
  cp "$GEN/entry_desktop/libs/arm64-v8a/libapp_lib.so" "$ENTRY_LIB/libapp_lib.so"
  echo "[rebuild] synced to HarmonyOS/entry_desktop/libs/arm64-v8a/"
fi

# Phase 2: 同步 mihomo 内核库（dlopen 目标，随 HAP libs 分发）
MIHOMO_SO="$ROOT/../deps/mihomo-ohos/libmihomo_ohos.so"
if [ -f "$MIHOMO_SO" ]; then
  cp "$MIHOMO_SO" "$GEN/entry_desktop/libs/arm64-v8a/libmihomo_ohos.so"
  [ -d "$ROOT/../HarmonyOS" ] && mkdir -p "$ENTRY_LIB" && cp "$MIHOMO_SO" "$ENTRY_LIB/libmihomo_ohos.so"
  echo "[rebuild] libmihomo_ohos.so synced: $(ls -lh "$GEN/entry_desktop/libs/arm64-v8a/libmihomo_ohos.so" | awk '{print $5}')"
else
  echo "[rebuild] 提示: 未找到 deps/mihomo-ohos/libmihomo_ohos.so，内核库不会打包（应用仍可启动，内核状态为 NotRunning）"
  echo "[rebuild]       构建方法见 deps/mihomo-ohos/OHOS_BUILD.md"
fi

# Phase 2: 同步 geo 数据库到 rawfile（运行时由 Rust 复制到内核 homeDir，规避设备侧 GitHub 下载）
RAWFILE="$GEN/entry_desktop/src/main/resources/rawfile"
mkdir -p "$RAWFILE"
GEO_SYNCED=0
for f in country.mmdb geoip.dat geosite.dat; do
  if [ -f "$ROOT/src-tauri/resources/$f" ]; then
    cp "$ROOT/src-tauri/resources/$f" "$RAWFILE/$f"
    GEO_SYNCED=1
  fi
done
if [ "$GEO_SYNCED" -eq 0 ]; then
  echo "[rebuild] 提示: 未找到 src-tauri/resources/ 下的 geo 数据，跳过同步（仓库 rawfile 已自带）"
fi
echo "[rebuild] geo files in rawfile: $(ls "$RAWFILE" | tr '\n' ' ')"
echo "[rebuild] done. 现在可在 DevEco Studio 里重新构建（会打包这个 .so）"
