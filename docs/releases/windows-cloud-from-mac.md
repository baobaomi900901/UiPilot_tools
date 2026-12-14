# 在 Mac 上构建 Windows Setup

Apple Silicon Mac 的 `Pack.command` 可请求源码仓库的 Windows x64 构建机打包。Mac 负责核对产物、签署版本和向主程序仓库发布。仍可在 Windows 上使用原来的 `Pack.cmd`。

## 使用条件

- 源码仓库 `baobaomi900901/UiPilot_tools` 默认分支 main 必须已有 [Windows 工作流](../../.github/workflows/windows-setup.yml)，并允许使用 GitHub 托管的 Windows 构建机。使用与 main 相同的干净提交。工具不会自动提交或推送源码。
- 在 Mac 安装 GitHub CLI，使用 `gh auth login` 登录有权触发该源码仓库 Actions 和读取附件的账号。工具使用 gh 已保存的登录身份。发版仓库的令牌用于另一个仓库，工具会在发版时单独提示输入。
- 按 [Mac 免证书发布手册](macos-update-publishing.md#免证书版) 配置 `.uipilot-local.json`。仅打包需要两把公钥，发版另需主程序私钥和密码。发版前在干净工作树运行 `npm ci --include=dev`。双平台命令使用 Mac 免证书模式。
- GitHub Actions 仅收到构建版本、源码提交、随机请求号、两个仓库名和两把公钥。安装包与回执保留一天。**公开源码仓库中的 Actions 附件可能在正式发版前被下载。** 不要用此流程构建保密版本。GitHub 工作流没有发布令牌及更新私钥，不会创建 Release。

## 在 Mac 上操作

菜单中的「打包 Windows Setup（GitHub Actions，仅下载）」对应以下命令。它会触发一次云端构建，在 `artifacts/packages/setup/` 保存 Windows 安装包。同名文件已存在时停止。没有正式更新签名，不写发布仓库。

```sh
./Pack.command cloud-setup --version 0.23.5
```

菜单中的「准备发布 Windows Setup（云端构建，本机签名）」会重新请求一次干净构建。工具只接收该次运行的附件，无法选择随手下载的安装包进行签名。第一条命令会上传草稿。检查通过后再用第三条命令单独确认公开。

```sh
./Pack.command prepare app --windows-cloud --version 0.23.5 --notes-file docs/releases/windows-0.23.5.md
./Pack.command inspect --batch app-0.23.5
./Pack.command publish --batch app-0.23.5
```

菜单中的「发布 Windows 和 Mac 免证书版」可直接一次准备两端，无需先做单端准备。两端版本都必须高于各自的线上版本。使用与提交对应的更新说明，版本示例为 0.23.5。

在交互菜单中选择「发布 Windows 和 Mac 免证书版（核对后公开）」，依次输入三段版本号、Windows 说明、Mac 说明。按提示输入主程序仓库发布令牌和签名密码。每端独立签名，终端输入密码时不回显。确认公开前检查终端已显示「已校验免证书版截图元素识别组件和悬停预览组件」。终端还会显示仓库名、提交、两个 tag 和各安装包的摘要。

```sh
./Pack.command publish-both --version 0.23.5 \
  --windows-notes docs/releases/windows-0.23.5.md \
  --macos-notes docs/releases/macos-0.23.5.md
```

Windows 使用 `windows-2022`、MSVC、锁定的截图组件和现有 NSIS 构建钩子。工作流检查主程序架构、版本、打包配置和安装包版本。Mac 核对 GitHub 返回的运行 ID、事件、仓库、分支、工作流、精确提交、请求号、首次运行成功状态、唯一附件、归档 SHA-256 及安装包回执。构建机与受信任的 main 均在信任边界内。Mac 不执行下载的 EXE。

双端构建和 Tauri 签名均成功后，核对提交、仓库、版本、说明与摘要。交互模式要求输入完整的 `both-0.23.5` 才开始向发布仓库写入。非交互的 `--confirm` 会直接授权两次公开，仅限已授权流程使用。Windows 发布并匿名验证 Latest 后，工具核对本次 Windows 清单与此前 Mac 清单，再把新 Windows 清单逐字节带入 Mac 批次。两个批次分别保留固定 tag 和附件。最终核对两个平台的更新入口及客户端实际安装。

## 中断处理

- 请求失败或中断时，先查看终端中显示的 Actions 链接。中断本地等待不会自动取消云端任务。不会从其他运行拿包，重新打包会创建新的运行。
- 两端确认之前取消，不会创建 Release 或草稿。已形成的云端测试附件仍按 Actions 策略保留。
- GitHub 上的两次发布无法原子完成。出现失败先检查 `artifacts/packages/.releases/`。已落盘的批次先用 `inspect` 核对，再用 `resume --batch` 加原批次号恢复。草稿仍需单独确认公开。禁止覆盖历史附件。
- 若 Windows 已公开，Mac 批次尚未落盘，待 Windows 入口验证通过后按 Mac 手册单独准备免证书版。若已有 Mac 批次则恢复该批次。不要重新运行整套双端发布。详细规则见[双平台协作手册](cross-platform-publishing.md)。
