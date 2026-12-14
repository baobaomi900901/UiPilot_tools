# macOS 签名与发布手册

适用原生 Apple Silicon，最低 macOS 15.7.4。支持免证书版与 Developer ID 公证版，两者均强制执行版本绑定的 Tauri 更新验签。普通本地包、插件 QA 版及磁盘映像内的 App 不参与线上更新。

如需在没有正式凭据的本机先验证更新流程，使用[隔离验收包与测试步骤](macos-update-acceptance.md)。验收包的模板插件和临时签名仅在本机使用。

## 日常从哪里开始

仓库根目录双击 `Pack.command`，或从终端运行 `./Pack.command`。使用方向键和回车，Esc 返回。前两项只创建本地产物。发版前先阅读[两台机器如何协作](cross-platform-publishing.md)，两端都要使用支持双清单的同版工具。

| 菜单项 | 行为 |
| --- | --- |
| 打包 Mac 程序主体 | 沿用测试版、正式版与截图组件菜单。默认本地签名。适合本机检查，不进入官方更新。 |
| 打包插件 | 从本地源码生成插件归档和校验和，对包内声明的每个平台运行 CLI 验证。 |
| 准备发布 Mac 正式版（签名和公证） | 在干净源码上构建，签署和公证，生成更新包及首次安装 DMG，向主程序发布仓库上传并核验草稿。 |
| 准备发布 Mac 免证书版 | 显式选择 Ad-hoc，生成不经过 Apple 公证的 DMG 和更新包，强制使用原项目更新密钥。 |
| 打包 Windows Setup（GitHub Actions，仅下载） | 下载并验证云端安装包，详见[从 Mac 操作 Windows 构建](windows-cloud-from-mac.md)。 |
| 准备发布 Windows Setup（云端构建，本机签名） | 在 Mac 签名并上传 Windows 草稿。 |
| 发布 Windows 和 Mac 免证书版 | 两份产物均验证后，确认一次，按 Windows、Mac 顺序公开。 |
| 准备发布官方插件 | 选择笔记、番茄钟、剪贴板历史，选择目标平台，再填写各自的更新说明。签署完整目录并上传插件草稿。 |
| 检查本地批次附件 | 用本机公钥复查本地哈希、清单与更新签名，可离线操作。此项不证明 Apple 在线状态或 GitHub 资产状态。 |
| 公开已准备的批次 | 选择批次，检查文件和摘要，输入完整批次号确认。公开、核验固定链接、切换 Latest 并匿名重读。 |
| 继续未完成的批次 | 核对实际状态，补齐草稿缺失附件，或继续已确认公开的验证和切换。未公开的草稿仍需单独确认。 |

## 免证书版

适用于能自行核实来源、接受系统安全提示的用户。首次安装时，核对维护者提供的下载地址及 DMG 摘要，再把 UiPilot.app 从映像复制到本机目录。仅在确认信任后按系统提示操作。受管理设备可能拒绝启动，后续更新可能触发安全提示或权限重授权。应用不会修改系统安全设置。Ad-hoc 只能检查代码完整性，无法证明首包的发布者身份。

已有普通本地版或 Update Lab 的用户需要手动安装首个免证书分发版。请保留原有数据备份。该模式可管理和更新官方插件，依赖同 Team 身份的 XPC 和渲染器不随包分发，相应插件不能执行。此模式不需要 CEF、Developer ID 或公证配置。

单独准备免证书版和双端发布都会从仓库锁定的 `mac_acc` 归档嵌入 `mac-acc-provider` 与 `mac-acc-hover-preview`，保留组件清单和第三方许可。发布前确认项目所有者的授权覆盖本次分发。工具会核对主程序内的两个组件摘要、可执行权限和资源，再分别检查 DMG 与更新归档中的 App。校验失败会中止发布。无需在菜单中另选截图组件，也无需准备本机 `mac_acc` 源码。

1. 使用干净提交的源码、原生 arm64 Rust、Xcode 命令行工具、Python 3.11+、Node 22+，执行 `npm ci --include=dev`。在仓库外恢复原来的 `app.key`、`app.key.pub` 和 `plugin.pub`。仅发主程序时无需插件私钥。把以下内容合并到当前工作树根目录的 `.uipilot-local.json`，保留其他字段。密钥、密码和令牌均不得写进配置。

```json
{
  "macos_release": {
    "app": "baobaomi900901/mtools_releases",
    "plugins": "baobaomi900901/mtools_plugins",
    "signing_directory": "~/.mtools-signing"
  }
}
```

2. 依[双平台发版手册](cross-platform-publishing.md)核对线上基线。选择独立菜单或使用以下命令。第一条会创建远端草稿。按终端提示输入 GitHub 令牌和更新密钥密码。现有仓库无需初始化。

```sh
./Pack.command prepare app --adhoc --version 0.23.5 --notes-file docs/releases/macos-0.23.5.md
./Pack.command inspect --batch app-macos-0.23.5
```

3. 核对批次字段 `adhoc` 为 true，Mac 清单 `macosSigning` 为 `adhoc-v1`。核对来源提交、版本、签名、DMG 摘要、更新归档和保留的 Windows 清单。决定上线后再执行 `./Pack.command publish --batch app-macos-0.23.5`。中断时使用同一批次的 `resume`。发布及恢复都会根据批次复核签名模式、挂载映像和更新归档，不能通过环境变量改换模式。
4. 发布后在另一台 Mac 上通过浏览器下载，按真实首次安装流程验收。用后续更高版本核对自动下载、用户确认、原路径升级、重启和配置保留。如用户拒绝或系统阻止启动，保留原包并按系统提示处理。

安装器仅接受同一模式且通过应用内置公钥验签的更新。Mac 只有一份线上主程序清单。未来改发公证版时，通知现有用户手动安装首个公证版。工具拒绝在已有公证版的清单上发布免证书版。省略 `--adhoc` 始终走公证流程，不会在缺少证书时回退。

## Developer ID 公证版签名机

1. 使用仓库规定的原生 arm64 Rust 工具链、Node 22+、Python 3.11+、Xcode 命令行工具和可用的 CMake。进入干净工作树后运行 `npm ci --include=dev`。脚本也能识别 `~/Library/Caches/UiPilotBuild` 下的项目工具链。按 [XPC 和渲染器组装说明](../../src-tauri/macos-plugin-runtime/README.md)准备固定 CEF 归档及 Rust 引擎的离线依赖。归档要匹配 [CEF 布局固定的 SHA-256](../../src-tauri/macos-plugin-renderer/layout.json)。
2. 在当前用户钥匙串配置有效的 Developer ID Application 证书及对应私钥。用 `security find-identity -v -p codesigning` 在本机确认身份，记录适用证书的 40 位 SHA-1 指纹。续签时保持原 Team、Bundle ID、凭据访问策略与所需权限相容。发布前需针对现有安装验证辅助功能、文件访问、截图及钥匙串。系统最终决定是否需要重新授权。
3. 参照 [Apple 公证工作流](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow/)在本机交互终端执行 `xcrun notarytool store-credentials "uipilot-notary"`。按提示把凭据存入钥匙串。配置仅引用 profile 名称。
4. 从维护者备份恢复现有的更新签名文件到仓库外的受限目录。沿用两端相同的信任根。切勿重新生成并覆盖现有密钥。确认部署机有权读取所需公钥和本次所用的私钥。

| 材料 | 用途与边界 |
| --- | --- |
| `app.key.pub`、`app.key` | Tauri 版本签名及验签。只给主程序签名进程提供私钥。 |
| `plugin.pub`、`plugin.pem` | 官方插件目录的 Ed25519 公钥和 PKCS#8 私钥。与主程序更新密钥独立。 |
| Developer ID Application | 由钥匙串提供的 Apple 签名身份，签署 App、嵌套组件和 DMG。 |
| Notary profile | 在钥匙串中引用 Apple 公证凭据。与 Apple 代码签名及 Tauri 签名分别管理。 |
| GitHub 令牌 | 仅限目标发布仓库的 Contents 读写，用于草稿、附件、发布记录分支与 Release。只在发布工具使用。 |

在此工作树根目录的 `.uipilot-local.json` 增加以下字段。保留已有的其他本机设置。文件由 Git 忽略，示例中的指纹、路径和 profile 名需要换成实际值。

```json
{
  "macos_cef_archive": "/path/to/approved-cef.tar.bz2",
  "macos_cmake": "/path/to/cmake",
  "macos_release": {
    "app": "baobaomi900901/mtools_releases",
    "plugins": "baobaomi900901/mtools_plugins",
    "signing_directory": "~/.mtools-signing",
    "identity": "DEVELOPER_ID_APPLICATION_CERTIFICATE_SHA1",
    "notary_profile": "uipilot-notary"
  }
}
```

已设置的进程环境变量优先。支持 `UIPILOT_CEF_ARCHIVE`、`UIPILOT_CMAKE`、`UIPILOT_MAC_SIGN_IDENTITY`、`UIPILOT_MAC_NOTARY_PROFILE`，以及 [Windows 手册中的两组仓库和公钥变量](windows-update-publishing.md#环境变量)。不要把私钥、密码、GitHub 令牌或 Apple 凭据写入本机配置、仓库、命令参数和聊天。交互发布时工具按需提示输入 GitHub 令牌和 Tauri 私钥密码，终端不回显。普通打包和离线检查无需发布令牌。

## Developer ID 公证版主程序操作

1. 用 `git status --short --branch` 和 `git rev-parse HEAD` 核对已提交源码。菜单选择准备 Mac 正式版，输入严格高于现有 **Mac** 版本的三段数字和纯文本更新说明。现有仓库已初始化，首次增加 Mac 也不要选择空仓初始化。
2. 工具以 `macos-plugin-signed-presentation`、截图及文件查找能力构建。正式包采用普通框选截图，不包含仅供内部验证的 mac_acc 组件。工具验证原生架构及权限，签署 XPC 和 CEF，校验嵌套组件并运行预检。当前采用宿主已有登录钥匙串路径。需要额外 profile 的数据保护钥匙串候选，另见[独立签名验收说明](../testing/macos-keychain-signed-qa.md)。
3. 工具先把 App 放入 ZIP 提交 Apple，获批后装订至 App，再生成 `.app.tar.gz` 和 DMG。DMG 另行签名、公证及装订。工具解开最终归档、验证票据与 Gatekeeper、核对四项内嵌仓库和公钥配置，再只读挂载 DMG 比较同一应用的代码签名。更新 tar 包使用 Tauri 签名并独立验签。
4. 草稿的批次号为 `app-macos-X`，tag 为 `macos-vX`。核对 `UiPilot_X_aarch64.app.tar.gz`、其 `.sig`、`UiPilot_X_aarch64.dmg`、`latest-darwin-aarch64.json` 和原样保留的 `latest.json`。核对后再由获授权维护者确认公开。公证阶段或草稿创建前失败应修复条件后重新准备。已有批次时按[恢复说明](cross-platform-publishing.md#异常处理)处理。
5. 正式发布成功后，由验收人员从 DMG 复制至本机应用目录，再从已安装的应用启动。旧的临时签名和前期测试版需要手动安装首个正式包。后续升级按原路径进行，无需把用户数据复制进 App。请勿通过关闭 Gatekeeper 或移除隔离标记代替验证。

## 插件操作

插件使用宿主密钥体系中的独立 Ed25519 目录签名，发布过程不需要 Apple 公证。普通插件归档打包仅做本地校验。官方发布需要干净的源码和对应的签名密钥。插件平台和版本选择详见[协作手册](cross-platform-publishing.md#官方插件)。正式插件需在带同 Team 的 XPC 和 CEF 的 Mac 包中核对应用使用中延期、番茄钟活动计时、批量授权、配置保留以及旧版 Windows 解析。

## 常见失败

- 找不到身份时，先检查同一用户的钥匙串、证书有效期、私钥和指纹，勿改用临时签名提交。
- Apple 公证拒绝时，用钥匙串 profile 在本机查阅 `notarytool history` 及对应 `log`。修复签名或 Hardened Runtime 问题后重新构建。
- 宿主缺少预期的发布配置时，确认构建用的两个仓库和公钥与签名配置一致。不要跳过校验或手改已签名应用。
- GitHub 入口尚未核验、批次冲突和断传处理见[协作手册](cross-platform-publishing.md#异常处理)。保留 `artifacts/packages/.releases/<批次号>/` 原件直到验证完成。

以上为正式操作步骤。离线脚本测试只覆盖相应替身和签名样本，不表示生产证书、公证服务或现有线上客户端已通过验收。
