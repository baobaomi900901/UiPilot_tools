# Mac 插件密钥真机验收包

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
