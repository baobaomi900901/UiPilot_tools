# Windows 主程序与官方插件发布更新实施计划

首期让维护者从 `Pack.cmd` 独立发布 Windows Setup 或官方插件。宿主在后台下载，校验并保存后提示，确认后在原路径升级主程序或替换指定插件。交付以两次隔离发布之间的真实升级为最终验收。

Python 和 Node 负责构建、签名、发布记录与 GitHub 操作。Windows Rust 宿主拥有网络、缓存、授权、安装与退出协调，React 只展示状态并提交用户意图。两条通道共享调度与安装互斥，独立保存就绪状态。macOS 本轮只验证兼容性，保持现有打包与管理入口。

## 2026-12-12 本地实施与验收记录

本轮在 `codex/windows-official-updates` 独立工作树实施。勾选项指本地实现和已记录的离线验证。真实发布和安装验收仍待单独授权。操作说明见[Windows 更新发布手册](../../releases/windows-update-publishing.md)。

- 缓存实现调整为每个目标一个原子替换的 `.ready` 文件。头部和载荷一起写入临时文件，同步并复核自动下载开关后再替换。清单与安装包共用一次原子发布，避免分开写入索引时错配。
- Tauri 依赖升级后，MSVC 库测试也由 Tauri 注入 Common Controls 清单，移除重复嵌入。保留独立 Helper 路径与 2.11.4 打包 CLI，另用 2.12.3 签名。
- 主程序用不可执行样本跨进程签名、落盘和验签。插件用仓库中三个真实包生成签名目录，在内存替身中核对两条通道，未访问真实发布仓库。
- 前端 1,142 项通过，18 项跳过。生产构建、Windows 二进制检查、Everything Helper 构建与源码检查通过。更新与状态迁移相关 Rust 测试 42 项通过，包括旧状态转换和启动期间恢复所用的验签。
- Python 发布检查覆盖 5 项签名及交付、10 项 GitHub 适配、6 项批次和 16 项打包测试。Node 目录测试 4 项通过。插件 CLI 276 项通过，采用 2 个工作线程、30 秒测试超时复测。CLI 冒烟、366 项示例测试、SDK 类型合同、Schema 和双平台参考包静态校验通过。
- `npm.cmd run verify:local` 在 Rust 阶段退出，默认并发下 10 项失败，其中一个进程退出码测试在四线程复测通过。四线程全量 Rust 测试 2,114 项通过、14 项忽略、9 项失败。涉及 3 项启动器命令清单与排序、1 项凭据权限范围、1 项查找事件监听、2 项插件面板焦点与脚本断言和 2 项截图渲染。对照分支基点，相关断言与被校验的片段未修改，未在基点重新跑全套。其余检查单独运行，保留原有断言。
- 仍需隔离 Windows 环境实测首次安装和原路径升级、UAC、普通用户重启、服务恢复、断网使用、主题、焦点和长列表，以及国内外匿名访问。未执行真实上传或安装，未验证 macOS 宿主构建。

## 依据与约束

- [总设计](../specs/2026-12-12-desktop-and-official-plugin-release-design.md) 第 1–7 节与[主程序设计](../specs/2026-12-12-github-releases-background-update-design.md) 第 2–8 节为产品合同。发布顺序以总设计第 3 节为准。
- 既有[桌面打包](../specs/2026-12-10-desktop-packaging-editions-design.md)、[批量安装](../specs/2026-12-10-windows-plugin-batch-install-design.md)、[内置迁移](../specs/2026-12-11-windows-builtin-ocr-translate-design.md)、[插件合同](../../plugin-sdk/public-plugin-v1.md)与[界面规范](../../ui-guidelines.md)继续适用。当前工作区的批量安装包含未提交文件。在独立分支先检查是否具备清单修订号和多包预览，缺少时在对应任务补齐依赖或合入已完成的上游提交，不携带其他工作区修改。
- 沿用 Tauri 2、NSIS perMachine、Rust、TypeScript/React、Python 3.10+ 和现有 Node 插件 CLI。正式签名密钥分离。开发与自动测试用临时密钥、模拟 HTTPS/GitHub、临时配置及受控时钟，不读取个人凭据、不上传附件、不调用真实安装器。
- 主程序更新采用[带版本签名](https://v2.tauri.app/reference/cli/#signer-sign)与[离线恢复](https://docs.rs/tauri-plugin-updater/latest/tauri_plugin_updater/struct.Updater.html#method.restore_update)。当前本地 CLI 2.11.4 的签名帮助缺少 `--app-version`，首项用真实签名样本验证升级后的依赖组合。
- 宿主识别每次操作的所属通道、目标、版本、摘要和当前状态修订号。按总设计第 4 节使用同一份签名目录测试样本，跨语言交叉验证。归档摘要与插件文件树摘要分别存储。仅正式发布配置包含目标仓库和验证公钥，缺失时禁用更新和发布，普通本地打包可继续。

## 执行规则

从仓库根目录执行。每项先写聚焦测试并确认预期失败，最小实现后重跑，核对通过的用例数与筛选器，按任务独立提交。按下列依赖顺序推进，各项通过设计符合性和代码质量审查再进入依赖任务。每位执行者读取任务列出的设计章节，遵循仓库的 CodeGraph 与插件开发要求。公共文件由集成人统一接线，避免在同一文件并发改动。

各模块可按已确定的合同独立开发与单测，联调和提交的依赖顺序为 Task 1 → 2 → 3 → 4，Task 1 → 5 → 6，Task 2 → 7，Tasks 5、7 → 8，Tasks 6、8 → 9 → 10 → 11，Tasks 4、11 → 12。任务内新增模块和测试路径是拟建位置，测试过滤器对应新增测试名。

### Task 1: 用跨进程测试确认版本签名与离线恢复

**Files:** `package.json`、`package-lock.json`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock`、`src-tauri/src/lib.rs`、`src-tauri/src/updates/mod.rs`、`src-tauri/src/updates/app_signature.rs`、`scripts/test_update_signing.py`。

**Dependencies:** 主程序设计第 5、7 节。

- [x] 保留现有 NSIS 打包 CLI 及其模板基线，单独锁定支持 `--app-version` 的 CLI 和具有 `restore_update`、`verify`、`install` 的 Windows updater。使用项目 CLI 而非全局安装，独立于安装器 Helper 构建。用临时密钥签署无执行能力的样本，生成 Tauri 清单，启动新的测试进程从磁盘读回并离线验签。
- [x] 验证发布版本与运行时比较来源，使用实际打包版本。正式路径启用签名版本校验，保持本地构建无需发布密钥。

**Distinct test coverage:** 使用合法签名和更高版本清单恢复成功。只改清单版本、换公钥、替换一个字节或使用不带版本的签名均拒绝。相同或更低版本返回无更新。测试不能调用安装器。

**Verify:** `python -m unittest discover -s scripts -p test_update_signing.py`，`cargo test --manifest-path src-tauri/Cargo.toml --lib updates::app_signature`。

### Task 2: 生成和验证跨语言插件目录

**Files:** `scripts/official-plugins.json`、`scripts/plugin-catalog.mjs`、`scripts/plugin-catalog.test.mjs`、`src-tauri/src/updates/mod.rs`、`src-tauri/src/updates/catalog.rs`、`tests/fixtures/updates/catalog-v1.json`。

**Dependencies:** Task 1，总设计第 1、4 节。

- [x] 限定 Windows 三个官方独立 ID，明确源码路径和允许平台。保留五个业务插件的本地打包。Node 使用内置 crypto 生成签名信封，Rust 使用现有 ring 验证原始字节并严格解析。样本只提交公钥和签名结果。
- [x] 合并前验证基线，按 ID 保留未变项的固定链接与摘要。对比三段数字版本、平台、最低宿主和包内身份。持久化最高序号及目录摘要，区分离线已就绪的签名证据和全局目录。

**Distinct test coverage:** 单发笔记仍能解析另两项。多选内重复、未授权 ID、重发同版、非法 URL、超过大小、未知密钥、重复字段、伪签名及同序异文均失败。先接收较新目录再收到旧响应时不回退。较高序号的包下载失败仍可验证旧缓存。

**Verify:** `node --test scripts/plugin-catalog.test.mjs`，`cargo test --manifest-path src-tauri/Cargo.toml --lib updates::catalog`。

### Task 3: 把独立发布批次接入本地打包入口

**Files:** `scripts/build-desktop.py`、`scripts/build-menu.mjs`、`scripts/package.py`、`scripts/release_batch.py`、`scripts/test_release_batch.py`、`scripts/test_build_desktop.py`、`scripts/test_pack_launcher.py`。

**Dependencies:** Task 2，总设计第 2、3 节，桌面打包设计「入口与交互」「构建类型与版本」。

- [x] 沿用 `Pack.cmd` 参数转发。为准备、发布、恢复操作增加独立解析与交互选项。保留所有既有本地命令。按目标、源码提交、输入版本、附件、说明、基线及阶段生成独立批次记录，持久化到 `artifacts/packages/.releases/`。
- [x] Setup 复用当前版本覆盖、provider、截图组件和 Everything 构建校验，签名最终安装包并生成 `latest.json`。插件按所选清单复用 `build_plugins`，逐平台校验实际归档与摘要，生成完整目录。仅使用本次任务交付的文件，并固定到批次目录防止本地重打包改写。

**Distinct test coverage:** 无 GitHub 配置时旧命令可用且无上传。测试版、便携版或 Mac 不能作为 Windows Setup。相关源码未提交、旧产物、版本不一致、缺失说明和多选中一项失败均不生成可发布批次。成功后本地同名产物被覆盖，批次摘要仍不变。

**Verify:** `python -m unittest discover -s scripts -p test_release_batch.py`，`python -m unittest discover -s scripts -p test_build_desktop.py`，`python -m unittest discover -s scripts -p test_pack_launcher.py`。

### Task 4: 发布草稿、核验公开附件并恢复中断批次

**Files:** `scripts/github_releases.py`、`scripts/release_batch.py`、`scripts/build-desktop.py`、`scripts/test_github_releases.py`、`docs/releases/windows-update-publishing.md`。

**Dependencies:** Task 3，总设计第 3 节，主程序设计第 7 节。

- [x] 分离主程序和插件的目标仓库、认证上传与匿名读取。准备完成后停在核验过的草稿。按批次展示摘要，经显式发布动作公开，先设 `make_latest=false`，匿名核验固定链接后再切换 Latest 并回读。发布端凭据不传入普通构建子进程。
- [x] 按仓库互斥并记录每次远端操作结果，恢复时先对账。写明首次初始化、密钥备份、两仓库配置、失败恢复、发布者确认步骤及历史包保留规则。

**Distinct test coverage:** 模拟网络失败与真实空仓库，只有显式初始化可用空基线。断传后仅补缺失附件，未批准的草稿不自动公开。公开前或切换前被其他批次抢先，停止并提示重建目录。匿名验包失败保持未推广。切换请求已成功但响应丢失，恢复时回读成功且不重复发布。日志无凭据。

**Verify:** `python -m unittest discover -s scripts -p test_github_releases.py`。

### Task 5: 共用下载调度、缓存发布和升级互斥

**Files:** `src-tauri/src/updates/{mod,cache,transport,service}.rs`、`src-tauri/src/settings.rs`、`src-tauri/src/lib.rs`。

**Dependencies:** Task 1，主程序设计第 2、4、5 节，总设计第 6 节。

- [x] 在生产启动路径异步先恢复本地缓存，再按 30 秒、6 小时及失败重试规则调度。使用受限 HTTPS、流式大小限制、独立候选临时文件和现有 atomic_file 原子发布缓存。
- [x] 区分后台任务和就绪包。统一手动与自动任务、开关、稍后提醒和停止逻辑，安装及插件提交在同一个互斥边界协调。

**Distinct test coverage:** 重启离线先恢复，同一目标合并重复检查。关闭开关后迟到的自动下载被丢弃。旧版本就绪后更高版本断流、超限、写失败或进程在索引提交前退出，旧缓存可用。旧任务不得覆盖新版本。安装和插件提交竞争时只有先取得许可者推进。

**Verify:** `cargo test --manifest-path src-tauri/Cargo.toml --lib updates::`。

### Task 6: Setup 原路径交接与取消恢复

**Files:** `src-tauri/src/updates/{mod,install}.rs`、`src-tauri/src/lifecycle.rs`、`src-tauri/src/lib.rs`、`src-tauri/tauri.windows.conf.json`、`src-tauri/windows/installer.nsi`。

**Dependencies:** Task 5，主程序设计第 6 节。

- [x] 核对当前二进制、整机注册信息和目标目录。复用 NSIS 更新、被动安装、普通用户重启及原有 Helper 钩子。拒绝便携版、测试版和位置不匹配的覆盖安装。
- [x] 绑定确认时的缓存身份，复验字节，记录尝试并协调保存。Tauri 退出前钩子可能在 UAC 前执行，成功直接退出，不依赖 RunEvent::Exit 才保存。为取消或启动失败保留可用的宿主状态，避免直接调用托盘退出。

**Distinct test coverage:** 授权拒绝和启动失败时恢复可重试，系统退出与重复点击不二次安装。确认后候选改变则要求重新确认。交接后旧版启动仍保留包，新版启动才清理。

**Verify:** `cargo test --manifest-path src-tauri/Cargo.toml --lib update_install`，`npm.cmd run test:managed-everything`。

### Task 7: 官方来源绑定和历史安装兼容

**Files:** `src-tauri/src/public_plugins/{state,state_codec,state_tests,activation,package}.rs`、`src-tauri/src/updates/official.rs`。

**Dependencies:** Task 2，总设计第 4、5 节，内置迁移「Windows 升级」。

- [x] 为旧状态提供未绑定默认值，明确标记开发目录。在暂存归档的相同字节上核对签名目录和清单，将来源、安装实例与已验证快照随激活事务持久化。
- [x] 官方升级须严格升版，显式切换允许同版。改装未验证归档、开发刷新与卸载撤销绑定，拒绝接管 Windows 内置身份。

**Distinct test coverage:** 同 ID 不自动接管，未确认不绑定。相同文件树不同归档不得互认。安装失败保留旧状态，重启可恢复成功绑定，卸载后同 ID 重装不继承旧下载。

**Verify:** `cargo test --manifest-path src-tauri/Cargo.toml --lib official_`。

### Task 8: 安全准备和提交已下载的插件

**Files:** `src-tauri/src/updates/{service,official}.rs`、`src-tauri/src/public_plugins.rs`、`src-tauri/src/public_plugins/{activation,activation_bundle,timers,tests}.rs`、`src-tauri/src/commands.rs`。

**Dependencies:** Tasks 5、7，总设计第 6 节，批量安装「提交与结果」。

- [x] 仅对已绑定的兼容目标下载。恢复缓存时核实安装实例，过低宿主版本提示先升级。预览时才创建令牌，将目标、来源和修订号绑定到本次准备，禁止替换降为新装。
- [x] 在现有提交与运行时就绪前后重检目标、授权和清单。阻止正在使用的插件被替换，保护从活动检查到发布的时段。保持禁用、撤权、数据和快捷键。

**Distinct test coverage:** 先打开面板或启动计时器则延期，先占用替换许可则拒绝旧代新活动。预览后卸载、变更绑定或令牌过期均拒绝。外部变更导致后续提交停止。结果未知保留证据并刷新核对。

**Verify:** `cargo test --manifest-path src-tauri/Cargo.toml --lib official_replace`，`cargo test --manifest-path src-tauri/Cargo.toml --lib batch_install`。

### Task 9: 只向 Windows 主界面开放更新命令

**Files:** `src-tauri/build.rs`、`src-tauri/src/{commands,lib}.rs`、`src-tauri/capabilities/main.json`、对应 `src-tauri/permissions/autogenerated/` 文件、`src/{protocol,main}.ts`、`src/launcher-browser-preview.tsx`。

**Dependencies:** Tasks 6、8，主程序设计第 4 节，总设计第 6 节。

- [x] 注册状态读取、检查、下载、开关、稍后、确认升级及官方预览。先验证本地 main 来源，再访问服务。前端传入有限操作和不透明标识，既有插件提交沿用预览授权。
- [x] 只通知主界面刷新，按修订号丢弃迟到响应。对不支持更新的构建不注册前端订阅。

**Distinct test coverage:** find、插件内容和非本地窗口在状态读取前拒绝，参数注入路径、公钥或 URL 失败。仅正式主界面拥有命令，探针路径不变。过期状态不使已撤销的安装动作复活。

**Verify:** `cargo test --manifest-path src-tauri/Cargo.toml --lib production_commands_are_exact`，`cargo test --manifest-path src-tauri/Cargo.toml --lib update_ipc`。

### Task 10: 通用设置和就绪提示

**Files:** `src/launcher-view.tsx`、`src/update-settings.tsx`、`src/update-settings.test.tsx`、`src/styles.css`。

**Dependencies:** Task 9，主程序设计第 2、3 节，总设计第 6 节。

- [x] 展示版本、开关、手动操作、进度、更新说明、重试和重启确认。隐藏时保留提醒，主动打开启动器才展示。单独显示插件就绪数量及查看入口。

**Distinct test coverage:** 下载中不弹窗，不抢输入焦点。Escape 等同稍后，重新启动可再提示。更高版本下载失败时旧包仍可安装。重复 Enter 不重提，说明作为纯文本渲染，Mac 不出现更新入口。

**Verify:** `npm.cmd test -- src/update-settings.test.tsx src/launcher.test.tsx`。

### Task 11: 插件更新选择、授权与逐项结果

**Files:** `src/public-plugin-panel.tsx`、`src/use-official-plugin-update.ts`、`src/plugin-install-dialog.tsx`、`src/public-plugin-recovery.test.tsx`、`src/styles.css`。

**Dependencies:** Task 10，总设计第 5、6 节，批量安装「从选择到确认」「提交与结果」。

- [x] 提供显式切换、逐项选择、兼容性提示与权限预览。按选中顺序提交，单项也携带修订号，成功使用返回的新修订号。取消和关闭时释放未提交令牌。
- [x] 独立呈现已完成、延期、失败、待核对与未执行。刷新失败不覆盖提交结果。

**Distinct test coverage:** 域名、权限、凭据扩展未经确认不能生效。取消后迟到的预览释放令牌。关闭时仅完成已发出的一项，明确未提交可继续，未知结果或外部修改停止。验证键盘及长列表。

**Verify:** `npm.cmd test -- src/public-plugin-recovery.test.tsx src/public-plugin-settings.test.tsx`。

### Task 12: 两条通道联合验收与记录

**Files:** `scripts/test_update_delivery.py`、`docs/releases/windows-update-publishing.md`。

**Dependencies:** Tasks 4、11，总设计第 7 节与主程序设计第 8 节。

- [x] 模拟两个仓库连续发包，使用真实签名样本和本地替身串联发布与恢复，验证互不影响及修复时升版。
- [x] 按验收条目记录已跑、未跑及环境限制。隔离仓库公开、实际 Setup 覆盖、UAC、重启、服务变更和真实输入控制会产生外部影响，本轮不对外发布，不在用户现用机器执行安装测试。后续在获准的隔离环境核验默认和自定义路径、拒绝授权、用户数据、Everything、国内外网络、双主题、焦点与滚动。

**Distinct test coverage:** 先独立升级一个插件，再发布提高最低宿主要求的版本。旧宿主仍能运行旧插件，升级宿主后重新评估被阻止的插件且不重复提示过期包。

**Verify:** `python -m unittest discover -s scripts -p test_update_delivery.py`，`npm.cmd run verify:local`，`git diff --check`。
