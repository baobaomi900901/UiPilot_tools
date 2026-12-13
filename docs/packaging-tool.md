# 终端交互打包

Mac 双击 `Pack.command`，Windows 运行 `Pack.cmd`。普通本地打包沿用已有菜单。使用双平台正式发布工具前请阅读 [Mac 签名与发布手册](releases/macos-update-publishing.md)、[Windows 手册](releases/windows-update-publishing.md)和[两端协同发版](releases/cross-platform-publishing.md)。同一仓库的新 Release 保留另一端的更新清单。应用正式发布仅限 Apple Silicon 和 Windows x64 Setup。

## 从同一提交构建双端候选

宿主版本取自仓库根目录的 `package.json`、`src-tauri/Cargo.toml` 和 `src-tauri/tauri.conf.json`。每个业务插件保留自己的 `package/plugin.json` 版本和最低宿主版本。同一宿主版本可以搭配不同版本的插件。

| 产物 | 入口 | 验证 |
| --- | --- | --- |
| Windows x64 程序 ZIP / 安装包 | Windows 上运行 `.\Pack.cmd`，选择主程序，再选测试版、正式版或正式版 Setup 包 | 使用 MSVC 和该版本的 Provider 构建输入，核对产物清单与 SHA-256 |
| Mac arm64 普通内部包 | Mac 上运行 `npm run tauri -- build --target aarch64-apple-darwin --bundles app,dmg --config src-tauri/tauri.macos-internal.conf.json -- --locked` | `node scripts/verify-macos-bundle.mjs` 核对签名、架构和包内容 |
| Mac 离线更新验收 DMG | `python3 scripts/build-macos-update-fixture.py` | [验收说明](releases/macos-update-acceptance.md)。使用独立应用标识和临时签名，内含两版主程序及三份插件样例。 |
| Mac 插件运行验收包 | 启用 `macos-plugin-local-qa`，使用固定路径组装宿主、XPC 和 CEF | 分别跑身份预检和启动器验收。[操作说明](testing/macos-local-plugin-qa.md) |
| 五个业务插件 | `node scripts/desktop-business-archives.mjs pack <新目录>` 从业务源码打包，使用已构建的插件 CLI | 两端核对五份归档的 SHA-256，再按清单声明的平台运行 CLI 校验 |

Windows 主程序编译时嵌入 OCR 与翻译的业务资源，ZIP 与 Setup 都包含这两项内置功能。Mac 也已内置 OCR 和翻译。旧版语言插件归档保留用于兼容性和迁移测试，不纳入自动更新目录。

五个业务插件直接从仓库中各自的 `package/` 目录生成，清单同时声明 Windows 和 macOS。[桌面验证工作流](../.github/workflows/desktop-port.yml) 发布对应宿主源码提交的候选归档及校验值。Windows 和 Mac 的原生任务下载同一份候选，Windows 使用 x64 runner，Mac 使用 Apple Silicon runner。

### 生成同一份双平台业务候选

先运行 `npm run build --workspace @uipilot/plugin-cli`，再运行以下两条命令。两个输出目录均由脚本新建。

```sh
node scripts/desktop-business-archives.mjs pack shared-plugins
python3 scripts/package-macos-business-qa.py shared-plugins desktop-candidates --desktop-candidates
```

`desktop-candidates/` 包含五份以 `-desktop-candidate.uipilot-plugin` 结尾的归档和一份 SHA-256 清单。Windows 与 Mac 使用清单中的同一文件。两种命名使用相同的归档字节。脚本逐包运行 Windows CLI 校验和显式的 `--platform macos --profile macos-signed` 静态校验。工作流还用 Windows 原生安装准备流程、Mac 签名构建的归档读取器分别核对同一清单。工作流按根目录 `package.json` 的宿主版本选择校验清单，并在临时库存测试替换后保留用户配置。Apple 签名、渲染器身份和真实服务调用仍需使用对应构建实测。

宿主 0.23.4 的两端候选归档使用[同一份 SHA-256 清单](releases/desktop-business-0.23.4.SHA256SUMS)，其中番茄钟为 1.2.3。

宿主 0.22.1 的剪贴板历史候选为 1.3.1。主输入框与历史列表使用不同的焦点样式；回车在主输入框执行查询，在获得焦点的历史项上使用单独授权的粘贴操作。两端使用同一份归档。[0.22.1 候选校验和](releases/desktop-business-0.22.1.SHA256SUMS)

宿主 0.22.0 归档时的插件版本如下。四个补丁版在源清单增加 macOS 声明，继续使用上一版的命令、业务资源和权限。Notes 已有双平台声明，本次用于同版本替换回归。

| 插件 | 上一版 | 本轮双平台候选 |
| --- | --- | --- |
| 剪贴板历史 | 1.2.1 | 1.2.2 |
| Notes | 1.2.13 | 1.2.13 |
| OCR | 1.1.0 | 1.1.1 |
| 番茄钟 | 1.2.0 | 1.2.1 |
| 翻译 | 1.5.0 | 1.5.1 |

### 包含插件 Runtime、渲染器与钥匙串的 Mac 分发候选

从同一提交使用 `macos-plugin-signed-presentation` 构建 arm64 宿主，依次组装同团队签名的 XPC、支持已安装文档的 CEF；需要数据保护钥匙串的版本再绑定宿主 profile。构建与授权参数见 [Runtime/CEF 操作说明](../src-tauri/macos-plugin-runtime/README.md) 和 [钥匙串组装说明](testing/macos-keychain-signed-qa.md)。

用最终的 App 制作磁盘映像。命令复制并核对组件，挂载生成的只读 DMG，复验其中的宿主签名和两项启动预检，最后输出 DMG 的 SHA-256。

```sh
python3 scripts/package-macos-plugin-dmg.py UiPilot-Combined.app UiPilot-0.22.0-arm64.dmg --identity CERTIFICATE_SHA1
```

该步使用与宿主相同的 Developer ID Application 身份签署磁盘映像。发布操作员完成公证、装订和从下载副本安装的验证后，再记录最终分发文件的 SHA-256。使用临时签名进行离线组装回归时，可对相同布局运行 `--adhoc-control`，校验挂载后仍返回零连接、零渲染器启动。

## Windows 终端打包

前两个菜单项仅生成本地产物。面向用户分发时，选择「准备发布 Windows Setup」或「准备发布官方插件」。这两项会访问 GitHub 并上传草稿。核对后用「公开已准备的批次」确认，中断时用「继续未完成的批次」核对进度。首次配置、公钥、私钥保管和命令参数见[Windows 更新发布手册](releases/windows-update-publishing.md)。

在项目根目录运行 `uv run scripts/build-desktop.py`，也可以运行或双击 `.\Pack.cmd`。两者进入相同的方向键菜单。Pack.cmd 优先使用 uv，兼容 py / python，并在结束后暂停；直接 Python/uv 入口没有结束暂停。

```text
选择目标：Windows 程序主体 / 插件
    ↓
主程序：测试版 / 正式版 / 正式版 Setup 包
    ↓
测试版：自动生成版本标识
正式版 / Setup：显示当前版本，回车沿用或输入版本
    ↓
选择截图组件：复用固定组件 / 本机源码重编（有源码时）
```

- 主程序默认选择测试版，使用 `<当前版本>_test_<yy.mm.dd>` 标识，例如 `0.23.4_test_26.12.13`，无需输入版本。内部版本使用 SemVer，例如 `0.23.4-test.26.12.13`；日期数字不保留前导零，避免无效 SemVer。日期在任务开始时取本地时间一次。
- 正式版和正式版 Setup 允许输入三段版本号，回车使用显示的当前版本。覆盖只用于本次产物，不修改仓库版本文件。三种类型均使用 Release 编译。测试版和正式版生成程序 ZIP，Setup 生成 NSIS 安装器。
- 插件列表显示名称、版本和支持平台，回车勾选或取消，最后选择「打包所选插件」。按清单声明的平台校验；单平台插件不强制通过另一平台。Esc/Ctrl+C 取消菜单。
- Windows 构建默认显示阶段和耗时；原始输出保存在 `run.log`，失败时显示末尾输出。`--verbose` 显示完整输出，例如 `.\Pack.cmd --verbose`。成功摘要包含类型、版本、产物路径、大小和 SHA256；取消不发布产物。

固定产物位置（相对于项目根目录）：

| 类型 | 位置 |
| --- | --- |
| 主程序测试版 | `artifacts/packages/windows/UiPilot_tools_<当前版本>_test_<日期>_x64.zip` |
| 主程序正式版 | `artifacts/packages/windows/UiPilot_tools_<版本>_x64.zip` |
| 正式版 Setup | `artifacts/packages/setup/UiPilot_tools_<版本>_x64-setup.exe` |
| 插件 | `artifacts/packages/desktop-plugins/<本次任务>/` 内的插件归档及 SHA256SUMS |
| 每次运行日志 | `artifacts/packages/.runs/<本次任务>/run.log` |

同名文件自动覆盖，无需确认。先在内部任务目录生成并校验新包，再替换固定位置的旧包；构建或校验失败时保留旧包。不同版本文件名不同，不自动删除旧版本。内部任务目录保留构建产物和诊断文件。

## 环境与流程

打包器需要 Python 3.10+，仅使用标准库，无需安装 Python 第三方包。还需要 Node.js 22+/npm，以及在项目运行过 `npm ci --include=dev`。Windows 主程序构建需要 Windows x64、Windows PowerShell 5.1（现有构建钩子使用）、仓库指定的 Rust/MSVC 工具链、C++ 构建工具及 Everything 资源。首次构建可能下载工具链依赖。

Setup 复用已有 NSIS 流程和生产 Everything Helper 钩子；只生成安装包，不运行安装器。程序 ZIP 使用受管的 `--no-bundle` 构建，并显式执行所需 Provider 与生产 Helper 校验，保留 `resources/...` 路径；归档含逐文件清单，不直接复制整个 Cargo release 目录。worker 仅清除自身的构建环境覆盖，不修改全局环境。Windows 取消会通过 Job Object 清理本次 worker 及后代，不按进程名结束其他任务。

ZIP 应整体解压，在目录内启动 `UiPilot_tools.exe`；不要单独移动 EXE。运行依赖 WebView2，文件搜索需要原有受管 `Everything (UiPilot)` 服务。干净机器可先使用正式 Setup 准备运行环境；程序 ZIP 本身不自动安装服务。设置和插件库存沿用原有数据目录。构建、归档校验、仓库外含中文空格目录的真实启动，以及干净环境验收必须分别记录，不能以单元测试替代真实运行。

直接运行脚本（无结尾按键暂停）：

```powershell
uv run scripts/build-desktop.py
# 自动化不进入菜单；--version 可省略以沿用当前版本
uv run scripts/build-desktop.py windows --edition test --screenshot-components reuse
uv run scripts/build-desktop.py windows --edition release --version 0.22.2
uv run scripts/build-desktop.py windows --edition setup --version 0.22.2
```

聚焦检查：

```powershell
python -X utf8 -m unittest discover -s scripts -p 'test_package*.py' -v
node --test scripts/test-preserve-build-output.mjs
```

显式 `windows` 省略 `--edition` 时为兼容旧脚本继续生成正式 Setup，显式 `macos` 默认正式 App；无参数菜单默认测试版。测试版不接受 `--version`，Mac 不支持 setup，插件不接受主程序类型/版本参数。

维护入口：`scripts/build-desktop.py` 管理统一菜单和调度；`scripts/package.py` 保留 Windows worker、旧数字菜单和原子发布；`scripts/package_portable.py` 负责程序包组装；`scripts/package_job.py` 封装 Windows Job Object 生命周期；`scripts/package_progress.py` 处理终端摘要。旧 `python -X utf8 scripts/package.py` 仍可使用，其单插件产物保留在 `artifacts/packages/plugins/`。原有项目构建钩子继续复用。

重复打包加速：Vite 仍执行类型检查和完整前端构建、正常清理旧资源。`scripts/preserve-build-output.mjs` 作为 Vite 插件，在构建前后比较文件内容，仅为同路径且字节完全相同的文件保留旧修改时间，避免 Cargo 因重写相同资源而重复编译嵌入前端的 Rust 主程序。内容变化、新增文件、Rust 源码或工具链变更仍由正常构建流程处理；首次构建不保证加速。Everything 助手身份检查、生产与测试产物隔离、NSIS 构建和最终哈希校验均保留。

2026-10-27 本机重复 Setup 打包对照：未改业务源码，优化前约 175.6 秒，优化后约 89.5 秒（减少约 49%）；主程序 Cargo 阶段由 2 分 04 秒降到 0.91 秒。两次均生成并发布完整 Setup，未运行安装器。这是单机单次对照，工具启动、磁盘、杀毒扫描和 NSIS 压缩开销会使总耗时波动。原始记录位于本机忽略目录 `.runs/setup-20261027-231450-0fd07a40ebd54f19be2eeaaa9c93e698` 和 `.runs/setup-20261027-232132-b4878ebe39674f85b6c533731c77df10`（完整前缀为 `artifacts/packages/`）。

人工验收：依次选择测试版、正式版和 Setup，核对对应版本与产物；插件多选时核对声明平台校验和 SHA256SUMS。Windows 程序 ZIP 解压后在仓库外含中文空格目录启动；真实 Setup 生成与安装验收分开执行。Mac App 原生签名和启动需在 Mac 上独立验收。

主程序三种类型及版本规则见 [2026-12-10 设计](superpowers/specs/2026-12-10-desktop-packaging-editions-design.md)。旧设计文档保留为历史记录。

## Everything 助手构建边界

自定义 Windows 构建目录时，在调用构建或打包入口前设置进程环境变量 `UIPILOT_NSIS_RELEASE_DIR`，值为主程序 `UiPilot_tools.exe` 所在目录的绝对路径。例如同时使用 `CARGO_TARGET_DIR=C:\Build\target` 和 `--target x86_64-pc-windows-msvc` 时，设置为 `C:\Build\target\x86_64-pc-windows-msvc\release`。打包前钩子会检查主程序存在，并将经过架构、manifest、生产模式与哈希检查的助手暂存到同一目录，供 NSIS 消费。未设置时保留默认目录行为；助手自身的隔离编译目录不变。

若主程序已成功编译，仅 NSIS 打包失败，可以保留相同源码、前端产物、target 与配置，使用 `python scripts/provider_build.py build-session -- bundle --target x86_64-pc-windows-msvc --bundles nsis` 重试。此入口仍会准备并校验 Provider、执行打包前钩子；它不会重新编译主程序。

`installer-helper-build` 仅用于显式构建独立安装助手。该模式不编译宿主库的业务模块，避免为助手重复优化截图、插件运行时及启动器代码。普通主程序与 Setup 的主程序阶段不启用该特性。首次构建助手仍可能需要编译 Cargo 包所声明的依赖；随后构建复用独立目标目录的依赖缓存。

## Windows 插件校验

插件 CLI 在一次目录读取、归档读取或输出目录检查中复用同一个 Windows 属性检查进程，结束或失败时关闭。每次读取前后的属性检查仍然实时执行，不缓存属性结果；重解析点拒绝、文件身份检查、协议大小限制和单次请求超时保持有效。插件打包不会构建主程序前端。

## Windows 插件校验

插件 CLI 在一次目录读取、归档读取或输出目录检查中复用同一个 Windows 属性检查进程，结束或失败时关闭。每次读取前后的属性检查仍然实时执行，不缓存属性结果；重解析点拒绝、文件身份检查、协议大小限制和单次请求超时保持有效。插件打包不会构建主程序前端。
