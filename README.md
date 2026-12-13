# UiPilot

UiPilot 是 Windows x64 和 Apple Silicon 上的桌面启动器。当前源码版本为 0.22.0。宿主使用 Tauri 2、React 和 Rust，公开插件使用 v1 Runtime / Panel / Window API。

## Apple Silicon 开发

Apple Silicon 内测包已在 M1 Pro / macOS 15.7.4 上验证从 DMG 安装、快捷键唤起与输入；核心启动器已验证应用搜索、启动和激活。按本轮安排跳过更高系统和更新芯片的实机测试。Windows 提供公开插件宿主。Mac 的普通构建支持插件管理，本机专用验收构建可从启动器运行 Return、Panel 和 Window。构建与签名条件见[本机插件验收说明](docs/testing/macos-local-plugin-qa.md)。详见[设备验收记录](docs/releases/2026-11-06-desktop-port-device-checks.md)和[插件兼容性说明](docs/plugin-sdk/public-plugin-developer-guide.md#windows-与-macos-兼容性)。

双端维护从同一 Git 提交选择宿主与插件版本。Windows 宿主内置文字识别（`/ocr`）和翻译（`/translate`），可在设置的插件列表中管理这两项内置功能，在「密钥配置」配置百度 OCR 和有道翻译。Mac 通过公开插件使用 OCR 和翻译。Notes、剪贴板历史和番茄钟在两个平台使用同一份插件归档。当前候选的覆盖范围和实机待验项见[双端验收记录](docs/testing/macos-public-plugin-coverage.md)，打包和 CI 入口见[发布说明](docs/packaging-tool.md)。

在 arm64 的 Node 22 环境运行 `npm ci`，再运行 `npm run dev` 预览前端，或用 `npm run build` 检查 TypeScript 并构建页面。Mac 原生入口为 `npm run tauri -- dev`，要求 aarch64-apple-darwin Rust 1.96.1 和 macOS SDK。Mac 核心宿主与前端已可一起打包。内部测试包使用本机临时签名：

```sh
npm run tauri -- build --target aarch64-apple-darwin --bundles app,dmg --config src-tauri/tauri.macos-internal.conf.json -- --locked
node scripts/verify-macos-bundle.mjs
```

校验脚本只读挂载本次 DMG，检查签名、arm64 架构、最低系统版本及资源，并输出 SHA-256。内部包用于本机测试；公开发布另需 Developer ID 签名与公证。前端预览不覆盖原生快捷键、窗口焦点或 IPC。

### 文件搜索预览

内部 Apple Silicon 文件搜索预览包可在主窗口输入 `/find 文件名` 并回车。默认搜索公共字体目录和本机共享目录 `/Users/Shared` 中已被 Spotlight 索引且允许读取的项目。要搜索本地「文稿」，点击「授权并记住文稿」，在系统窗口选中当前账户的「文稿」文件夹并确认。Find 会用原关键词重新搜索，包括子目录。显示「停止并忘记文稿」即表示授权已保存；退出并重新打开同一个安装包，首次搜索会自动恢复。点击该按钮可移除保存的授权。若只需本次使用，在 ⌘K 操作菜单中选择「仅本次搜索文稿」。

选中文件行后按回车可在 Finder 中定位文件，选中文件夹则会打开它。支持的普通文档另有「打开文件」操作。正式目标是免配置搜索系统已索引、UiPilot 可访问的本地文件。全系统范围仍待签名身份与系统隐私授权验收，常规构建继续关闭 Find。

使用以下命令构建并验证支持记住文稿的内部包。只有主程序携带应用专属书签权限。更换签名或安装新版本后可能需要重新授权。发布状态与测试边界见[文件搜索设计](docs/superpowers/specs/2026-11-06-macos-file-search-design.md)。

```sh
npm run tauri -- build --features macos-find-preview --target aarch64-apple-darwin --bundles app,dmg --config src-tauri/tauri.macos-internal.conf.json --config src-tauri/tauri.macos-find-documents.conf.json -- --locked --no-default-features
node scripts/verify-macos-bundle.mjs --documents
```

## 工具链与开发

安装 Node.js 22 LTS（CLI 最低要求 Node 20）、npm、Rust stable / Cargo、Windows MSVC C++ 构建工具与 WebView2。首次准备依赖运行 `npm ci`；Rust 离线验证需要本地已有 Cargo 依赖缓存。验证不会下载依赖或修复生成文件。

```powershell
npm run dev:vite   # 仅浏览器前端预览
npm run dev        # Windows 完整开发入口（检查 Everything 运行条件并启动 Tauri）
npm run build      # TypeScript 检查与 Vite 构建
npm run tauri -- build # 原生应用构建
```

完整开发入口需要已准备的 Everything.exe 及可用服务；请参阅 `scripts/dev-with-everything.ps1`。验证不安装或修改服务。安装器构建入口为 `npm run build:managed-everything`，其系统与 VM 验收独立进行。

## 从 main 构建桌面主程序与插件

在仓库根目录使用 Python 3.10+、Node.js 22+，首次构建或更新依赖锁文件后先运行 `npm ci --include=dev`。以下命令在 macOS 用 `python3`，Windows 用 `python`。

在终端运行 `uv run scripts/build-desktop.py` 进入菜单，Windows 也可运行或双击 `Pack.cmd`。用 ↑ / ↓ 切换目标，回车确认，Esc 退出。主程序菜单默认选择「测试版」：自动使用当前版本和构建当天日期，例如 `0.23.4_test_26.12.13`，不询问版本号。「正式版」和 Windows 专有的「正式版 Setup 包」显示当前版本，回车沿用，或输入新的三段版本号。版本覆盖仅作用于本次产物，不改写仓库版本文件。测试版与正式版均使用 Release 编译，沿用已有平台签名流程；Windows 测试版和正式版交付可解压运行的程序 ZIP，Setup 交付安装器。随后选择复用截图组件或从本机源码重编。插件菜单支持回车多选，最后选择「打包所选插件」；每份归档按插件声明的平台校验。

测试版展示日期使用两位数字，内部版本使用合法 SemVer，例如 `0.23.4-test.26.12.13`；1 月 2 日展示为 `26.01.02`，内部为 `26.1.2`。构建中跨午夜仍使用任务开始时的本地日期。

| 目标 | 命令 | 产物 |
| --- | --- | --- |
| Windows 测试版 | `uv run scripts/build-desktop.py windows --edition test --screenshot-components reuse` | `artifacts/packages/windows/UiPilot_tools_<当前版本>_test_<日期>_x64.zip` |
| Windows 正式版 | `uv run scripts/build-desktop.py windows --edition release --version 0.22.2` | `artifacts/packages/windows/UiPilot_tools_0.22.2_x64.zip` |
| Windows 正式版 Setup | `uv run scripts/build-desktop.py windows --edition setup --version 0.22.2` | `artifacts/packages/setup/UiPilot_tools_0.22.2_x64-setup.exe` |
| Apple Silicon Mac 正式版 | `python3 scripts/build-desktop.py macos --edition release` | 本机签名的 `UiPilot_tools.app`，含自由框选截图和 Find。构建结束会显示实际路径 |
| Apple Silicon Mac 测试版 | `python3 scripts/build-desktop.py macos --edition test --screenshot-components reuse` | 含既有本机测试 Runtime/CEF 组件的 App，需准备下述本机依赖 |
| 两端共用的五个业务插件 | `python3 scripts/build-desktop.py plugins` | `artifacts/packages/desktop-plugins/` 下本次构建目录，包含五个插件包及 SHA256SUMS |
| 单个插件 | `python3 scripts/build-desktop.py plugins --source examples/public-plugins/com.uipilot.notes/package` | 按 supportedPlatforms 校验；双平台插件在 Windows 与 macOS 签名宿主配置下校验同一归档 |

显式指定目标后不会询问版本：`--version` 仅用于正式版或 Setup，省略时沿用当前版本。为兼容旧命令，不写 `--edition` 的 `windows` 仍生成正式 Setup，`macos` 仍生成正式 App；无参数菜单默认测试版。`--verbose` 显示完整构建输出。

Windows ZIP 应整体解压后启动目录中的 `UiPilot_tools.exe`，保留相邻的 `resources/`，不能单独移动 EXE。运行需要 WebView2；文件搜索沿用受管的 `Everything (UiPilot)` 服务要求，干净机器可先用正式 Setup 准备运行环境。打包器不会自动安装服务。设置与插件库存继续使用宿主原有数据目录，免安装包不表示数据随 ZIP 携带。ZIP 内容校验与原生启动验收分别进行。

Windows 构建需要 x64 MSVC Rust 工具链和 C++ 构建工具。Mac 构建需要 Apple Silicon 原生 Node、仓库指定的 Rust 和 macOS SDK。脚本优先使用当前终端的原生 Rust，其次检查 Cargo 的 bin 目录和已有的 `~/Library/Caches/UiPilotBuild/toolchain/bin`。Mac 测试版默认包含元素探测，需要 Python 3.11+。可在本机的 `.uipilot-local.json` 中设置 `macos_screenshot_packages`，指向包含已审核 `provider/` 和 `hover-preview/` 的持久目录；每次打包都会校验清单和二进制哈希。也可以将已审核组合包的 App 路径保存在本机的 `.uipilot-local.json`（字段 `macos_reviewed_g0_app`），或设置环境变量 `UIPILOT_REVIEWED_G0_APP`。本机测试版同时组装插件 XPC 服务、执行引擎和 CEF 呈现器。将固定版本 CEF arm64 minimal 归档路径写入同一配置的 `macos_cef_archive`，并将 CMake 可执行文件路径写入 `macos_cmake`（已在 PATH 上时可省略）。也可分别使用 `UIPILOT_CEF_ARCHIVE`、`UIPILOT_CMAKE`。归档校验值见 [CEF 组件清单](src-tauri/macos-plugin-renderer/layout.json)。可将 App 拖入「应用程序」后启动。插件服务从当前 App 校验宿主及嵌套组件；开发版使用独立的插件库存和设置。普通正式版默认支持自由框选。需要构建带控件吸附的内部正式版时，用 Python 3.11+ 在干净的提交上运行 `python3 scripts/build-desktop.py macos --reviewed-g0-app "/绝对路径/UiPilot_tools.app"`，传入包含两个已审核 helper 的旧组合包。脚本会校验组件并给出新 App 的独立位置；该组合包仅供内部使用。

**复用截图组件。** 仓库随附 macOS arm64 和 Windows x64 的组件 ZIP。运行主程序打包菜单，选择「复用仓库内的截图组件」即可。打包器校验当前平台归档、清单和二进制的 SHA-256 后嵌入主程序。成员只需克隆 UiPilot_tools 并准备宿主构建工具。Windows Setup 打包默认复用仓库内的 Provider。[组件目录](third-party/screenshot-components/) · [版本和 SHA-256](third-party/screenshot-components.lock.json)

```sh
uv run scripts/build-desktop.py macos --edition release --screenshot-components reuse
uv run scripts/build-desktop.py windows --edition setup --screenshot-components reuse
```

**更新组件。** 打包菜单在找到当前平台的源码入口后显示「从本机源码重新编译并嵌入」。Mac 支持同级 `mac_acc`、环境变量 `UIPILOT_MAC_ACC_ROOT` 或本机配置；Windows 支持同级 `rust_uia`、`UIPILOT_RUST_UIA_ROOT`、本机配置或原有的 `D:/code/rust_uia`。选择此项或传入 `--screenshot-components rebuild` 可为当次构建使用本机源码。升级团队共用的版本时，请一起提交审核过的 ZIP（含上游清单及许可）和锁文件中的版本及哈希。

双端插件使用共同的 SDK 能力，在 `plugin.json` 中声明支持 Windows 和 macOS。每个插件生成一份归档，两端使用相同的 SHA-256。Mac 普通主程序支持插件管理；实际运行 Return、Panel 和 Window 的专用宿主按[本机插件验收说明](docs/testing/macos-local-plugin-qa.md)组装。

## 终端交互打包

Windows 下运行 **.\Pack.cmd**（也可双击）进入同一打包菜单，优先使用 uv，兼容 py / python，并在结束时暂停。直接执行 `uv run scripts/build-desktop.py` 不会结束暂停，适合终端和自动化。旧 `python -X utf8 scripts/package.py` 仍保留原来的数字菜单。准备条件、产物位置及日志说明见[打包工具说明](docs/packaging-tool.md)。

## 原生 CI 验证

[Desktop port verification](.github/workflows/desktop-port.yml) 由维护者手动触发。Mac runner 需要 `self-hosted, macOS, ARM64, uipilot-build` 标签、原生 Node 22、仓库指定的 Rust 和 macOS SDK。Windows runner 需要 `self-hosted, Windows, X64, uipilot-provider` 标签、Node 22、MSVC/Rust、NSIS 与现有 Windows 构建依赖，另需备妥独立 Provider 源码（通过 `UIPILOT_RUST_UIA_ROOT` 指定，或使用既有位置）。两个 runner 均需能取得锁定依赖。工作流构建本地测试包并检查，不发布。本轮实机结果按 M1 最低系统与 Windows x64 分列记录。

## 验证

```powershell
npm run verify:local -- --list # 只列出阶段与实际发现数量
npm run verify:local           # 全仓本地门禁
npm run verify                 # 同义入口
```

九个阶段依次为：协调器测试、前端测试、前端构建、Rust 库离线测试、manifest Schema 只读检查、插件 CLI 完整 verify、全部公开插件 Node 测试、全部 SDK contract 类型检查、全部参考 package 静态校验。任一失败立即退出非零。公开示例递归发现并稳定排序，缺失、空集合或符号链接会失败；不自动更新 Schema，也不执行真实插件 Runtime 或请求真实 API。

聚焦检查（从仓库根目录运行）：

```powershell
node --test scripts/verify-local-foundation.test.mjs
npm test                         # 原有 Vitest 语义
npm test -- src/protocol.test.ts
cargo test --manifest-path src-tauri/Cargo.toml --lib --offline
cargo run --manifest-path src-tauri/Cargo.toml --offline --bin generate_public_plugin_schema -- --check
npm run verify --workspace @uipilot/plugin-cli
node --test examples/public-plugins/com.uipilot.demo-panel/tests/runtime.test.js
npm exec tsc -- --ignoreConfig --noEmit --strict examples/public-plugins/com.uipilot.demo-win/tests/sdk-contract.ts
```

部分 React 测试存在已知 `act(...)` 与 Ant Design 警告，应保留并结合断言结果检查。浏览器预览和单元测试不能替代真实 Windows 宿主的焦点、键盘、双主题、剪贴板粘贴、安装/升级/卸载以及 Everything 服务/安装器 VM 验收。

## 源码导航

| 位置 | 职责 |
| --- | --- |
| `src/` | React 启动器、设置及前端状态 |
| `src-tauri/src/` | Rust 宿主、系统集成与公开插件运行时 |
| `packages/plugin-cli/` | 独立本地插件打包与静态校验 CLI |
| packages/plugin-ui/ | 随插件离线分发的 List、Detail、Form、ActionPanel 组件 |
| `examples/public-plugins/` | 可测试的本地插件参考包 |
| `docs/plugin-sdk/` | 公开插件教程、API、类型和 Schema |
| `docs/ui-guidelines.md` | 宿主及插件 UI 规范 |
| `scripts/` | 验证、开发和安装器辅助入口 |

## Windows 插件开发技能

从 [Windows 插件开发技能](skills/uipilot-public-plugin-windows/SKILL.md) 开始，按[基座能力表](skills/uipilot-public-plugin-windows/references/capabilities.md)选型，用 [Ctrl+K 操作规范](skills/uipilot-public-plugin-windows/references/actions.md)设计交互，按[功能交付规范](skills/uipilot-public-plugin-windows/references/delivery.md)验收。

**给第三方开发者**　解压技能 ZIP，保留整个 `uipilot-public-plugin-windows` 目录。把该目录放入 Codex 的 `$HOME\.codex\skills\`，或直接让 AI 读取解压目录的 `SKILL.md`。运行示例和打包只需要 Node.js 20+。ZIP 包含公开 SDK、示例源码和离线 CLI，生成的 `.uipilot-plugin` 才用于安装到 UiPilot。

> 示例请求　使用 `$uipilot-public-plugin-windows` 开发一个搜索术语的面板插件。搜索框回车查询，选中条目后回车看详情，Ctrl+K 可以复制释义。请交付源码、离线测试和安装包。

**给仓库维护者**　安装仓库开发依赖后，在 Git 工作区用 Python 3.9+ 和当前 CLI 生成分发包。输出使用新文件名，避免覆盖以前的交付。

```powershell
npm.cmd run build --workspace @uipilot/plugin-cli
if ($LASTEXITCODE -ne 0) { throw 'CLI 构建失败' }
python scripts/test-windows-plugin-skill.py -v
if ($LASTEXITCODE -ne 0) { throw '离线分发验证失败' }
python scripts/package-windows-plugin-skill.py artifacts/packages/uipilot-public-plugin-windows.zip
```

## 本地插件流程

先读[公开插件教程](docs/plugin-sdk/public-plugin-developer-guide.md)和 [UI 规范](docs/ui-guidelines.md)，选择最接近的参考示例，保持 `tests/` 与实际安装的 `package/` 分离。API 合同见 [v1 规范](docs/plugin-sdk/public-plugin-v1.md)、[类型定义](docs/plugin-sdk/uipilot-plugin-api-v1.d.ts)和 [Schema](docs/plugin-sdk/uipilot-plugin-v1.schema.json)。

```powershell
npm run build --workspace @uipilot/plugin-cli
node packages/plugin-cli/dist/cli.mjs validate examples/public-plugins/com.uipilot.demo-panel/package --platform windows
node packages/plugin-cli/dist/cli.mjs pack examples/public-plugins/com.uipilot.demo-panel/package --output ./demo-panel.uipilot-plugin --platform windows
node packages/plugin-cli/dist/cli.mjs validate ./demo-panel.uipilot-plugin --platform windows
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/package-demo-plugin.ps1 -PluginId com.uipilot.demo-return
```

在 UiPilot 插件设置中选择 `package` 目录或生成的 `.uipilot-plugin` 产物进行本地安装。`pack` 必须显式指定源目录外的输出路径，后缀严格为 `.uipilot-plugin`，父目录须已存在且祖先无链接或 reparse point；输出文件系统须支持硬链接（Windows 通常为 NTFS）。已有目标不会覆盖，没有 `--force`，再次打包请换文件名。第三方开发者可安装提供的 npm tarball，使用同样的 `uipilot-plugin pack` / `validate` 命令，详见 [CLI README](packages/plugin-cli/README.md)。运行示例自身 Node 测试与 SDK contract 检查后，在真实宿主确认权限提示、打开/关闭/重载和数据持久化。

本仓库路线以本地包为范围；在线商店、在线发布、自动下载和云同步不属于当前基座。真实凭据请求、系统安装和服务变更需要单独的人工验收环境。

Windows Host `0.4.0+` 支持将已授权的 secret 作为精确 HTTPS host 的 bearer 引用消费，Runtime 仅提交 credential ID。参见 [credential demo](examples/public-plugins/com.uipilot.demo-credentials/README.md) 与 [SDK 合同](docs/plugin-sdk/public-plugin-v1.md#host-managed-https)。示例测试仅使用合成值和离线 fake provider；服务端回显、配置保存失败的非回滚与后续核验恢复边界必须按合同处理。CLI npm 包版本独立保持 `0.1.0`，校验目标 Host 为 `0.14.0`。


## 0.14.0 本地插件基座交付

Host 与 CLI 校验目标为0.14.0，CLI npm包版本独立保持0.1.0。已交付本地打包安装、多命令与统一结果动作、逐命令全局快捷键、普通设置及凭据消费、Panel/Window到Runtime调用、标准插件UI、浏览器链接、选定文本导入、授权粘贴、升级卸载及恢复诊断。各切片核心人工验收和最终代表组合测试已通过，详见[交付清单与已知限制](docs/local-plugin-foundation-delivery.md)。

开发插件时，代理先读项目 [UiPilot 插件开发 skill](skills/uipilot-public-plugin/SKILL.md)，开发者从[公开插件教程](docs/plugin-sdk/public-plugin-developer-guide.md)开始。完整分类与选型见[插件与开发示例索引](docs/plugin-sdk/plugin-examples.md)：业务插件、基座能力参考、最小 Demo 和测试夹具分别维护。以下三个工具是基座开发时形成的参考示例，不列为正式业务插件；失效的独立窗口 `note` 已移除，笔记使用 `notes`。

| 场景 | 示例 |
| --- | --- |
| 多命令、结果动作、共享存储 | [文本片段](examples/public-plugins/com.uipilot.text-snippet/README.md) |
| 面板表单、预览、标准UI | [文本模板](examples/public-plugins/com.uipilot.demo-templates/README.md) |
| 独立窗口与用户选定文本导入 | [JSON工作台](examples/public-plugins/com.uipilot.demo-json-workbench/README.md) |
| 实际Host认证HTTPS | [认证链路验收](examples/public-plugins/com.uipilot.demo-auth-check/README.md) |
| SDK组件复用 | [Plugin UI](packages/plugin-ui/README.md) |

公开插件保持受控v1合同；能力最低Host版本、权限及平台要求以SDK和manifest为准。旧单命令包保持兼容。数据schema升级后的目录不保证可由更旧Host读取，不提供任意插件数据的自动迁移或旧schema回写。

临时测试副本与中间产物不纳入Git；测试夹具和插件package内的分发代码属于源码，必须保留。已验收程序、插件包及原始构建记录保存在本机忽略目录 .superpowers/deliveries/，远端源码不包含这些交付二进制。可审计的版本、文件大小和SHA256清单见[交付文件清单](docs/releases/local-plugin-foundation-0.14.0-artifacts.json)。

普通Enter次数问题按用户要求暂缓；安装器/干净VM发行验收独立安排。在线商店、在线安装发布和云同步不属于本轮范围。
