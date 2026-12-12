# Windows 更新发布手册

适用于 Windows x64 MSVC、Python 3.10+ 和 Node 22+。先按[本地打包说明](../packaging-tool.md)准备依赖。日常使用 `Pack.cmd` 的前两个菜单项或原有的 `windows`、`macos`、`plugins` 命令无需密钥。仅 `prepare`、`publish` 和 `resume` 访问 GitHub。普通 `windows --edition release` 生成便携包，`windows --edition setup` 仅本地打包。

## 用户端行为

- 仅已配置两套发布源与公钥的 Windows x64 正式 NSIS 安装版启用。用户第一次需手动安装这样的版本。便携版和开发版不自动覆盖。
- 每次启动先校验本地缓存，30 秒后检查 GitHub，正常运行时每 6 小时再检查。应用完全退出期间暂停。国内外均使用 GitHub，网络失败可在「设置 → 通用」重试。首期没有镜像和断点续传。
- 自动下载默认开启，可在「设置 → 通用」关闭。后台下载不显示弹窗，完成并验签后在启动器提示。「稍后」保留本地包，本次运行不再主动提醒该版本。确认「安装并重启」后由 NSIS 处理原路径升级，可能出现 UAC。
- 在「设置 → 插件」查看更新并逐项授权。仅自动下载已绑定官方来源的笔记、番茄钟和剪贴板历史。旧版手动安装需先确认切换到官方来源。开发目录不参与。使用中的插件可能延期，最低宿主版本不足时先升级 UiPilot。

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
uv run scripts/build-desktop.py prepare app --version 0.23.0 --notes-file ..\app.md
uv run scripts/build-desktop.py prepare plugins --plugin com.uipilot.notes --plugin com.uipilot.pomodoro --notes-file ..\plugins.json
```

主程序仅允许正式 Setup，复用已提交截图组件。插件名单见 [official-plugins.json](../../scripts/official-plugins.json)，版本由维护者先在插件包内升版并提交。Windows 的 OCR 和翻译跟随主程序。逐平台检查新包并保留其他插件的历史链接。完整签名目录为 `plugins.json`，主程序清单为 `latest.json`。

确认摘要、版本变化、最低宿主、说明、源码提交、目标提交和附件。准备成功后停在私有草稿阶段。妥善保留 `artifacts/packages/.releases/<批次号>/` 下的原件与记录。请勿编辑这些文件。

## 发布和恢复

下列命令中的批次号换成准备时打印的实际值。交互发布须再次输入完整批次号。经审核的非交互流程须显式指定 `--confirm`。

```powershell
uv run scripts/build-desktop.py publish --batch app-0.23.0
uv run scripts/build-desktop.py resume --batch plugins-20261212-01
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

## 验收记录与上线门槛

本轮离线测试覆盖签名样本、错误密钥和篡改、单插件目录合并、打包入口、草稿断传、基线竞争、匿名核验失败和切换响应丢失。双仓模拟使用临时密钥、不可执行样本和本地替身，只检查发布内容及兼容性输入。

尚未对外发布或执行真实安装。后续经授权在隔离仓库与 Windows 实例验证首次发布的实际可见性、连续两个版本的默认与自定义目录升级、UAC 拒绝及重试、普通用户重启、Everything、内置资源、用户数据、离线恢复、单插件和批量升级，以及国内外网络。另在真实界面核对浅色与深色、焦点、长列表滚动、搜索框与结果区的回车行为。验收完成前不得把模拟结果当作上线结论。
