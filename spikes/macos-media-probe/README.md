# WKWebView 媒体暂停独立探针

仅供 UiPilot 约 70% 统一人工节点使用。**本轮只构建，不运行。** 此 app 不运行插件，不是 GuardProof，UiPilot 生产插件保持关闭。

## 构建

需要 macOS、Xcode Command Line Tools 和本机 SDK；目标仅 arm64，最低系统 15.7.4。

```sh
./spikes/macos-media-probe/build.sh
```

默认输出到新的 `/private/tmp/uipilot-media-probe.XXXXXX`，也可传入一个尚不存在的绝对目录。禁止覆写既有输出。构建执行纯 C 测试、Objective-C 编译/link、ad-hoc 签名和校验，生成 `.app`、zip、SHA-256、Mach-O/版本信息与源码哈希；**不启动 app**。`source-base-commit.txt` 为构建时仓库 HEAD，源码哈希另记录尚未提交的变更；最终归档须记录实际提交。

## 人工清单（以后统一执行）

先确认允许听到短促测试音；不要为此修改系统音量或系统权限。解压并自行打开 app，默认只显示说明、无 WKWebView/媒体播放。系统 Light/Dark、窗口缩放、键盘焦点和日志选择均需人工复核。

1. 保持“额外测试语音”关闭。点击 **播放短音基线**（⌘1）。低音量 HTML data WAV 和 WebAudio oscillator 尝试播放；JS 约 1.7 秒清理，原生自加载准入起 2 秒截止并请求暂停、移除 handler 和销毁视图。只有相应通道的时间推进才说明该通道基线有效；任一基线失败不能把后续不播放当作隔离通过。
2. 点击 **先暂停再加载**（⌘2）。确认暂停 completion 前没有 `fixtureStarted`，之后记录原生四态和脚本观测。不观察到推进只代表本次观测；若听到声音或时间推进，记录异常。完成回调不是静音证明。
3. 点击 **暂停 → reload → 新导航**（⌘3）。自动运行三个 2 秒阶段，始终同一 WKWebView，不调用恢复。第二阶段调用真实 `reloadFromOrigin`，第三阶段使用新固定 URL。各阶段必须有对应 generation 的报告；若缓存导致旧报告被拒绝，则记录缺报告/不确定，不能算成功。
4. 点击 **迟到回调 / 替换实例**（⌘4）。先收到旧 completion，但延迟消费；退役并替换旧实例，500ms 后处理旧回调。应记录旧回调拒绝，不能加载旧页面或撤销新实例。
5. 在准备/加载期间用 **取消**（⌘.）、新案例或关窗打断。记录没有旧页面污染新案例；停止先退役 token 再原生清理。停止动作不等待 JS 成功。
6. 只有明确愿意听到固定词“测试”时才勾选语音，分别重复基线与暂停案例。SpeechSynthesis 是独立未证实路径；记录 start/end/error 和是否听见，不以 HTML/WebAudio 结果推断语音隔离。未勾选、缺 start 或基线失败均未验证。
7. 用鼠标选择日志，手动 ⌘C 复制；app 不自动访问剪贴板、不自动保存日志。记录系统版本、源码哈希、逐通道基线和所有不确定项。

## 安全与解释边界

只使用非持久 WKWebsiteDataStore、内存 WAV、合成 oscillator 和固定语音。页面 CSP 拒绝网络、frame、表单；原生导航只准入本次固定 scheme URL 的主 frame 一次，外部 URL、popup 和 download 全拒绝。不会读取用户页面、设备名、文件索引、音频输入或 Keychain，不申请麦克风权限。

页面消息需要原生 WKWebView 实例、generation、mainFrame 和 nonce 同时匹配，且仅记录固定字段。未知消息/系统错误正文不输出。原生请求只在固定阶段读取活动状态，不做轮询修复，不覆盖 WebAudio API，不调用 private SPI。原生定时器以主线程调度为准，不承诺操作系统卡顿期间精确实时截止；语音取消和 WebView 销毁是额外清理，不能当作已证明该路径被原生暂停覆盖。

None/Paused 是活动状态，不是隔离开关。没有公开的意外恢复通知；空白页读回也不能证明静音。普通 reload 不等于 WebContent 进程更换；后者本探针未强制触发，始终未验证。探针不会输出“全部通过”或“已安全开放插件”。

纯 C 测试覆盖真实共用准入核心：准备前禁止加载、重复 completion、重复 load、取消/超时等价退役、实例替换、同实例新代际、mainFrame/nonce、计数耗尽。它不验证 AppKit/WebKit 行为；编译签名检查也不是实机播放结论。

## 2026-11-25 宿主 Panel 和 Window 的生产准入复核

macOS SDK 15.2 的公开接口中，本次没有找到能在第一条插件脚本之前绑定到确切 WKWebView、覆盖其全部发声出口、并在内容或进程替换期间持续强制隔离的机制。2026-11-08 的目标设备记录已给出一个反例：网页媒体元素被暂停，WebAudio 时钟仍推进约 1.698 秒，用户听到声音，同时原生报告 Suspended。原始结论见[探针规格及实机记录](../../docs/superpowers/specs/2026-11-07-macos-media-probe-design.md)。

| 接口 | 检查结果 |
| --- | --- |
| WKWebView 媒体控制 | SDK 从 macOS 12 提供当前的暂停和状态查询方法。状态描述播放活动；麦克风和摄像头的 muted 描述采集。播放手势设置仍允许用户操作后的播放。[Apple 播放控制](https://developer.apple.com/documentation/webkit/wkwebview/setallmediaplaybacksuspended(_:completionhandler:)) |
| Core Audio 设备的进程静音 | Swift AudioHardwareDevice 从 macOS 15 提供。底层 AudioHardware.h 将 kAudioDevicePropertyProcessMute 限定为当前进程在物理设备上的输出，排除聚合设备。由宿主调用无法证明 WebKit 辅助进程或后续切换设备已受控。[Apple 设备接口](https://developer.apple.com/documentation/coreaudio/audiohardwaredevice) |
| Core Audio 进程 tap | AudioHardwareCreateProcessTap 从 macOS 14.2 提供。CATapDescription.processes 使用 Core Audio 进程对象 ID。公开 WKProcessPool 和 WKWebViewConfiguration 接口未提供视图全部音频输出进程的独占集合。进程终止通知发生在终止后，无法据此在新进程执行脚本之前绑定其音频。给每个视图分配一个宿主辅助进程也未提供这项映射。[Apple 进程 tap](https://developer.apple.com/documentation/coreaudio/catapdescription) · [Apple WebView 配置](https://developer.apple.com/documentation/webkit/wkwebviewconfiguration) |

以下命令只读 SDK 并运行纯 C 生命周期测试，无需启动探针或音频设备。在仓库根目录执行。

```sh
sdk=$(xcrun --sdk macosx --show-sdk-path)
xcrun --sdk macosx --show-sdk-version
headers="$sdk/System/Library/Frameworks"
rg -n 'setAllMediaPlaybackSuspended|requestMediaPlaybackState|CaptureState' "$headers/WebKit.framework/Headers/WKWebView.h"
rg -n 'webViewWebContentProcessDidTerminate' "$headers/WebKit.framework/Headers/WKNavigationDelegate.h"
rg -n -A4 'kAudioDevicePropertyProcessMute|AudioHardwareCreateProcessTap\(' "$headers/CoreAudio.framework/Headers/"{AudioHardware,AudioHardwareTapping}.h
rg -n 'processes|muteBehavior' "$headers/CoreAudio.framework/Headers/CATapDescription.h"
out=$(mktemp -d)
xcrun clang -Wall -Wextra -Werror spikes/macos-media-probe/lifecycle{,_test}.c -o "$out/lifecycle" && "$out/lifecycle"
```

本次重跑纯 C 测试通过准入、退役及实例身份、计数耗尽三组检查。Panel 和 Window 的 open 继续核对原生视图、实例与文档 guard。若要保留现有 HTML 插件兼容性，重新评估的前提是取得可审查的原生前置隔离与替换保证，再分别验 WebAudio、媒体元素、语音、子帧、重新导航及真实进程替换，包含旧回调晚到和并行视图互不影响。另一项产品决定是批准由宿主渲染声明式控件、插件逻辑置于无网页媒体能力的独立运行时；这需要新的 UI 契约及原包兼容性评估。

## arm64 Chrome 无界面对照

在安装 Google Chrome 的 arm64 Mac 上，从仓库根目录运行：

```sh
node spikes/macos-media-probe/chromium-headless.mjs
```

脚本先用 codesign 深度校验 Apple 签名链、Google Team ID 和 bundle ID，并检查 arm64 架构。Chrome 158.0.8127.37 的原安装带有 FinderInfo；本机额外加 `codesign --strict` 会因这项元数据失败，实验没有改动安装。每轮启动独立的临时 HOME、profile 和浏览器进程组，通过继承的 DevTools pipe 通信。两轮都使用 `--disable-audio-output`，禁用音频输入及后台联网，只播放合成零样本 WAV 和零增益振荡器。每个页面只检查语音 API 是否存在。浏览器诊断取自该临时 Chrome 自身的 media-internals，不输出设备或路径。

macOS 15.7.4、Chrome 158.0.8127.37 的两组结果：

| 配置 | 初始及替换页面的 HTMLMedia / WebAudio 时钟 | SpeechSynthesis 与 utterance 两个接口 | 本次进程替换 |
| --- | --- | --- | --- |
| 假音频输出 | 均前进 | 均可见 | 已观察 |
| 假音频输出并禁用 ScriptedSpeechSynthesis | 均前进 | 均不可见 | 已观察 |

两轮均对当前实验的确切目标调用 `Page.crash` 并收到其 targetId 对应的崩溃事件，再新开受控目标复测。SystemInfo 同时观察到本浏览器的一项 renderer PID 退出和新 renderer PID 出现。CDP 没有将某个 PID 权威绑定到所测页面。实验从 Chrome 自己报告的命令行确认假输出开关；此版本 media-internals 未提供本探针可识别的假流分配回执，`observedFakeAllocation` 为 false。时钟和播放状态也不能独立证明物理设备的输出状态。此结果供 CEF 选型参考，实际 CEF 构建、进程级开关在嵌入宿主中的约束、所有文档与音频出口仍需验证。现有 WKWebView 的 Panel/Window 媒体门禁继续生效。

## 真实 CEF 嵌入宿主的首次导航与静音

在 arm64 Mac 的私有测试账户运行独立探针。需要 Apple Command Line Tools、CMake 和 CEF 官方 macosarm64 minimal 压缩包。这里固定使用 CEF 158.0.3+g8c29be2、Chromium 158.0.8127.18；官方索引的大小为 140226159 字节、SHA‑1 为 `25c8a98f652214b852f06ec943b504415d115e74`。脚本在解包前校验该归档的 SHA‑256。可从 [CEF 官方构建索引](https://cef-builds.spotifycdn.com/index.html) 选择该版本。

```sh
python3 spikes/macos-media-probe/cef/run.py /path/to/cef_binary_158.0.3+g8c29be2+chromium-158.0.8127.18_macosarm64_minimal.tar.bz2 /path/to/cmake
```

脚本在新的私有临时目录中编译官方 C++ wrapper、离屏宿主和五种 Helper。每种 Helper 都在加载 framework 前执行 CEF 的 macOS 沙箱初始化。签名和深度严格校验只作用于测试副本。三个进程各自使用新建的临时 HOME 和缓存；无可见窗口、调试端口或远程页面。宿主核对启动级假音频输出、禁用网页语音、无 `no-sandbox` 和无单进程开关。夹具使用零样本 PCM 和零增益振荡器。

**macOS 15.7.4 实测，在默认 SOUND 设置下，首次静音读回成功，随后网页导航会清除该状态。** 前两个进程验证了这一行为：

- 严格分支在 `OnAfterCreated` 设置并读回静音。初始 `about:blank` 到达 `OnLoadEnd` 时读回 false，记录 `blankLostBrowserMute`，关闭 browser 并以专用状态 7 返回。此分支没有装载媒体夹具。外层脚本将这个真实拒绝作为有效的实验结果。
- 诊断分支在空白文档重设并读回静音后，才允许导航至固定 data URL。目标文档的 `OnLoadEnd` 再次读回 false。该文档只定义实验函数；宿主再次确认静音后才显式启动它。`mediaActiveMuted` 表示两个媒体对象已开始播放且宿主当时读回静音，随后约 1.2 秒内 HTMLMedia 和 WebAudio 的时钟均前进，两个语音接口均缺失。
- 宿主只对这个 browser 调用 `Page.crash`。CEF 报告 `TS_PROCESS_CRASHED`，回调中静音读回 true；同一 browser 重新加载空白文档后静音再次丢失。第二次目标导航、重设和播放完整复现第一次结果。

目标页面的脚本可以早于宿主的 `OnLoadEnd` 执行。诊断中可行的重设依赖于受控惰性文档，也有进程级假输出保护，不能当作任意插件脚本的首次执行屏障。此实验没有证明硬件输出隔离、嵌入 CEF 对所有媒体出口的控制或生产发布条件；UiPilot 的 WebKit 媒体门禁保持原状。

### 独立 request context 的 SOUND 默认策略

同一命令还会启动第三个全新的测试进程。它在该进程的临时缓存根目录下为单个 browser 创建带专用磁盘缓存的 `CefRequestContext`。在 UI 线程的 `OnRequestContextInitialized` 中，宿主确认该 context 未与全局对象共享存储，用两个空 URL 将默认 SOUND 设置为 BLOCK，并读回确认。创建 browser 前后还分别复核了全局默认设置未改变，以及 browser 实际持有的 context 身份。

在同一 arm64 CEF 158.0.3 上，这项实验改变了导航结果。宿主仍只在 `OnAfterCreated` 调用一次 `SetAudioMuted(true)`。初始空白文档、固定目标文档、renderer 崩溃回调以及替换 renderer 的空白和目标文档，在每个检查点读回的静音状态均为 true。两次媒体时钟都前进，语音接口均不可见。此分支禁止诊断分支的事后重设，读回 false 即停止。完整回执顺序由运行脚本核对。

这与 Chromium 在主页面变更时根据请求上下文 SOUND 设置重新决定 tab 静音一致。[Chromium 158.0.8127.18 源码](https://chromium.googlesource.com/chromium/src/+/refs/tags/158.0.8127.18/chrome/browser/content_settings/sound_content_setting_observer.cc)

实验覆盖了该版本、临时独立 context、受控 data URL 和一次 renderer 替换。两种音频仍强制使用进程级假输出。所有原生读回都是离散采样，尚不能证明任意插件首条脚本、所有导航/媒体通道或物理输出的生产隔离。

### Windows 发布样例的 CEF 资源加载

同一构建脚本可单独运行内容测试。此模式需要仓库包含冻结提交 `bccecb134ed06e9692a8322be9d8a9b39e03c4a3`、可用的 Mac Rust 工具链和离线 Cargo 依赖。

```sh
python3 spikes/macos-media-probe/cef/run.py --assets /path/to/cef_binary_158.0.3+g8c29be2+chromium-158.0.8127.18_macosarm64_minimal.tar.bz2 /path/to/cmake
```

Rust 测试 `export_cef_reference_surfaces` 从固定 Git 对象取得 demo-templates 与 demo-win 完整包，经过 Mac 包快照校验，显式采用这两个包声明的 Windows 平台。它调用真实 `PanelContent::from_installed` 和 `WindowContent::from_installed`，逐字节核对可见资源并导出 MIME 和内容。CEF 装配程序把这份只读表编进私有临时宿主。运行期不会按页面传入的 URL 访问磁盘。插件 manifest、Runtime 和其他未列入表的文件不能作为页面资源领取。

主进程和 Helper 都注册 standard、secure、CORS-enabled 自定义 scheme。每个离屏 browser 只使用自己随机生成的主机名、固定入口和持有者标识。主文档只能凭一次性导航许可从空白页进入；同一文档的子资源必须使用 GET，且 CEF 提供的发起 origin 必须匹配。对上下文间共享存储和弹窗均拒绝。会话退役后，排队响应在打开、取头和读取字节时继续核对有效性。测试从 Mac Panel 和原生 Window 响应实现核对 CSP，并在每项成功的 CEF 响应上检查 HTTP 200、MIME、CSP、`no-store` 和 `nosniff`。

在 macOS 15.7.4、CEF 158.0.3 上，实际响应如表。名称均相对包根目录。

| 样例 | 路径 | MIME | 字节 |
|---|---|---|---:|
| demo-templates | dist/panel.html | text/html | 4620 |
| demo-templates | dist/panel.css | text/css | 4835 |
| demo-templates | dist/panel.js | text/javascript | 17309 |
| demo-templates | dist/ui/ui.js | text/javascript | 5357 |
| demo-templates | dist/ui/form.js | text/javascript | 3320 |
| demo-templates | dist/ui/action-panel.js | text/javascript | 3942 |
| demo-templates | dist/ui/ui.css | text/css | 4339 |
| demo-win | dist/window.html | text/html | 687 |
| demo-win | dist/window.css | text/css | 914 |
| demo-win | dist/window.js | text/javascript | 576 |

两张页面的真实 DOM 和已解析的 stylesheet 均通过检查。模板页的原始 ES 模块经相对导入创建了四个带原始动作 ID 的按钮。没有注入插件 SDK；模板页和窗口页分别在原始脚本首次调用 `onHostKey` 和 `onUpdate` 时报告接口缺失。SDK 注册、更新、私有 IPC 和正常业务操作均待另验。

每个页面都验证了浏览器请求不存在的同源样式，以及退役后再次请求已知文件时，宿主实际收到并拒绝请求。其他 origin 的样式和同源 fetch 均被浏览器 CSP 拦截。错误 browser 标识、非主 frame、非 GET、带查询串的入口和私有 Runtime 的拒绝另在宿主资源查找函数上核对。探针打印固定的公开资源名与结果，不输出会话主机名。这些证据只覆盖两个冻结样例的资源路径和测试会话；CEF 没有进入 UiPilot 普通版或签名候选的生产门禁。

### Windows 三种插件形态的本机对标

在 arm64 macOS 上使用本段前述官方 CEF 158.0.3 minimal 归档、CMake、Xcode Command Line Tools 和已缓存的 Cargo 依赖。运行时 Git 对象库须含冻结提交 `bccecb134ed06e9692a8322be9d8a9b39e03c4a3`。从仓库根目录执行：

```sh
python3 spikes/macos-media-probe/cef/run.py --three-demos "$CEF_ARCHIVE" "$CMAKE"
```

该入口固定选择三个冻结 Windows 包，逐文件从同一 Git 树读取原清单及资源。成功退出码为 0。测试用临时库存、离屏 CEF 与本地 QuickJS 服务 ABI，无需 Apple 签名身份。

- **demo-return 1.0.2** 经 Mac 管理器安装，显式提交中文输入，校验主结果和单次复制授权。接收者仅比较文本，系统剪贴板不参与。
- **demo-panel 1.0.5** 的原页面通过匿名管道调用真实 Mac Panel endpoint。创建文档后执行原包 `onCommand`，检查 `keys.ready → ready → take → 私有存储读取／写入 → ack`、页面显示的输入和请求 ID。重开后使用第二次输入，并显示第一轮持久化的内容。离开旧文档后再次尝试写入会被拒绝。
- **demo-win 1.0.4** 的原 Runtime 产生两个 Window 首更，受控时钟驱动的临时通知队列核对每次返回文本。逐次从真实 WindowDocument 取出 DTO，然后在 CEF 重放首更，用原页面核对文本、主题与实例号。此处检查的是两份首更和内容页面，系统窗口壳、原生单实例复用与真实通知仍待验。

Panel、Window 参考包通过测试专用 Windows 准入载入。两轮 CEF 页面验证媒体限制、上下文归属、退役调用与迟到回执。生产启动器签名 XPC、媒体证明和桌面呈现仍须分别验收。

### CEF document-start SDK and first update

Run the same verified arm64 archive and CMake command above with `--sdk` in place of `--assets`. The runner compiles a separate offline QA host and renderer. Four independent browser documents open in order (Templates, demo-win, then both again with different input). Each receives the repository's Panel or Window bootstrap in the main frame's initial V8 context. The temporary WebKit message-handler shim is removed before package code runs. Browser and renderer exchange request/reply messages, bound to the current browser, main frame and document. The real original page verifies the rendered input, theme and card or return text.

The Rust export uses the Mac document controllers to generate both take payloads per surface. The browser's fixed QA port replays those payloads and checks the first-update protocol. `CEF_TAKE` prints only the synthetic fixture. Panel registers its keys, signals ready, takes and acknowledges the update. Window takes and acknowledges it. Each retired page's storage request is rejected before any storage access. Three previously issued data-free replies are replayed against colliding pending IDs in subsequent documents and rejected by the renderer. The runner checks all four DOM results and the complete operation sequence.

This exercises the real CEF process transport. Live dispatch to the product's Rust endpoint, privileged SDK operations and production media admission remain separate acceptance steps.

### Templates editor, Runtime actions and persistent storage

Run the command above with `--templates`. The runner builds the ignored Rust test executable with the signed-candidate test feature. Both the browser assets and the Runtime fixture come from the same pinned Windows Git tree. The browser host communicates with that executable over two anonymous pipes; it marks both descriptors close-on-exec before initializing CEF. This mode uses the native Mac Panel endpoint, the local QuickJS service engine and a plugin-private store in a temporary directory.

The first original Templates document creates a draft, previews a missing variable, supplies a Unicode sample, verifies the expanded text and saves. The body is exactly 8,192 UTF-8 bytes. After the Mac document, Runtime owner and browser close, a new owner opens the same temporary data. The second original page lists one template, loads it at revision 1, and previews its exact saved body and sample. Both retired pages click the original Save button and display the original recovery state. The Rust driver also submits a valid stale save directly to each closed endpoint and verifies `ExpiredPanelSession`. The replacement renderer rejects a replayed receipt before its current reply.

The action fixture accepts 65,792 UTF-8 bytes after the private action prefix, matching the native Panel action request limit. It allows a 64 KiB SDK result plus 4 KiB of response wrapping. These bounds apply to the tested action path. Other SDK operations and production-wide CEF response limits require their own acceptance. Windows-only package admission is supplied by the existing test fixture, and local service invocation exercises the real engine without a launchd XPC connection. Product media admission and the default renderer continue to use their existing paths.

The Templates driver first publishes an isolated launcher result for the installed fixture, then presents its exact request/result IDs, command and argument to the Mac launcher. Mounting requires a current media admission and returns a Panel epoch. The separate first submit executes onCommand for that epoch and queues the update. The driver checks an incorrect row, changed argument, stale query, missing media admission, and a duplicate submit. Production searches continue to mark these surfaces unavailable while no renderer can supply the required native media proof. The signed-candidate main-window handlers are present; ordinary builds omit them. Native positioning, focus, wake delivery to a real visible Panel and launchd XPC remain separate acceptance steps.

### CEF 帧到离屏 AppKit 视图

将上述 `--templates` 命令的开关换为 `--frames`。它运行同一份冻结 Templates 页面、原版桥和宿主 QuickJS 数据操作，另启动一个未创建窗口的原生进程。收到页面完成信号后，CEF 从下一次 `OnPaint(PET_VIEW)` 取固定 480×320、每像素四字节的预乘 BGRA，经过匿名管道发布。接收端将图像赋给 NSView 的 CALayer，用 Quartz 读回原生图层并检查至少 16 种非透明颜色。两次打开分别要求一次绘制和清屏。退出、帧截断和非法帧都清空图层。独立负例覆盖错误 owner、epoch、大小、长度和重复序号。

该 QA 协议在本机 arm64 使用固定 40 字节头，拥有者由启动器生成，序号 1 表示画面，2 表示退役。当前验证每次打开的一张完整帧。连续帧调度、输入转发、窗口实际呈现、签名进程间身份和生产媒体证明仍待验收。

Mac Panel 和 Window 在更新回调前按宿主主题设置 SDK 的七个颜色变量和字体。CEF 的 `--sdk` 用原页面检查两种主题下的计算样式；`--frames` 同时要求在原生图层的每张回读图中，至少八分之一的像素与该轮的背景色或表面色完全一致。第一轮为浅色，重开后为深色。

### 连续帧、局部输入和尺寸变化

用相同参数运行 `--interactive`。独立 AppKit 进程和 CEF browser 仅继承匿名控制 socket 及一块本轮专用、由内核清零的固定映射。每个进程使用 arm64 无锁 32 位原子 try-lock，控制流不依赖帧锁。CEF 写入最新一张完整的 BGRA 帧，接收端按 owner、epoch、递增序号和两个固定的 1× 尺寸核对宽、高、stride、长度，复制后释放锁才绘制。慢端暂停 260 ms，要求恢复后跳过中间序号。已退役的映射不会交给另一次启动。单独负例在已有可见像素后验证不合法帧，及生产者持有该锁退出时仍可清屏。

首轮从 480×320 调整至 640×400。CEF 完成异步 resize 后，固定测试脚本报告原版“新建模板”按钮的可见中心；AppKit 端在视图本地坐标与左上角原点的 CEF 逻辑点之间转换，发送局部点击。原页面主动将焦点转给标题框。测试再失焦、重新点击标题框、发送固定字符 Q，并验证控件实际收到了可信的输入事件。错误 owner、错误 epoch 和两次没有焦点的字符均须拒绝。随后继续既有的保存及重开测试，两次退役均清屏。标题同步标记、固定字符和焦点控制仅服务本探针；正式系统输入、IME、Retina、多窗口及签名呈现仍待验收。

### 离屏中文组合文本

使用 `--ime` 运行同一 Templates 验收。AppKit 进程创建未显示、未激活的自有 NSWindow，以 `sendEvent:` 将合成的本地 keyDown 交给实际 first responder。测试自供 `NSTextInputClient` 回调。CEF 的 `ImeSetComposition` 接收“中🙂文”（四个 UTF-16 单元）及选区 [1,3]；原页发出可信的 compositionstart/update。失焦后取消，标题框须为空。再次聚焦后，旧组合 ID 与孤立代理项被拒绝，`ImeCommitText` 将“晨间模板 🧪”交给原输入框。成功判据包括可信 input、实际字段值，以及真实保存并重开后的原版列表。compositionend 的可信位会随引擎路径变化，不能单独证明提交。本轮保存后另起预编辑，在退役前取消；向下一页重放旧 epoch 的提交被拒绝。

组合输入只在该专用模式增加固定长度的 UTF-16 记录（最多 24 个单元）；不支持任意周边文本读取或非空 replacement range。正式的系统中文输入法、候选窗口位置、屏幕坐标、可见原生窗口与产品签名仍须另外验证。

### 同一 CEF 宿主中的并发媒体

`--concurrent` 使用同一个 CEF browser 进程和互不共享的临时 request context。每个 context 在创建 browser 前写入并读回独立的 SOUND=BLOCK，空白页设置原生静音，只有静音读回通过才能进入固定页面。页面首个内联脚本直接启动全零 PCM、音量为零的 HTMLMedia 与零增益的 WebAudio，并检查两个网页语音接口均不存在。宿主沿用进程级假输出、禁用音频输入、背景联网限制和 CEF 沙箱。

CLI 先报告 `concurrent-active`。A 与 B 同时播放约 1.5 s，之后关闭 A。B 独自继续约 1.5 s，再与全新 request context 中的 A2 共同播放约 1.5 s。渲染器侧原生 CEF 回调在准确主文档创建时提供 PID，每次时钟采样之前都要从同一 browser、主 frame 和渲染进程重新收到本轮 challenge 的回复。每个等待区间要求 HTMLMedia 和 WebAudio 时钟都前进至少 250 ms。日志包含当前测试进程 PID 与合成时钟，便于独立的只读 OS 采样。

本项检验有序关闭与新建 renderer 时另一页的连续性。音频服务故障后的恢复独立验收；本探针没有终止 AudioService、读取音频设备或验证实际物理声压。普通产品不构建或装载 CEF，NativeMediaProof 仍未放行。

### 双页播放时让 A 的 renderer 崩溃

`--concurrent-crash` 沿用上述双页和新建 A2 的时间窗口。两种时钟第一次共同推进后，宿主向 A 的真实 renderer 多发一次 challenge，验证并暂存原本有权交付的回复。它在 A 的已确认 PID 上先注册 kqueue NOTE_EXIT，再对 A 自己的 browser host 调用固定的 DevTools Page.crash。收到准确 browser 的 TS_PROCESS_CRASHED 回调后立即退役 A；相同的未消费回复在退役和替换两处都必须被拒绝。内核报告该 PID 已退出后才关闭 A 的 browser 并继续 B 的独立采样，其他页面意外崩溃会令本次测试失败。

`first-renderer-crash-requested`、`first-renderer-crashed-old-reply-denied`、`first-renderer-exit-observed` 分别标记请求、CEF 回调及内核退出。B 的 renderer 在所有阶段逐次回报身份，A2 使用新 request context 和新 renderer。此模式只注入专用测试页面的 renderer 故障。它不检验共用 AudioService 崩溃后的恢复。

旧 A 的保留回复与 A2 的首轮 challenge 同为 4。测试仅在 A2 的 challenge 已登记、真实回复尚未消费时重放；此时序号本应可接收，旧 browser/frame/PID 的归属仍须被拒绝。
