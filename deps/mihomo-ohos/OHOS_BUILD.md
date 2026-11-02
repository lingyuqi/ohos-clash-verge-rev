# libmihomo_ohos.so 构建说明（OpenHarmony 交叉编译）

本目录是 mihomo（MetaCubeX/mihomo，GPL-3.0）的 OpenHarmony 移植增量，不包含 mihomo 主干源码。
主干请从上游获取（Alpha 分支，本移植基线版本常量 `constant/version.go: Version = "1.10.0"`，
快照约 2026-09），把本目录的增量放到主干树根后按下方命令构建。

## 目录内容（相对 mihomo 主干树根）

| 路径 | 说明 |
|---|---|
| `openharmony_bridge/main.go` | cgo 桥（`package main`，`-buildmode=c-shared` 入口）：以库模式启动 mihomo，导出 `MihomoOhosStart/Stop/TunStatus/LastError` 等 C 符号；`StartConfigFileWithTunFd` 接收 TUN fd 免 root 跑 TUN |
| `openharmony_bridge/poc04_minimal.yaml` | 最小联调配置（poc 遗留，可删） |
| `openharmony_shims/` | OHOS 不可用依赖的本地 replace 垫片（`go.mod` replace 指向）：`go-krypto`、`mieru`、`klauspost/cpuid/v2`、`metacubex/gvisor`（gvisor 为主，含 inotify/eventfd 等 syscall shim） |
| `libmihomo_ohos.h` | cgo 生成的 FFI 头（与 so 导出符号一致，Rust 侧 dlopen 对照用） |
| `libmihomo_ohos.so` | 参考构建产物（arm64-v8a，llvm-strip 后约 39MB）；app 侧实际分发副本在 `app-src/src-tauri/gen/ohos/entry_desktop/libs/arm64-v8a/`，两者 SHA-256 相同 |

## 构建命令（已在 OpenHarmony 2in1 PC 上实证）

前置：OpenHarmony Go fork（`go1.25.12`，`go tool dist list` 需含 `openharmony/arm64`）+ OHOS NDK clang。

```sh
export GOOS=openharmony
export CGO_ENABLED=1
export CC=<OHOS_NDK>/llvm/bin/clang
go build -tags "with_gvisor no_tailscale" -buildmode=c-shared -o libmihomo_ohos.so ./openharmony_bridge
<OHOS_NDK>/llvm/bin/llvm-strip --strip-debug libmihomo_ohos.so
# 校验导出符号
<OHOS_NDK>/llvm/bin/llvm-readelf --dyn-syms libmihomo_ohos.so | grep MihomoOhosTunStatus
```

注意事项（实证坑位）：

- 离线/受限网络环境：显式 `GOMODCACHE=... GOPROXY=off`，避免默认代理超时。
- shims 经 `go.mod` replace 接线，无需额外 vendor 步骤；gvisor shim 体积较大（~22MB 源码）属正常。
- 产物 so 与 `libmihomo_ohos.h` 中的 `MihomoOhosTunStatus` 等 v7 新增符号需保持同步（旧 so 缺符号时 Rust 侧按可选符号降级）。

## 产物指纹

`libmihomo_ohos.so` SHA-256:
`c5be2c583d6c00ed7b6b7452ab99c442dca9993e9765857c2af9ee93ba438cb1`

## 许可证

mihomo 主干与 bridge 增量均为 GPL-3.0。分发 so 时应一并提供本目录源码与上游主干获取方式（对应源码义务）。
