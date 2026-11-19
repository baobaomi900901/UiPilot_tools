# UiPilot G0 原生验证器（内部）

此构建只验证 mac_acc 在始终存在的不透明遮罩下的 geometry-only 探测及普通嵌入 CLI 的实际 TCC 行为。使用现有 Mac 分支、`com.uipilot.launcher` 和 `macos-g0-validator` feature；不合并 Windows main，不开放普通截图入口或编辑器。合同、真实遮罩、消费 DTO、嵌入 TCC 与联合冻结仍为 `g0_pending`。

## 构建与启动

原生 Apple Silicon Mac，macOS 15.7.4+，Node 22+，Python 3.11+，Rust 1.96.1，Xcode CLI tools。先安装仓库 npm 依赖。构建要求宿主源码已提交且工作区干净；使用包内完整 Schema、55 个完整样例和原始负例，不接受旧 Issue 字段。

```sh
python3 scripts/build-macos-g0-validator.py \
  --provider-package /Users/mobytang/Documents/RengarTang/code/mac_acc/dist/mac-acc-provider-0.1.0-g0.3.1-internal-reviewed \
  --output /Users/mobytang/Documents/UiPilot-G0-Native-internal
```

输出目录必须不存在，且在仓库外。脚本校验固定 manifest 与每个文件的哈希、大小、路径、完整文件清单及 SHA256SUMS，然后执行下列编译命令，最后组装并签名内部交付目录。它不会执行 Provider 或 `.app`。

```sh
export UIPILOT_G0_PROVIDER_PACKAGE=/Users/mobytang/Documents/RengarTang/code/mac_acc/dist/mac-acc-provider-0.1.0-g0.3.1-internal-reviewed
npm run tauri -- build --features macos-g0-validator --bundles app --config src-tauri/tauri.g0.conf.json
```

只运行第一条构建脚本产生的完整 `.app`；Tauri 原始中间制品尚未嵌入 Provider。用户可从 Finder 打开最终 `.app`，或自行运行：

```sh
open -n "/Users/mobytang/Documents/UiPilot-G0-Native-internal/UiPilot G0 Validator.app"
```

在输出目录中按完整路径打开 `UiPilot G0 Validator.app`。日常版本可留在 Applications 中。两个版本在系统中仍使用同一个 bundle ID，验收前先退出其他 UiPilot 实例，以便区分权限记录。首次打开直接进入 G0 页面，等待用户启动测试。无需修改 JSON。

## 首项人工节点

第一次只点击一次 **「1. 被动握手」**，然后回报页面中的 `passive_observed`、`child_exit.actual`，以及是否出现额外 GUI 或授权提示。此步骤只从该 `.app` 启动 `Contents/Helpers/mac-acc-provider --stdio`，依次执行 `system.ping`、`permission.status`，取得响应后关闭 stdin 并回收 Child。

页面同时显示实际宿主可执行文件路径、SHA-256、PID、嵌入哈希及签名元数据。`trusted=false` 是可观察的被动状态，不是需要立即触发授权的错误。`trusted=true` 也不能独立证明 TCC 的 responsible identity 或合同已冻结。Terminal 权限及终端直接运行 Provider 的结果不能替代这一步。系统设置中的授权主体和撤权行为需要后续单步观察。

G0 页面默认在可滚动、可复制的只读文本域中显示测试日志。用 `⌘F` 聚焦关键词框，匹配计数显示当前序号与总数。Enter 切换到下一处，Shift+Enter 返回上一处，也可使用两侧导航按钮。上方选择器可切换到完整状态或完整 CG 目录。「复制日志」将 host 当前保留的完整测试事件复制为 JSON，搜索只负责定位。复制结果显示在底栏左侧。「清空日志」清除本次运行积累的事件，握手状态和制品信息仍可在完整状态查看。

## 后续遮罩节点（首项通过后才安排）

后续由用户明确点击「2. 冻结屏幕并显示遮罩」。录屏权限仅预检，缺失即停止并提示用户手动处理；不调用任何自动请求权限接口。AX 未授权时保留窗口选择和自由拖框。G0 页面在冻结前隐藏，随后每屏创建始终存在、全屏不透明、拦截输入的原生遮罩。移动鼠标探测；单击锁定当时选择；拖动自由框选；**Esc 原生退出遮罩**，回到状态页查看日志和实际退出方式。

每屏帧通过 ScreenCaptureKit 一次采集，仅留在内存；录制音频、光标均关闭。不隐藏遮罩、不设置输入穿透、不激活目标应用、不点击目标控件来制造命中。原生本地事件监视器在鼠标按下/拖动/抬起时立即撤销在途 AX 发布，并在渲染进程失效时仍能处理 Esc；不安装全局输入监视器。

遮罩就绪后，AppKit 每 50 ms 采样鼠标位置，只在最新采样点保持不变至少 100 ms 后提交一次探测。WebView 负责拖框与按键交互。宿主在提交悬停、开始探测和发布时用 AppKit 检查遮罩是否会接收该点的输入，并在发布时确认鼠标仍停在原点。诊断包含 `first_hover_sample` 和退出时的 `hover_summary`。

鼠标在同一窗口的当前绿框内移动时，先保留框线作为预览，同时撤销旧点的可选候选。停稳后重新探测，命中更小的子元素时更新绿框，返回相同几何时保留原框。离开当前框或窗口时清除绿框。当前点通过复核后显示绿色元素框，确认降级后才显示白色窗口框。已过期的悬停结果不能改变选框。

「查看完整 CG 目录」显示公开 CG 几何目录及显示器布局。`optionAll` 提供全目录，`optionOnScreenOnly` 提供屏上窗口从前到后的顺序。两边的屏上窗口需一致。目录包含窗口 ID、PID/启动身份、layer、onscreen、alpha、bounds，无标题。宿主用 CGWindowID 核对两份 CG 清单和候选变化，传给 Provider 的仍是 AX 引用与几何。零面积 CG 项保留在目录中，几何模型确认它们无法命中或遮挡任何点。坐标统一为全局左上原点 point，几何匹配采用精确比较。

冻结前后布局一致、目录不完整时，遮罩保留冻结画面和自由框选，本会话停用窗口和 AX 候选。`frame_frozen` 记录两次的目录大小、完整状态、`cg_geometry_block` 及 CG 条目诊断计数。显示器布局变化会使冻结画面的坐标映射失效，此时结束本次冻结。

每个私有 Child 按 `apps.list → tree.open(app) → screenshot.windows → screenshot.probe` 建立同一进程启动身份的证据。完整 CG 目录在冻结前后、探测前、发布前都参与校验：同一查询点的最前窗口、目标进程的全部正面积普通窗口（包括屏外窗口）及布局必须一致。与目标进程和查询点均无关的窗口变化可独立于本次匹配。AX 目录必须完整，CG↔AX 归一化几何必须双向唯一，携带真实 window_ref、generation、directory_revision 和 expected_window_bounds。发布前还复核进程启动身份、遮罩状态、录屏预检及请求序号。每次新点先撤销旧候选。目标移动、候选域变化、歧义、超时、撤权、按下/拖动或结果迟到时保留窗口选择或自由框选。

状态日志提供 `AX_directory`、`probe_result`、`publication`、`fallback`、`child_exit` 和跟踪回收状态。诊断白框时，`AX_directory_rejected` 记录目录拒绝原因，`window_association_rejected` 区分缺少精确匹配和多重匹配，并记录 CG 框与最多 12 个 AX 窗口的几何和最小化状态。Provider 仅证明 AX 窗口归属；不证明 CGWindowID、完整树中的最小控件、像素可见性或冻结帧原子一致性。候选字段遵守 `association=ax_window`、`completeness=api_hit_test/tree_complete=false`。不调用 element.read、probe.confirm、旧指认、标签搬运或高亮接口。日志不含目标正文或截图。

## 进程与制品证据

每会话只有一个私有 Child/stdio；一条执行请求加一个最新悬停点，离散输入队列有界。stderr 持续排空，原始尾部在内存中最多保留 8192 字节，仅报告字节数。独立解析器从 stderr 收集包内 schema 允许的 `stage`、`kind`。其中 `directory.AXRole.classification / unexpected_role` 必须带白名单 `role_class`，`directory.AXScrollArea.ancestry / unexpected_role` 必须带白名单 `ancestry_class`。每行最多 160 字节（含换行符），每个 Child 按完整记录去重后最多 64 条。所有读写和等待均为后台异步。收到所需响应后 EOF，先等 3 秒，仍存活则仅终止自有未回收 Child，再等 1 秒，必要时强杀；100ms 回收宽限后仍未完成则后台跟踪 wait，阻止新 Child。记录真实退出码、信号及终止请求，在后台排空后更新最终回收记录。

诊断候选的显示名称为 `UiPilot G0 Directory Diagnostics`。复现后按 Esc 返回，在「测试日志」查找本次遮罩 Child 的 `child_exit.actual.stderr_diagnostics`，可直接从只读文本域复制。如果退出模式为 `reap_pending`，在「完整状态」查看同一 PID 的 `reaps[].stderr_diagnostics`，以 `finished=true` 的报告为准。`stderr_eof` 表示读到独立管道 EOF。stdout 和 stderr 到达顺序独立，诊断也可能丢失。空数组无法证明 AX 目录完整。

交付目录中的 `delivery.json` 和 `.app/Contents/Resources/mac-acc-provider/embedding.json` 记录宿主 commit/dirty、上游 source/dirty、固定 manifest SHA、嵌入前后 helper SHA、helper/host 签名标识和 entitlements。`delivery.json` 另含主程序 SHA、完整制品清单、工具链和构建系统版本。普通 helper 内到外 ad-hoc 重签，无额外授权 entitlement；签名成功不等于 Developer ID/公证或稳定 TCC 身份验收。

上游 manifest SHA-256：`bf893204d2578c31f19872deef91e1b426caf7154ec2ab393e5653a9768f9cf1`。上游 helper SHA-256：`9124e10cd88464f129a4aecf3173023d3f3261ed12290d383978212d31b3d071`。包仅授权 UiPilot 内部集成与验证；二进制、原合同/Schema/文档仅进入内部 `.app` 的 Helpers/Resources，不进入 Git，不公开再分发。

访达目录诊断候选另用 `0.1.0-g0.3.1-directory-diagnostics.1`，manifest SHA-256 固定为 `37bd4025043ac19f866c774e1313fdf96948c815a5147426354019e14aadfddc`。访达角色诊断候选用 `0.1.0-g0.3.1-directory-diagnostics.2`，manifest SHA-256 固定为 `be4e6731a700cb52cad39bff434c258db3a038379f697624193b7ba7203c7212`。两者用同一个 builder 传入各自的 Provider 路径和新的外部目录，生成不同文件名的 `.app`，沿用 G0 宿主签名标识。`delivery.sha256` 对应交付目录中的 `delivery.json`。

角色诊断应用名称为 `UiPilot G0 Finder Role Diagnostics`。复现访达返回白框后，在上述 `stderr_diagnostics` 数组中定位 `directory.AXRole.classification`，复制完整的三字段记录。每次目录调用最多识别本次遍历遇到的首个拒绝条目，角色分类仍需结合条目语义才能判断窗口候选归属。当前候选仅用于取证，阶段保持 `g0_pending`。

访达归属诊断应用 `UiPilot G0 Finder Ancestry Diagnostics` 使用 `0.1.0-g0.3.1-directory-diagnostics.3`，manifest SHA-256 为 `cb9a6ed9675e6ab9e4b6362b8c0e0edd38b564d29d0236970905adfb4cf10a2a`。复现目录失败后，在相同数组中查找 `directory.AXScrollArea.ancestry` 记录。正常退出的记录可点「复制日志」复制，延迟回收的最终记录从「完整状态」中复制。归属诊断仍保留原目录拒绝行为，阶段为 `g0_pending`。

## 自动验证边界

```sh
export UIPILOT_G0_PROVIDER_PACKAGE=/Users/mobytang/Documents/RengarTang/code/mac_acc/dist/mac-acc-provider-0.1.0-g0.3.1-internal-reviewed
cargo test --locked --offline --manifest-path src-tauri/Cargo.toml --lib --features macos-g0-validator macos_g0::
cargo check --locked --offline --manifest-path src-tauri/Cargo.toml --all-targets --features macos-g0-validator
cargo check --locked --offline --manifest-path src-tauri/Cargo.toml --all-targets
npm test -- src/g0-input.test.ts
node --test scripts/macos-host-acl.test.mjs scripts/verify-macos-bundle.test.mjs
python3 -m unittest discover -s scripts -p test_macos_g0_builder.py
```

测试使用离线 Schema、合成几何、fake 子进程和前端队列；不运行真实 Provider，不操作真实 AX、屏幕、遮罩或权限。真实 UI/输入、混合显示器、嵌入式 TCC、撤权、超时与联合冻结均等待用户单步验收，禁止 computer use。正常 Mac 构建的 screenshot capability 保持关闭。
