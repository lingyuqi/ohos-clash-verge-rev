#!/bin/sh
# setup-ohdev-patch.sh — 一次性还原 Cargo 的 ohdev patch 指向本 clone 的实际路径
# 归档仓中 app-src/Cargo.toml 与 Cargo.lock 的 [patch.crates-io] git URL 使用
# file://__REPO_ROOT__/tauri-src/ohdev-workspace.git 占位符（避免提交本机绝对路径）。
# 本脚本把占位符替换为 clone 后的绝对路径；git rev 不变，不触发依赖重解。
set -e
ROOT=$(cd "$(dirname "$0")/.." && pwd)
for f in "$ROOT/app-src/Cargo.toml" "$ROOT/app-src/Cargo.lock"; do
  [ -f "$f" ] || { echo "缺少 $f"; exit 1; }
  perl -pi -e "s|file://__REPO_ROOT__/|file://$ROOT/|g" "$f"
done
LEFT=$(grep -c '__REPO_ROOT__' "$ROOT/app-src/Cargo.toml" "$ROOT/app-src/Cargo.lock" | awk -F: '{s+=$2} END {print s+0}')
echo "[setup] ohdev patch 已指向: file://$ROOT/tauri-src/ohdev-workspace.git (占位符残留 $LEFT 处)"
