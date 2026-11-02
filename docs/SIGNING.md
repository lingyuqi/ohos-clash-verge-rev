# 签名指引（HarmonyOS / OpenHarmony）

> **本仓库不含任何签名材料。** `build-profile.json5` 的 `signingConfigs` 恒为空数组；
> 证书、Profile、口令、别名一律由本机库外载体提供，构建产物默认为 `*-unsigned.hap`。

---

## 0. 先明确你的设备属于哪一类

| 设备类型 | 可信证书来源 | 本仓库能否直接安装 |
|---|---|---|
| **HarmonyOS**（华为商用/开发者设备，`const.ohos.fullname` 形如 `OpenHarmony-x.y.z`） | 华为 AGC 签发的调试/发布证书 + 绑定设备 UDID 的 Profile | 仅当 Profile 的 `bundle-name` 与本工程一致且含你的 UDID |
| **OpenHarmony**（社区发行版 / 开发板） | SDK 自带 `OpenHarmony.p12` 自签即可 | 取决于设备是否信任 OpenHarmony 根证书 |

判据不确定时先跑：

```bash
hdc shell param get const.ohos.fullname      # 例：OpenHarmony-7.0.0.105
hdc shell param get const.ohos.apiversion    # 例：26
hdc shell bm get --udid                      # 调试证书需要把该 UDID 加入 Profile
```

---

## 1. 路径 A：DevEco Studio 图形化自动签名（华为设备唯一可行路径）

1. DevEco Studio 打开仓库内 `HarmonyOS/` 目录（**不是**仓库根）。
2. 登录华为开发者账号：右上角头像 → Sign In。
3. `File > Project Structure > Project > Signing Configs` → 勾选 **Automatically generate signature**。
4. 连接设备（`hdc list targets` 能看到序列号），点击 `Apply`。

**它会做两件事（都发生在库外）**

- 在 `~/.ohos/config/` 生成 `default_<工程名>_<hash>.{p12,p7b,cer,csr}`；
- **把 `signingConfigs` 写回 `HarmonyOS/build-profile.json5`**，其中 `storeFile/certpath/profile`
  是本机绝对路径，`storePassword/keyPassword` 是加密串。

> ⚠️ 提交前务必还原：`git checkout -- HarmonyOS/build-profile.json5`
> 该字段一旦入库即违反本项目的隐私红线。建议提交前跑一次：
> `git diff --quiet -- HarmonyOS/build-profile.json5 || echo "签名配置被写回，禁止提交"`

5. 直接构建并安装：

```bash
cd HarmonyOS
hvigorw --no-daemon -p product=default -p module=entry_desktop@default assembleHap
hdc install -r entry_desktop/build/default/outputs/default/entry_desktop-default-signed.hap
```

---

## 2. 路径 B：命令行（可脚本化，适合 CI / OpenHarmony 设备）

工具：`<SDK>/default/openharmony/toolchains/lib/hap-sign-tool.jar`（JDK 17 运行）。

### 2.1 准备密钥与证书

```bash
# 1) 生成密钥对（自签测试用；正式发布请用 AGC 签发的证书）
keytool -genkeypair -alias app -keyalg EC -groupname secp256r1 \
  -dname "CN=<YOUR_NAME>, O=<YOUR_ORG>, C=CN" \
  -keystore my.p12 -storetype PKCS12 -storepass <STORE_PWD> -keypass <KEY_PWD> -validity 3650

# 2) 生成 CSR（向 AGC / CA 申请证书时提交）
keytool -certreq -alias app -keystore my.p12 -storepass <STORE_PWD> > app.csr
```

拿到证书链后导出为 PEM（顺序：叶子 → 中间 CA → 根 CA）：

```bash
keytool -exportcert -rfc -alias app  -keystore my.p12 -storepass <STORE_PWD> > app-leaf.pem
cat app-leaf.pem intermediate.pem root.pem > app-chain.pem
```

### 2.2 准备并签名 Profile

以 SDK 模板为基线（`<SDK>/.../toolchains/lib/UnsgnedDebugProfileTemplate.json`），必须改三处：

| 字段 | 改成 |
|---|---|
| `bundle-info.bundle-name` | 与 `HarmonyOS/AppScope/app.json5` 的 `bundleName` 完全一致 |
| `bundle-info.development-certificate` | 上面导出的**叶子证书** PEM 文本 |
| `debug-info.device-ids` | 你的设备 UDID（`hdc shell bm get --udid`） |

同时把 `validity.not-before/not-after` 改成有效区间（模板默认值早已过期）。

```bash
J=<SDK>/default/openharmony/toolchains/lib/hap-sign-tool.jar

# 签名 Profile（用 Profile 专用证书，不是应用证书）
java -jar $J sign-profile -mode localSign \
  -keyAlias "openharmony application profile debug" -keyPwd <PWD> \
  -profileCertFile <SDK>/.../OpenHarmonyProfileDebug.pem \
  -inFile profile.json -signAlg SHA256withECDSA \
  -keystoreFile <SDK>/.../OpenHarmony.p12 -keystorePwd <PWD> \
  -outFile profile.p7b
```

### 2.3 签名 HAP

```bash
java -jar $J sign-app -mode localSign \
  -keyAlias app -keyPwd <KEY_PWD> \
  -appCertFile app-chain.pem -profileFile profile.p7b \
  -inFile entry_desktop-default-unsigned.hap \
  -signAlg SHA256withECDSA \
  -keystoreFile my.p12 -keystorePwd <STORE_PWD> \
  -outFile entry_desktop-signed.hap \
  -compatibleVersion 20 -signCode 1

hdc install -r entry_desktop-signed.hap
```

或者直接用仓库脚本（读环境变量，脚本内无任何证书内容）：

```bash
export SIGN_KEYSTORE=$HOME/keys/my.p12 SIGN_KEY_ALIAS=app
export SIGN_STORE_PWD=*** SIGN_KEY_PWD=*** SIGN_PROFILE=$HOME/keys/profile.p7b
./scripts/sign-hap.sh HarmonyOS/entry_desktop/build/default/outputs/default/entry_desktop-default-unsigned.hap
```

---

## 3. 常见报错排查表（均为本仓库实测）

| 现象 | 错误码 / 原文 | 根因 | 处置 |
|---|---|---|---|
| 安装被拒 | `9568320 error: no signature file` | 装了 `*-unsigned.hap` | 先签名再装 |
| 安装被拒 | `9568257 error: fail to verify pkcs7 file` | 设备不信任该证书链（典型：华为设备用社区自签证书） | 走路径 A，用 AGC 签发的证书 |
| 构建告警 | `WARN: No signingConfig found for product default` | `build-profile.json5` 的 `signingConfigs` 为空（**这是本仓库的正常状态**） | 得到 unsigned HAP 属预期；随后手工签名 |
| 安装被拒 | `9568289 / 9568332` 类 | Profile 的 `bundle-name` 与 HAP 不一致 | 改 Profile 的 `bundle-name` 后重签 |
| 安装被拒 | 提示 device not in profile / 未授权设备 | Profile 的 `device-ids` 不含当前 UDID | 把 `hdc shell bm get --udid` 的值加进 `debug-info.device-ids` |
| 签名失败 | `verify certificate chain failed! Signature does not match` | `-appCertFile` 不是"叶子→中间→根"的完整链，或链与密钥不匹配 | 重新按 2.1 导出链 |
| 签名失败 | `11010001 Unknown error / Illegal base64 character 20` | `-profileFile` 与 `-appCertFile` 组合不被接受（实测：Profile 内 `development-certificate` 使用自签证书时必现） | 换用与 `-keyAlias` 同源的证书，或走路径 A |
| `keytool` 报错 | `Keystore was tampered with, or password was incorrect` | 口令错；DevEco 生成的 `.p12` 口令是**随机串**并存在 `~/.ohos/config/material/` 中，CLI 拿不到明文 | 用 DevEco 重新导出，或改用路径 A |

---

## 4. 自检清单（提交 PR 前）

```bash
git status --short -- HarmonyOS/build-profile.json5   # 必须无输出
git ls-files | grep -Ei '\.(p12|p7b|cer|pem|keystore|jks)$'   # 必须无输出
grep -c '"signingConfigs": \[\]' HarmonyOS/build-profile.json5  # 必须为 1
```
