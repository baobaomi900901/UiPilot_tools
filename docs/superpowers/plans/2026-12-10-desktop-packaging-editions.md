# 桌面打包类型实施计划

目标：统一 `build-desktop.py` / `Pack.cmd`，提供测试版、正式版程序 ZIP 和正式 Setup。以[已批准设计](../specs/2026-12-10-desktop-packaging-editions-design.md)为行为合同。

架构：构建类型与版本使用独立纯函数；Python 入口负责交互和参数，Windows `package.py` 复用 worker、日志与原子发布，新模块负责免安装包资源组装。保留 Mac 既有 App 构建器与插件 CLI。

技术：Python 3.10+ 标准库、Node 22+、现有 Tauri 2/MSVC Rust。Mac 截图开发组件沿用 Python 3.11+ 要求。构建与原生运行验收分开记录；不自动启动程序、安装器或系统服务。

## 执行规则

按顺序执行 Task 1 → Task 2 → Task 3。每项先增加并运行失败测试，完成最小实现，再运行聚焦回归；每项独立提交。测试使用临时目录与模拟原生构建，不把 mock 结果当作实际安装/启动证据。每项完成后对照设计做规范与代码质量检查。

在 `codex/desktop-packaging-editions` 隔离工作树执行，保留用户原工作区与 main。基线：`test_build_desktop.py` 6 项（Windows 跳过 1 项 POSIX fixture），`test_package.py` 15 项通过。沙箱阻止临时目录时，使用获准的测试命令，不修改测试语义规避失败。

### Task 1: 构建类型、版本与入口调度

**Files:** 新增 `scripts/desktop_editions.py`、`scripts/test_desktop_editions.py`；修改 `scripts/build-desktop.py`、`scripts/test_build_desktop.py`、`scripts/build-macos-screenshot-elements.py` 及其现有测试。

- [x] 依据设计「入口与交互」「构建类型与版本」「命令行合同」实现三种类型和纯版本函数；日期只捕获一次，区分展示日期与有效 SemVer。
- [x] 无参数主程序默认测试版，Windows 显示 Setup；显式目标沿用兼容默认值；非法参数在构建前失败。
- [x] Mac 将新测试版本识别为既有开发构建，同时保留旧 `-dev` 兼容；产物目录使用展示标识。

**Distinct test coverage:** 1 月 2 日与年末命名；测试版禁止覆盖版本；正式版本输入重试与取消；三种类型实际调度；Mac 拒绝 Setup；非法组合不创建构建任务；环境设置不泄漏到调用者。

**Verify:** `python -m unittest discover -s scripts -p test_desktop_editions.py -v`；`python -m unittest discover -s scripts -p test_build_desktop.py -v`；Mac 构建器现有测试。

### Task 2: Windows 程序目录与 ZIP

**Files:** 新增 `scripts/package_portable.py`、`scripts/test_package_portable.py`；修改 `scripts/package.py`、`scripts/package_progress.py`、`scripts/test_package.py` 及进度测试。

**Dependencies:** Task 1；设计「Windows 程序包组装」「产物、日志与发布」。

- [x] 增加 portable worker 模式，使用受管 Tauri build 会话和 `--no-bundle`，以任务配置覆盖版本，保留正式 Setup 调用。
- [x] 显式执行必要的 Provider 与生产 Everything helper 校验，按照实际资源清单组装目录；禁止直接复制整个 release 目录。
- [x] 验证主程序本次生成、x64 PE 和资源完整性；产生逐文件清单、顶层目录 ZIP，复核归档内容及哈希后复用原子发布。
- [x] 完整记录日志、构建类型及两个版本标识；失败和提交点之前的取消不覆盖旧包，提交点之后的取消保留并报告发布成功。

**Distinct test coverage:** no-bundle 不触发 NSIS、配置覆盖传递；中文空格路径；资源缺失、错架构、重解析点和旧主程序拒绝；归档包含所有配置资源及清单；失败校验不发布；已有 Setup 及插件测试保持通过。核查资源定位代码与 Everything 服务要求，真实运行依赖在文档如实说明。

**Verify:** `python -m unittest discover -s scripts -p 'test_package*.py' -v`。

### Task 3: 快捷入口、插件统一与文档

**Files:** 修改 `Pack.cmd`、`scripts/build-desktop.py`、`scripts/test_build_desktop.py`、`README.md`、`docs/packaging-tool.md`。

**Dependencies:** Task 2；设计「插件统一与兼容」「验收」。

- [x] Pack.cmd 转到统一入口，兼容 uv / py / python，保留退出码和结束暂停。
- [x] 插件多选和 --source 都按 supportedPlatforms 打包与校验；CLI 每任务只构建一次。
- [x] 同步三种类型、版本命名、命令行默认值、输出位置和运行依赖，标注未执行的 Mac/原生启动验收。
- [x] 对最终 diff 做规范与质量复核，运行聚焦回归及 CLI help，记录真实构建的结果或具体限制。

**Distinct test coverage:** 单平台和双平台插件校验顺序；第二个插件失败不发布部分结果；Pack.cmd 目标及退出码传递；兼容旧显式命令。

**Verify:** Task 1 与 Task 2 全部聚焦测试；`node --test scripts/test-preserve-build-output.mjs`；`python scripts/build-desktop.py --help`；`git diff --check`。

## 原生验收记录要求

Windows ZIP / Setup 构建须记录实际产物哈希。ZIP 在仓库外含中文空格目录的启动、WebView2 和 Everything 条件，以及 Mac 原生签名/运行分别记录；没有执行时明确标记未验证。构建过程不运行安装器或更改服务。

## 实施与验证记录（2026-12-10）

三项实现已完成并经过独立规范/质量复核；最后代码提交为 `2f59f1c`。实现期间固定了 Task 1/2 的版本与 worker 接口，使文件互不重叠的工作可同时进行，最终统一回归。

最终在 Windows 上显式选择以下 Python 模块：`test_package`、`test_package_portable`、`test_package_progress`、`test_build_desktop`、`test_desktop_editions`、`test_desktop_build_output`、`test_pack_launcher`、`test_provider_build`、`test_provider_build_review`、`test_macos_g0_builder`。共 84 项，81 通过、3 跳过：1 项仅适用于 POSIX 的原生 Rust fixture，2 项缺少已审核 candidate-2 交付件。`node --test scripts/test-preserve-build-output.mjs` 两项通过。用户实际入口 `uv run .\scripts\build-desktop.py --help`、本机 Tauri `build --help` 的参数支持和 `git diff --check` 检查通过。

扩展校验曾在未修改的 main 上复现 Mac G0 校验器的两个 Windows 路径错误；将清单路径改为 POSIX 拼写后，原有清单、哈希和拒绝链接用例全部通过。复核发现的发布取消、Mac 源码构建进程所有权、收据发布顺序、跨午夜日期及缓存告警问题均已修正并通过回归。

原生 Windows ZIP/Setup 构建、解压目录启动、安装和服务验收，以及 Mac 原生构建、签名和启动均未执行。隔离工作树未安装 Node 构建依赖；以上结果为真实文件/ZIP/短进程夹具及模拟原生构建边界验证，不代表已生成可交付二进制。旧的 Cargo 主程序可能在强制终止 worker 后留作 `.runs` 中的诊断备份，已发布产物不受该备份影响。
