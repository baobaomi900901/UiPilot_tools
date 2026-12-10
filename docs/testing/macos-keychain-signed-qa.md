# Mac 插件密钥真机验收包

宿主第三方服务凭据另支持本机验收版。无 Team ID 且已通过自身代码签名验证的临时签名宿主，使用当前用户的登录钥匙串保存有道、百度和 DeepSeek 凭据。记录按宿主 bundle ID 隔离，只把状态写入本地索引。退出并重新打开同一份 App 后可继续使用。若重建导致 App 签名变化，系统可能要求重新授权。团队签名版与插件自有密钥继续使用数据保护钥匙串。

Mac 宿主的「设置 → 密钥配置」可逐项选择「仅保存在本机」。切换时重新填写全部凭据，并通过服务验证后保存。宿主将凭据写入当前账号专用的 `0700` 目录及 `0600` 文件，旧钥匙串条目保留。此模式使用时不访问钥匙串，删除本机配置会删除对应的凭据文件。同一 macOS 账号运行的其他程序仍可能读取文件。凭据与只记录状态的索引分别保存，插件继续通过宿主业务接口调用服务。

可在已解锁的登录账户用独立合成记录验收跨进程保存、读取和删除。测试不调用真实供应商。

```sh
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib login_keychain_survives_process_restart -- --ignored
```

## 数据保护钥匙串的签名验收

仅在独立 QA 登录账户上执行。准备从本次源码构建的普通 UiPilot.app、该账户实际可用的 Apple 代码签名身份（40 位证书 SHA-1 指纹），以及 Apple 为该团队和测试机器签发的 macOS provisioning profile。使用独立 QA 账户可隔离与其他同团队、同标识 UiPilot 版本共用的默认钥匙串访问组。

```sh
python3 scripts/stage-macos-keychain.py /path/to/UiPilot.app /path/to/UiPilot.provisionprofile CERTIFICATE_SHA1 /path/to/UiPilot-Keychain-QA.app
```

脚本在新目录处理副本，并检查源签名、宿主标识、原签名权限、profile 有效期、平台和证书指纹。此入口只支持 App ID 前缀与 Team ID 相同、精确授权 `com.uipilot.launcher` 的 profile。宿主签入自己的应用标识、团队标识及原本已有的文件书签权限，使用应用默认钥匙串访问组。profile 内其他授权保持未申领。签名后脚本再次检查 Apple 证书链要求、团队、叶证书和实际签入的权限，再发布到原先不存在的路径。普通包和 XPC 验收包有各自的构建入口。

`security cms -D` 用于解码。静态检查与代码签名验证通过后，profile 的系统接受情况、设备资格和数据保护钥匙串的实际访问仍须在目标 Mac 核验。打开新副本，使用独立 QA 插件检查密钥状态，显式保存合成值，退出并重新打开同一副本，检查显示「已配置」，然后清除并再次核对「未配置」。记录操作结果与固定错误提示，验收记录中省略密钥值。无可用身份时只运行离线用例。

```sh
python3 scripts/test-stage-macos-keychain.py
```

Apple 说明了 macOS 数据保护钥匙串的访问组来源，以及 profile、签名标识和实际签入权限之间的关系。[TN3137](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains) · [TN3125](https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles)

### 在带插件 Runtime 和渲染器的同一个包验收

先组装 `macos-plugin-signed-presentation` 宿主，用同一团队身份依次签入 PluginRuntime.xpc 和带 `--installed-documents` 的渲染器。最后在该包的副本上绑定精确匹配宿主的 profile。[Runtime 与 CEF 打包说明](../../src-tauri/macos-plugin-runtime/README.md)

```sh
python3 scripts/stage-macos-keychain.py SignedPluginHost.app UiPilot.provisionprofile CERTIFICATE_SHA1 UiPilot-Combined.app --plugin-host
```

该步骤检查原宿主签名并保留内层组件签名。最终宿主只申领自己的应用及团队标识，以及原先持有的书签授权（如有）。发布到新路径前，会在最终副本上分别核对 XPC 的零连接预检和 CEF 的零启动预检。这两份回执之后，仍需在签名设备上实际验收插件三形态及密钥的保存、重启保留、清除。
