# 桌面统一打包入口与三种主程序类型

日期：2026-12-10。

用户已确认菜单包含「测试版 / 正式版 / 正式版 Setup 包」，正式版指解压后可直接运行的程序包。本文将已确认的交互展开为实现合同；尚未执行实现或真实打包。

## 目标与边界

以 `scripts/build-desktop.py` 统一交互和参数调度，`Pack.cmd` 作为 Windows 双击与终端快捷入口。复用 `scripts/package.py` 的 Windows 构建、日志、校验和发布机制，以及已有 Mac 构建器。插件继续使用现有 CLI，不修改 SDK 合同。

本次工作是打包工具调整。默认不启动生成的程序、不运行安装器、不修改系统服务、不自动安装依赖。真实运行验收与构建成功分别记录。免安装指程序可从解压目录启动，不表示设置和插件库存全部存储在该目录。

## 入口与交互

无参数运行 `uv run scripts/build-desktop.py` 进入菜单：

```text
选择目标
├─ 当前平台主程序
│  ├─ 测试版
│  │  └─ 自动生成版本标识
│  ├─ 正式版
│  │  └─ 显示当前版本，回车沿用或输入版本
│  └─ 正式版 Setup 包（仅 Windows）
│     └─ 显示当前版本，回车沿用或输入版本
└─ 插件
   └─ 多选 → 打包所选插件
```

主程序默认选中测试版。版本确定后选择截图组件：默认复用锁定组件，仅发现当前平台独立源码时提供重编选项。Mac 正式版保留已有「仅自由框选」选项和内部元素探测组件校验。Mac 不显示 Windows Setup，不在本次新增 DMG 安装类型。

保留方向键移动、回车确认和 Esc/Ctrl+C 取消。版本输入处 q 取消；任何构建前取消均不创建任务或启动构建。插件回车勾选/取消，只有选择至少一个插件才可开始。

`Pack.cmd` 改为调用同一入口，优先使用可用的 uv，兼容现有 `py -3` / `python`；参数原样透传，保留退出时暂停，并传播真实退出码。文档明确无暂停自动化使用 Python/uv 入口。旧 `package.py` 入口与已有显式命令保持兼容，不删除供其他脚本使用的函数。

## 构建类型与版本

三种类型均为 Release 构建；测试版不是 Cargo debug 构建。沿用现有平台签名流程，不改变 Mac 测试版本已有的 Runtime/CEF 组装行为。

| 类型键 | 菜单 | 展示及产物版本标识 | Tauri 内部版本 | 交付物 |
| --- | --- | --- | --- | --- |
| test | 测试版 | `<base>_test_<yy.mm.dd>` | `<base>-test.<yy>.<month>.<day>` | Windows ZIP / Mac App |
| release | 正式版 | `<version>` | `<version>` | Windows ZIP / Mac App |
| setup | 正式版 Setup 包 | `<version>` | `<version>` | Windows NSIS Setup |

当前版本从 `src-tauri/tauri.conf.json` 读取。测试版始终使用当前版本，不接受自定义版本，也不询问版本。日期取构建开始时构建机器的本地日历日期，一次任务只取一次，跨午夜不改变。

展示日期各段保留两位，例如 `0.22.1_test_26.12.10`。内部 SemVer 的数字预发布段不得有前导零，例如 2026-01-02 对应 `0.22.1-test.26.1.2`，展示仍为 `0.22.1_test_26.01.02`。下划线只用于展示标识和产物名称，不写入 Tauri/Cargo 版本字段。

正式版及 Setup 显示当前版本，允许回车沿用或输入三段数字版本；每段 0–65535，不允许多余前导零、路径字符或预发布后缀。无效输入提示后重新输入。

版本覆盖通过本次任务的临时配置传递，不改写 `package.json`、Cargo 清单、锁文件或仓库 Tauri 基准配置。测试版不作为正式版本升级承诺；Windows 测试版不生成安装包。

## 命令行合同

保留位置参数 `windows`、`macos`、`plugins` 及现有截图组件、插件来源和 Mac 审核来源参数。新增：

- `--edition test|release|setup`：明确主程序构建类型。
- `--version X.Y.Z`：只用于 release/setup；省略时沿用当前版本。
- `--verbose`：输出完整构建日志；默认显示阶段、耗时和简短警告。

无位置参数且有终端时进入菜单。指定目标时不询问任何问题；版本、类型不完整时使用文档化默认值或报错，不能等待输入。为兼容已有脚本，`windows` 未指定 edition 时继续生成正式 Setup，`macos` 未指定时继续生成正式 App。新文档中的自动化示例一律显式提供 edition。

以下组合在启动构建、下载组件或创建任务前失败：test 与 version；Mac 与 setup；plugins 与 edition/version/截图组件；非 plugins 与 source；非 Mac 与 reviewed-g0-app；rebuild 与 reviewed-g0-app。

示例：

```powershell
uv run scripts/build-desktop.py windows --edition test --screenshot-components reuse
uv run scripts/build-desktop.py windows --edition release --version 0.22.2
uv run scripts/build-desktop.py windows --edition setup --version 0.22.2
uv run scripts/build-desktop.py plugins --source examples/public-plugins/com.uipilot.notes/package
```

## Windows 程序包组装

测试版和正式版使用受管 Provider 构建会话编译主程序，但不执行 NSIS。不能只复制一个 `UiPilot_tools.exe`，也不能通过解包安装器获得程序包。

由组装步骤显式校验并复制本次主程序、有效 Windows bundle 配置声明的资源及必要运行文件。Provider 的 PE 架构、能力、清单和哈希校验，Everything 资源与生产 helper 的身份校验，继续复用既有机制。跳过 NSIS 后，原本仅在 `beforeBundleCommand` 执行的必要校验必须由程序包组装显式调用，不能跳过。

解压目录中的相对资源布局必须与宿主资源定位逻辑一致；禁止将开发源码路径、测试桩或 VM instrumented helper 带入交付物。不复制整个 Cargo release 目录，按实际资源清单组装并输出逐文件大小、SHA256 和构建类型、内部版本、展示标识。

原生验收需确认解压后在与仓库无关、含中文和空格的目录启动，能够定位 Provider、提示音及 Everything 资源。WebView2 和 Everything 服务等系统依赖沿用现有宿主要求；明确记录干净环境所需条件，不将文件完整性检查等同于免安装功能验收。如果现有宿主必须依赖安装器写入的信息才能运行，应先报告具体缺口，再确定必要的宿主适配，不能交付无法运行的 ZIP 并称为完成。

## 产物、日志与发布

建议固定 Windows 对外路径：

- 测试版：`artifacts/packages/windows/UiPilot_tools_<展示标识>_x64.zip`。
- 正式版：`artifacts/packages/windows/UiPilot_tools_<版本>_x64.zip`。
- Setup：保留 `artifacts/packages/setup/UiPilot_tools_<版本>_x64-setup.exe`。

ZIP 内含一个同名顶层程序目录及逐文件清单。Mac 保留已有独立 App 交付目录，测试版路径使用展示标识。插件保留 `artifacts/packages/desktop-plugins/` 本次任务子目录和 `SHA256SUMS`。

同名 Windows 文件沿用现有「先暂存并校验，再替换」行为；不同版本不自动清理。失败或取消保留诊断日志，不发布半成品，也不删除旧产物。每次任务使用独立日志目录，成功摘要显示构建类型、展示标识、内部版本、最终路径、大小及 SHA256。

只依据本次任务退出码和当前版本的新产物验证判断成功，不挑选目录中的第一个 EXE，不接受历史 Setup 或旧的程序集合作为本次结果。取消只清理本次拥有的进程树，不按进程名终止其他任务。

## 插件统一与兼容

交互多选和 `--source` 均按插件 `supportedPlatforms` 校验：CLI 每次任务构建一次，每个插件 pack 一次，再对声明平台逐一 validate；Mac 使用现有 `macos-signed` 静态配置。静态校验不宣称完成真实 Mac 签名宿主运行验收。

不带 source 的显式 `plugins` 继续沿用五个业务插件的候选集合。保留既有多插件失败即停止、先校验再发布的行为。插件流程不受主程序构建类型和版本选择影响。

## 验收

1. Windows 菜单提供三种主程序类型；Mac 无 Setup；默认测试版且不询问版本。取消不启动构建。
2. 固定日期验证测试标识及内部 SemVer，覆盖 1 月 2 日、年末和跨午夜；release/setup 的空输入、合法输入和非法输入分别符合版本合同。
3. 命令行三种类型、兼容默认值和非法组合覆盖到实际调度；Python/uv 直接调用均无结束暂停。
4. 程序包路径不触发 NSIS，Setup 路径继续触发原有 NSIS；两者均保留 Provider 和 Everything 校验，资源缺失、错架构或哈希不符时失败。
5. 只选取本次产物；组装、ZIP 校验或发布失败时保留旧文件和诊断日志。退出码经 Pack.cmd 传递。
6. 单平台插件只校验声明平台，双平台插件归档在两端规则下分别验证，多选只构建一次 CLI。
7. 更新 README 与打包文档，区分菜单默认值、兼容命令行默认值、免安装运行依赖、构建验证与真实运行验证。
8. 使用聚焦 Python/Node 测试验证调度、清单与失败行为；Windows 真机构建 ZIP 和 Setup 后分别核对版本、文件清单和最终哈希。Mac 构建/签名和运行结果只能以 Mac 原生证据记录，不能以 Windows mock 测试替代。
