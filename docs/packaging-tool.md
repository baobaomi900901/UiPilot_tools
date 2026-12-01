# 终端交互打包

## 从同一提交构建双端候选

宿主版本取自仓库根目录的 `package.json`、`src-tauri/Cargo.toml` 和 `src-tauri/tauri.conf.json`。每个业务插件保留自己的 `package/plugin.json` 版本和最低宿主版本。同一宿主版本可以搭配不同版本的插件。

| 产物 | 入口 | 验证 |
| --- | --- | --- |
| Windows x64 安装包 | Windows 上运行 `.\Pack.cmd` 选择主程序，或运行 `npm run tauri -- build -- --locked` | 使用 MSVC 和该版本的 Provider 构建输入，核对 NSIS 安装包 SHA-256 |
| Mac arm64 普通内部包 | Mac 上运行 `npm run tauri -- build --target aarch64-apple-darwin --bundles app,dmg --config src-tauri/tauri.macos-internal.conf.json -- --locked` | `node scripts/verify-macos-bundle.mjs` 核对签名、架构和包内容 |
| Mac 插件运行验收包 | 启用 `macos-plugin-local-qa`，使用固定路径组装宿主、XPC 和 CEF | 分别跑身份预检和启动器验收。[操作说明](testing/macos-local-plugin-qa.md) |
| 五个业务插件 | `node scripts/desktop-business-archives.mjs pack <新目录>` 从业务源码打包，使用已构建的插件 CLI | 两端核对五份归档的 SHA-256，再按清单声明的平台运行 CLI 校验 |

手动触发 [Desktop port verification](../.github/workflows/desktop-port.yml) 会从选定的同一 Git 提交打出 Notes、剪贴板历史、OCR、番茄钟和翻译的标准归档。Windows 和 Mac 任务下载同一组文件。当前 Windows 校验五个插件，Mac 校验 Notes。四个仍仅声明 Windows 的插件会另行检查本机 Mac 启动器实际内嵌的 QA 归档。工作流比较全部业务资源和清单，唯一允许的清单变化是增加 macOS 平台；检查通过后将这四份 QA 归档和原版 Notes 一起上传到 mac-business-plugins-local-qa 制品。两端随后运行各自的宿主回归和构建。共享插件、通过原生检查的 Windows x64 安装程序和 Mac arm64 内测 DMG 均可从该次运行下载；文件由产物名中的同一提交号关联，摘要记录在运行汇总中。Windows 原生任务需要预置 Provider 的 x64 runner，Mac 任务需要 Apple Silicon runner。发布记录可按 Git 提交、宿主版本、插件 ID 和版本、文件 SHA-256 对应到构建和实机结果。普通内部包、本机 QA 包和 Developer ID 分发包各自使用对应的签名与验收记录。

本地复验时，先执行 `npm run build --workspace @uipilot/plugin-cli`。对打包输出目录分别执行 `node scripts/desktop-business-archives.mjs verify <目录> windows` 和 `node scripts/desktop-business-archives.mjs verify <目录> macos`，即可核对文件集合、哈希和对应平台的包清单。要导出本机 Mac 验收包，运行 `python3 scripts/package-macos-business-qa.py <标准归档目录> <新的验收目录>`，随后用固定路径 QA App 的 `--plugin-local-qa-validate` 逐包核对宿主准入。

### 生成同一份双平台业务候选

先运行 `npm run build --workspace @uipilot/plugin-cli`，再运行以下两条命令。两个输出目录均由脚本新建。

```sh
node scripts/desktop-business-archives.mjs pack shared-plugins
python3 scripts/package-macos-business-qa.py shared-plugins desktop-candidates --desktop-candidates
```

`desktop-candidates/` 包含五份以 `-desktop-candidate.uipilot-plugin` 结尾的归档和一份 SHA-256 清单。Windows 与 Mac 使用清单中的同一文件。普通发布归档继续按各业务插件现有版本的发布清单生成。脚本逐包运行 Windows CLI 校验和显式的 `--platform macos --profile macos-signed` 静态校验。工作流还用 Windows 原生安装准备流程、Mac 签名构建的归档读取器分别核对同一清单。Apple 签名、渲染器身份、权限及真实服务调用仍需使用对应构建实测。

### 包含插件 Runtime、渲染器与钥匙串的 Mac 分发候选

从同一提交使用 `macos-plugin-signed-presentation` 构建 arm64 宿主，依次组装同团队签名的 XPC、支持已安装文档的 CEF；需要数据保护钥匙串的版本再绑定宿主 profile。构建与授权参数见 [Runtime/CEF 操作说明](../src-tauri/macos-plugin-runtime/README.md) 和 [钥匙串组装说明](testing/macos-keychain-signed-qa.md)。

用最终的 App 制作磁盘映像。命令复制并核对组件，挂载生成的只读 DMG，复验其中的宿主签名和两项启动预检，最后输出 DMG 的 SHA-256。

```sh
python3 scripts/package-macos-plugin-dmg.py UiPilot-Combined.app UiPilot-0.22.0-arm64.dmg --identity CERTIFICATE_SHA1
```

该步使用与宿主相同的 Developer ID Application 身份签署磁盘映像。发布操作员完成公证、装订和从下载副本安装的验证后，再记录最终分发文件的 SHA-256。使用临时签名进行离线组装回归时，可对相同布局运行 `--adhoc-control`，校验挂载后仍返回零连接、零渲染器启动。

## Windows 终端打包

在项目根目录运行 `.\Pack.cmd`，也可以双击该文件。仅使用终端菜单，不启动桌面打包窗口。

```text
UiPilot 打包工具
1. 主程序 Setup 包
2. 插件
0. 退出
请输入编号:
```

- 输入 `1`：直接打包生产 Release / Windows x64 / NSIS Setup。
- 输入 `2`：显示 `examples/public-plugins/*/package` 下插件的名称、ID、版本，再输入编号，只打包选中的插件；输入 `0` 取消。
- 默认显示当前阶段、阶段耗时及去重后的简短警告；长步骤每 15 秒提示仍在执行。Rust 长步骤还显示最近的编译目标和无新输出时长；等待 Cargo 目录锁时会单独提示。Ctrl+C 取消。结束后显示总耗时、产物路径、大小和 SHA256，通过 `Pack.cmd` 启动时按任意键关闭。
- 原始构建输出始终完整保存在 `run.log`。失败时额外展示最后 18 行输出；需要实时查看全部细节时加 `--verbose`，例如 `uv run scripts/package.py --verbose` 或 `.\Pack.cmd --verbose`。

固定产物位置（相对于项目根目录）：

| 类型 | 位置 |
| --- | --- |
| 主程序 | `artifacts/packages/setup/UiPilot_tools_<版本>_x64-setup.exe` |
| 插件 | `artifacts/packages/plugins/<pluginId>-<版本>.uipilot-plugin` |
| 每次运行日志 | `artifacts/packages/.runs/<本次任务>/run.log` |

同名文件自动覆盖，无需确认。先在内部任务目录生成并校验新包，再替换固定位置的旧包；构建或校验失败时保留旧包。不同版本文件名不同，不自动删除旧版本。内部任务目录保留构建产物和诊断文件。

## 环境与流程

打包器需要 Python 3.10+，仅使用标准库，无需安装 Python 第三方包。`Pack.cmd` 优先使用 `py -3`，否则使用 PATH 中的 `python`。还需要 Node.js/npm，以及在项目运行过 `npm ci`。Setup 还需要 Windows x64、Windows PowerShell 5.1（现有构建钩子使用）、仓库指定的 Rust/MSVC 工具链、C++ 构建工具及 Everything 资源。首次 Setup 构建可能下载工具链依赖。

Setup 复用 `npm run tauri -- build --bundles nsis` 和既有生产 Everything Helper 钩子；只生成安装包，不运行安装器。插件依次执行当前 CLI 构建、源码校验、pack 和归档校验，不执行插件 Runtime。worker 仅清除自身的构建环境覆盖，不修改全局环境。取消或关闭终端会通过 Job Object 清理本次 worker 及后代，不按进程名结束其他任务。

直接运行脚本（无结尾按键暂停）：

```powershell
uv run scripts/package.py
# 或使用已安装的 Python
python -X utf8 scripts/package.py
```

聚焦检查：

```powershell
python -X utf8 -m unittest discover -s scripts -p 'test_package*.py' -v
node --test scripts/test-preserve-build-output.mjs
```

维护入口：`scripts/package.py` 包含菜单、插件发现、构建与产物发布；`scripts/package_job.py` 仅封装 Windows Job Object 进程生命周期；`scripts/package_progress.py` 处理终端摘要。`Pack.cmd` 只负责启动 Python 和结束后的按键暂停。原有项目构建钩子继续复用。

重复打包加速：Vite 仍执行类型检查和完整前端构建、正常清理旧资源。`scripts/preserve-build-output.mjs` 作为 Vite 插件，在构建前后比较文件内容，仅为同路径且字节完全相同的文件保留旧修改时间，避免 Cargo 因重写相同资源而重复编译嵌入前端的 Rust 主程序。内容变化、新增文件、Rust 源码或工具链变更仍由正常构建流程处理；首次构建不保证加速。Everything 助手身份检查、生产与测试产物隔离、NSIS 构建和最终哈希校验均保留。

2026-10-27 本机重复 Setup 打包对照：未改业务源码，优化前约 175.6 秒，优化后约 89.5 秒（减少约 49%）；主程序 Cargo 阶段由 2 分 04 秒降到 0.91 秒。两次均生成并发布完整 Setup，未运行安装器。这是单机单次对照，工具启动、磁盘、杀毒扫描和 NSIS 压缩开销会使总耗时波动。原始记录位于本机忽略目录 `.runs/setup-20261027-231450-0fd07a40ebd54f19be2eeaaa9c93e698` 和 `.runs/setup-20261027-232132-b4878ebe39674f85b6c533731c77df10`（完整前缀为 `artifacts/packages/`）。

人工验收：选一个插件打包两次，确认固定目录中的同名文件更新；选择 `1` 确认生成 Setup。真实 Setup 生成与安装验收分开执行。

此交互以用户 2026-10-27 的终端菜单及同名覆盖要求为准，替代此前桌面 GUI 和每次独立对外交付目录的方案。旧设计文档仅保留作为历史记录。

## Everything 助手构建边界

自定义 Windows 构建目录时，在调用构建或打包入口前设置进程环境变量 `UIPILOT_NSIS_RELEASE_DIR`，值为主程序 `UiPilot_tools.exe` 所在目录的绝对路径。例如同时使用 `CARGO_TARGET_DIR=C:\Build\target` 和 `--target x86_64-pc-windows-msvc` 时，设置为 `C:\Build\target\x86_64-pc-windows-msvc\release`。打包前钩子会检查主程序存在，并将经过架构、manifest、生产模式与哈希检查的助手暂存到同一目录，供 NSIS 消费。未设置时保留默认目录行为；助手自身的隔离编译目录不变。

若主程序已成功编译，仅 NSIS 打包失败，可以保留相同源码、前端产物、target 与配置，使用 `python scripts/provider_build.py build-session -- bundle --target x86_64-pc-windows-msvc --bundles nsis` 重试。此入口仍会准备并校验 Provider、执行打包前钩子；它不会重新编译主程序。

`installer-helper-build` 仅用于显式构建独立安装助手。该模式不编译宿主库的业务模块，避免为助手重复优化截图、插件运行时及启动器代码。普通主程序与 Setup 的主程序阶段不启用该特性。首次构建助手仍可能需要编译 Cargo 包所声明的依赖；随后构建复用独立目标目录的依赖缓存。

## Windows 插件校验

插件 CLI 在一次目录读取、归档读取或输出目录检查中复用同一个 Windows 属性检查进程，结束或失败时关闭。每次读取前后的属性检查仍然实时执行，不缓存属性结果；重解析点拒绝、文件身份检查、协议大小限制和单次请求超时保持有效。插件打包不会构建主程序前端。

## Windows 插件校验

插件 CLI 在一次目录读取、归档读取或输出目录检查中复用同一个 Windows 属性检查进程，结束或失败时关闭。每次读取前后的属性检查仍然实时执行，不缓存属性结果；重解析点拒绝、文件身份检查、协议大小限制和单次请求超时保持有效。插件打包不会构建主程序前端。
