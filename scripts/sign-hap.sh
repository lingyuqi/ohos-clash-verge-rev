#!/usr/bin/env bash
# sign-hap.sh — 用库外证书签名 unsigned HAP（本脚本内不含任何证书/口令）
#
# 必需环境变量:
#   SIGN_KEYSTORE   签名密钥库绝对路径 (.p12)
#   SIGN_KEY_ALIAS  密钥别名
#   SIGN_STORE_PWD  密钥库口令
#   SIGN_PROFILE    已签名的 Profile (.p7b) 绝对路径
# 可选环境变量:
#   SIGN_KEY_PWD        密钥口令（默认同 SIGN_STORE_PWD）
#   SIGN_APP_CERT      证书链 PEM（叶子→中间→根）；缺省时尝试从密钥库导出
#   SIGN_COMPATIBLE     compatibleVersion（默认 20）
#   SIGN_ALG            SHA256withECDSA | SHA256withRSA（默认 SHA256withECDSA）
#   DEVECO_SDK_HOME     SDK 根目录（缺省按 hvigorw 位置推断）
#
# 用法: ./scripts/sign-hap.sh <unsigned.hap> [out.hap]
set -uo pipefail

die() { printf '\033[31m[sign]\033[0m %s\n' "$*" >&2; exit "${2:-1}"; }
say() { printf '\033[36m[sign]\033[0m %s\n' "$*"; }

IN=${1:-}
OUT=${2:-}
[ -n "$IN" ] && [ -f "$IN" ] || die "用法: $0 <unsigned.hap> [out.hap]" 2
[ -n "$OUT" ] || OUT="${IN%-unsigned.hap}-signed.hap"
[ "$OUT" = "$IN" ] && die "输出不能覆盖输入" 2

for v in SIGN_KEYSTORE SIGN_KEY_ALIAS SIGN_STORE_PWD SIGN_PROFILE; do
  [ -n "${!v:-}" ] || die "缺少环境变量 $v（见脚本头部说明，或 docs/SIGNING.md）" 2
done
[ -f "$SIGN_KEYSTORE" ] || die "密钥库不存在: $SIGN_KEYSTORE" 2
[ -f "$SIGN_PROFILE" ]  || die "Profile 不存在: $SIGN_PROFILE" 2

# 定位 SDK
if [ -z "${DEVECO_SDK_HOME:-}" ]; then
  if command -v hvigorw >/dev/null 2>&1; then
    DEVECO_SDK_HOME="$(cd "$(dirname "$(command -v hvigorw)")/../sdk" 2>/dev/null && pwd)"
  fi
fi
[ -n "${DEVECO_SDK_HOME:-}" ] || die "未设置 DEVECO_SDK_HOME，且无法从 hvigorw 推断" 2

TOOL=$(ls "$DEVECO_SDK_HOME"/default/openharmony/toolchains/lib/hap-sign-tool.jar 2>/dev/null | head -1)
[ -n "$TOOL" ] || TOOL=$(ls "$DEVECO_SDK_HOME"/*/openharmony/toolchains/lib/hap-sign-tool.jar 2>/dev/null | head -1)
[ -n "$TOOL" ] || die "未找到 hap-sign-tool.jar（DEVECO_SDK_HOME=$DEVECO_SDK_HOME）" 2

KEY_PWD="${SIGN_KEY_PWD:-$SIGN_STORE_PWD}"
ALG="${SIGN_ALG:-SHA256withECDSA}"
COMPAT="${SIGN_COMPATIBLE:-20}"

# 证书链：未提供则尝试导出（仅当密钥库口令可用）
if [ -z "${SIGN_APP_CERT:-}" ]; then
  SIGN_APP_CERT=$(mktemp -t chain).pem
  if ! keytool -exportcert -rfc -alias "$SIGN_KEY_ALIAS" -keystore "$SIGN_KEYSTORE" \
        -storetype PKCS12 -storepass "$SIGN_STORE_PWD" > "$SIGN_APP_CERT" 2>/dev/null; then
    die "无法从密钥库导出证书，请显式设置 SIGN_APP_CERT=<证书链.pem>" 2
  fi
  say "未提供 SIGN_APP_CERT，已从密钥库导出单证书（若签名报 chain 错误，请提供完整链）"
fi

say "签名: $(basename "$IN") → $(basename "$OUT")"
set +e
java -jar "$TOOL" sign-app -mode localSign \
  -keyAlias "$SIGN_KEY_ALIAS" -keyPwd "$KEY_PWD" \
  -appCertFile "$SIGN_APP_CERT" -profileFile "$SIGN_PROFILE" \
  -inFile "$IN" -signAlg "$ALG" \
  -keystoreFile "$SIGN_KEYSTORE" -keystorePwd "$SIGN_STORE_PWD" \
  -outFile "$OUT" -compatibleVersion "$COMPAT" -signCode 1
rc=$?
set -e

if [ $rc -ne 0 ]; then
  cat >&2 <<'EOF'

签名失败。常见原因（详见 docs/SIGNING.md 排查表）：
  - verify certificate chain failed  → appCertFile 不是完整链（叶子→中间→根）
  - Illegal base64 character 20      → Profile 内 development-certificate 与签名证书不同源
  - Keystore was tampered with       → 口令错误（DevEco 生成的 p12 口令为随机串，CLI 拿不到）
EOF
  exit 3
fi

say "完成: $OUT ($(ls -lh "$OUT" | awk '{print $5}'))"
echo "安装: hdc install -r \"$OUT\""
