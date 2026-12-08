# Mac 插件本机验收构建

该构建用于当前开发机器上验证正常启动器的三种插件形态。通过 `macos-plugin-local-qa` 显式启用，使用临时签名和系统 XPC。默认构建继续使用现有准入规则。

本机包可以移入「应用程序」。每次启动时从当前 App 的相对布局验证宿主、服务和工作进程。修改嵌套服务、放宽服务授权或破坏资源密封会导致身份校验失败。App 包只承载代码与固定资源。本机构建使用独立身份 `com.uipilot.launcher.local-qa`，插件安装、用户设置、存储和日志位于其独立的应用数据目录，不读取或迁移普通版库存。

## 单独检查插件验收包

将 `LOCAL_APP` 设为本机 QA App 的当前路径，`PACKAGE` 设为待检 `.uipilot-plugin` 归档的绝对路径，然后运行：

```sh
"$LOCAL_APP/Contents/MacOS/UiPilot_tools" --plugin-local-qa-validate "$PACKAGE"
```

这条命令校验本机宿主身份，使用安装预览的同一份 Rust 归档读取器和权限规则核对清单、版本与资源。成功时以退出码 0 输出 `localQaPackageValid`、插件 ID、版本和快照摘要，拒绝时以退出码 4 输出原因。过程只读，不创建库存、不执行插件。可以分别传入剪贴板历史、番茄钟、OCR 和翻译的 Mac QA 包。正式发布包的兼容性仍使用插件 CLI 的 `validate --platform macos` 检查；插件的实际运行及凭据可用性通过后面的启动器场景验收。

### 从业务插件源码更新 Mac QA 归档

剪贴板历史、番茄钟、OCR 和翻译各自维护一份业务源码，位于 `examples/public-plugins/com.uipilot.<名称>/package/`。在仓库根目录执行下面的示例，把 `slug` 换成 `clipboard-history`、`pomodoro`、`ocr` 或 `translate`。现有 CLI 按发布版本的规则验证并打包 Windows 源码。以下命令在临时副本中向清单追加 `macos`，用系统 `zip` 替换归档里的这一个文件，再用本机 QA 宿主验证完整归档。

```sh
set -e
slug=ocr
id="com.uipilot.$slug"
work=$(mktemp -d)
work=$(cd "$work" && pwd -P)
cp -R "examples/public-plugins/$id/package" "$work/package"
version=$(node -p 'require(process.argv[1]).version' "$work/package/plugin.json")
name="$id-$version-mac-qa.uipilot-plugin"
if [ "$slug" = pomodoro ]; then name="pomodoro-$version-local-qa.uipilot-plugin"; fi
npm run build --workspace @uipilot/plugin-cli
node packages/plugin-cli/dist/cli.mjs pack "$work/package" --platform windows --output "$work/$name"
node - "$work/package/plugin.json" <<'JS'
const fs = require('node:fs')
const path = process.argv[2]
const manifest = JSON.parse(fs.readFileSync(path, 'utf8'))
if (JSON.stringify(manifest.supportedPlatforms) !== '["windows"]') throw Error('Review supportedPlatforms')
manifest.supportedPlatforms.push('macos')
fs.writeFileSync(path, JSON.stringify(manifest, null, 2) + '\n')
JS
(cd "$work/package" && zip -q -X "$work/$name" plugin.json)
"$LOCAL_APP/Contents/MacOS/UiPilot_tools" --plugin-local-qa-validate "$work/$name"
cp "$work/$name" "src-tauri/tests/fixtures/launcher-local-qa/$name"
npm test --workspace @uipilot/plugin-cli -- macos-business-archives
```

版本号变化时，将对应夹具和宿主 `include_bytes!` 引用切换到新文件名，并同步 `.gitignore` 中该归档的精确例外，再运行最后一条测试。测试核对四个清单的全部字段、版本、插件 ID、完整目录和文件列表，以及每个业务资源的原始字节。

## 代码身份与运行范围

- 宿主和嵌入式 XPC 服务分别验证静态签名、当前运行代码、角色标识和 CodeDirectory 哈希。宿主资源密封覆盖嵌套代码，运行中宿主的哈希须与深度验证后的磁盘代码一致。
- XPC 每次宿主请求使用一份仅在该请求内存活的校验收据，保存已验证的服务签名要求、工作进程代码哈希、固定路径和精确继承权限；工作进程仍在挂起时验证实际父进程、运行代码和路径。收据不跨请求复用。XPC 每条连接只配置一次系统代码签名要求，限制对端为本次已验证角色的精确代码哈希。
- 服务只声明 App Sandbox 权限。插件数据调用继续由宿主逐请求授权。
- 本机 XPC 服务是可信调度器，每条请求通过私有 socket 交给全新的 `PluginEngine`。工作进程仅有 App Sandbox 和继承授权。宿主在进程仍挂起时核对其父进程、精确代码哈希及权限，并安装内核退出观察后才允许继续。调度器与宿主分别确认工作进程正常退出，随后发布结果。调度器保持运行以避免 launchd 对短命服务的重启节流。
- CEF 子进程需要单独通过代码身份、媒体隔离、文档身份和呈现会话验证。XPC 连接成功不会使 Panel 或 Window 自动可用。
- 本机 APFS 卷内，每次重新读取 App 的全部普通文件并计算 SHA-256，同时核对物理路径、文件身份、权限、纳秒时间戳和符号链接。与先前成功验签的快照完全一致时，才复用静态签名结果；冷启动、任意变化或遍历失败均不能命中，其他文件系统继续完整验签。深度验签前后的完整快照必须一致。运行角色和工作进程仍逐次检查，请求收据仍不跨请求复用。
- 大于等于 16 MiB 的文件在同一个已校验文件描述符上用四个固定区段并行读取，按区段序号、偏移、长度和 SHA-256 摘要折叠。每个字节仍被读取；同时最多四个 256 KiB 缓冲区。该摘要仅供进程内静态签名快照比较，短读或文件身份变化均拒绝。
- Apple 团队签名构建的要求独立保留。本机验收结果单独记录。

本机验收包在退出后才更换组件。安装版的 Panel 和 Window 在 CEF 主进程禁用仅供 Chromium 运行中更新使用的 `MacAppCodeSignClone`，避免临时克隆的硬链接改变封装内渲染器可执行文件的链接数和变更时间。内容摘要、签名和运行身份检查采用原有规则。对照检查分别观察原版和优化版在 Panel、Window 启动时的元数据，再比较正常启动器各阶段耗时。[Chromium 克隆实现](https://chromium.googlesource.com/chromium/src/+/lkgr/chrome/browser/mac/code_sign_clone_manager.mm)

## 构建与无界面检查

使用仓库既有 arm64 工具链及缓存依赖，从仓库根目录运行。

```sh
npm run tauri -- build --target aarch64-apple-darwin --bundles app \
  --features macos-plugin-local-qa \
  --config src-tauri/tauri.macos-internal.conf.json -- --locked
python3 scripts/stage-macos-plugin-local-qa.py "$SOURCE_APP" "$LOCAL_APP"
"$LOCAL_APP/Contents/MacOS/UiPilot_tools" --plugin-runtime-local-qa-preflight
"$LOCAL_APP/Contents/MacOS/UiPilot_tools" --plugin-runtime-local-qa-smoke
```

目标路径必须尚不存在。组包完成后运行签名身份检查。实际运行插件时，请先将 App 安装到「应用程序」。直接在 Documents 下运行时，沙箱可能在 installReadiness 阶段拒绝服务，即使只读包校验已通过。

运行 `python3 scripts/test-macos-relocated-plugin-app.py "$LOCAL_APP" [兼容插件包 ...]` 可验收移动后的交付物。脚本在 /Applications 的临时子目录放置同一签名的副本，检查插件包、真实 XPC 命令及 Panel/Window，结束后清理副本。Smoke 使用临时插件库存、受控文件和本地监听端口，验证真实 XPC 往返及系统拒绝。正常启动器通过身份检查后使用同一 XPC 传输。

包含 CEF 组件时，组包增加 `--cef-archive <固定版本官方归档> --cmake <cmake 可执行文件>`。同包呈现器检查使用以下命令，依次验证真实 Panel 与 Window 子进程的身份、媒体隔离、空白页握手和回收，不执行插件命令。

```sh
"$LOCAL_APP/Contents/MacOS/UiPilot_tools" --plugin-runtime-local-qa-renderer-smoke
```

## 本轮正常启动器范围

- `mainResult` 沿用宿主结果列表及受控结果动作。
- 基础 `panel` 使用正常结果项进入、宿主顶部输入和底栏，提供文档更新、私有存储、声明的 Host Keys、焦点返回、隐藏及状态桥。
- 基础 `window` 经正常提交和一次性窗口移交，提供更新、文档 ACK、私有存储、同插件同代窗口复用、固定／关闭、内容输入和通知。
- 本机 CEF 呈现器暂只接收基础 Panel／Window 清单。Panel Runtime actions、Window Runtime actions／文本文件选择、图片、共享和业务服务等扩展仍保留原有独立测试路径，不因基础形态就绪而宣称已接入。

初始验证包使用冻结 Windows Demo 的 Runtime 和页面。Return 包原样不变；Panel 1.0.5 和 Window 1.0.4 只增加 `supportedPlatforms` 中的 `macos`，其余字节与冻结基线相同。后续 Panel 1.0.6 显式修订包内 UI，增加虚拟滚动条；该修订的 Windows 与 Mac QA 归档使用相同页面资产，仅平台声明不同。旧冻结归档仍保留。实际归档与哈希随验收包记录。Windows 原版仅声明 Windows 的包继续拒绝在 Mac 安装。

基础 Panel 在首次合法更新 ACK 后异步补充一个经过完整身份及媒体校验的空白备用呈现器。挂载失败或 ACK 前关闭同样触发补位。备用槽只保存从未加载插件的进程，领取后不能放回；不会复用已挂载的插件页面或其授权。构建中状态独立保留，重复补位合并；快速重开可等待同一个构建最多 8 秒，超时不再启动竞争构建。备用管理的单阶段耗时不代表完整启动器从回车到正确主题内容出现的时延，该时延仍须实机复验。

独立 Window 也有自己的单个空白备用呈现器。窗口交接成功或预约释放后后台补位，后续同代窗口复用仍为新文档领取新的呈现器。Panel 与 Window 分别校验角色，备用进程同样不会回收旧文档。`windowLaunchCase` 记录首次打开、保留窗口复用、原生关闭重开、停顿三秒后复用的提交至窗口可见及非空帧耗时。连续提交可能等候正在准备的备用进程。`windowTiming` 和 `windowXpc` 分开记录渲染器领取、命令执行和原生往返，均只在本机 launcher smoke 输出。

CEF Panel 的合法 ready 回执可携带宿主当前的浅色或深色枚举，让页面在首个 Runtime 结果到达前取得公开主题变量。旧布尔回执保持兼容；初始主题不构造业务更新、不调用 onUpdate、不提前 ACK，也不能覆盖已经接收的真实更新主题。分段诊断使用专用 launcher smoke 的单调时钟；页面布局可读与动态命令结果返回应分别计量。

CEF 文档焦点跟随所属 AppKit 窗口和第一响应者：宿主输入框拥有焦点时 `document.hasFocus()` 为假，点击内容后为真，返回宿主输入或切换应用后为假。窗口重新激活仅在内容仍是第一响应者时恢复内容焦点。焦点消息排队失败会退役当前文档，避免键盘所有者和页面状态永久不同步。

Panel 内容中的未消费 ⌘F 通过宿主注入的页面桥返回当前会话的参数输入框，不要求插件另写监听器。先让插件处理本地搜索；组合输入、长按、额外修饰键、模态或动作菜单、已消费事件及已退役文档不会触发回退。CEF 组合键必须携带字符数据，不能只传虚拟键码。专用解锁 launcher smoke 用 `panelCommandFFocusedSuffix` 确认真实焦点回执及主窗口实际参数输入框，离屏桥调用本身不替代此项。

Mac 明确返回参数输入框的焦点请求还会将选区折叠到文本末尾；普通鼠标聚焦保留编辑位置。参数输入框先按声明路由上下键，其余方向导航按字素移动光标并抑制本次导航的原生功能字符回退。内容区使用真实 Mac 方向键码和标准按键事件，输入法组词期间保留输入法处理。专用 focused smoke 以 `QaCaret` 的末尾光标及 `panelSuffixArrows` 验证真实 WK 响应者 Left/Right 后文本不变。

普通启动器和文件查询框、MainResult 参数框也使用 Mac 方向导航防护；上下键仍选择结果，图片模式仍阻止结果键，左右键移动文本光标。`mainQueryArrows` 在实际主搜索框输入 `demo` 后发送四个局部物理方向键，检查文本未变、左右光标移动和上下选中结果往返，避免仅验证 Panel 参数框而漏掉主搜索入口。

基础 Panel 的 ⌘K 操作菜单支持宿主参数框与插件正文两个入口。宿主参数框的“搜索”动作沿用当前 epoch、参数快照及一次性票据，返回宿主焦点后才提交；取消菜单恢复打开前的选区，显式 ⌘F 仍将光标放到末尾。Window 不接受该私有提交桥。原生 Return 携带 Mac 键码、字符及重复状态，使共享菜单可以执行当前选项并忽略长按重复。`panelMenuSubmit` 从真实 WK 参数框派发局部 ⌘K，等待当前菜单就绪后向实际 Panel 响应者派发 Return，并确认新 Runtime 更新 ACK；离屏 CEF 的双主题 Demo 检查另覆盖正文菜单、取消及重复回车。

Panel 正文获得焦点时，Esc 由操作菜单优先处理。菜单关闭后，插件仍可用 `preventDefault()` 消费 Esc；模态、组合输入和长按也不会触发宿主隐藏。当前文档未处理的 Esc 走 `requestHide()`，隐藏启动器并结束本次 Panel 会话。`panelEscapeHideAndReopen` 从 AppKit 的 Panel 响应者派发 Esc，检查窗口隐藏及当前会话失效，再唤出空白主搜索。

从固定路径使用 `--plugin-local-qa-window-timing` 启动本机验收 App 可记录人工操作的 Window 时间。该模式保留日常验收库存和正常窗口行为。用 `open -n -a` 的 `--stderr` 保存记录。计时以宿主收到提交为起点，通过宿主分配的序号关联呈现器就绪、XPC、窗口首次可见、首个内容帧、通知预约与写入消息中心。字段使用单调时钟和毫秒计数，不记录插件参数或消息文本。系统横幅由系统控制，消息入库时间不能替代横幅出现的人工观察。

人工计时也可在本机 QA 数据目录用私有文件 `window-timing.enabled` 持久启用。文件权限为 `0600`，内容仅为 `enabled` 和末尾换行。正常无参数启动后，宿主检查文件和本机 QA 身份，并把同样的事件追加到 `window-timing.jsonl`。每次启动写一条 `sessionStart`，按文件中的顺序切分会话。移除标记后，下次正常启动停止记录。专用 smoke 和显式计时参数仍可按上述方式输出到标准错误。

正常窗口的外观、鼠标、输入法、真实焦点、失焦隐藏和系统通知最终需要用户实际操作验收。无界面握手、受控页面回放或测试注入不替代这些结果。

## 必须等待 Apple 身份的部分

| 项目 | 依赖 |
| --- | --- |
| 正式团队身份下的 XPC 双向校验 | 有效的 Apple 代码签名证书 |
| 数据保护钥匙串密钥的保存、重启保留和清除 | 对应证书、有效 macOS 描述文件及钥匙串授权 |
| Developer ID 分发与公证 | 有效 Developer ID 签名身份及公证凭据 |

基本命令处理、结果动作、页面桥接、呈现和输入的开发与本机验收，可随该构建逐项完成。实际通过范围以交接记录和正常启动器的人工结果为准。


## 同包正常入口检查

```sh
open -n -W -a "$LOCAL_APP" \
  --stdout "$QA_OUTPUT/launcher.stdout.log" \
  --stderr "$QA_OUTPUT/launcher.stderr.log" \
  --args --plugin-local-qa-launcher-smoke
```

此精确参数首先完成宿主和呈现器预检，随后创建随机的临时应用数据目录和非持久 WebView，安装编译时固定的三份 Demo，驱动正常前端与既有 IPC。结束后清除测试目录。它不注册全局快捷键，不向系统推送测试通知，也不修改普通版或日常本机验收库存。检查应同时核对结果 JSON，不能只看 `open` 命令退出码。

解锁会话要求窗口真实可见并获得焦点。系统确认锁屏时，仅此专用进程保留自己的测试展示会话以检查前端、IPC、SDK ACK 和原生图层内容；解锁后立即恢复正常焦点要求。锁屏成功回执必须包含 `scope: "lockedSessionIpc"` 与 `focusTested: false`，不得据此记录鼠标、键盘、真实可见画面和失焦行为已经通过。正常无参数打开 App 保持原来的失焦隐藏与请求退役规则。


静态签名复用的原生回归使用 `python3 -B scripts/test-macos-local-pair-cache.py`。它在临时签名小包中验证热复用、不同身份参数、未刷盘内存映射改写、符号链接和权限模式变化；不使用用户插件库存或剪贴板。`--plugin-runtime-local-qa-smoke` 的 `localQaCommand ... elapsedMs=...` 只记录固定测试命令的耗时，不能代替用户界面及实际系统复制的时延测量。

## 业务插件的独立验收库存

以同一可执行文件运行 `--plugin-local-qa-launcher-smoke`，每次只选择一个场景。驱动从固定归档安装插件，再从启动器打开。日志末行记录此次运行的范围和实际焦点状态。

| 环境变量 | 自动检查 | 实机补验 |
| --- | --- | --- |
| `UIPILOT_CLIPBOARD_HISTORY_SMOKE=1` | 在解锁会话打开原版历史面板，使用该进程创建的专属剪贴板，方向键进入正文后按 Return 并核对复制结果 | 对日常系统剪贴板复核文字、图片、文件及撤权后的表现 |
| `UIPILOT_CLIPBOARD_HISTORY_SMOKE=read` | 锁屏下从专属剪贴板采集文本，核对原版页面的实际列表回复和内容首帧 | 解锁后使用上一行复核焦点、Enter 和系统复制 |
| `UIPILOT_POMODORO_SMOKE=1` | 原版窗口开始、暂停、重置，再运行完整十分钟。详细回执及会话条件见[番茄钟说明](../../examples/public-plugins/com.uipilot.pomodoro/README.md) | 扬声器实际听感、回到启动器后的停铃时机 |
| `UIPILOT_SHARE_SMOKE=1` | 独立测试插件从面板发起分享，经正常启动器选择、取消、重试，目标面板核对收到的文本 | 解锁后用 ⌘K 和物理按键完成选择 |
| `UIPILOT_PROVIDER_SMOKE=1` | 真实 OCR 面板接收固定图片并显示无凭据时的只读错误，原版翻译面板收到离线来源的文本、完成预填并显示有道拒绝 | 配置真实服务后验收识别、从成功结果分享和翻译 |
| `UIPILOT_STORAGE_SMOKE=1` | 原版 Notes 保存并重开长正文，面板读写接近 5 MiB 的值、拒绝超额写入并恢复，独立窗口核对当前请求的存储读写 | 此场景只使用临时库存 |
| `UIPILOT_WORKBENCH_SMOKE=1` | 原版 JSON 工作台在独立窗口格式化、保存及读取草稿，验证文件权限撤销，以及系统选择器的取消路径 | 用「导入文件」实际选取一份普通 UTF-8 文本（最多 8 KiB）并核对内容 |

### 跨应用划词翻译

在固定路径打开本机 QA App，安装翻译 QA 归档，启用插件和「读取选中文字」，并在 macOS 的「隐私与安全性 → 辅助功能」允许这个 App。在 UiPilot「设置 → 通用」录制划词快捷键，确认显示「划词快捷键已启用」。在文本编辑器选中一段自写的非敏感文字，保持编辑器在前台并按该快捷键。预期进入原版翻译面板，源文本与选区一致。无服务凭据时仍可验收取词和预填。关闭「读取选中文字」后应暂停。锁屏回执不能证明系统全局按键或跨应用选区读取已通过。

### 在同一候选上重复运行桌面回归

在已解锁的专用 Mac 桌面运行 `python3 scripts/verify-macos-launcher-qa.py "$LOCAL_APP" "$QA_OUTPUT/new-logs"`。最后一个参数为尚未创建的日志目录。脚本依次检查预检、XPC 和七个启动器场景；每个场景核对独有的检查点、进程退出状态和真实焦点回执。番茄钟在这里使用三秒计时，完整十分钟到期另行验收。

手动触发 Desktop port verification 工作流时可选 `macos_launcher_qa`。在相应 Mac runner 上准备固定校验值的 arm64 CEF 压缩包与 CMake，通过仓库变量 `UIPILOT_CEF_ARCHIVE` 和 `UIPILOT_CMAKE_BIN` 指定两者在 runner 上的绝对路径。工作流临时构建固定路径的 QA App，上传逐场景日志。普通内测 DMG 由同一工作流先行独立构建。
