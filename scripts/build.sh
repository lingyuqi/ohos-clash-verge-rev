#!/usr/bin/env bash
# build.sh — 一键构建 HarmonyOS HAP（不签名；无需任何证书）
#
# 用法:
#   ./scripts/build.sh                 # 只打包（要求 native 库已存在）
#   ./scripts/build.sh --with-native   # 先重编 Rust so，再打包
#   ./scripts/build.sh --skip-ohpm     # 跳过 ohpm install
#
# 退出码: 0 成功 / 1 环境缺失 / 2 native 库缺失 / 3 构建失败
set -uo pipefail

REPO_ROOT="${REPO_ROOT:-}"
if [ -z "$REPO_ROOT" ]; then REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"; fi
OHOS_DIR="$REPO_ROOT/HarmonyOS"
MODULE="${MODULE:-entry_desktop}"
PRODUCT="${PRODUCT:-default}"
LIB_DIR="$OHOS_DIR/$MODULE/libs/arm64-v8a"
HAP="$OHOS_DIR/$MODULE/build/$PRODUCT/outputs/$PRODUCT/$MODULE-$PRODUCT-unsigned.hap"

WITH_NATIVE=0
SKIP_OHPM=0
for a in "$@"; do
  case "$a" in
    --with-native) WITH_NATIVE=1 ;;
    --skip-ohpm)   SKIP_OHPM=1 ;;
    -h|--help)     sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "未知参数: $a" >&2; exit 1 ;;
  esac
done

say()  { printf '\033[36m[build]\033[0m %s\n' "$*"; }
warn() { printf '\033[33m[build]\033[0m %s\n' "$*" >&2; }
die()  { printf '\033[31m[build]\033[0m %s\n' "$*" >&2; exit "${2:-1}"; }

# ---------- 1. 环境自检 ----------
say "环境自检"
missing=0
need() {
  if command -v "$1" >/dev/null 2>&1; then
    printf '  %-8s %s\n' "$1" "$($2 2>&1 | head -1)"
  else
    printf '  %-8s \033[31m缺失\033[0m\n' "$1"; missing=1
  fi
}
need node    "node -v"
need pnpm    "pnpm -v"
need ohpm    "ohpm -v"
need hvigorw "hvigorw -v"
command -v hdc >/dev/null 2>&1 && printf '  %-8s %s\n' hdc "$(hdc -v 2>&1 | head -1)" \
  || printf '  %-8s 未找到（仅影响安装步骤）\n' hdc
[ "$missing" -eq 0 ] || die "缺少必需工具，请安装 DevEco Studio 命令行工具并加入 PATH" 1

# ---------- 2. 可选：重编 native so ----------
if [ "$WITH_NATIVE" -eq 1 ]; then
  say "重编 native 库（app-src/rebuild-so.sh）"
  [ -f "$REPO_ROOT/app-src/rebuild-so.sh" ] || die "缺少 app-src/rebuild-so.sh" 3
  ( cd "$REPO_ROOT/app-src" && bash rebuild-so.sh release ) || die "native 构建失败" 3
fi

# ---------- 3. 校验 native 库（B-4：禁止静默产出坏包） ----------
GEN_LIB_DIR="$REPO_ROOT/app-src/src-tauri/gen/ohos/$MODULE/libs/arm64-v8a"
if [ ! -f "$LIB_DIR/libapp_lib.so" ] && [ -f "$GEN_LIB_DIR/libapp_lib.so" ]; then
  say "从 gen/ohos 树补齐 native 库"
  mkdir -p "$LIB_DIR"
  cp "$GEN_LIB_DIR"/*.so "$LIB_DIR"/ 2>/dev/null || true
fi
if [ ! -f "$LIB_DIR/libapp_lib.so" ]; then
  cat >&2 <<EOF
$(printf '\033[31m[build]\033[0m 缺少 $LIB_DIR/libapp_lib.so')

hvigor 不会因为缺 native 库而报错，会静默产出一个无法启动的 HAP。
两条路任选其一：

  a) 已有编译环境：  ./scripts/build.sh --with-native
  b) 手工交叉编译后拷入：
       cd app-src && bash rebuild-so.sh release

若连 mihomo 内核库都缺（libmihomo_ohos.so），先按
deps/mihomo-ohos/OHOS_BUILD.md 构建内核。
EOF
  exit 2
fi
say "native 库就绪: $(ls -lh "$LIB_DIR/libapp_lib.so" | awk '{print $5}')"

# ---------- 4. 依赖安装 ----------
if [ "$SKIP_OHPM" -eq 0 ]; then
  say "ohpm install"
  ( cd "$OHOS_DIR" && ohpm install --all ) || die "ohpm install 失败" 3
fi

# ---------- 5. 构建 ----------
say "hvigorw clean"
( cd "$OHOS_DIR" && hvigorw --no-daemon clean ) >/dev/null 2>&1 || true

say "hvigorw assembleHap ($PRODUCT/$MODULE)"
( cd "$OHOS_DIR" && hvigorw --no-daemon -p product="$PRODUCT" -p module="$MODULE@$PRODUCT" assembleHap ) \
  || die "HAP 构建失败" 3

# ---------- 6. 结果 ----------
[ -f "$HAP" ] || die "构建声称成功但未找到产物：$HAP" 3
say "产物: $HAP"
say "大小: $(ls -lh "$HAP" | awk '{print $5}')"
echo
echo "下一步（未签名，直接安装会报 9568320）："
echo "  ./scripts/sign-hap.sh \"$HAP\""
echo "  hdc install -r <signed.hap>"
