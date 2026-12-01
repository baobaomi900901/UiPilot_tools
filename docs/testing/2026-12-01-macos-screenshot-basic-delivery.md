# macOS 区域截图基础版交接

普通 UiPilot Mac 宿主通过 `macos-screenshot-preview` 和对应的打包配置启用区域截图。主界面输入 `/screenshot` 后回车进入，也可以从结果菜单收藏。设置的「插件 → 内置功能」提供「区域截图」开关。截图暂时使用区域拖框，无辅助功能权限要求。

## 实机验收

1. 使用本候选启动 UiPilot，执行 `/screenshot`。首次录屏需要在「系统设置 → 隐私与安全性 → 屏幕与系统录音」允许当前候选。授权后如系统要求，请重开 App。拒绝权限时保持启动器可用并显示授权提示。
2. 确认启动器隐藏、屏幕冻结，拖框后选区保持，按 Esc 可以取消。可在任意显示器开始拖框，每次选区范围限于鼠标按下的显示器。多屏和 Retina 的原生遮罩也在本步骤验证。
3. 用工具栏「复制」或 ⌘C，将图像粘贴到支持图片的应用。核对粘贴图像为选中的冻结区域、像素尺寸正确、截图 UI 未入图。
4. 重新框选，用「保存 PNG」或 ⌘S。默认保存到桌面，文件名为 `截图 YYYY-MM-DD HH.MM.SS.png`，重名时加数字后缀。若 macOS 询问桌面文件夹访问权限，由用户决定。核对新文件内容、尺寸与选区一致。输出失败时保留选区供重试。

当前自动检查已通过，原生冻结、拖框、复制、保存和授权仍待用户报告。基础版只消费原始冻结帧，控件吸附另按 G0 的支持范围验收。

## 候选与复建

- 2026-11-29 交付的测试 App 为 `/Users/mobytang/Documents/UiPilot-Mac-Screenshot-Basic-20261129-internal/UiPilot_tools.app`。本地 ad-hoc 签名，arm64，最低 macOS 15.7.4。主可执行文件 SHA-256 为 `b58da22c364f76c751da77c262a5e104d624312d44db69bf116850e72e356fbf`。
- 2026-12-01 对交付包重新执行严格签名、资源、架构和最低系统检查，并核对当前 `/Applications/UiPilot_tools.app` 的主可执行文件哈希与候选一致。该核对只确认制品身份。
- 此候选保留 Find 和登录项预览。构建使用现有 macOS 分支，命令如下：

```sh
npm run tauri -- build --features macos-screenshot-preview,macos-find-preview,macos-login-item-preview \
  --bundles app --config src-tauri/tauri.macos-screenshot.conf.json \
  --config src-tauri/tauri.macos-find-documents.conf.json
```

自动验证覆盖 2 项原始像素裁剪与文件保存测试、446 项相关前端测试、12 项 Mac ACL 和签名检查脚本测试，以及 114 项 G0 回归。默认 Mac 配置仍不启用截图预览权限。预览配置仅允许启动器发起截图，选区和输出命令限于当前本地截图遮罩。

## 0.22 宿主集成

截图预览可与 `macos-plugin-runtime-acceptance` 同时编译。组合构建在上述命令的 `--features` 后追加 `,macos-plugin-runtime-acceptance`。继续沿用插件验收所需的 Runtime 组装及签名流程。普通插件验收包可以单独启用其原有 feature 和配置。

截图预览沿用 0.22 的本地插件目录、结果动作、图标协议、消息与凭据权限。截图图片使用独立协议，配置只给本地主界面增加截图入口，只给截图遮罩增加选区和输出权。Mac 设置继续只读显示默认桌面目录。独立 G0 保持 0.22 基线的实现、入口及权限。

0.22 组合验证通过 2 项 Rust 裁剪与保存测试、579 项前端测试、14 项 ACL 和签名检查脚本测试，以及 80 项 G0 基线回归。已生成 `/Users/mobytang/Documents/UiPilot-Mac-Screenshot-0.22-Integration-20261201/UiPilot_tools.app`，通过 arm64、最低 macOS 15.7.4、资源和深度严格签名校验。主程序 SHA-256 为 `9b57658f7cedc6eb1aea2ee24a2f20769df594894bd0a3cb3dd4065b3c002026`。此包验证组合宿主的编译和打包，真实截图操作及需要生产签名的插件组件仍待相应验收。
