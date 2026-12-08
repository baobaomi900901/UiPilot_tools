# 公开插件双平台验收记录

## 2026-12-04　0.22.1 合并前复核

本轮 Windows 桌面验收使用 `7cb7af8c`，Mac 首装导航复验使用 `16111b3e`，Mac 有道凭据验证使用 `61c06e7f`。两端已确认首次安装后停留列表、详情设置重开保留、取消及确认替换、从插件详情失焦后重新打开设置进入通用，以及 Panel 菜单的焦点、取消和回车执行。Return 和 Window 的已有人工回执继续适用。Windows 另通过两轮冷启动托盘测试。

五个业务包已从维护目录重建，并分别通过 Windows 和 macOS 静态校验。剪贴板历史 1.3.1 与本轮交付包逐字节一致，插件测试 45 项通过。Mac 原生包读取与临时库存升级用例均通过；其中剪贴板历史从 1.2.1 升级到 1.3.1 时保留命令别名、收藏和已有权限选择，新增粘贴授权需确认。[0.22.1 发布清单](../releases/desktop-business-0.22.1.SHA256SUMS)

| 场景 | 已确认 | 仍需的人工结果 |
| --- | --- | --- |
| 主窗口插件右键菜单 | 2026-12-05 在 Windows 验收包 `b7b72d4c` 右键 `/translate`，可见「插件详情」和「设为常用」。点详情打开翻译插件，返回后回到插件列表。 | 已通过 |
| 网页搜索、快速链接 | Windows 已实测搜索参数与链接打开。Mac 普通网页搜索和自定义 `/qalink 中文 & test` 均已实测，浏览器切到前台，Bing 搜索框完整显示「中文 & test」。两端新建和编辑快速链接时，`{Query}` 按钮都在「链接」标签行最右侧，与输入框右边缘齐平。 | 已通过 |
| 有道翻译、划词与 OCR | 同一账户在两端通过服务验证。Mac 本机 QA 提示钥匙串未保存。当前 QA App 重新获得系统辅助功能授权后，从「文本编辑」按 Option+A 唤出翻译面板，顶部和左侧原文均为选中的 `中文 & test`，空格及 & 保留，前后缀未带入。Windows 记事本划词也已实测，翻译面板显示同一选区，空格、符号和选区边界一致。Windows 有道在线翻译复测取得实际译文。首次在线翻译提示「翻译请求超时，请稍后重试」。12 月 5 日在同机用 curl 单测 IPv4，TCP 建连累计 2.13 秒，TLS 完成累计 47.24 秒，结束时未收到 HTTP 响应。仅用 IPv6 时未解析到可用地址。随后在同一台 Windows 的设置页点击「验证并保存」，约 2 秒提示「验证成功，已保存」。首次超时的具体原因未定位。 | Mac 在线翻译随签名包验收。百度 OCR 识别与分享待有可用凭据 |
| 原生文件选择 | Windows 和 Mac 均通过 JSON 工作台 1.1.1 导入同一份 UTF-8 样本，左侧保留原文，右侧显示缩进结果。取消第二次文件选择后均回到原工作台，左右内容、文件名和「未保存」状态保留。Windows 从共享盘导入时提示需选本地普通文件，复制到本地后成功。 | 已通过 |
| 区域截图 | Mac 已实测冻结、浏览器和访达悬停及单击固定、自由拖框绿色虚线、粘贴裁剪图像、桌面保存 PNG、冻结后首次 Esc，以及副屏内的区域截图。跨屏拖动后，选区在起始主屏边缘截住并保留。浏览器测试页底层按钮点击次数保持 0。 | 本轮区域截图实机通过。[截图交接](2026-12-01-macos-screenshot-basic-delivery.md#2026-12-05-区域截图实机验收) |
| 剪贴板历史 | Mac 已实测撤权、重新授权、原草稿只插入一次及焦点态。Windows 1.3.1 在记事本从历史项按一次回车，面板收起，内容在原光标处只插入一次，继续输入落在刚粘贴的文本之后。 | 已通过 |
| macOS 启动器 Esc 返回焦点 | 2026-12-09，用户从微信草稿中间呼出 UiPilot，按一次 Esc 后直接输入字符，字符出现在原光标处，全程无需点击输入框。测试包 `806ee023b071`。 | 已实机通过 |
| 正式分发 | Windows 便携 QA 与 Mac 固定路径 QA 已用于交互验收。Windows 已在本机生成并核验 0.22.1 x64 MSVC/NSIS 内测 Setup，用户实测安装并启动成功，运行中的主程序与 Setup 内嵌文件逐字节一致。Windows 0.22.1 → 0.22.2 覆盖安装、启动及 `/quicklinks` 常用星标保留实机通过。Windows 安装版 `/find` 已实测命中安装目录中的主程序，双击结果在资源管理器中定位并选中文件。 | Mac 同团队签名组件、钥匙串保存／重启／清除、公证与 Gatekeeper 在发布候选上验收 |

### 2026-12-05 Windows 安装包构建预检

统一本机内测构建包固定宿主 `4493a96038a72ef651880362c0c765356ee87674` 和干净的 Windows Provider `0bb397e0f9ea0caf1a05d25193f44a364c8de5dc`。已在 Mac 核对源码归档、版本、Provider Git 身份、Everything 构建资源及清单。17 项 Windows 交接预检与 Provider 组装测试通过。构建入口另用替身验证了传给 MSVC/NSIS 流程的命令、x64 主程序和 Provider 检查、Setup SHA-256 回执及输入哈希错误路径。本轮 Mac 截图实机结果见上表。

交付位于共享桌面的 `UiPilot-0.22.1-Windows-NSIS-QA-4493a960`，清单 SHA-256 为 `4af4fb69f36f69be87234f51806b68ffca5bbf7210db6195a83686ed6af1ed47`。在 Windows 开发环境运行 `Build-Windows-Installer.cmd` 可重建 Setup 和回执。脚本在新的本地构建目录执行，构建日志和制品复制到交付目录的 `results/`。现场安装与升级单独验收。

首次 Windows 执行在 PATH 上未找到 Cargo。已更新交付脚本，支持当前用户默认的 `.cargo/bin`、自定义 `CARGO_HOME/bin`，以及为本次构建选择已安装的 x64 MSVC 工具链。路径恢复和选工具链逻辑经模拟验证，Windows 原生 Setup 构建待复验。

2026-12-06，用户已安装 x64 MSVC Rust。构建随后发现系统 Node.js 低于 22，Node.js MSI 因安装所需 DLL 无法运行而中止。交付包现随附官方 Node.js 24.23.0 x64 ZIP，每次构建核验 SHA-256 后解压到本地构建目录，并使用其中的 Node.js 和 npm。完整输入及校验清单通过。替身构建验证了旧 Node.js 在 PATH 上时的调用、错误哈希拒绝和回执记录。随后在 Windows 原生构建通过，确认便携 Node.js 24.23.0、Provider、前端、Everything 辅助程序和 Tauri NSIS 链路完成。

原生 Setup 位于上述交付目录的 `results/20261206-105530-7csyjhfh/UiPilot_tools_0.22.1_x64-setup.exe`。已独立核对 NSIS 文件格式、无 Authenticode 签名及回执中的 Setup SHA-256 `3700e134bb40bb9c10da9fb69868b6383c7ed697d1c2c0d4ad0840fdaed64aea`。原回执记录 x64 主程序构建输出 SHA-256 `a27c6fd562609312190da2812bbc582da6da90d8441d29da8caa99d304744eba` 和 Provider SHA-256 `e3325257808e2807479474b5fcc2cada4a445f6a58f7fc6625d49b6d6186ea0a`。2026-12-06，用户确认该 Setup 显示 UiPilot 安装界面、安装完成，且 UiPilot 已启动。实机运行路径为 `C:\Users\mobytang\UiPilot_tools\UiPilot_tools.exe`，SHA-256 `8783d8cb4e90d4ff7aef52e3474790ce6ff378b5ccb9e0728f3dc52cb4acda82`，与从 Setup 直接提取的主程序完全一致。嵌入 Provider 的 SHA-256 与原回执一致。

Tauri 打包时写入 NSIS 类型标记，随后还原构建目录中的主程序。将提取的 EXE 中唯一的 NSIS 标记恢复为初始标记后，SHA-256 与构建输出一致。既有回执保留原样，新回执使用 `host_build_output_sha256` 明确哈希范围。覆盖升级记录见下节。

### 2026-12-06 Windows 覆盖升级实机验收

用户已在原生安装的 0.22.1 中将 `/quicklinks` 设为常用，并确认启动器显示星标。

0.22.2 仅用于本轮覆盖升级验收。独立分支 `codex/windows-nsis-upgrade-qa` 的提交 `8c4dc0aab5959b161eb7fb8b5e03a55816852423` 基于同一个 0.22.1 源码，只同步了 npm、Cargo 和 Tauri 的版本元数据。安装标识、NSIS 模板、安装钩子、应用代码、Provider 和 Node.js 均沿用基线。锁文件版本一致，源码与构建输入校验、前端类型检查和生产构建通过。

新构建包位于共享桌面的 `UiPilot-0.22.2-Windows-NSIS-Upgrade-QA-8c4dc0aa`，清单 SHA-256 为 `9faebe9d3b76e611d86c9dd4419504c6279537264932de77d589d736d33a4b0d`。在 Windows 运行包内 `Build-Windows-Installer.cmd` 生成 Setup，构建脚本不会启动安装。Windows 原生构建产物为 `results/20261206-122322-6j0n19rv/UiPilot_tools_0.22.2_x64-setup.exe`，SHA-256 `70bdf6d5b6b86eca8cf54b27b33a84bbe82884a7dd3a7fb9eb04755fd7856a07`。已核查 NSIS 格式及签名状态、内嵌主程序与 Provider 均为 x64。内嵌主程序 SHA-256 `baa723a86a31df2eb6e7d699cd483c226191149bf57bd8492fe211fca6f04ad0`，还原 Tauri NSIS 标记后与构建回执一致。内嵌 Provider SHA-256 `aecbeebf67793a9b7f0212c1887c5a20b69dddf9d92399447a48aaa54ccaefbd` 与回执一致。

用户确认通过这份 Setup 覆盖安装并启动，并确认升级前设置的 `/quicklinks` 星标仍在。0.22.1 → 0.22.2 覆盖安装及该常用项保留实机通过。

### 2026-12-06 已安装 Windows 版本的 Find 验收

从 0.22.2 Setup 独立提取 Everything EXE、许可证、锁文件和配置，逐件与冻结源码及适用的锁定哈希核对一致。内嵌安装辅助程序为 x64，SHA-256 为 `bc9239a59d6fe530bfb1c5c2303bf0069ce1cbbf61c022cce75c0acb04d64d9a`。Windows 构建预检单测 6 项、Find 前端单测 88 项通过。用户在已安装的 Windows 0.22.2 启动器输入 `/find UiPilot_tools.exe` 并回车，Find 列出了安装目录中的主程序，标记为实机通过。本次属于普通安装上的文件搜索验收，受管 Everything 的隔离 VM 专项使用其独立验收记录。

已核对结果双击走 Windows 文件定位路径，调用 `SHOpenFolderAndSelectItems` 在资源管理器中选中对应文件。Find 的结果操作、失效结果及等待定位时的焦点定向测试 3 项通过。用户双击该结果后，资源管理器打开安装目录并选中 `UiPilot_tools.exe`，标记为实机通过。

### 2026-12-06 已安装 Windows 版本的截图贴图验收

在已核验的 0.22.2 Setup 内嵌主程序中确认存在原生截图「贴图」操作与独立贴图窗口。Windows 版 0.22.2 与 0.22.1 的截图实现及资源一致。[既有受控原生证据](builtin-screenshot-acceptance.md#当前扩展图标工具栏贴图与默认保存目录自动验证通过待实机验收)。用户确认 Windows 0.22.2 可以截图，记事本与资源管理器可吸附到内部元素。Chrome 工具栏和网页控件两处均只回退到已有的窗口／自由选区。Windows 贴图的浮窗行为待实机确认。现有宿主从可见 Win32 HWND 选种子并消费原版 Provider 的完整 UIA 子树；根对象不符或目录超预算会舍弃细粒度候选。该链路有两处可能降级，现有反馈尚未定位 Chrome 的失败阶段。未修改 Windows Provider 或识别规则。

macOS 同轮新增截图编辑工具，见[内测包与验收入口](2026-12-01-macos-screenshot-basic-delivery.md#2026-12-06-macos-截图编辑工具)。

## 2026-12-02　双平台源码发行候选 0.22.0

宿主冻结在 `9cac0299`。剪贴板历史 1.2.2、Notes 1.2.13、OCR 1.1.1、番茄钟 1.2.1、翻译 1.5.1 均由各自的发布源码目录打包。五个包都声明 Windows 和 macOS。Windows 便携验收包携带的插件与 Mac 启动器实装的插件逐字节一致。四个包使用新的插件版本，Notes 沿用已发布归档。[版本与制品校验](../packaging-tool.md) · [五个归档的 SHA-256](../releases/desktop-business-0.22.0.SHA256SUMS)

| 范围 | 当前结果 | 真机或分发待验 |
| --- | --- | --- |
| 主结果、内嵌面板、独立窗口 | 本机 QA 正常启动器通过三种输出、操作菜单、焦点与键盘、关闭重开和已有窗口复用。文档和结果动作按当前请求处理，撤权后旧请求失效 | Windows 本次桌面界面实操；正式 Mac 宿主与 XPC、CEF 的同团队握手 |
| Notes、剪贴板历史、番茄钟 | 五包归档经 Mac 签名配置的读取器和独立临时库存验证升级及取消。正常 QA 窗口实测 Notes 编辑重开、命名板复制。番茄钟 1.2.1 完整运行十分钟，实测到期通知、闹铃播放及窗口获得焦点后停止 | 历史粘贴向真实外部应用交付、文件历史的系统目录选择和通用剪贴板 |
| OCR、翻译及扩展 API | 正常 QA 面板实测缺凭据时的反馈和分享预填；原版图片主结果和有道主结果在真实 QuickJS 中通过离线服务测试。另覆盖按主机授权的 HTTPS、Bearer、结果动作、普通结果命令通知，以及用户取消文件选择 | 有效账号下的识别和翻译、跨应用辅助功能选区、实际文件选择、系统钥匙串保存／重启读取／清除 |
| 网页搜索、快速链接、区域截图 | 前两项沿用普通启动器入口；区域截图由截图审核任务集成，本机组合 QA 包包含该入口 | 浏览器前台体验；截图录屏授权、多屏选区、复制及 PNG 保存由截图审核任务继续跟进 |
| 安装与发布 | Mac 普通内测 DMG、可交互 QA App、签名模式负控 DMG、Windows x64 便携包均取自同一宿主提交。工作流以同一 Git SHA 归集宿主、插件与校验清单 | Windows 原生 MSVC/NSIS 构建安装；Mac 正式团队签名和公证 |

Windows 验收包完整解压后，运行 `tests\run-windows-plugin-tests.cmd`。脚本先暂存五个真实归档并核对旧版升级，再运行所选测试，输出 `tests\windows-execution.log`。Windows 11（系统构建 26300）已用修正清单的测试程序 `88459483` 实际通过 14 组、113 条选定用例，失败 0 条。另有一项五包暂存及替换测试通过，命令改名、收藏和权限选择均保留。便携宿主仍为 `9cac0299`。Mac 实操使用保留固定路径的 QA App；普通内测 DMG 用于检查管理界面和安装，临时签名负控用来核验宿主拒绝无团队身份的运行组件。[当前候选的构建与验证回执](../releases/2026-12-02-desktop-release-source-verification.json) · [截图交接](2026-12-01-macos-screenshot-basic-delivery.md)

## 2026-12-01 至 12-02　Windows 0.22 与 Mac 统一集成

集成基于 Windows `bccecb13` 和 Mac 验收分支 `39164484`，合并提交为 `f5e7523a`。截图负责人适配的 `44752d5a` 已合入 `092b3331`。宿主源码版本为 0.22.0。Mac 普通构建、固定路径本机 QA 构建和 Developer ID 分发分别记录。

| 范围 | 已有证据 | 还需要的证据 |
| --- | --- | --- |
| Return、Panel、Window | 用户已在先前 Mac QA 宿主验证复制及撤权、焦点与键盘、虚拟滚动条、窗口复用、固定和十秒延迟通知。统一构建在隔离库存完成三个正常启动器入口的锁屏 IPC 及解锁桌面焦点回归 | 双端正式发布构建的回归 |
| Notes 1.2.13 | 共享归档 SHA-256 为 `7829eae621fb1d7bf183431d6933eefc738d340954bf9e59a8d8542bd282dc21`，与已人工验收的 Mac 包逐字节一致。Windows 与 macOS CLI 校验通过。原版 Notes 在真实 CEF 面板保存 21,504 字节正文，重开后完全一致。配额边界另验 5,177,344 字节的读写、超额拒绝后保留原值、删除，以及独立 Window 按请求归属读写 | 同一归档在本轮 Windows 原生宿主的运行结果 |
| 剪贴板历史 1.2.1 | QA 归档保留 Windows 原页面、Runtime 和资源。统一宿主在锁屏会话从正常启动器打开已安装的原版 CEF 面板，实际返回专属 AppKit 剪贴板的指定记录并渲染首帧。解锁后同一候选从原版面板以真实焦点按 Return，已在专属剪贴板核对复制结果 | 日常系统剪贴板中真实文本、图片及文件的表现 |
| Pomodoro 1.2.0 | 隔离库存安装原插件资源，启动器打开独立窗口，已取得开始、暂停、重置、真实十分钟到期、唯一消息及原生音频播放回执。已分别取得锁屏点重置及解锁后运行完整十分钟、启动器实际获焦的停止回执。一次锁屏起步的十分钟回放只收到到期消息，未观察到启动播放；已增加原生播放和前台状态诊断 | 扬声器实际听感及桌面锁定状态变化时的表现 |
| OCR 1.1.0 | 从正常启动器进入原版面板，固定 PNG 到达百度 OCR 请求入口。无服务凭据时，原页面显示错误且结果只读 | 配置真实服务后的识别结果，以及把成功识别的文字分享给翻译 |
| Translate 1.5.0 | 原版面板经启动器选择器接收准确文本并确认签收，原页面完成预填。无凭据时，有道请求返回拒绝，面板正确显示错误。本机 QA 已接入系统划词快捷键，授权、会话失效及中文选区传给原版插件有回归覆盖。两份离线插件另验过取消、重试和接收者冷启动 | 有效服务配置下的真实译文，跨应用划词及语音听感 |
| 内置快速链接、网页搜索 | 普通 Mac 宿主已接入 `/quicklinks`、`/web-search`、启停和搜索结果。已有设备记录覆盖两个开关独立生效及重启保留。统一分支沿用两端的插件管理与查找入口 | 本轮统一候选上的系统浏览器打开和切换前台体验。见[设备记录](../releases/2026-11-06-desktop-port-device-checks.md) |
| JSON 工作台 1.1.1（SDK 示例） | 原窗口通过 `window.runtimeActions` 格式化约 7.5 KB 输入、保存及重读草稿。撤权后拒绝读取文件，重新授权后真实 macOS 文件选择器可打开和取消，原草稿保留 | 通过系统选择器实际选择一份 UTF-8 文本并核对导入结果 |
| 截图 | 组合配置构建、签名、裁剪与 G0 回归已通过 | 录屏授权、真实桌面冻结、多屏拖框、复制与 PNG 保存。见[截图交接记录](2026-12-01-macos-screenshot-basic-delivery.md) |
| Windows x64 | 在 Apple Silicon 上对统一宿主的 Windows x64 目标及测试进行编译检查，并链接 x64 PE 主程序和测试程序 | 在 Windows 上运行测试、构建并安装该提交的 MSVC/NSIS 正式候选 |

### 同一提交的双端候选 cc578180

当前候选用同一提交生成 Windows x64 宿主和 Mac arm64 宿主。仓库共有 17 份业务插件、示例和验收夹具。只把其清单改为声明双平台，17 份均通过两端 CLI、Windows 清单解析和 Mac 签名归档读取，并验证了各自 Runtime 模块图。正式双端运行情况另看各项实测。Notes、剪贴板历史、OCR、番茄钟和翻译的五份候选归档逐字节相同。仓库保留各插件的独立版本。Windows 便携包解压后双击 `tests\run-windows-plugin-tests.cmd`，会先在临时目录暂存五份归档，再运行 14 组测试。回执位于 `tests\windows-execution.log`。本轮本机核对了 EXE 内的 113 个用例名，原生执行和安装包验收待 Windows 设备回传。

Mac 固定路径 QA 包的八个桌面场景已取得焦点回执，包含自定义目录中的面板和窗口。首轮分享面板遇到一次 XPC 退出确认失败，第二轮完整通过，首次失败记录已保留。签名模式的 Rust 库 911 项通过，另有 48 项默认忽略，启动入口 4 项通过。临时签名的只读镜像在创建 XPC 或启动 CEF 前按预期拒绝。正式签名的握手和钥匙串成功路径仍待实机验证。[候选标识、制品哈希、实际回执与待验范围](../releases/2026-12-02-desktop-shared-candidate.json)

### 先前候选 00590f33

已交给人工验收的单分支集成候选 `00590f33` 在同一源码上生成了可运行的 Mac arm64 本机 QA App、普通内测 DMG 和 Windows x64 Release 主程序。Mac 固定路径 QA 包已在解锁桌面完成七个启动器场景，从启动器打开三形态、剪贴板历史、分享、OCR/翻译、存储、JSON 工作台和番茄钟由各场景回执覆盖。五个业务插件均通过本机归档预检。Notes 交付同一份双端归档，另四个业务包保留 Windows 发布声明，Mac QA 包使用相同业务资源。按平台验证后的宿主产物和共享插件可由同一次 CI 归档。[双端打包说明](../packaging-tool.md) [冻结候选的制品与插件校验值](../releases/2026-12-02-desktop-0.22.0-acceptance.json)

| 发布前的工作 | 目前所处阶段 |
| --- | --- |
| 正常 Mac 用户启动插件 | 普通临时签名 DMG 提供插件管理，固定路径 QA App 可交互运行。后续的 `macos-plugin-signed-presentation` 构建把三种形态接入无参数的正常启动器。后台验签和预热成功后才公布相应角色。真实 Apple Team 下的运行、进程退出与授权回收待验。 |
| 正式签名的 Panel 和 Window | 统一分支已接入正常启动器的安装库存、文档生命周期和权限。原版番茄钟、JSON 工作台、剪贴板历史和翻译已有对应宿主或原插件回归。在独立 CEF 中观察到 Workbench 首更 ACK、非空绘制及大值存储往返。完整临时签名包及其只读 DMG 均在创建 XPC 连接及启动渲染器前被拒。签名机需验证三种形态在同一正常宿主内通过实际系统握手。[运行与验收入口](../../src-tauri/macos-plugin-runtime/README.md) |
| 密钥和在线服务 | 数据保护钥匙串的保存、重启读取及清除需要相应签名授权。组装脚本现在可为已包含 XPC 和 CEF 的同团队宿主绑定精确 app-id 的 profile；最终签名检查和库内授权须实机验证。真实识别和译文还需要有效服务凭据。本轮覆盖无凭据时的宿主拒绝、原版错误页面和分享预填。[钥匙串条件](macos-keychain-signed-qa.md) |
| 跨系统发布 | Windows x64 交叉构建已链接，前端和资源已核验。仍需 Windows 系统中运行测试并验证 MSVC/NSIS 安装。对外分发的 Mac 包另需 Developer ID 签名及公证。 |

Windows 便携补充包 `UiPilot-Windows-x64-00590f33-runner-bcf5aaa4-QA.zip` 复用上述候选的 EXE。完整解压后双击 `tests\run-windows-plugin-tests.cmd`，逐项 Windows 执行回执保存在 `tests\windows-execution.log`。当前在冻结的测试程序内核到 14 组共 112 个用例；实际 Windows 执行数以回传日志为准。[脚本](../../scripts/run-windows-plugin-tests.ps1)

本机可继续验收系统文件选择、系统通用剪贴板、实际全局快捷键和外部选区。系统录屏授权与截图实操由截图审核任务跟踪。[本机 QA 入口](macos-local-plugin-qa.md)

## 2026-11-24 对标 Windows 0.22

冻结基线 `bccecb1` 的 17 个现行参考包中，3 个声明支持 Windows 和 macOS，即 `demo-return`、`demo-settings`、`demo-multi`。**双端生产宿主同包通过数为 0 / 17。** 下面 11 月 10 日起的记录保留当时的包集合和平台声明。

普通 Mac 的插件详情可按命令录制或清除快捷键，重开后保留。设置的「权限」页可跨插件搜索并查看授权范围，重新授予 HTTPS 或有道凭据要由用户确认。已安装图标由宿主按包标识和代际读取，安装预览按确认令牌读取，取消或提交后预览令牌失效。包图标来自已校验的资源快照。消息中心按当前安装包取图标；包已卸载时仍保留消息与原插件名。签名候选的主结果也绑定自己的插件图标。

签名主结果候选对已启用的主结果命令注册快捷键。宿主在录制、命令绑定、显示与执行各阶段复验所有者；系统拒绝注册与暂停配置分别显示。普通包仍可保存配置。真实全局键注册、跨应用唤起及正式双端签名下的完整执行须在授权机器复验。

文本历史采集器在签名 Runtime 可用、有已安装启用的插件明确获准读取历史时启动，Panel 从同一授权实例读取；撤权先关闭新读取，再由后台工作线程排空旧任务。已用独立设备替身和临时目录验证采集、列表、撤权和退出。临时启动失败后同一个授权可有限重试，首个已打开 Panel 可在后台等候。当前普通包不准入 Windows-only 历史插件；系统通用剪贴板、真实 WK 页面、图片与文件项另行验收。

受控文本历史另有可独立测试的 `clipboardHistory.paste({id, routeSequence})`。仅当前文档已声明并获准历史粘贴、宿主刚路由普通 Enter 时可领取一次。宿主读取当前插件的完整文本记录，页面先收到 admitted，随后按同一显示世代核对目标、剪贴板收据和按键状态。已用临时仓库、注入投递器与私有桥验证顺序和过期处理；系统提交成功后原记录 ID 在其插件内置顶。宿主写入带专用类型，观察器会跳过它并接收下一次普通文本复制。原版 clipboard-history 1.2.1 的正常页面操作是显式复制，粘贴扩展单独计。完整卸载会等收集器排空并删除该插件的私有历史，保留数据卸载则保留记录。

| 入口 | 已验证范围 | 待验收项 |
| --- | --- | --- |
| 普通 Mac 宿主 | 已安装包管理、授权、改名和收藏、设置、开发目录更新、密钥设置与清除、保留或完全卸载。Launcher 接受粘贴事件提供的图片，可预览、清除并筛选图片接收者。宿主设置提供四种服务的凭据管理。 | 系统钥匙串读写、实际桌面粘贴、服务供应方验证；插件生产执行仍关闭。 |
| 签名主结果验收分支 | 产品 App 内嵌 XPC 服务，主结果发现、提交/live、设置、私有存储、复制准入及受控 HTTPS 已接线。三份原包与设置升级包可经本地服务 ABI 复验。独立 HTTPS 验收包走专用准入，保留原 Windows 示例的平台声明。 | 需要正式身份复验 XPC 双向签名、操作系统沙箱、进程退出及正常启动器往返。本地 ABI 与合成网络测试单独计数。 |
| Panel、Window、OCR 与分享 | 已有图片原图和预览归属、正式 OCR/翻译清单与文本单接收者注册表测试。 | WK 原生媒体静音及回读仍待通过。普通用户的 Panel/Window 加载、OCR 调用与向实际面板交付待验收。 |

### 图片与文件历史的范围及验收条件

签名 Runtime 验收构建提供图文历史。安装包须声明 macOS、单一提交式 Panel 命令及两项权限 `ui.panel`、`clipboard.history.read`。仅在签名 Runtime 可用、插件启用且两项均获准时启动观察；撤回任一授权会关闭该会话。单 item 的纯文本、PNG 或 TIFF 可入库；同时提供 PNG 和 TIFF 时优先读取 PNG。多个 item 或带宿主回写标记的内容不入库。TIFF 支持单页、交错存储的 8 位 RGB 和带明确 alpha 的 RGBA；按方向标签旋转或翻转，预乘 alpha 转为直通 alpha。内嵌 ICC 仅接受与本机 AppKit 标准 Display P3 或 sRGB 配置逐字节相同的内容。Display P3 在恢复直通 alpha 后转换到 sRGB，sRGB 样本保留原色值。灰度、CMYK、其他 ICC 配置、分平面及多页 TIFF 不入库。PNG 和 TIFF 输入最多 8 MiB，最长边 4096、总计最多 1600 万像素，规范化原图最多 4 MiB。插件只收到尺寸和限额缩略图。源文件、原图和系统文件 URL 均不交给插件。

首次授权时，宿主从锁定的旧文本索引原子迁入独立候选目录 `clipboard-history-candidate-v2`，保留历史 ID、修订和排序。其后观察与 Panel 共用一份图文索引；文本与图片合计最多 50 条、8 MiB。允许查询、删除、清空和修订通知。保留数据卸载会保留索引，完全卸载按同一可重试清理收据删除。独立命名板测试通过管理安装、原生读取、Panel 查询和撤权。仅有读取授权时会拒绝复制。包可另行声明 `clipboard.history.copy`；升级新增该权限须再次同意。Panel 的显式复制只写入所选文本或规范化 PNG（同一 item 附有 TIFF），受当前文档、读取和复制授权、记录与目标剪贴板版本约束。宿主标记用于忽略此次回写。真实签名双端身份、WK 媒体、通用板及跨应用粘贴仍待单独验证。

签名候选的观察器、Panel 和混合仓已接入按插件绑定的宿主会话目录授权。授权时冻结本地目录及祖先身份，重新选择同一目录也会使进行中的旧操作失效。授权和撤销均推进历史修订；重启后保留文件名摘要，重新选择匹配目录才可恢复可用状态。签名候选的插件详情提供“选择目录”“更换目录”和“撤销目录授权”。单目录选择器仅向仍在原详情的主窗口交付一次性收据；宿主在提交前复核页面、插件、修订及目录身份。取消保留原授权。页面和 IPC 使用注入结果验收，文件读取与复制使用临时目录和独立命名板。索引恰满 8 MiB 时，目录变更的修订保存在本次会话，不淘汰历史条目。实际签名 App 中的系统选择器及访问范围释放仍待人工验证。普通版仍按文本观察合同运行。

文件列表限 64 项、URL 数据合计 64 KiB。每项必须提供本地文件 URL；同一项可附带其他表示，宿主仅读取 URL。整组路径须在所选目录内，逐层核对身份并拒绝符号链接，不读取文件正文。索引保留顺序及重复项，与图文共用 50 条和 8 MiB 上限。Panel 可按任一文件名筛选、移除或清空，摘要仅含 kind、id、capturedAt、firstFileName、fileCount、available。原对象移出后不可用，原样移回可恢复；采集时缺失的文件须重新采集。显式复制须另有复制权限，发布前复核当前文档、记录、目录及每个对象，再向剪贴板写入有序的文件 URL。命名板已验证 AppKit 可识别目录、保留重复项并抑制宿主回写。签名 App 的真实 Finder 选择、通用板和跨应用粘贴仍待独立验收。

签名候选可为显式声明 macOS、单个 submit + Panel 命令的文件历史插件单独授予 `clipboard.history.paste`。仅有复制或读取权限时不能粘贴；从已安装的读取版升级时需同意新增权限。只有宿主交付的 Enter 可以领取一次粘贴请求。插件先收到 `admitted`，待桥接观察该结果后，宿主才可写入文本、规范化 PNG/TIFF 或已授权的有序文件引用。宿主在写入和交付原窗口前分别核对授权、记录及目录；按项随机标记和剪贴板版本用来拒绝中途换板。仅在原窗口交付得到确认后才将原记录置顶。Windows 验收插件的原始页面资源已用双平台测试清单、唯一命名板和模拟目标覆盖上述流程。签名、系统辅助功能授权、真实按键交付和跨应用粘贴尚待人工验收。

用户已在 Mac 开发版实测微信输入框中的新复制文本出现在历史首条。当应用未公开焦点控件时，历史列表回车可绑定呼出时的原窗口。宿主复核原进程、原窗口及安全输入状态后向该窗口发送一次 ⌘V，具体插入位置由应用决定。已取得控件身份的请求仍按原控件复核。用户已确认微信和 ChatGPT 的历史项回车粘贴均可插入。在访达「前往文件夹」中实测到输入框的 AXWindow 指向主窗口，AXTopLevelUIElement 与 AXFocusedWindow 都指向附属表单。宿主已在该表单上通过只读绑定和复核。用户在访达按 ⌘⇧G 打开「前往文件夹」，呼出 UiPilot 后选中一条路径历史记录并按回车，路径在输入框中只插入一次，对话框保持打开。此项实机通过。

文本观察器读取单个 item 显式提供的 `public.utf8-plain-text`。同一项可附带应用自定义格式，只读取 UTF-8 正文。隐私、临时、自动生成及宿主回写标记会阻止入库。文件、系统识别的图片及多 item 不回退为文本。每条历史文本最多 1 MiB，每个插件的私有索引最多 8 MiB。Launcher 已经支持用户明确粘贴图片作为命令输入，图片历史采集仍待设计。[观察器规格](../superpowers/specs/2026-11-07-macos-clipboard-observer-design.md) · [存储规格](../superpowers/specs/2026-11-07-macos-clipboard-storage-design.md)

宿主测试构建另有独立的 PNG 入站验收候选。它只观察自己创建的唯一命名测试板，需要显式启动；停止会使排队事件失效。只接受单 item、唯一 `public.png`，输入最多 8 MiB，最长边 4096、总计最多 1600 万像素，拒绝动画。解码后用 Windows 历史算法生成 RGBA 指纹、宿主私有 PNG（最多 10 MiB）与最长边 256 的缩略图。原始编码元数据不参与输出。结果仅在内存中供宿主验收；普通收集器和插件历史列表仍只处理文本。独立测试入口为 `cargo test --manifest-path src-tauri/Cargo.toml --lib macos_png_candidate`。有 pasteboard 服务时可另加 `-- --ignored` 验证命名板。

PNG 测试仓在独立的 `clipboard-history-png-qa-v1/<pluginId>` 命名空间使用单次原子替换。每插件最多 50 条、索引与图片合计最多 8 MiB（含 Base64 编码），单张规范化 PNG 最多 4 MiB。超总预算淘汰最旧条目。重复图片保留 ID 与首次时间并置顶。在同一 QA 目录关闭、重开可保留数据；显式完全清理只删除指定插件的 QA 仓，需要先关闭收集器与仓库。原图仅在宿主私有索引内，单条摘要复用 Windows SDK 的 Image 类型。可运行 `cargo test --manifest-path src-tauri/Cargo.toml --lib macos_png_store`，另加 `-- --ignored` 验证唯一命名板→存储→重开链路。普通文本目录与卸载流程仍遵循原合同。

测试构建的只读 Panel 列表可以通过现有文档和插件读取授权打开该插件的 PNG 仓。每张供 Panel 展示的 PNG 缩略图最多 24 KiB，Base64 最多 32 KiB；50 条合计最多 1600 KiB Base64，其余空间容纳公开字段与 JSON 信封。现有文本摘要最多 120 个 Unicode 标量，以 JSON 最宽的转义计算也低于一张图片的行预算。完整的 50 条真实回复测试覆盖 49 张高熵图；非空查询按 Windows 语义排除图片。生产 Panel 的 2 MiB 回复上限保持不变。

正式接入前须在普通宿主验证下述混合仓迁移、保留旧文本 ID 和 revision，并验收去重、删除、复制、粘贴、变更通知和完整卸载。测试绑定可另外启用显式复制。原版历史页面传递记录 ID，宿主在已有复制授权和当前页面绑定下，从该插件的私有仓读原 PNG。宿主先准备一项 PNG、TIFF 与内部写入标记，再向专用命名板单次发布。准备期间授权、文档、板或记录变化会终止写入；清空板之后的系统写入异常只能报告未确认，无法保证恢复先前内容。此测试不触发跨应用粘贴。真实 AppKit 用例为 `reference_clipboard_panel_copies_reopened_png_to_private_board`（`macos-plugin-runtime-acceptance` 构建，显式 `--ignored`）。普通宿主继续使用原文本仓。

另有仅供测试的混合仓 `clipboard-history-mixed-qa-v2/<pluginId>`。首次导入借用已授权、已持锁的 schema 1 文本仓，保留所有原 ID、首次时间（含旧版允许的非 RFC3339 值）、排序、revision 与两个分配计数，一次原子提交到独立位置。迁移不淘汰记录。已有有效 v2 时直接复用；无法验证任一必要索引时报告失败。新捕获共用 Windows 历史去重、排序和 ID 分配逻辑，图文合计 50 项、整个索引含编码原图最多 8 MiB。新捕获超预算时优先淘汰最旧项；原图单条 4 MiB，文本单条 1 MiB。宿主按记录类型查找原文或 PNG，SDK 图片摘要只携带展示缩略图。撤销并重新授予后旧访问令牌失效。回归入口为 `cargo test --manifest-path src-tauri/Cargo.toml --lib macos_mixed_store`。

测试构建中的真实 Panel Endpoint 可从同一已授权混合仓列出、复制、删除及清空记录。已有文本与新 PNG 共用 ID 空间；按 ID 复制时由宿主决定写入文本或 PNG/TIFF，原文与原图均不经过 JavaScript。删除生效后或清空时发布新的 revision 并通知同一权限会话，重复删除缺失 ID 保持 revision。绑定复核文档、读取和独立复制授权。验收用例 `reference_panel_mixed_history_lists_copies_and_mutates_one_authorized_store` 经过真实 op6/12/37/38，以一条迁移文本和 49 张高熵图片核对完整 JSON、过滤、命名板内容和变更回调。运行时加 `--features macos-plugin-runtime-acceptance` 和 `-- --ignored`。测试中的同一服务、插件与读取授权周期共享一个混合仓实例。保留卸载会排空旧访问，重装可恢复原记录。完整卸载沿用管理器的持久清理收据，先排空已准入的写入，再清理这个插件的文本、独立 PNG 和混合测试目录；遇到占用或异常文件可在重开管理器后显式重试。普通发行版依旧只清理已启用的文本历史命名空间。测试入口为 `management_retain_then_purge_retires_mixed_owners_and_retries_only_the_target`；专用命名板及在途写入测试为 `management_mixed_purge_drains_admitted_named_png_before_removal`（显式 `--ignored`）。系统通用板、原应用粘贴与普通宿主混合历史仍待验收。

若扩充图片历史，需先决定可接收的原生类型、混合格式的选择规则、尺寸与解码预算、缩略图上限及原图的私有存储与清理策略。文件历史还需决定哪些文件 URL 可接受、如何保持用户授予的访问范围、文件移动或删除后的行为，以及向插件公开的摘要字段。完整路径只能在批准的宿主访问范围内处理。两者都需定义旧索引迁移、撤权、保留卸载与完全卸载的行为。

验收先使用独立命名的 NSPasteboard、合成图片及临时文件，核对类型识别、大小边界、索引重开、跨插件隔离和完整卸载。图片需验证透明度、方向和派生预览；文件需覆盖多项、移动、删除及符号链接替换，核对插件摘要与日志均无私有路径。取得明确授权后，再在签名 App 上用专门的桌面测试资料验证 Finder 复制、原窗口恢复、单次粘贴和撤权。上述结果单独计入图片或文件历史。

以 Windows 0.22 原归档运行 `node scripts/verify-macos-plugin-archives.mjs --service-abi` 可核对服务 ABI。独立 HTTPS 手测包由 `node scripts/prepare-macos-https-acceptance.mjs` 生成。

签名验收分支可从开发目录导入 `tests/fixtures/public-plugins/macos-youdao`，授权后使用 `/qa-macos-youdao` 提交英文。自动测试使用同一清单与入口、合成钥匙串和传输，覆盖正常结果、去除供应方额外字段、撤销后复制失效及在途晚回复。真实供应方、真实钥匙串及签名系统往返待实测。

图片主结果验收代码已接通 Launcher 的显式命令选择、签名服务 ABI 和宿主百度 OCR。只有当前宿主能运行的已安装主结果命令才显示识别按钮。插件收到独立于展示 ID 的请求引用、尺寸及字节数，宿主从确认的原图产生上传表单。测试使用合成 HTTPS/钥匙串核对识别结果、上下文撤销及复制准入。Mac 基线版本 0.19 低于 `image.ocr` 所需的 0.20；冻结 Windows OCR 1.1.0 另要求 0.22、Windows 平台及 Panel。此路径当前没有可在普通 Mac 安装和执行的正式 OCR 包。

Panel 签名候选还包含独立 WKWebView 的私有资源与消息适配。内容控制器处理资源、ready、定向更新、ACK 和已授权文档的剪贴板历史文本查询，供应链输入来自确认的安装快照。Rust 已用固定参考包复核回调及失效，JavaScript 已用隔离文档复核更新时序。原生媒体证明类型尚无生产构造入口；真实 WK 页面加载、静音及焦点仍待单独验收。历史查询在有界后台工作线程借用收集器已授权的同一存储实例，按全文筛选并只返回摘要。存储发生变更时单独唤醒对应文档的订阅者。已用临时数据核对收集中查询、撤权、跨插件隔离、过期回复与缓存修订。原版剪贴板历史 1.2.1 的 HTML 和两个 ES 模块已在 jsdom 中核对首次 Ready/ACK、首行和后续变更。候选支持清单声明的宿主按键、内容操作菜单以及向当前启动器发布有序状态。参考包选中记录后按 Enter 可经私有端口发起显式复制。宿主在提交系统写入前再次检查文档和独立复制授权；自动验收使用合成写入替身。生产收集器启动、真实剪贴板与键盘焦点、WK 显示尚待验收。

签名验收分支的受控 HTTPS 支持已授权的 Bearer 引用。两个 Windows 参考包 `auth-check`、`demo-credentials` 的原始 Runtime 已通过服务 ABI、测试 Keychain 与离线 HTTPS 验证。测试使用显式声明 Mac 的临时安装清单。安装确认列出每个引用的密钥设置与目标域，改变绑定需要重新授权。真实签名通道和供应方仍待手验。

两个源树有 16 个相同插件 ID，其中 12 个清单仅有显示名称差异，4 个包的 HTML 标题也有差异。剪贴板历史、笔记和番茄钟的包文件完全一致。Mac 样例中的翻译为 1.4.3，Windows 基线为 1.5.0；Windows 的 OCR 1.1.0 尚未进入 Mac 样例目录，Mac 仍有历史 note。包版本及显示文本的差异与上表的宿主能力分别核对。

## 历史记录

2026-11-10 核对了仓库中的 17 个参考插件。CLI 以 Windows 为目标接受 17 个，以 macOS 为目标接受 4 个，其余 13 个返回 `PLATFORM_INCOMPATIBLE`。macOS 宿主管理器对实际包目录的安装预览接受 3 个，拒绝 14 个。双端生产宿主同包通过数为 **0 / 17**。

| 参考插件（省略 `com.uipilot.`） | CLI 接受的目标 | macOS 管理器 | 生产验收所需能力或操作 |
| --- | --- | --- | --- |
| auth-check | Windows | 拒绝 | 受控 HTTPS、插件秘密引用与认证状态 |
| clipboard-history | Windows | 拒绝 | 面板、读取与复制历史 |
| demo-credentials | Windows | 拒绝 | 受控 HTTPS、插件秘密引用 |
| demo-http | Windows | 拒绝 | HTTPS 白名单及拒绝路径 |
| demo-multi | Windows、macOS | 可预览 | 实时、提交、共享存储。已有 macOS 诊断证据 |
| demo-panel | Windows | 拒绝 | 面板、键盘焦点和导航 |
| demo-recovery | Windows | 拒绝 | 激活失败及恢复 |
| demo-return | Windows、macOS | 可预览 | 主结果、复制授权及撤销。已有 macOS 诊断证据 |
| demo-settings | Windows、macOS | 可预览 | 设置、重启恢复、兼容升级。已有 macOS 诊断证据 |
| demo-win | Windows | 拒绝 | 独立窗口、延迟通知 |
| json-workbench | Windows | 拒绝 | 独立窗口、受控文件读取 |
| note | Windows、macOS | 拒绝 | 独立窗口隔离、写入与重开读回 |
| notes | Windows | 拒绝 | 面板、笔记保存与恢复 |
| pomodoro | Windows | 拒绝 | 独立窗口、计时器、通知 |
| templates | Windows | 拒绝 | 面板、模板保存、恢复和调用 |
| text-snippet | Windows | 拒绝 | 复制、打开 URL、受控粘贴 |
| translate | Windows | 拒绝 | 面板、选区、受控 HTTPS、宿主凭据、语音与复制 |

CLI 检查由 `npm run verify:local` 的 `reference package validation` 阶段执行。macOS 安装预览使用 `cargo test --locked --offline --manifest-path src-tauri/Cargo.toml --lib --features macos-find-preview,macos-login-item-preview tracked_reference_packages_respect_the_current_management_boundary`。两个入口都读取仓库中的参考插件目录。

三个主结果插件与一份兼容升级归档由 `scripts/verify-macos-plugin-archives.mjs` 记录 SHA-256 和 macOS 诊断结果。Windows 侧使用同一份报告和归档，入口为 `scripts/verify-windows-plugin-archives.mjs`。Windows 归档管理验证已通过；2026-11-13 用户在 Windows ARM64 虚拟机内使用 x64 安装包，完成上述三个主结果插件的安装、运行、设置、升级、启停、命令改名与收藏、权限撤销和恢复验收。macOS 同包真实 QuickJS 诊断已通过，但生产执行仍关闭，双端生产宿主同包通过数仍为 0 / 17。详细包哈希和手工结果见 `docs/releases/2026-11-06-desktop-port-device-checks.md`。旧插件另行验收。


2026-11-14 Mac 管理人工验收补充：`demo-settings` 安装、普通设置保存/重启恢复和 1.0.1 兼容升级保留设置已通过；`demo-multi` 的命令目录、独立收藏、改名及恢复默认、重启保留、名称冲突/格式拒绝已通过。设置图钉、统一底栏提示也已实测。以上是管理能力证据，Mac 生产 Runtime 仍关闭，不增加双端生产运行通过数。候选 `b77d3e4` 的命令设置直达入口待人工验证，详情见设备验收记录。

2026-11-14 模块加载补充：安装快照模块图与真实 QuickJS 诊断共用包路径规则，43 个模块、Unicode/空格路径、循环/live binding、re-export/TLA、源码目录替换隔离与失败后恢复通过。初始化容量单独计入，原 RPC 限额、重复键拒绝与进程取消回收保留；三个示例加兼容升级归档诊断回归通过。具体证据见[模块图计划](../superpowers/plans/2026-11-14-macos-runtime-module-graph.md)。生产运行、签名身份和 OS 沙箱不由此证明，仍为 0 / 17。

2026-11-14 管理接线补充：候选 `4be2d92` 增加 Mac 列表直接启停整个插件；自动验证覆盖多命令包停用/重开/恢复时命令名称、独立收藏、普通设置及撤回权限均保留。列表开关、目录同步与重启的实机检查已安排为下一人工节点，尚未验收。生产 Runtime 继续关闭，双端运行通过数不变。

上述管理候选的后续人工结果：用户确认列表启停、upper/lower 目录同步和独立星标、详情直达与开关状态一致、停用重启保持、已撤回权限在启停和重启后不恢复。9b1540a 修复保存后丢焦点，用户确认复测通过；普通设置示例原问候文本仍保留。进一步主题测试按用户要求暂缓。这些是管理配置验收，不增加双端生产运行通过数。

2026-11-23：已安装插件可从详情重新选择开发目录更新。宿主核对新快照的插件 ID，错选后可重新选择，匹配后仍需确认替换。Mac 主结果调度和 Windows 调度共用命令截止时间，live 为 5 秒，submit 为 30 秒。QuickJS 包入口执行、模块装载及普通设置和私有存储接口已提取到 `src-tauri/plugin-runtime-engine`，三个实际包与兼容升级包的 Mac 诊断均由真实 helper 链接此库。诊断进程独立设有更短的引擎预算。签名 XPC 服务接线、系统沙箱验证及生产插件运行仍待完成。

2026-11-23 密钥状态：Mac 插件详情可显式检查已声明 secret 的状态，插件可通过 `settings.isSecretConfigured(key)` 读取布尔值。管理页查询在锁外执行，返回前复核会话与清单修订；Runtime 每次调用和回复使用原请求的租约。原生适配只按确切插件地址检查 Keychain 项是否存在，不请求密码数据，访问失败显示为无法确认。已用注入后端验证管理、Keychain 调用参数与真实 QuickJS 往返。用户 Keychain 原生访问、管理写入/删除和签名服务执行尚待验收。

2026-11-23 后续增量：Mac 安装详情支持为当前清单声明的 secret 显式设置或确认清除。写入前持久推进清单修订和插件 generation、退休旧请求，跨窗口重置维持写入预留，Keychain 修改在管理锁外执行。保留数据卸载会保留钥匙串中的值；升级移除声明后无法查询该 key。清单仅持久记录曾触及的 key，供后续按准确地址清理。合成后端和临时安装目录覆盖保存/清除、兼容升级、保留卸载与重装、窗口重置及在途写入。完全清除卸载与真实钥匙串读写另行验收。

2026-11-23 完全卸载：移除对话框默认保留私有数据，勾选“同时清除私有存储和钥匙串密钥”后才可确认全部卸载。宿主先持久记录清理待办，停用包并清空授权，再删除该插件已声明或历史记录中的确切 Keychain 地址与私有数据文件，最后移除安装记录。失败或关窗后可从待清理详情显式重试；重启不会自动清理或恢复运行。临时数据测试覆盖升级移除的旧密钥、部分失败后重启、拒绝替换后的链接文件及保留其他插件数据；界面测试覆盖详情切换时旧确认失效和重复点击。实机 Keychain 验收仍待签名条件。

Mac 私有 Panel 候选的分享接收端使用已安装清单的 receiver 声明和宿主选定的文档。初始请求完成 ACK 后，接收端才能领取一次不可变文本，回执绑定该请求及 transferId。异步接收回调按拒绝处理。该部分已做离线桥接验证，普通 Mac 版尚无可验收的原生分享界面。

来源 Panel 的宿主快照入口仅接受已确认请求，可读取保留空白和换行的 text/plain，支持上限 16 KiB。宿主在工作线程核对文档归属后才创建接收者清单。接收端等待当前异步 Ready 成功再领取，替代、关闭或初始化失败会丢弃旧交付。测试使用合成文本和隔离桥。

签名候选中的可信 Panel 控制器支持原生单接收者选择表。表单只接收清单元数据，显示不兼容原因，允许取消；用户明确选中后，宿主复验来源请求并返回绑定目标的打开许可。关闭来源、取消和故障会释放仍在选择中的文本。实际桌面的打开、焦点、键盘和选中目标的冷启动仍须通过 WK 媒体门槛后验收。

QuickJS 服务内核现可独立调度受限的 onPanelAction。冻结 Windows OCR 1.1.0 的原 Runtime 和 providers 模块已通过该服务入口，测试用请求专属图片引用和离线百度回包校验保留换行的识别结果。该测试未经过真实 XPC 或生产 Panel。

OCR 1.1.0 原始页面已在 DOM 测试里通过 Mac 私有桥显示和清除图片预览。候选 Panel 可从 Launcher 确认态接收同一份原图、预览，到新会话后使用独立展示 ID；初始 Ready 后送达图片，清图或关闭使旧 OCR 引用失效。真实 WK、系统剪贴板、供应商和整包生产执行仍待实机验收。

Panel.request 已从私有 WK 消息处理器接至已安装 Runtime 的独立 Panel action 入口。隔离验收使用冻结 OCR 清单、Runtime、合成图片和临时凭据，经真实服务 ABI 调用固定百度代理；并发请求返回 Busy，换图或关闭丢弃迟到结果。实际包仍受 Windows-only、0.22 版本及正式媒体/签名条件限制。

来源的 ⌘K 操作菜单可进入候选宿主原生选择器；选择器支持按接收者或插件名搜索与键盘取消。可信选择只返回单个目标，宿主用其真实 onCommand 初始化，再将同一打开许可、初始更新与新文档绑定。原 OCR 来源菜单、原翻译 Runtime 的存储读取和目标 ACK 后单次领取通过独立夹具；系统用户手势、焦点和真实窗口呈现仍待原生验收。

独立 Window 的服务内核已通过原 JSON 工作台 Runtime 的初始化、格式化、保存、修订冲突和重新读取。Mac 本地文本读取器与 Windows 共用 8192 字节、严格 UTF-8、BOM 和 NUL 合同，临时目录验收通过。服务测试注入私有存储，这两项本身不代表普通版能打开插件窗口。

独立 Window 候选使用单独的原点和私有接口，共用已校验的安装资源、主 frame 与媒体证明。已验证 demo-win 和 JSON 工作台原页面的更新/ACK，以及工作台导入和取消。原生文档测试覆盖共享 5 MiB 存储、替换后重读、读取所选合成文件、旧请求不恢复焦点或交付内容。普通版尚不提供这些 Windows-only 安装入口。

普通 Mac 设置的插件详情可查看脱敏诊断并复制预览快照。同版本“重新载入”按已安装插件标识、版本和清单修订重新选择开发目录，预览新增权限。普通版报告 runtimeNotReady 并保留原安装、设置与修订。签名验收构建可向独立服务送交确认时的资源图作只读就绪检查；测试端口已验证模块装载、onCommand 导出和提交后的修订更新，真实双端签名仍待验证。

签名候选的普通归档和开发目录在首次安装、替换及停用状态下升级时，也要通过同一项只读检查。用户确认新增权限后，服务装载预览固定的模块图并检查清单所需导出。缺少服务、超时或导出无效时，诊断记录对应的 Prepare 或 Replace、Readiness 和 NotAttempted，已安装版本及配置继续保留。普通 0.19 宿主继续支持静态安装。

签名候选按插件当前代际统计最近五分钟内的运行故障。有效执行成功会清空计数，累计三次会原子保存停用状态和 runtimeUnavailable；替换包保留故障、原授权与兼容配置。设置显示“运行故障，已停用”，选择“重新启用”时确认已安装模块就绪。服务区分插件模块或处理函数异常与宿主调用、传输和会话失效；后者不计入故障。Mac 签名候选还接受当前请求的 CPU 超时证明。模块或处理函数占用 QuickJS 执行且被原始截止时间中断时，服务返回固定超时状态。宿主以同一绝对截止时间关闭数据接口与普通结果，只为这项状态预留 250 毫秒以确认正常进程退出。若所有者已变更、宿主回调阻塞至超时、服务无响应，或未及时取得退出证明，此次超时不计入插件故障。真实双端签名及原生媒体隔离仍待验收。

Window.request 已从独立文档按该安装清单、授权和当前 ACK 路由到签名候选的 Window action。隔离测试从 Window 原生端口调用未改的 JSON 工作台 Runtime，验证格式化、保存和冲突。真实签名传输与可见 WK 窗口仍待验收。

签名验收宿主可从普通归档入口导入显式声明 macOS 的 JSON 工作台验收包。该清单仅包含一个 submit Window 命令、Window Runtime 动作、`ui.window` 与 `files.openText`。安装需明确同意两项权限，重开时复核安装快照；用户可单独撤销文件访问。搜索及快捷键仍不提供可执行窗口入口，设置会显示媒体隔离待验。测试覆盖冻结 Windows 1.1.1 全部四个资源、取消与拒绝、重开和撤权，经受控文档验证格式化动作。官方 Windows-only 包与普通 Mac 导入策略保持原约束。

Window 完成 ACK 后按插件和安装代际保持会话。隔离测试让两个 Window 同时执行 Runtime 动作，撤销、重新授予、停用及移除其中一个插件，另一个仍可完成在途动作、访问私有存储并发起下一次请求。库存损坏会关闭所有文档。Windows-only Window 包在这里通过固定安装快照验收，正常包准入与原生媒体证明仍单独设闸。

独立窗口候选从已安装快照运行 onCommand，按同一修订创建文档。JSON 工作台通过真实内核保存再打开后恢复了原文和修订。原生 NSWindow 在文档完成 ACK 后显示；关闭、替换或撤销会退役文档。可见窗口和系统选取器仍待独立媒体证明与人工验证。

Window 请求使用按插件独立的宿主数据会话并共享原私有存储。双文档测试在 A 的处理器写入标记后保持运行，A 重入返回 Busy，B 可初始化并完成动作；关闭 A 后 B 仍可继续。此项通过测试端口同时运行两个真实引擎。XPC 候选维持每个服务进程只执行一个请求、终止后才发布的限制；两个真实签名服务并行执行尚未证明。

宿主候选可把已授权插件的即时消息和进程内延时消息写入普通 Mac 消息页。原 demo-win 的 onCommand 已经真实服务内核注册 10 秒提醒，隔离时钟推进后只投递一次，撤权后丢弃后续提醒。系统通知仅在用户已经授权时尝试显示；离线测试未显示系统通知。Windows-only 包的普通版准入保持关闭。

Pomodoro 原窗口和 Runtime 已在候选链路离线覆盖开始、暂停、继续、关闭窗口后继续计时、到期消息和重新打开。Mac 使用 mach_continuous_time，并用注入时钟跨过休眠时长验证只领取一次，未实际休眠。计时器使用封装自安装快照的固定 PCM WAV，插件窗口不能读取该文件；候选宿主通过 AVAudioPlayer 循环播放。原包测试把同一份固定 WAV 交给注入扬声器，并验证主窗口重新获得焦点后停止。真实扬声器、音量和设备切换待人工验收。

OCR/翻译 Panel 的显式复制已接到候选文档桥。原 OCR 页面点击复制后保留换行及 emoji。隔离宿主测试覆盖精确授权、16 KiB 边界和系统写入前文档失效，未改写系统剪贴板。真实签名、WK 媒体及 GUI 仍待验。

翻译 Panel 可通过私有会话请求系统已有的 Apple 本地声音，播放、停止、查询及订阅状态沿用 Windows 的会话与撤权合同。原 1.4.3 与冻结 Windows 1.5.0 页面均以注入的声音目录和播放端口实测复制、朗读、停止；宿主测试验证排队期间撤权、播放期间撤权和旧会话隔离。未发声、未列出测试人员的声音，真实设备表现待验。

text-snippet 1.2.0 的原始 Runtime 已通过候选启动器验证四类动作菜单、默认复制、保存后刷新、读取已存片段，以及在独立验证 URL 和授权后交给默认浏览器的路径。测试只使用注入剪贴板和浏览器。查询、文档或授权过期后不可再用旧动作 ID。原包的粘贴动作仍报告没有可返回的目标应用。签名候选允许具有明确 macOS 声明、仅主结果且权限至多为 clipboard.write / url.open 的动作包正常导入、逐项授权、撤权和重开。Windows-only 发布包的平台声明保持原样。

划词翻译候选路径在显式宿主操作时绑定前台应用、AX 窗口和焦点控件，并仅在获得 selection.read / ui.panel 后读取本次选区。它仅使用已获授权的 AX，不请求系统授权，不有意触发临时复制。测试以合成目标向原翻译 Runtime 和私有 Panel 交付完整选区，并覆盖空选区、大小、焦点替换和过期。Panel 的全局快捷键仍待原生媒体闸门和正式宿主注册，未读取用户选区。

2026-11-24 补验。普通 Mac 的通用设置可录制、清除划词翻译组合键并检查与宿主已有快捷键的冲突。尚无通过媒体及生产门槛的翻译面板，取词快捷键显示为暂停。选区候选读取明确手势时的外部 AX 目标，仅使用有效授权，原样交付最多 8 KiB 的 UTF-8 文本。未访问个人选区。

Notes 原页面在专用测试中创建笔记、关闭后重新打开并读回。安装快照上的 Panel 与同插件 Runtime、Window 共用 5 MiB 私有存储；替换文档后旧调用失效。原剪贴板历史页面已覆盖删除、清空与修订更新。签名候选按显式读取授权启动文本收集器，与 Panel 共用同一份存储。系统通用剪贴板尚待人工验证。图片和文件历史另行验收。独立 Window 的 SDK close 仅关闭发起调用的文档。

当前 SDK 的 `onPanelAction`、`onWindowAction` 和 `onAction` 与 `onCommand` 共用上下文类型。执行回调时 Windows 提供 `windows`，Mac 提供 `macos`。可以安装或运行哪些能力仍由插件清单、宿主模式和权限控制。

签名候选可通过正常归档入口安装显式声明 macOS 的 text-snippet 验收包。1.1.0 与 1.2.0 验收包分别采用对应 Windows 版本的原始 Runtime，升级需单独同意新增的 `clipboard.paste`。复制、运行时保存、打开链接与粘贴共享宿主结果句柄；插件无法自选目标或按键。领取粘贴后，写入、激活及投递仍需同一库存修订有效。隐藏启动器保留这一次授权，撤权后重新授权也不能恢复旧收据。普通 Mac 导入和已发布 Windows 包的平台声明保持原约束。真实系统授权和跨应用文字插入待人工验收。

text-snippet 的原包 Runtime 生成的 pasteText 动作已通过私有结果句柄进入候选宿主；合成目标测试验证领取前可重试、领取后消耗同批动作及单次提交顺序。原生适配仅在当前安装有相关授权时绑定显示前的外部应用、窗口、元素；等待触发键释放后校验当前主窗、剪贴板写入标记及序号，返回原应用后仅向绑定 PID 提交固定的 Command+V。测试用内存剪贴板、未向任何应用发送输入。Windows-only 清单未放宽；真实布局、授权、原应用恢复、系统提交以及最终文字插入尚待人工验收。

### CEF renderer 专用签名包预检

普通版不包含 CEF。`macos-plugin-renderer-acceptance` 启用无界面的签名预检，以及空白页、固定媒体页和 Templates 首次呈现三个诊断入口。使用仓库原有的 arm64 Mac 构建命令创建 UI App 时，在 Tauri build 参数中追加 `--features macos-plugin-renderer-acceptance`。要组合既有 XPC，构建时使用 `--features macos-plugin-renderer-acceptance,macos-plugin-runtime-acceptance`，先按原 XPC 流程将已经启用 Hardened Runtime 的宿主组装为 XPC 候选。既有 XPC 必须已按该宿主配置和签名团队签好。

在签名机运行以下命令。参数分别是上述 App、一个尚不存在的目标、来自官方的 CEF 158.0.3 macOS arm64 minimal 归档和受信任 CMake。脚本需要 Python 3.11+、Apple CLT 和可用的签名身份。SHA‑1 参数标识本地签名证书；归档字节单独按固定 SHA‑256 验证。

```sh
python3 scripts/stage-macos-plugin-renderer.py "$source_app" "$new_app" "$official_cef_archive" "$cmake" --identity "$certificate_sha1"
"$new_app/Contents/MacOS/UiPilot_tools" --plugin-renderer-preflight
```

预检校验宿主、独立 browser、官方版本化 framework、三个动态库、五个 helper 和存在时的 XPC。先校验规范路径、角色签名 ID、Hardened Runtime、权限和 deep/strict 密封，再逐项检查 Apple 签名要求及与宿主相同的团队。Renderer 和 GPU helper 各仅有 allow-jit；其他 CEF 角色无 entitlement。宿主保留原空权限或书签能力，已有 XPC 保留原签名和 app-sandbox。官方签名建议见 [CEF code signing](https://github.com/chromiumembedded/cef/blob/8c29be2/docs/code_signing.md) 和 [Apple Hardened Runtime](https://developer.apple.com/documentation/security/hardened-runtime)。

有效签名及所有检查通过时约定返回 0 / `eligibleNotStarted`。普通版返回 2 / `acceptanceBuildRequired`；结构或角色错误返回 3 / `invalidRendererBundle`；完整临时签名包返回 3 / `blockedSigningIdentity`。四种结果均为 `rendererStarts:0`。使用 `--identity -` 可制作临时签名控制包，运行 `python3 scripts/test-stage-macos-plugin-renderer.py "$new_app"` 验证负例。staging 仅修改新副本，在发布路径上使用原子排他重命名；不会执行任何嵌套 CEF 程序。

在有效 Apple 签名的验收包上，单独运行以下命令可测试固定的空白离屏页。

```sh
"$new_app/Contents/MacOS/UiPilot_tools" --plugin-renderer-signed-smoke
```

宿主复用上述静态预检，在独立进程组挂起创建内嵌 browser，核对加载的签名、CodeDirectory 哈希和路径后才恢复执行。browser 校验直接父进程签名，在本次私有目录启动 CEF，并核对假音频输出、禁用网页语音、沙箱启动参数、空白主文档的请求上下文、SOUND BLOCK 与静音状态。正常关闭页面和 CEF 后，它在专用匿名 socket 回送固定标签与本轮 16 字节随机数。宿主只在收到完整回执和 EOF、进程正常退出、专用进程组排空、临时目录删除后返回 0 / `signedBlankRendererClosed`。静态预检后子进程阶段共用 20 秒截止，强制终止后的清理最多另等 1 秒。计数 `rendererStarts` 仅表示获准恢复执行的 browser 数。

普通版返回 2 / `acceptanceBuildRequired`；带额外参数返回 2 / `invalidArguments`；完整临时签名包返回 3 / `blockedSigningIdentity`。以上均为零启动。运行 `python3 scripts/test-macos-renderer-smoke.py` 可用真实本地替身进程复验拒绝、成功、故障及清理。本机没有可用 Apple 签名身份，有效签名包的实际正例待签名机复验。该入口只打开固定空白页，插件页面、物理媒体隔离、系统输入与产品 NativeMediaProof 仍需单独验收。

同一签名候选另支持 `--plugin-renderer-signed-media-smoke`。空白主文档通过上下文、SOUND BLOCK 和原生静音检查后，只放行一次编译入包的固定页面。它的首段脚本验证两个语音合成接口均不存在，启动全零 PCM、零音量 HTMLMedia 和零增益 WebAudio；两次抽样间隔 500 ms，两种时钟都须推进超过 100 ms。宿主要求该轮专用回执、正常退出和进程组排空，才返回 `signedMediaRendererClosed`。普通或临时签名版本的结果与空白测试相同。

运行 `python3 spikes/macos-media-probe/cef/run.py --smoke-client "$official_cef_archive" "$cmake"` 可在独立离屏 CEF 测试 App 中复跑同一控制器和同一页面。此项覆盖页面和原生状态，真实签名宿主入口的正例仍待签名机执行；该测试不能证明物理设备静音或插件页面已获生产准入。

`--plugin-renderer-signed-templates-smoke` 用同一签名宿主、挂起验签、20 秒截止和专用进程组验证 Templates 首次呈现。staging 从仓内冻结的 Windows 提交 `bccecb134ed06e9692a8322be9d8a9b39e03c4a3` 提取原包的 7 个页面资源，编译为内存表；打包机需有该 Git 对象。每轮使用独立 Panel origin，实际响应须有对应 MIME、宿主 CSP、no-store 和 nosniff。原版页面经 document-start Mac SDK 完成 keys.ready、ready、take、ack，主题、筛选词和唯一模板标题符合固定快照后，宿主要求后续 480×320 OSR 帧有可见且不同的像素。验收成功返回 `signedTemplatesRendererClosed`。

```sh
"$new_app/Contents/MacOS/UiPilot_tools" --plugin-renderer-signed-templates-smoke
```

可在独立离屏程序用 `python3 spikes/macos-media-probe/cef/run.py --templates-client "$official_cef_archive" "$cmake"` 复验同一控制器、编译期资源及 SDK helper。该命令覆盖固定首更和渲染，同时回归使用同一 helper 的空白页和固定媒体页。有效 Apple 签名宿主链的正例须在签名机执行。

独立运行 `python3 spikes/macos-media-probe/cef/run.py --templates-endpoint "$official_cef_archive" "$cmake"` 会将上述 TemplatesClient 的四个首更操作交给真实 Rust Panel Endpoint。LauncherRuntime 通过本地服务 ABI 执行冻结的 QuickJS onCommand，临时私有存储初始为空。该程序验收浅色空查询和深色「晨间 QA」的过滤值、原版页面文字和最终帧。缺首更、错误 sessionEpoch 或错误 requestId 均应在交给页面前拒绝，Rust 端不能收到 ACK。此程序使用测试专用的 Windows 样例装入与导航替身。

打包时将 Windows 原包的九个文件写入候选 App 的 `Contents/Resources/UiPilotTemplatesAcceptance.bin`。打包核对冻结 Git 树的完整路径集合、类型、长度和 SHA-256。宿主用目录句柄读取固定资源，逐项核对长度和 SHA-256。资源被截断、附加字节、替换或经链接提供时，预检返回 `invalidTemplatesMaterial` 和 `rendererStarts:0`。页面的资源范围是原包的七个页面文件。运行 `cargo test --manifest-path src-tauri/Cargo.toml --features macos-plugin-renderer-acceptance --bin uipilot frozen_templates_snapshot` 可复验读入快照与文件替换的处理。

**签名 Templates Runtime 首更**。构建宿主时同时启用 `macos-plugin-runtime-acceptance` 和 `macos-plugin-renderer-acceptance`。先将同团队签名的 PluginRuntime.xpc 组装进候选包，再组装 renderer 到新的 App。使用以下命令在签名机验收。

```sh
"$new_app/Contents/MacOS/UiPilot_tools" --plugin-renderer-signed-templates-runtime-smoke
```

此入口要求 CEF 和 XPC 两套签名预检通过。当前 CEF 主文档通过原生静音和上下文检查，原 SDK 按顺序发出 take 后，CEF browser 才从专用 FD3 提交本轮随机数、origin 和请求号。Rust 从宿主已核验的九文件快照取得原样的 onCommand，以固定输入「签名验收」执行。该调用仅能从本轮私有存储读取一次 `templates.catalog-v1`。XPC 调用经对端身份和截止检查，CEF 复核返回的文档身份与更新数据。原页完成 ACK、显示筛选词并交付非空帧后，宿主核对独立终态回执、CEF 正常退出和进程组排空，成功状态为 `signedTemplatesRuntimeRendererClosed`，`rendererStarts` 为 1。会话失效时关闭通道。

可在无签名机运行 `python3 spikes/macos-media-probe/cef/run.py --templates-runtime-client "$official_cef_archive" "$cmake"`，使用相同 CEF 首更控制器和原 QuickJS 服务 ABI 验证正常更新、错误回显、错误请求号、提前 ACK 和断连。另可运行 `python3 scripts/test-macos-renderer-smoke.py` 复验实际挂起的子进程及回执。正式 Apple 签名、launchd XPC 和 CEF 在同一轮贯通仍待签名机验证。

## 公开 SDK 能力边界

以下按 Windows [API v1 合同](../plugin-sdk/public-plugin-v1.md)和[类型声明](../plugin-sdk/uipilot-plugin-api-v1.d.ts)核对。Mac 的归档格式校验、用户授权、正常启动器准入和实际操作分派是四个不同环节。即使 CLI 可验证同一归档，正式签名模式仍会逐次检查已安装清单、当前命令及可用的呈现角色。[Mac 清单准入](../../src-tauri/src/public_plugins/manifest.rs) · [正式 Runtime 分派](../../src-tauri/src/public_plugins/signed_mainresult_macos.rs)

| 能力 | 正常签名入口与本机 QA 的边界 |
| --- | --- |
| 多命令、结果动作 | 正式 MainResult 和本机 QA 采用稳定命令 ID；符合动作清单的 text-snippet 可从结果菜单显式复制、打开 URL、贴回原窗口，或通过 onAction 发布新结果。宿主检查当前结果、一次性动作及各项授权。声明 network.https 的结果动作可经当前请求访问获批域；此组合可同时声明复制或打开 URL。[结果动作宿主](../../src-tauri/src/public_plugins/launcher_actions_macos.rs) · [QA 传输](../../src-tauri/src/public_plugins/xpc_runtime_macos.rs) |
| HTTPS、凭据、企业集成 | 正式 Panel 接受符合 OCR 或翻译契约的权限、端点与服务组合。正式和 QA 均可为单个 submit MainResult 提供获批 HTTPS 目标与按主机绑定的 Bearer 凭据引用。有道翻译的单 submit MainResult 另可按服务授权使用宿主管理的凭据，目标固定为有道 API。原 demo-http、auth-check、demo-credentials 使用离线传输复核请求与撤权；普通 legacy submit Panel/Window 仅组合对应 UI 权限与 network.https 时，onCommand 及已声明的文档动作可使用同一宿主 HTTPS broker。每次请求核对授权域与可选 Bearer 绑定，撤权后旧请求失效。CEF 页面本身仍受原 CSP 限制。仓库的 auth-check 指向 httpbun.com，要求公开测试值，不能作为企业内网、SSO 或客户密钥链路的实测。企业包须逐项核对清单与目标服务。[认证夹具清单](../../examples/public-plugins/com.uipilot.demo-auth-check/package/plugin.json) · [示例目录](../plugin-sdk/plugin-examples.md) |
| 页面入口、静态资源与动作 | 基础 Panel 和独立窗口均可使用清单中的相对 HTML 入口。宿主按已安装快照绑定文档，逐段编码路径；业务专用的权限组合仍按其清单核对。实际 Notes 面板和独立窗口已从含中文、空格、井号和百分号的目录加载相对模块并读回存储。页面快照供给入口 HTML、包内 CSS/JS，排除 Runtime 入口。模块相对加载不等于可以读取任意包资源。正式 Panel 可以为离线 submit 命令转发已声明的 Runtime 动作，也可转发 OCR/翻译组合的动作。离线独立窗口只需 `ui.window` 和 `window.runtimeActions` 即可执行动作，读取用户选择的文本另需 `files.openText`。[快照资源选择](../../src-tauri/src/public_plugins/package_macos.rs) · [CEF 操作分派](../../src-tauri/src/public_plugins/cef_launcher_panel_macos.rs) |
| Runtime 通知 | 单命令 submit MainResult 可单独声明并申请 `notifications.publish`。当前请求可立即发布或登记一次延迟消息；撤权、停用或替换会取消该代待投递消息。归档签名与真实系统横幅另作实机验收。[通知队列](../../src-tauri/src/public_plugins/notifications_macos.rs) |
| 分享、图片、文件 | SDK 的分享接收类型为 `text/plain`。正式入口核对来源和接收角色，可验证 OCR 文本送入翻译；普通离线 Panel 也能声明文本分享，并可按需单独申请写剪贴板、朗读或两项。每次操作复核当前文档与对应授权。发送与接收分别鉴权，接收者只可领取当前传输。图片随当前 OCR 请求交付；文件通过当前独立 Window 的 `files.openText` 选择器读取授权文本，需相应 Window 动作声明。历史面板的文件列表则受单独的目录授权约束。以上均不授予页面通用文件路径或图片读取权。[清单与角色](../../src-tauri/src/public_plugins/manifest.rs) · [文档分派](../../src-tauri/src/public_plugins/cef_launcher_panel_macos.rs) |

**签名机验收**应在同团队正式包里核对宿主、XPC、CEF 角色、正常启动器文档回执与撤权，并用明确授权的服务账户另验在线 OCR/翻译及钥匙串。跨应用 AX 选区、贴回目标和系统选择器需要实机授权与焦点条件。证书可用于验证已经实现的路径；其他混合网络权限组合须按实际清单核对。
