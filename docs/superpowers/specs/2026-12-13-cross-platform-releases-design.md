# Windows 和 macOS 共用 GitHub Releases 的发布协议

适用基线为 `8a47d87b`。沿用主程序仓库 `baobaomi900901/mtools_releases` 和插件仓库 `baobaomi900901/mtools_plugins`。两个仓库分别切换 Latest。同一仓库的一次切换必须同时保留两个平台各自最后可用的更新。发布仓库名来自独立配置，产品显示名与 Bundle ID 不参与仓库推导。

## 旧客户端约束与方案选择

Windows 0.23.4 的 `Offer::app` 先比较根级版本，再选择 `platforms.windows-x86_64`，并要求下载地址完全符合 `vX/UiPilot_tools_X_x64-setup.exe`。若把 Mac 的版本写在根上，Windows 也会看到升级。Windows 还会拒绝插件 v1 中的未知字段、缺少 Windows 支持的条目、重复 ID 和未列入名单的 ID。

| 方案 | 结果 |
| --- | --- |
| 共用一个根版本和 `platforms` | 只适合同步发版，无法表达分平台补丁。 |
| 每个平台轮流占用 Latest | 一方切换后另一方可能读到 404。重新上传已公开附件还会引入部分可见的窗口。 |
| 每个正式 Release 携带两份平台清单 | 采用此方案。固定版本链接指向原始资产，后续 Release 只复用对端的小清单。单独签名的平台目录可避免跨平台重放。 |

## 清单与链接

| 仓库 | Latest 下的文件 | 数据及固定下载路径 |
| --- | --- | --- |
| 主程序 | `latest.json` | Windows 原格式和版本。下载路径保持 `vX/UiPilot_tools_X_x64-setup.exe`。 |
| 主程序 | `latest-darwin-aarch64.json` | Tauri 静态清单，单一 `platforms.darwin-aarch64`，下载路径为 `macos-vX/UiPilot_X_aarch64.app.tar.gz`。 |
| 插件 | `plugins.json` | 原 `official-v1` 信封和 Windows schema 1。 |
| 插件 | `plugins-macos.json` | 同一 Ed25519 信封，签名覆盖的正文使用 `schemaVersion: 2`、`platform: "darwin-aarch64"`。条目必须声明 macos。 |

X 是该平台的三段数字版本。清单入口均为 `https://github.com/{repo}/releases/latest/download/{filename}`。包链接始终是 `https://github.com/{repo}/releases/download/{tag}/{asset}`。令牌只发给 GitHub API 和上传域，跨域获取附件时不传 Authorization。公开入口匿名核验，重定向仅准许指定的 GitHub HTTPS 资产域。清单上限 1 MiB，安装包上限 1 GiB，插件包上限 16 MiB。

两个平台在各自电脑上构建。同版本可先发布任意一端，第二端读取最新基线后再准备自己的批次。Mac 单独升级时复制 Windows 版 `latest.json` 的原始字节，反向发布则保留 Mac 清单。新的 Latest tag 与对端包 tag 可不同。新版发布工具核验保留清单所指向的历史附件的大小、摘要与版本签名。现有两个仓库均以 Windows 清单作为兼容基线，首次引入 Mac 不使用空仓初始化。存在历史 Mac 清单时若 Latest 缺失该文件，拒绝用空基线覆盖。禁止旧版发布脚本和网页手工切换 Latest，外部写入者无法受本协议的并发保护约束。

## 主程序签名和安装包

两端复用已备份的 Tauri 主程序更新密钥。清单根字段为 `version`、`notes`、`pub_date`、`platforms`，每个平台条目包含 `url`、`signature`、`size`、`sha256`。版本必须高于本平台上一次发布。Tauri 签名覆盖最终包和受信的版本注释。显示说明视作纯文本。Mac 下载包仅有一个顶层 App，保留可执行权限及指向包内的相对软链接，排除绝对路径、越界路径、硬链接和特殊文件。构建时从已提交源码生成 arm64 正式宿主并嵌入分发用 XPC 和 CEF，校验证书、签名、架构、应用身份、版本和运行时预检。对 App 公证并装订后再归档和签名。按 [Apple 的公证工作流](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow/)装订到 App，解开更新包后再次验证票据。首次安装提供独立的已签名、公证、装订的 DMG。Developer ID、Apple 公证凭据、Tauri 私钥、插件私钥和 GitHub 令牌各自独立，构建子进程只接收必需的非敏感配置。

## 插件目录合并

- 目录均使用原插件密钥。以原始 UTF-8 字节验签，拒绝未知字段、重复键、错误平台、错误签名和无效版本。Windows 与 Mac 的 `sequence` 各自递增，签名包含平台差异和完整条目。同序号不同正文或更低序号应被客户端拒绝。
- 每次选择一个或多个官方插件。按清单声明的平台发布通用包时，两个目录引用同一个归档。单平台发布只更新选中的平台。若同一 ID 同版本有不同实现，分别选择平台、分批出包，使用不同 tag 下的同名文件。每批 tag 为 `plugins-YYYYMMDD-NN`，文件名为 `{pluginId}-{version}.uipilot-plugin`。
- 每个目标平台在已验签的上一份完整目录上按 ID 合并，只允许严格升版。未变更条目保留原有版本、最低宿主、声明平台、SHA-256、说明及固定 URL。未选中的整个平台保留原始清单字节。Mac 首次建立目录可继承已有签名 Windows 目录中兼容双端的历史包，仍需用 Mac v2 重新签名和验证。首次 Mac 发布前读取不到 Mac 清单只表示尚未发布。
- 草稿或恢复前核验本次归档内的 `plugin.json` 和本地大小、摘要。公开前回读每个保留的历史包并核对摘要。只允许三项已列入正式名单的插件。平台专用包仍需在包内声明对应平台并通过目标平台 CLI 校验。当前插件格式是 Web 资源，架构限制由签名平台目录、宿主和运行时共同执行。

## 批次、并发和恢复

1. 在干净的源码提交上准备。记录两个平台清单的摘要、Latest ID 和 tag、发布仓库目标提交、源提交、版本、说明、批次身份及附件回执。固定链接与匿名 Latest 取到的清单字节必须一致。草稿核验后停下，公开需要单独确认。
2. 同仓发布使用本机文件锁及远端基线占用记录。仅在用户确认公开后才尝试占用。两个操作者即使同时通过基线检查，也只有一位能原子地获得同一基线的发布权。占用记录包含本次 Release 身份，不含凭据。请求响应丢失时只允许原批次核对并恢复。不可通过删除他人记录强行解锁。详见下文的快进约束。
3. 重新读取基线并核对草稿附件列表、每项大小及摘要。公开用 `make_latest=false`，此时新 tag 已公开；匿名核验所有固定链接，通过后复核基线和占用权，再切换 Latest。最终逐一核验两份清单，已知上一次清单的 CDN 缓存可有限等待，未知内容立即停止。
4. 上传中断仅补缺失附件。发布响应丢失先读取实际状态；已公开的包不重复上传、不改写，已切换的批次只复验。失去发布权或基线已变化时停止，基于新 Latest 重新生成批次。外部人员有权手改仓库时 GitHub 无法提供覆盖所有请求的事务；应限制正式发布权限并采用同版工具。
5. 两个仓库互不阻塞。插件可先于最低主程序发布，由客户端提示升级主程序。不得删除仍被任何清单引用的旧 Release。

## 发布记录的快进约束

发布时在目标发布仓库使用独立分支 `uipilot-release-ledger`。第一次以发布目标提交为父提交，之后以该分支当前尖端为父提交，[创建提交](https://docs.github.com/en/rest/git/commits#create-a-commit)时沿用父提交的树，仅记录发布号、基线与批次摘要。已有记录必须对应当前 Latest，或精确对应本次批次。首次创建引用不得覆盖已有引用，后续按 [GitHub 引用更新规则](https://docs.github.com/en/rest/git/refs#update-a-reference)设置 `force=false`。同基线的竞争提交互为兄弟，另一方无法通过快进覆盖。引用写入之后再次读取并验证，响应丢失则由原批次恢复。该分支不改变默认分支、源码仓库和发版 tag。

[GitHub Release 的 make_latest](https://docs.github.com/en/rest/releases/releases#update-a-release) 与 Git 引用是两个独立操作。记录只协调遵守协议的发布工具，无法约束绕过脚本的网页或 API 操作。切换后若入口异常，记录会保留用于追溯，不自动回退已公开版本。

## 验收

用临时密钥和本地 GitHub 替身重放 Windows → Mac → Windows、同版本双端、单平台补丁及同一插件不同平台包。检查跨平台清单字节保留、签名域隔离、旧客户端字段约束、历史附件被篡改、选择性合并、同基线竞争、上传和切换响应丢失、过期批次恢复拒绝。脚本测试不构成真实 Apple 签名、公证、公开下载或旧版 Windows 实机升级证据。
