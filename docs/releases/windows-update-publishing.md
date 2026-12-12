# Windows 更新发布手册

适用于 Windows x64 MSVC、Python 3.10+ 和 Node 22+。先按[本地打包说明](../packaging-tool.md)准备依赖。日常使用 `Pack.cmd` 的前两个菜单项或原有的 `windows`、`macos`、`plugins` 命令无需密钥。仅 `prepare`、`publish` 和 `resume` 访问 GitHub。普通 `windows --edition release` 生成便携包，`windows --edition setup` 仅本地打包。

## 日常发布

当前主程序仓库是 [mtools_releases](https://github.com/baobaomi900901/mtools_releases/releases)，插件仓库是 [mtools_plugins](https://github.com/baobaomi900901/mtools_plugins/releases)。两者已有正式版本，日常发版无需勾选首次初始化。仅发布选中的通道。

1. 在配置好本地密钥路径的工作树运行 `git status --short --branch` 和 `git rev-parse HEAD`，核对提交及版本。勿把另一项开发中的工作区直接用作发版目录。
2. 从项目根目录运行 `.\Pack.cmd`，选择「准备发布 Windows Setup」或「准备发布官方插件」。应用填写高于线上版本的三段版本号和面向用户的说明。插件先在包内升版、测试并提交，再选择要发布的插件，分别填写说明。
3. 发布令牌用于访问目标 GitHub 仓库。主程序签名提示需要生成 `app.key` 时设置的密码。仅在本机终端中输入。插件使用独立的插件签名密钥。
4. 出现草稿后核对仓库、源码提交、批次号、版本、附件和说明。主程序应包含安装包、对应的 .sig 和 latest.json。插件应包含本批次归档及完整的 plugins.json。
5. 选择「公开已准备的批次」，输入完整批次号。看到「已核验 Latest 入口」后，再用安装版检查更新。若输出提示已经公开但核验未完成，按下方恢复步骤操作。

## 用户端行为

- 仅已配置两套发布源与公钥的 Windows x64 正式 NSIS 安装版启用。用户第一次需手动安装这样的版本。便携版和开发版不自动覆盖。
- 每次启动先校验本地缓存，30 秒后检查 GitHub，检查成功后每 6 小时再检查，失败后约 30 分钟重试。应用完全退出期间暂停。国内外均使用 GitHub，网络失败可在「设置 → 通用」重试。首期没有镜像和断点续传。
- 自动下载默认开启，可在「设置 → 通用」关闭。后台下载不显示弹窗，完成并验签后在启动器提示。「稍后」保留本地包，本次运行不再主动提醒该版本。确认「安装并重启」后由 NSIS 处理原路径升级，可能出现 UAC。
- 在「设置 → 插件」查看更新并逐项授权。仅自动下载已绑定官方来源的笔记、番茄钟和剪贴板历史。旧版手动安装需先确认切换到官方来源。开发目录不参与。使用中的插件可能延期，最低宿主版本不足时先升级 UiPilot。
- 已有就绪包时，可手动下载更高版本。新版完成校验前，旧版安装入口仍然可用。
- 已启用且无故障的插件切换官方来源时，若版本和已验证的内容摘要一致，只变更来源。版本相同但内容不同仍须替换。实际替换若延期，请结束或重置计时、确认闹钟并关闭相关窗口和面板后重试。暂停的计时也受保护。

## 部署前

准备两个可匿名读取、有初始提交的公开发布仓库。每个仓库独立维护 Latest。私有源码无需公开。发布仓库的默认分支提交用于打 tag，本地批次另记实际源码提交。不要向发布仓库上传源码、私钥、日志或批次目录。

### 当前工作树的本机设置

可在项目根目录的 `.uipilot-local.json` 加入以下配置。该文件由 Git 忽略，换工作树时需单独配置。已有其他设置时保留原字段。

```json
{
  "windows_release": {
    "app": "owner/app-releases",
    "plugins": "owner/plugin-releases",
    "signing_directory": "~/.mtools-signing"
  }
}
```

把两个仓库名替换为实际值。签名目录中的 `app.key.pub` 和 `plugin.pub` 分别提供 Tauri 公钥和插件公钥，`app.key` 和 `plugin.pem` 分别用于主程序和插件签名。只在准备、公开或恢复批次时加载这些默认值。已设置的进程环境变量优先。普通本地打包不会因此启用更新。

交互发布时，若未配置 `GH_TOKEN`，终端会提示输入对应仓库的令牌。准备主程序时若未提供签名密码，签名之前会提示输入。输入不回显，工具不会保存这些凭据。请勿把密码、令牌或私钥写入本机设置。非交互运行仍需提前设置对应的环境变量。

### 环境变量

| 进程环境变量 | 值 |
| --- | --- |
| `UIPILOT_APP_RELEASE_REPO` | 主程序仓库的 `owner/repo` |
| `UIPILOT_PLUGIN_RELEASE_REPO` | 官方插件仓库的 `owner/repo`，与主程序分开 |
| `UIPILOT_APP_UPDATE_PUBKEY` | Tauri 签名工具生成的公钥文件文本，Base64 |
| `UIPILOT_PLUGIN_UPDATE_PUBKEY` | 独立的 Ed25519 原始 32 字节公钥，标准 Base64，密钥 ID 为 `official-v1` |
| `GH_TOKEN` | 仅授权当前发布仓库内容读写的发布者令牌 |
| `TAURI_SIGNING_PRIVATE_KEY_PATH` | 准备主程序时提供的 Tauri 私钥文件路径，也可用 `TAURI_SIGNING_PRIVATE_KEY` |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 主程序私钥密码，按密钥设置提供 |
| `UIPILOT_PLUGIN_SIGNING_KEY_FILE` | 准备插件时提供独立的 Ed25519 PKCS#8 PEM 私钥路径。仅传入签名进程，需限制文件访问权限 |

公钥和仓库名编入主程序。签名机从受限的进程环境取得凭据，在仓库外保管、离线备份两套密钥并验证恢复。不要把私钥写入命令历史、脚本或 Git。Tauri 更新签名与 Windows Authenticode 独立。切换公钥前先制定仍可由旧公钥验证的宿主迁移方案。首次支持更新前的旧宿主需手动安装一次正式 Setup。

## 准备草稿

在干净的已提交工作树中操作。将说明文件置于仓库外，或放在 `docs`。主程序用 UTF-8 纯文本。插件用 UTF-8 JSON 对象，每个所选 ID 对应一段非空说明。例如

```json
{"com.uipilot.notes":"修复笔记搜索。","com.uipilot.pomodoro":"改进计时提醒。"}
```

以下命令会产生远端写入，只能由获授权的维护者在指定仓库执行。首次发布时各通道分别追加 `--initialize`，工具确认没有历史公开发布后才使用空基线。网络失败、清单缺失或验签失败须先排查。

```powershell
uv run scripts/build-desktop.py prepare app --version 0.23.3 --notes-file docs/releases/windows-0.23.3.md
uv run scripts/build-desktop.py prepare plugins --plugin com.uipilot.notes --plugin com.uipilot.pomodoro --notes-file ..\plugins.json
```

主程序仅允许正式 Setup，复用已提交截图组件。插件名单见 [official-plugins.json](../../scripts/official-plugins.json)，版本由维护者先在插件包内升版并提交。Windows 的 OCR 和翻译跟随主程序。逐平台检查新包并保留其他插件的历史链接。完整签名目录为 `plugins.json`，主程序清单为 `latest.json`。

确认摘要、版本变化、最低宿主、说明、源码提交、目标提交和附件。准备成功后停在私有草稿阶段。妥善保留 `artifacts/packages/.releases/<批次号>/` 下的原件与记录。请勿编辑这些文件。

## 发布和恢复

下列命令中的批次号换成准备时打印的实际值。交互发布须再次输入完整批次号。经审核的非交互流程须显式指定 `--confirm`。

```powershell
uv run scripts/build-desktop.py publish --batch app-0.23.3
uv run scripts/build-desktop.py resume --batch app-0.23.3
```

公开时先请求 `make_latest=false`。此时附件已可访问，订阅者可能收到通知，首发可能已可从 Latest 看到。工具匿名核验固定 tag 下的签名原件，检查基线后按远端实际状态切换 Latest。最后匿名读取 `https://github.com/<owner>/<repo>/releases/latest/download/<清单名>`，匹配预期 Release、tag 和清单摘要才报告成功。

| 现象 | 操作 |
| --- | --- |
| 草稿上传中断 | 用 `resume` 核对远端，仅补缺失附件，草稿仍需 `publish` 确认 |
| 基线被其他机器改变 | 停止切换。读取新基线后准备新批次，重新审阅。应用版本已占用时升版 |
| 已公开，匿名核验失败 | 当前批次保持待核对。检查匿名访问、tag 指向及内容，恢复后用 `resume` 重验 |
| 切换请求超时或入口尚未刷新 | 先用 `resume` 读取实际指向，避免盲目覆盖其他发布 |
| 公开包有误 | 升版重新准备。勿覆盖已公开附件，勿删除仍被目录引用的历史 Release |

同一工作树按仓库串行。跨机器操作不具备原子性，应安排同一仓库同一时间只由一位维护者发布。

仅在 GitHub 最新发布已是目标批次、固定附件正确且匿名入口返回上一批次目录时，工具会自动等待并重读，累计等待至多 185 秒，网络请求另计。无需重新生成版本。草稿遇到空的 starter 附件时，工具会先核实批次、其他附件和远端状态，再按原附件 ID 清理并重传。不要自行删除已发布附件。插件发布与恢复会校验沿用的历史插件链接，旧包损坏时先排查原链接。

## 验收记录与上线门槛

本轮离线测试覆盖签名样本、错误密钥和篡改、单插件目录合并、打包入口、草稿断传、基线竞争、匿名核验失败和切换响应丢失。双仓模拟使用临时密钥、不可执行样本和本地替身，只检查发布内容及兼容性输入。

2026-12-12，Windows x64 自定义目录实机验证记录如下。

- 0.23.0 从 GitHub 下载 0.23.1，重启后识别本地包，确认安装后从原目录打开。
- 本地测试版 0.23.2 将番茄钟 1.2.2 从手动安装切换到官方来源，重开设置后重复提示消失。随后独立更新至 1.2.3，主程序进程未变，15 分钟设置保留，7 个文件和发布包一致，就绪缓存已清理。此次未单独观察安装前的插件缓存。
- 0.23.2 仅用于本地测试。下一次主程序使用 0.23.3，确保测试版也能正常升版。发布说明见 [Windows 0.23.3](windows-0.23.3.md)。

发布后请分别核对通用设置中的版本、原安装路径、插件设置和缓存。仍需独立验收默认目录、UAC 拒绝与重试、不同用户、批量升级、不同网络、双主题、键盘焦点与长列表滚动。开发版和便携版不提供自动安装，从上方主程序发布页手动获取安装包。
