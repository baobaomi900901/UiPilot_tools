# macOS 截图元素识别联合开发路线

目标是在 UiPilot 冻结画面后，用户把鼠标移到支持的窗口控件上时，能看到并选中与该控件对应的矩形。UiPilot 负责冻结帧、Core Graphics（CG）窗口目录、遮罩、输入和选区。mac_acc 提供可嵌入的普通 CLI，在目标进程的 Accessibility（AX）窗口内验证命中及几何。

**2026-11-23 当前执行 Task 6。** 双方已签认并实现 `g0-candidate-2`，已交付独立内部宿主。阶段为 `g0_pending`。下文 Tasks 1–5 及其检查项保留立项时的工作说明，实施与签认记录见[宿主合同评审](../../testing/macos-g0-candidate-domain-review.md)。

| Task 6 验收项 | 实机结果及后续工作 |
| --- | --- |
| Fixture 控件与单击锁定 | 用户已看到控件绿框，确认单击由遮罩拦截，移开后虚线选框仍留在原处。悬停手感由宿主独立验证，先比较连续移动和停止时的采样派发。 |
| Finder 目录及命中 | 目录完整。独立对照的 10 次应用级探测均命中非窗口对象；9 次裁剪后包含采样点。正式路径在窗口归属检查处回退，点击序号 56 锁定窗口。 |
| Finder 控件绿框 | 待验。下一项可进入实现的证据须能区分同几何但归属互换的窗口，且保留整块选区的可见性检查。现有数据已足以复验本轮判断。 |

原生证据按制品与会话分别记录在[宿主实机记录](../../testing/2026-11-18-macos-g0-native-delivery.md)和[Provider 归属评估](/Users/mobytang/Documents/RengarTang/code/mac_acc/docs/provider/g0-candidate-2/NATIVE_FINDER_EVIDENCE.md)。普通宿主接入与生产交付仍分别由 Tasks 7、8 管理。

## 立项时的证据（2026-11-20）

| 已有证据 | 对开发的影响 |
| --- | --- |
| 独立宿主 `d9d4a61` 已嵌入 `diagnostics.3`，上游 manifest SHA-256 为 `cb9a6ed9675e6ab9e4b6362b8c0e0edd38b564d29d0236970905adfb4cf10a2a`。提供树、属性、全局指认和截图专用 RPC。 | G0 只启用截图所需白名单。普通 Mac 宿主和 G0 验证器是两个编译入口。 |
| 用户已在真实宿主观察被动握手、授权与撤权、Fixture 按钮绿框和自由拖框。此次 Finder 遮罩会话握手成功，冻结前后 CG 目录均完整。 | 可引用既有实机记录。对更换后的制品记录实际嵌入身份，不能仅从 `trusted=true` 推断生产 TCC 归属。 |
| Finder 的原始 AX 窗口目录中遇到 `AXScrollArea`，报告 `application_ancestor`。这次同 PID 父链到达目标应用，沿途未观察到 AXWindow。宿主在 `screenshot.windows` 返回不完整时结束该次采样。 | 尚未得到 Finder 域完整、Finder 控件探测或绿框发布的证据。按 Child 去重的诊断不能证明条目数量、桌面语义或它没有 CG 表示。 |

可核对[宿主完整实机记录](../../testing/2026-11-18-macos-g0-native-delivery.md)、[宿主发布逻辑](../../../src-tauri/src/macos_g0/host.rs)、[Provider 候选域提案「当前合同阻塞点」](/Users/mobytang/Documents/RengarTang/code/mac_acc/docs/provider/FINDER_CANDIDATE_DOMAIN_PROPOSAL.md#当前合同阻塞点)与[Provider 总计划「开发阶段与验收标准」](/Users/mobytang/Documents/RengarTang/code/mac_acc/docs/UIPILOT_SCREENSHOT_INTEGRATION_PLAN.md#开发阶段与验收标准)。

## 技术、约束与执行顺序

- 沿用 Apple Silicon、Tauri 2、AppKit/ScreenCaptureKit 和普通 `Contents/Helpers/mac-acc-provider --stdio`。CLI 0.1.0、ABI 1、protocol 1 是当前基线。合同修订须显式协商。内部 ad-hoc 包仅限 UiPilot 内部集成验证。
- 截图只传有界几何。遮罩在探测时始终不透明并拦截输入，禁止隐藏、穿透、点击或激活目标来制造命中。全局 `element.at_point`、`probe.confirm`、属性正文、树面板及高亮接口不进入截图路径。操作系统的实时 AX 几何与冻结帧没有已证明的原子一致性。
- 完整目录、同一进程启动身份、公开 API、精确归一化矩形、双向唯一、代次/目录版本/布局/采样序号和遮挡复核共同约束发布。窗口移动、超时、歧义、撤权或旧结果到达，立即撤销相应 AX 候选；保留仍可验证的窗口选择和自由拖框。
- **依赖**：Task 1 与 2 并行 → Task 3 联合裁决 → Task 4 两端并行实现及离线复审 → Task 5 独立内部制品 → Task 6 原生 G0 及支持矩阵 → Task 7 普通宿主内部集成 → Task 8 生产发布。Task 3 未通过就在此停住；Task 6 未通过仍使用验证器。
- 下文路径和命令相对于各任务所指仓库。当前文档任务以草案、逐例期望及独立复审作验收。进入行为实现后，每个独立单元先以聚焦测试证实预期失败，再做最小实现、复验和原子提交；不得纳入原有未提交修改。各阶段依次做合同符合性与代码/制品质量复审。自动测试只用离线合同、合成数据和 fake Child。
- 真正捕获、探测、授权、切换窗口和安装由用户操作。人工节点一次只给一个动作；不使用 computer use，不自动申请权限或启动真实 AX 测试。此阶段不合并 Windows main，不开发完整截图编辑器。

## 当前阶段可单独转交的任务

### Task 1: mac_acc agent 修订 AX 候选域和几何关联草案

**Files:** mac_acc 的 `docs/provider/FINDER_CANDIDATE_DOMAIN_PROPOSAL.md`，拟议修订的合同、完整 schema 草案与样例独立于已交付 candidate-1。

**Dependencies:** 已有 diagnostics.3、[提案「初始枚举与每次探测复核共用规则」](/Users/mobytang/Documents/RengarTang/code/mac_acc/docs/provider/FINDER_CANDIDATE_DOMAIN_PROPOSAL.md#初始枚举与每次探测复核共用规则)、[Finder 实机记录](../../testing/2026-11-18-macos-g0-native-delivery.md)。与 Task 2 并行，只交付设计，保持 `g0_pending`。

- [ ] **当前工作**：将 `axwindow_rooted_v1` 明确列为待双方接受的产品范围。草拟原始目录完整、域分类完整、原始/排除计数、分类标识、失败空目录及无可用 revision 的约束。保留初次双遍枚举及 probe 后全目录复核。排除条目的对象、角色、父链身份也进入基线。指定原始条数、链深、访问数、总时间、有界临时/保留引用和跨会话准入与回收。
- [ ] **必须回答的反例**：被排除条目可能有正遮挡查询点的 CG 窗口 R；保留的 AXWindow 几何也恰为 R，而它自己的 CG 窗口缺席或在其他域。过滤后出现单对单依然可能选错。写出足以拒绝这一歧义的公开证据、读取预算与失败输出；若现有信息无法区分，写明可观察上等价的两种情况、保证损失及需谁明确接受。待共同裁决前该例白框。提案中的 `application_ancestor` 本身不足以免除竞争。
- [ ] **交付给 UiPilot**：版本和域绑定的完整请求/响应草案，列明握手 feature、windows/probe 回显及失败分支；附一份按用例编号排列的输入、预期结果、尚待共同决定的条目。保留协议错误、权限与会话错误的原有语义。本阶段不改 Provider 行为、不另发包。

**Distinct test coverage:** 为正常 AXWindow、原始目录短页/未知角色、错 PID、窗口缺几何、最小化字段类型错误、父链循环/跨进程/截断、排除数量相同但对象被替换、并发临时引用预留超限分别写预期。基线失效后旧 probe 不可发布；失败归还本次预算，不释放别的会话引用。

**Verify:** 在 mac_acc 执行 `git diff --check`，并用 `python3 -m json.tool` 逐个解析新建的完整 JSON 草案。独立审核人逐项比对样例与规则，记录保守拒绝或剩余风险；JSON 语法通过只作为格式检查。

### Task 2: UiPilot_tools agent 定义 CG 三个范围与冻结遮挡用例

**Files:** 拟新增宿主评审稿 `docs/testing/macos-g0-candidate-domain-review.md`，以 `src-tauri/src/macos_g0/{model,native,host}.rs` 为只读依据。

**Dependencies:** 已有 [CG 配对模型](../../../src-tauri/src/macos_g0/model.rs)、[捕获和目录枚举](../../../src-tauri/src/macos_g0/native.rs)、[消费设计「G0 双方交付与最小实机点」](../specs/2026-11-16-macos-screenshot-mac-acc-design.md#g0-双方交付与最小实机点)。与 Task 1 并行，只交付设计，保持 `g0_pending`。

- [ ] **当前工作**：提交三个范围的谓词和反例表。可选目标取查询点前方且满足可见性、层级、身份和有效几何的窗口。同 PID、layer 0 的正矩形构成较宽的竞争集合，含屏外或 alpha=0 的同几何项。点遮挡按完整前后层序判断，含其他进程与层级；属性未知或目录不一致则不能确立可见目标。解释提议的 `cg_visible_normal_v1` 只作可选域时如何保住后两者，并列出其余未解决的误配。禁止标题、私有 ID、距离或容差兜底。
- [ ] **交付合成用例设计**：记录冻结前、冻结后、发布前的窗口集和顺序，标明预期为绿框、白框或仅自由拖框。加入置顶 Find 窗口遮住另一应用的例子：目前宿主过滤整个自身 PID，实际截帧排除窗口列表为空且仅尝试隐藏主窗。比较「确认所有常规宿主窗口均不在帧内」与「保留宿主窗口作为遮挡物，单独识别本会话遮罩」并提出推荐方案。
- [ ] **待共同决定**：鼠标点暴露、控件右半被浮窗覆盖时，当前发布的是 AX 窗口/滚动祖先裁过的矩形。明确吸附整矩形的可见性承诺、跨屏间隙和非矩形剩余可见区域如何降级，不能用包围框填补遮挡。把 Task 1 的同矩形误配列为独立反例。
- [ ] **性能记录设计**：若排查跟手性，定义从采样、驻留、CG 枚举、排队、RPC 到发布复核的耗时字段，只带请求序号和数值。目前移动采样 50 ms、同点驻留 100 ms，最终还会在主线程读取 CG。预览可保留旧框，点击须有新证据，父框内仍要能探测子元素。此阶段产出测量设计，不调参数、不接正式截图入口。

**Distinct test coverage:** 点上被跨层窗口盖住、同矩形屏外/透明竞争、点外部分遮挡、自身置顶 Find、两个显示器之间留空，以及先改变窗口/布局再收到旧序号。每个反例注明哪些对象留在竞争或遮挡集合、UI 可以继续做什么。

**Verify:** 在 UiPilot_tools 执行 `rg -n 'fn (front|stable_window_at|associate|snapshot)|excludingWindows|HOVER_DWELL|sequence.publish' src-tauri/src/macos_g0` 核对评审表与代码，再用 `git diff --check` 检查文档。输出带逐例期望和未决项的评审稿给 mac_acc。

### Task 3: 双方裁决两个阻断点并签认候选合同

**Files:** Task 1 的候选域提案及合同草案、Task 2 的宿主评审稿。

**Dependencies:** Tasks 1、2 完成并互审。

- [ ] **阻断点一**：双方逐项确认 CG 可选域、竞争域、遮挡域及其版本。域收窄后仍须保留透明/屏外同几何竞争、前方覆盖物和未知状态拒绝。
- [ ] **阻断点二**：双方对被排除 ScrollArea 可能有 CG 表示的误配形成书面决定。优先选择可验证的拒绝条件。若仅能支持更弱的关联，把范围、反例和可能错误吸附的后果交由产品负责人显式决策；在缺少该决定时维持白框。即使按新域发布，Provider 仍只证明 AX 窗口归属。
- [ ] **退出条件**：产品对仅支持可验证 AXWindow 后代有明确决定；两边确认上述两点、成功/失败完整样例、原始与域完整语义、候选修订与域 ID 的双向绑定。宿主另外绑定 CG 域版本、启动实例、窗口引用/代次/目录版本、冻结布局和请求序号。明确命中 AXWindow 根自身时是回退到窗口选择，还是可作为控件候选，以及各自的界面状态。规定失效或替换域、修订、权限或启动实例时退役旧目录缓存和全部在途候选。写明旧宿主遇新包、新宿主遇意外旧包或混用域时的拒绝行为。未达成则记录 `deferred`，继续使用 candidate-1，后续任务不上线。

**Distinct test coverage:** 用相同 JSON 和成对的 CG/AX 输入在纸面逐例推导结果；包含只改域、只改修订、计数不自洽、无完整域带 revision、失败带候选几何和单对单误配。双方对同一例输出须一致。

**Verify:** 各仓执行 `git diff --check`。原审核 agent 复审两份草案和对应完整样例，两个项目分别在评审记录注明修订、接受/拒绝/延期及理由。此处签认仅授权实现候选合同，运行阶段仍为 `g0_pending`。

## 联合决策通过后的开发路线

### Task 4: 双端实现经签认的合同并离线互测

**Files:** mac_acc 的 `native/Sources/AXBackend/ScreenshotGeometry.swift`、`tests/provider/test_contracts.py`、`native/Tests/AXBackendTests/` 与版本化 schema；宿主 `src-tauri/src/macos_g0/{contract,dto,model,process}.rs` 及离线合同输入。

**Dependencies:** Task 3 明确通过。两边可用获准共享的合同输入并行。

- [ ] mac_acc 共用一套目录分类与复核实现。UiPilot 实现严格消费 DTO、握手和 CG 拒绝路径。新修订与旧修订隔离；最终宿主构建以实际候选包内的完整 schema/样例为准。双方均不得新增任意 renderer/plugin 调用 Provider 的入口。
- [ ] 复用已有 Child/stdio 生命周期和有界诊断，保持最多一个在途加一个最新点；退役会话、拖动、关闭或撤权后到达的结果不可发布，保留可行的窗口/自由选择。

**Distinct test coverage:** 执行 Tasks 1–3 约定的所有正反例及严格词法/UTF-8 字节/非有限数/多余字段断言；请求 A 发出后，移动或按下产生 B，迟到的 A 不能覆盖 B；非 G0 窗口调用受限命令需在读取目标之前被拒。

**Verify:** mac_acc 使用已安装测试依赖的解释器运行 `PYTHONPATH=scripts python3 -m unittest discover -s tests/provider -p test_contracts.py`；宿主在已配置对应内部合同输入后执行 `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --features macos-g0-validator macos_g0`。确认新合同、反例和 fake Child 测试均实际执行，再进入打包。

### Task 5: 生成独立内部包并复审整个嵌入宿主

**Files:** mac_acc `scripts/provider/package.py`；宿主 `scripts/build-macos-g0-validator.py`、`scripts/test_macos_g0_builder.py`、仓库外专用交付目录。

**Dependencies:** Task 4 两端通过。

- [ ] mac_acc 提供新版本完整内部包、许可、精确 manifest SHA、源码 commit/dirty。宿主 pin 指定版本/哈希，校验逐文件尺寸及哈希、SHA256SUMS，将普通 CLI 放入 Helpers、元数据放入 Resources，保留旧交付。由内到外签名，单列上游与重签后 helper 哈希、宿主及交付清单哈希、签名身份与权限项。
- [ ] 复用私有 Child、独立 stderr 和既有退场预算：收齐所需响应后 EOF，等 3 秒，仅终止自有 Child，再等 1 秒，必要时强杀并跟踪回收。UiPilot 整包脚本只组装与校验，不启动 Provider。mac_acc 既有制品流程可执行被动版本、ping 和权限状态检查。两者均不查真实目标 AX、不操作 GUI；被动制品检查不构成嵌入式 TCC 证据。

**Distinct test coverage:** 缺文件、错误清单 pin、混入旧 schema、签名后字节变化；stderr 最终诊断晚于 stdout 或进程退出时仍能按 Child 收齐。

**Verify:** 宿主执行 `python3 -m unittest discover -s scripts -p test_macos_g0_builder.py`。以下变量均指向本次新制品：在上游包目录运行 `shasum -a 256 -c SHA256SUMS`，对宿主运行 `codesign --verify --deep --strict --verbose=2 "$G0_APP"`。原审核 agent 复审代码和制品，交付绝对路径、入口与证据清单。

### Task 6: 用户在新宿主核实 Finder 目录与控件绿框

**Files:** `docs/testing/2026-11-18-macos-g0-native-delivery.md` 或独立后续验收记录、相应交付清单。

**Dependencies:** Task 5。

- [ ] 先由用户从新版 .app 被动握手，核对嵌入 Child、被动权限与退出方式。需要对应系统授权时由用户自行操作。后续每取得一个结果再给下一步。
- [ ] **Finder 第一关**：在真实不透明遮罩下只确认同一 Finder 启动实例、当前域与 `directory_complete=true`。若失败，带本次 Child 的白名单诊断退回负责方；不进行绿框验收。
- [ ] **Finder 第二关**：另一步检查目标控件的 `screenshot.probe` 候选、`publication.accepted=true`、当前序号及肉眼重合的绿框。还需核对 Fixture 正常路径、真实不完整目录下的白框/自由框和本次变更影响的撤权、迟到、布局或遮挡行为。相同制品/条件的既有用例可引用证据。
- [ ] 双方用制品身份、操作、期望、实际、证据和剩余限制确认 G0 支持矩阵，明确冻结/退回的决定；单个成功样本不能自动升级 `g0_pending`。

**Distinct test coverage:** 分辨目录失败、配对失败、probe 无候选及宿主拒绝发布。按 Esc 后迟到的结果不会恢复遮罩；用户所见绿框要与同一会话发布记录对应。

**Verify:** 各次由用户复制 G0 测试事件数组。离线运行 `jq '.[] | select(.event == "AX_directory" or .event == "probe_result" or .event == "publication" or .event == "child_exit")' "$G0_EVENTS"`，结合各次现场观察核对目标、序号及结果。终端 smoke 不能代替嵌入式证据。

### Task 7: 把通过验证的几何服务接入普通 Mac 截图

**Files:** `src-tauri/src/platform.rs`、`src-tauri/src/macos_host.rs`、`src-tauri/src/screenshot/`、从 G0 提取的私有适配层、截图专用 ACL 和宿主界面。

**Dependencies:** Task 6 的联合决定及支持矩阵；Provider G1–G4 收口。按[消费设计「可先推进与验收」](../specs/2026-11-16-macos-screenshot-mac-acc-design.md#可先推进与验收)进入另行安排的产品开发。

- [ ] 普通宿主以内部开关接入经验证的服务，沿用其私有接口，UiPilot 负责遮罩、输入、选区和输出。将 Task 2 明确的自身窗口与局部遮挡策略实施并验证。对手感有疑问时先取得分段时延，再优化调度，并验证父控件内探测子控件。
- [ ] 先交付冻结→控件/窗口选择→自由拖框→取消或输出的最小闭环。复制、保存及随后完整编辑器按[原产品计划 Task 4](2026-11-16-macos-screenshot-mac-acc.md#task-4-对齐完整截图交互并交付最小人工节点)另行安排，遵循宿主 UI 规范。

**Distinct test coverage:** 在置顶 Find 覆盖目标时不会选择背后控件；自身窗口扩大、局部遮挡、跨屏空洞均符合签认语义。老会话保存完成不关闭新会话。只允许当前受信任截图窗口发起选择操作。

**Verify:** `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib screenshot` 及 `npm run build`；普通宿主新增回归用例须实际运行。内部验收单记录与 G0 验证器的拓扑差异并补测受影响部分。

### Task 8: 生产制品、授权与签名放行

**Files:** 双方发布清单及许可、宿主签名流程和 G5/G6 验收记录。

**Dependencies:** Task 7、明确生产再分发权、宿主生产签名与目标渠道放行条件。

- [ ] 权利人给出生产嵌入/再分发授权后，绑定最终 Provider 和宿主制品身份。对目标渠道完成 Developer ID 签名、公证等要求，检查架构、依赖、嵌套签名与清单。
- [ ] 用最终安装和升级路径验证实际 TCC 责任主体、拒绝/授权/撤权后的行为。未取得授权或发布签名证据时，继续保留内部交付，G0 实测不代替生产放行。

**Distinct test coverage:** 生产签名和内部 ad-hoc 签名、变更前后 helper 哈希分别记录；升级引起 TCC 变化时有可辨别提示和可用降级。

**Verify:** 在目标渠道的最终制品上运行 `codesign --verify --deep --strict --verbose=2 "$RELEASE_APP"`；使用已装订公证票据的 Developer ID 路径时运行 `xcrun stapler validate "$RELEASE_APP"`。许可与 TCC 原生记录须另由双方确认。

## 可选的独立实时 Inspector

若产品另需与 Mac ACC.app 相似的实时指认、元素树或属性面板，另行定义用户主动打开的模式、权限边界、独立会话和界面。现有全局指认命中的是当下最前方的可访问对象；全屏遮罩也可能成为命中对象。它适合在遮罩之外实时检查。截图验收继续使用目标进程内、AXWindow 归属可复核的几何证据。[Provider 提案「与 Mac ACC.app 鼠标指认的差距」](/Users/mobytang/Documents/RengarTang/code/mac_acc/docs/provider/FINDER_CANDIDATE_DOMAIN_PROPOSAL.md#与-mac-accapp-鼠标指认的差距)
