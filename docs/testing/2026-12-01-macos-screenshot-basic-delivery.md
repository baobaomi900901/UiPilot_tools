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

## 2026-12-05 截图入口退出修复

旧组合包在用户执行 `/screenshot` 后退出。13:55:13，RunningBoard 记录 PID 11637 的退出状态为 25856，即退出码 101。该次运行的安装包与上面的 0.22 组合包主程序哈希一致。截图入口在录屏预检之前通过错误的类型取 Tauri 状态。Mac 宿主注册的是 `Arc<ResultRegistries>`，旧入口却用裸 `ResultRegistries` 取值，导致主线程 panic。

新入口按注册类型取状态，缺失或查询过期时返回错误。遮罩开始绘图前仍要等所有显示器就绪。初始化失败、冻结帧解码失败、坐标不匹配和超时分别走截图清理及启动器恢复。截图开始后若系统移除遮罩，宿主回到启动器。复测首先执行 `/screenshot` 并核对冻结画面和拖框提示，再按现有验收步骤验证输出。

修复基于统一宿主提交 `c3695ab6`。使用相同组合 feature 生成 0.22.1 测试 App，路径为 `/Users/mobytang/Documents/UiPilot-Mac-Screenshot-Recovery-20261205/UiPilot_tools.app`。主程序 SHA-256 为 `84bee680f2911d4a46c9af41e4b3a848a5341b69af0f09ad1cc7a733e244a7d8`。深度严格签名、arm64、macOS 15.7.4、资源与原有书签 entitlement 检查通过。4 项截图 Rust 测试、启动器回归、14 项 ACL 与打包检查、前端构建均通过。原生屏幕捕获和图片输出仍待用户复测。

## 普通启动器的控件截图候选

内部组合包使用 `macos-screenshot-elements`，复用已审核的 `g0-candidate-2` Provider。准备好依赖后在已提交的候选分支执行下列命令，输出目录须为新路径。也可使用 `--reviewed-g0-app`，传入同时包含两个已审核 helper 的 G0 .app 绝对路径。构建器从旧 App 取出字节后仍逐项对照上游清单校验。

```sh
npm ci
python3 scripts/build-macos-screenshot-elements.py \
  --provider /absolute/path/to/reviewed-candidate-2-package \
  --hover-preview /absolute/path/to/reviewed-finder-hover-package \
  --output /absolute/path/to/new-internal-delivery
```

输出包含 `UiPilot_tools.app`、`delivery.json`、`delivery.sha256` 和离线验收页 `macos-screenshot-browser-button.html`。组合包为 arm64，使用本地 ad-hoc 签名，仅限内部验证。既有 `macos-screenshot-preview` 构建仍可单独使用，保持自由拖框、取消、复制及保存 PNG，不需要 Provider。

从普通启动器执行 `/screenshot`。在冻结画面上悬停，源应用、窗口几何、显示器和完整选区的可见性通过检查后显示绿色虚线。单击选中后保留同样的虚线。自由拖框从拖动到松手固定也使用绿色虚线。鼠标按下绑定当前绿框并退役在途悬停，释放位置来自原生鼠标事件。点击会取得新目录并独立复核窗口、控件矩形和遮挡，随后显示复制及保存按钮。每个探测请求只使用自己目录中的临时 AX 引用。捕获时目录不完整、竞争窗口歧义或窗口归属无法确认的场景仍可自由拖框。

访达存在符合合同的排除项时，宿主用独立 `hover-preview-1` 辅助程序返回几何。通过复核的范围显示虚线预览与「访达控件预览」提示。只有当前截图遮罩已绘制并回执的虚线才可参加原生点击。按下和释放均须在框内，之后复核当前帧、显示器、权限、原目录和整框可见性。通过后固定当时已绘制的冻结像素矩形，保留虚线。用户可再点复制或保存，拖动仍进入自由框选。冻结像素选区没有 AX 控件归属。两个不同启动实例或多个 AX 窗口同矩形、真实遮挡、窗口域变化、缺少有效控件几何均退回自由拖框。工具栏按钮、侧栏的「桌面」、内容区中的可见文件项是三处相互独立的验证点，取决于访达对同点返回的可见控件几何。通知中心全屏表面只有在冻结前后两份 alpha 证据均覆盖完整目标矩形且该矩形无覆盖时才允许访达预览。该规则只为经过实机验证的访达轮廓提供候选像素范围，严格控件校验继续使用完整 CG 窗口目录。

Esc 经 AppKit 本地事件处理。它只接收当前会话的可见遮罩事件，以及本应用仍活跃、正在冻结且无键窗口时的无窗口事件。合成事件测试覆盖多屏归属和提前取消，当前候选的首次 Esc 实机结果见下节。真实截图、嵌入 AX 权限和输出验收仍由用户操作。

## 2026-12-05 区域截图实机验收

用户在 `d72d87b9` 测试包中从普通启动器执行 `/screenshot`，确认自由拖框在拖动中和松手固定后均显示绿色虚线。自由拖框实机通过。

截图复制实机通过。用户点击「复制」后，遮罩自动关闭且未出现错误。按 ⌘V 后，粘贴的图片与冻结选区一致，画面中没有绿框或截图工具栏。

保存 PNG 实机通过。用户点击「保存 PNG」后，遮罩自动关闭且未出现错误。打开桌面新生成的 PNG 后，确认图片与冻结选区一致，画面中没有绿框或截图工具栏。

首次 Esc 退出实机通过。用户执行 `/screenshot` 并等待画面冻结，期间未点击鼠标，直接按一次 Esc 后遮罩立即关闭。

副屏实机通过。用户确认在副屏操作区域截图，效果均符合预期。此条记录的范围是副屏内的截图操作。

跨屏拖动边界实机通过。用户从主屏按下鼠标并拖到副屏，松手后绿色虚线选区仍保留在主屏，止于屏幕边缘。单次选区限制在起始显示器内。

## 2026-12-06 macOS 截图编辑工具

在普通启动器 `/screenshot` 的冻结选区中新增八个调整手柄、方向键移动、马赛克、可编辑的多行文字、实心矩形、撤销重做和独立贴图浮窗。选区调整与标注共用历史。复制、PNG 和贴图共用编辑结果，宿主独立校验编辑图与会话当前选区的像素尺寸。无标注时沿用原始冻结画面裁剪。通用设置可通过系统文件夹选择器变更保存位置或恢复桌面。Mac 仍限定在起始显示器内调整选区。

内测包为 `/Users/mobytang/Documents/UiPilot-Mac-Screenshot-Editor-f151ed5f-20261206/UiPilot_tools.app`，源码 `f151ed5fd6f36908f98f79e569cf2e4774d456c4`，构建时工作树干净。主程序 SHA-256 `754e89659037363d114a9ce3769be6dc5fb56304d7831cf82eaa44db9f2ad06d`，交付清单 SHA-256 `53425066655c80a479fffe1f0165a43a5d4c54860fc6d9361b45969d2de6e5dc`。arm64、最低 macOS 15.7.4、深度严格本地签名及 54 项 Bundle 库存校验通过。嵌入的 mac_acc Provider 和 Finder 预览 Helper 复用前版已核验的字节，G0 维持 `g0_pending`。

前端构建通过，选定前端回归 506 项通过、18 项既有跳过，macOS 截图 Rust 9 项、G0 Rust 64 项及 ACL 9 项通过。新工具真实交互待验收。首项在新版的选区中画一块实心矩形，观察标注是否随拖动绘制并保留。

### 2026-12-06 无标题栏贴图与圆形选区锚点

用户在前一版确认能生成贴图，并要求去掉截图上方的窗口标题栏。新版贴图以无标题栏原生浮窗显示，鼠标可直接拖动图片，右键关闭当前贴图，有焦点时也可按 Esc 关闭。八个锚点使用 8 像素绿边白底圆点，保留 16 像素操作区域。

内测 App 位于 `/Users/mobytang/Documents/UiPilot-Mac-Screenshot-Pin-8fe61d80-20261206/UiPilot_tools.app`，源码 `8fe61d80239f458b8870689b865b3f02cf72a8e3`，构建时工作树干净。主程序 SHA-256 `e14c36089d1480b0d77edb0357c422a07283edcbfcb438bb47e0b14f276b36bc`，交付清单 SHA-256 `1eabf2a8f68e2b178e1381cd9b08847d7dff6c81d3a08845a9441785bc1369fa`。前端 14 项、原生截图 9 项、ACL 9 项及八个锚点的样式与可访问名称检查通过。生产前端构建、arm64、深度严格签名与 54 项 Bundle 库存通过。浮窗和锚点的真实交互待用户复测。
