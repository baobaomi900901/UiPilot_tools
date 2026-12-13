# macOS 自动更新本机验收报告

2026-12-13 · Apple Silicon · macOS 15.7.4 · Rust 1.96.1 · Node 22.22.1 · Python 3.11.4

**Update Lab 隔离升级已通过本机人工验收。** 开发基线为 `origin/main` 的 `8a47d87b`，工作分支为 `codex/macos-updates`。打包使用的应用、前端与验收程序源码已收录在 `61d3bb39`，之后的变更为测试及文档。未发布到 GitHub，未修改在线清单、日常使用的 UiPilot 或正式签名材料，未推送或合并。

[两端差异和技术设计](../superpowers/specs/2026-12-13-macos-updates-design.md) · [实施清单](../superpowers/plans/2026-12-13-macos-updates.md) · [发布协议](../superpowers/specs/2026-12-13-cross-platform-releases-design.md) · [Mac 签名操作](macos-update-publishing.md) · [双平台协作](cross-platform-publishing.md)

## 本机人工验收结果

2026-12-13，用户在 UiPilot Update Lab 中操作，以下结果依据截图与逐步反馈记录。主程序与示例插件的更新内容均来自本地验收包。

| 项目 | 实机观察 |
| --- | --- |
| 就绪与推迟 | 1.0.0 通用页显示自动下载已开启、1.0.1 已下载。确认窗显示目标版本和说明。选择「稍后」后仍为 1.0.0，安装入口保留。 |
| 插件导入及切源 | 三个示例均以 1.0.0 安装。番茄钟单独确认切换来源后版本不变，复查只剩剪贴板和笔记。 |
| 插件更新 | 两项均就绪，预览中有独立的授权复选框。用户完成两项更新，核对笔记已为 1.1.0。再次检查显示 0 个已就绪，没有重复提示。 |
| 安装与重启 | 用户确认「安装并重启」后，应用自动重启至 1.0.1，全程无报错。再次检查显示「当前已是最新版本」，不再出现安装按钮。 |
| 数据保留 | 插件更新后及主程序重启后均核对了三个插件。剪贴板保持停用，笔记与番茄钟保持启用。笔记的自定义命令 `/my-notes` 和收藏星标均保留。 |

单独勾选笔记时可以提交。用户在核对中间状态前已完成两项更新，因此未单独观察首次提交后剪贴板是否仍待确认，也未从详情页单独核对剪贴板的最终版本。原路径替换和同内容切源不替换文件由下文的自动化验收覆盖。

## 本机测试入口

| 项目 | 结果 |
| --- | --- |
| 验收包 | `artifacts/packages/macos/UiPilot-Update-Lab-arm64-cb316c8c.dmg`，26,404,913 字节，仅保留在这台 Mac 的工作树中 |
| SHA-256 | `f437c86020f774b56070b51fc934dc1911927e2bcb5a09a1ec29a0f2fea658cd` |
| 应用 | UiPilot Update Lab，标识 `com.uipilot.updates.fixture`，原生 arm64，最低 macOS 15.7.4 |
| 主程序 | 1.0.0 → 1.0.1，包和清单放在验收 App 的签名资源内，更新检查不访问 GitHub |
| 插件 | 零权限示例模拟笔记、剪贴板历史和番茄钟。它们使用官方 ID，只允许导入 Update Lab。没有产品功能或正式 CEF 运行环境。 |
| 信任与隔离 | Apple 本机临时签名。Tauri 版本签名、Ed25519 目录验签、摘要与平台校验真实执行。密钥为本轮临时生成，正式密钥未使用。独立应用数据目录、单实例标识和分密钥缓存。 |

**先做这一步**　打开 DMG，把 `UiPilot Update Lab.app` 拖至本机可写目录，打开复制出的 App。不要在映像内运行，也不要覆盖原有的 UiPilot。若系统拒绝启动，请停止并记录提示，勿关闭 Gatekeeper。

### 进入验收版后可逐项核对

1. 核对菜单栏提示为「UiPilot 更新验收」。打开「设置 → 通用」查看版本和自动下载开关。默认约 30 秒后检查，也可以手动点「检查更新」。可先关闭自动下载再检查，手工下载 1.0.1。下载完成之前应无安装提醒。
2. 在验收版「设置 → 插件」中导入映像中「仅供验收版导入的示例插件」目录下的三包，在笔记详情中把启动名称改为 `my-notes`，点击「保存启动名称」并点亮收藏星标。停用剪贴板示例。不要导入日常使用的 UiPilot。
3. 点插件区「检查更新」。首次导入没有绑定来源，需逐个点「切换到官方版本」下载。点「查看更新」，只批准笔记并提交，核对剪贴板仍是 1.0.0 且待确认，再批准剪贴板并核对其详情版本。预计笔记和剪贴板历史升至 1.1.0，番茄钟保持 1.0.0 并仅绑定来源。检查设置和停用状态，复查应无相同候选。
4. 主程序提示中选择「稍后」。核对本次不再主动提醒，通用页仍可安装。退出后重开本机副本，已下载的更新应重新就绪。确认「安装并重启」后检查原路径和版本，复查更新应为「当前已是最新版本」。再次核对插件状态和主程序设置。
5. 若要重测，可将原映像内的验收版复制到另一个空目录。相同标识的验收版共用自己的设置和库存。一次只运行一个验收版。正式安装与验收版的标识不同。

## 实际执行

| 范围 | 本次结果 | 说明 |
| --- | --- | --- |
| TypeScript / 前端构建 | 通过 | `node_modules/.bin/tsc --noEmit` 和打包内的 `npm run build`，包含 Vite 生产构建 |
| React / Vitest | 65 个文件，1,200 通过，18 跳过 | `npm test -- --maxWorkers=3`。基线 1,189 通过、18 跳过。测试环境有伪元素计算样式提示。 |
| Rust 默认 Mac | 903 通过，31 忽略 | `cargo test --locked --lib`，含 25 项 updates 用例。基线 868 通过，31 忽略。 |
| Rust 完整 Mac 功能组合 | 1,053 通过，52 忽略 | `cargo test --locked --lib --features macos-plugin-signed-presentation,macos-screenshot-preview,macos-find-preview`。该组合中另跑 `official` 过滤器，16 项通过。 |
| Python 打包和发布 | 168 项，157 通过，11 跳过 | `python3 -m unittest discover -s scripts -p 'test_*.py'`，GitHub 与 Apple 采用本地测试替身。测试生成临时签名并实际验签。 |
| Node 脚本 | 49 通过 | `node --test scripts/*.test.mjs examples/public-plugins/com.uipilot.demo-settings/tests/runtime.test.js`，含 ACL、清单、平台构建入口和样例 |
| Windows 目标 | 交叉编译检查通过 | `cargo check --target x86_64-pc-windows-gnu --lib --tests --locked`，未执行 Windows 二进制 |
| 本地菜单工具 | 通过 | `./Pack.command --help`，`./Pack.command plugins --source examples/public-plugins/com.uipilot.pomodoro/package` 实际生成 1.2.3 并按两个平台校验，`./Pack.command macos --edition release` 实际打包校验本地 0.22.1 App。普通 App 未配置生产更新，仅供构建检查。 |
| 更新演练 | 通过，制作时及从最终映像复制后各跑一遍 | `python3 scripts/build-macos-update-fixture.py`，后续独立 `hdiutil verify`、只读挂载、`codesign --verify --strict --deep`、逐个核对三个示例文件、复制至带中文及空格的目录，弹出映像后重验 |
| 仓库检查 | 通过 | `git diff --check 8a47d87b`，DMG、临时密钥、测试库存、二进制与日志均不入库 |

Rust 命令在 `src-tauri` 下运行，其余命令在工作树根目录运行。依赖用 `npm ci --include=dev` 和 `npm run build --workspace @uipilot/plugin-cli` 准备。测试进程用 `export TMPDIR="$(cd "$TMPDIR" && pwd -P)"` 解析 Mac 的临时目录别名，避免把系统路径别名误当成测试构造的软链接。没有改动全局环境。重新构建的验收包使用新的随机后缀和临时密钥，摘要会变化。

## 主程序验证边界

- **真实本地文件和进程**　验收器以独立临时缓存检查 1.0.0，自动读取并验签 1.0.1，重建服务后离线恢复。对一个新建的、签名有效的应用副本提交篡改数据，Tauri 拒绝，原副本仍可通过系统签名校验并启动。随后对这个正在运行的临时副本按原路径执行 Tauri 安装，副本调用 Tauri 重启，只有新版进程重新校验且确认已是最新版才发出完成标记。核对临时目录内独立的用户数据样本未变。没有自动操作桌面或更新正在使用的 UiPilot。
- **自动化与替身**　使用回环网络模拟截断后重试、超时、停止和错误分类。独立子进程用 HTTPS_PROXY 与 all_proxy 连接回环代理并捕获 CONNECT。系统代理地址和例外规则测试使用样本，没有改系统代理。检查下载摘要、错误公钥、签名版本不符、跨平台、损坏缓存、就绪旧包保留、异常路径、挂载目录、App Translocation、归档逃逸和架构。注入权限拒绝、交换失败及恢复异常，核对失败不触发重启、成功只触发一次。
- **未实测**　没有让定时器实际运行 6 小时，没有走线上 GitHub 更新，未触发真实管理员授权、用户拒绝、磁盘已满、原生 Gatekeeper 首次下载隔离或真实权限迁移。回滚只覆盖安装器的文件替换失败。极端情况下无法恢复会保留备份并报错。未承诺新版启动后崩溃自动降级。

## 插件和界面验证边界

- **真实临时库存**　使用 CLI 生成三个样例，手工来源批量导入，保存笔记设置、命令别名和收藏，停用剪贴板历史。下载后重建服务并离线逐项提交。核对两项升版，同内容番茄钟只变更绑定而不替换代码。重开库存后逐项核对设置、别名、收藏、停用状态和版本，重新检查候选为零。
- **自动化与替身**　完整 Mac 配置额外验证仓库内三种实际业务包，角色资格使用受控测试值。覆盖活动窗口和面板、真实关闭、后台任务、计时与暂停、待确认闹铃、陈旧授权、单项占用继续、提交失败、来源绑定、版本和平台不相容、通道错误隔离，以及插件页关闭与提交同时发生。未在正式 CEF 窗口中操作业务数据。
- **前端**　在 720 × 420 浅深色窗口中用 Chromium 渲染实际组件和模拟 IPC。65 行列表及长说明可滚动，修复了说明越界和 Tab 跳过入口。组件测试覆盖稍后、二次确认、确认时版本变化、键盘焦点、旧响应、逐项批准和结果。用户在验收版的 macOS WebView 中完成了上表所列操作。

## 跨平台协议与基线

使用内存 GitHub 和临时密钥，验证同版本分批发布、单平台补丁、原样携带对端清单、平台专属与通用插件、保留未选项、签名篡改、防回退、双机竞争、恢复、Latest 缓存和匿名校验。另从 Windows 提交 `23dc159` 提取未改动的 `Offer::app` 和目录解析代码，在 Mac 上编译运行。用本轮发布工具生成的测试数据验证 Windows 0.23.4 在 Mac 发布 0.24.0 后仍无更新，随后正确识别 Windows 0.23.5。旧代码接受 Windows v1 签名目录，拒绝 Mac v2 与旧序号回放。未安装或运行 Windows 0.23.4 客户端。

本次发现并处理两个可复现的原有测试问题。

1. 干净基线 Python 144 项中 1 项错误、11 项跳过。原用例在 Mac 传入 Windows 专用进程标志，且帮助命令在输出前即被平台检查拒绝。已修正跨平台帮助入口并保留 UTF-8 断言，Windows 专属打包仍限制平台。
2. 完整 Mac 配置首次运行出现旧 OCR 包测试失败。在单独导出的 `8a47d87b` 上以同一配置复现相同的 `IncompatiblePlatform`。原测试仍要求安装旧插件，产品已按[内置迁移设计](../superpowers/specs/2026-12-12-macos-builtin-ocr-translate-design.md)拒绝。保留包级签名角色和百度权限校验，改为断言拒绝旧包、库存不变且遗留插件不出现于启动器和官方更新。未放松安装规则或跳过该测试。

## 正式分发仍需的条件

此机没有可用的 Developer ID Application 签名身份。正式签名、公证和装订、同 Team 的 XPC 与 CEF、真实系统授权和业务数据迁移，以及 Windows 客户端安装与跨端联网升级尚未实测。上线前还需配置既有两套更新签名材料、Apple 公证 profile 和发布仓库令牌。不要重新生成正式密钥。两台发版机需同时换用新工具；获授权公开时会在各自发布仓库创建或快进 `uipilot-release-ledger`，旧工具和人工切换 Latest 不受其保护。本轮没有执行这些线上动作。

本机原始日志在忽略目录 `artifacts/test-temp/`，包括 `front-final.log`、`default-complete.log`、`signed-complete.log`、`python-final.log`、`node-all.log`、`windows-final.log`、`fixture.log`、`verify-mounted.log`、`windows0234/probe.log` 和两份基线复现记录。
