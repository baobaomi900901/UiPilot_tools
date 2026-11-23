# macOS G0 CG 候选域与冻结遮挡评审稿

状态：提案，供 UiPilot 与 mac_acc 的 Task 3 共同裁决；仍为 `g0_pending`，不改变现有行为或 candidate-1 合同。本文是合成设计，不是实机验证。AX 目录分类及其完整性以双方待签认合同为准。

## 三个不同的范围

坐标均为同一冻结显示布局下的全局逻辑坐标；矩形边界和点包含规则须双方固定，比较使用精确归一化结果，不使用标题、私有 ID、距离或容差消歧。CG 系统窗口引用仅用于同一次观察中的身份及前后复核，不作为 AX 配对证明。

1. **可选域 `cg_visible_normal_v1`（提议）**：完整且一致的 CG 目录中，查询点所在实际显示器内，按已知前后顺序找到覆盖该点的最前项；该项必须 onscreen、alpha > 0、layer 0、正且有限的有效矩形、有效 PID 和可复核的进程启动身份。它必须是可选目标而非本会话遮罩或其他宿主窗口。前方未知对象、未知属性、次序无法确定或目录不一致时，不能跳过它推定后方可见。
2. **竞争域**：在完整的全量目录中，目标 PID 的所有 layer 0、有限正矩形窗口，包括屏外、alpha=0 及不在可选域中的条目；与目标同矩形的 CG 条目必须恰好一个，完整 AX 域中同矩形也必须恰好一个。比较冻结前、冻结后和发布前该进程域及启动身份；变化或不可读则拒绝。屏外项无需虚构层序，它仍参与唯一性检查。
3. **遮挡域**：已知 onscreen、alpha > 0、正矩形且可能覆盖查询点或拟发布区域的所有层级、所有进程窗口，按可证明的前后顺序处理，包括普通宿主窗口。以矩形作为保守覆盖上界，不能凭透明像素或非矩形形状假设露出；完全透明项不遮挡，但仍可能竞争。未知或不一致时不能证明可见。仅在确认身份、代次、位置和遮罩拦截状态后排除本会话截图遮罩；不能按宿主 PID 全部排除。

`cg_visible_normal_v1` 仅约束选择，不得用其过滤全量竞争域或遮挡域。当前 `front` 按 onscreen 顺序找正 alpha 的点覆盖项，`stable_window_at` 比较同 PID layer 0 正矩形集合，`associate` 做精确双向几何唯一；`native::snapshot` 组合全量与 onscreen 目录并拒绝不一致。但当前 `decode_window` 排除整个自身 PID，不能满足上述宿主遮挡提议。空矩形可留在目录但不参与竞争或遮挡；无法解析的属性使目录不完整。可选域不证明 AX 与 CG 是同一个原生窗口，也不能证明冻结帧和实时 AX 原子一致。

## 合成场景与期望

以下 `B/A/P` 分别为冻结前、冻结后、发布前完整快照；`>` 为前到后，屏外项在花括号中，无层序承诺。除明确变化外，剔除经验证的 M 后，三次集合、显示布局、目标启动身份一致；B 为捕获前目录，A 为捕获完成后、建立遮罩之前的目录，P 为遮罩建立并验证后的发布前目录。遮罩仅在 P 出现，记为 `M`，只有通过会话身份、创建代次、位置及拦截验证才可豁免。若 A 实际在遮罩建立后取得，必须同样验证并剔除 M 后才能比较；不能假定遮罩天然存在或天然可信。`T` 是外部目标，`C` 是其同 PID layer 0 竞争项，`O` 是其他进程或其他层级遮挡物，`F` 是宿主 Find。假定 AX 目录完整、目标 AXWindow 与 T 精确唯一匹配、probe 证据有效；只有相应用例明确覆盖这些假设。绿色是可发布控件候选，白色是仍可证明的窗口选区，自由是遮罩和帧仍有效时仅可自由拖框；自动吸附失效时，在帧、布局、录屏权限和遮罩仍有效的前提下可继续手动自由拖框；恢复自动吸附须重冻结。每次发布还需会话、布局、目录修订、序号和权限均有效。

| 编号 | B / A / P 的集合和顺序；查询点 | 竞争、遮挡及期望 |
|---|---|---|
| 1 基线 | `T / T / M>T`，点在 T 控件内 | 竞争 `{T}`，无前方遮挡，且 excluded_count=0；其他门禁成立时绿框。 |
| 2 跨层盖点 | `O>T / O>T / M>O>T`，O 为非零层或另一进程且盖点 | T 竞争 `{T}`；O 留在遮挡域，不能选择后方 T。O 若自身符合可选和 AX 条件可独立评估，否则仅自由拖框。 |
| 3 同矩形屏外 | `T,{C} / T,{C} / M>T,{C}`，C 与 T 同 PID 同矩形但 onscreen=false | 竞争 `{T,C}`，C 不遮点；禁止关联绿框。T 可验证为点上窗口则白框，亦可自由拖框。 |
| 4 同矩形透明 | `T>C / T>C / M>T>C`，C 与 T 同 PID 同矩形且 alpha=0 | 竞争 `{T,C}`，C 不遮点；白框或自由拖框，不能因不可见删去 C。 |
| 5 控件部分被盖 | `O>T / O>T / M>O>T`，点在控件左半露出，O 覆盖右半 | 竞争 `{T}`；O 不盖点但遮挡候选区域。整矩形可见性未获证明，提议不发布绿框；若整个 T 也被部分遮挡，窗口整框同理不得宣称完整可见，仅自由拖框；支持区域选择须另签合同。 |
| 6 宿主 Find 置顶 | `F>T / F>T / M>F>T`，F 盖住 T 的点 | F 留在遮挡域，T 的竞争域仍 `{T}`；不得穿过 F 选择 T。F 可否作为宿主窗口选区另行裁决，保守仅自由拖框。现有自身 PID 过滤可能错误选中 T。 |
| 7 显示器间隙 | `T / T / M>T`，两显示器间有空隙，点在显示器上但候选矩形跨空隙 | T 竞争 `{T}`；空隙不是已捕获像素，不能用包围框填补。提议拒绝整候选绿框及跨空隙窗口整框，仅自由拖框（限制在实际捕获区域）；点在间隙时不产生选择。 |
| 8 旧结果 | B 为 `T`，A 为 `T`，P 为 `M>T`；请求序号 10 发出后新采样产生序号 11，再收到 10 | 10 不得发布或覆盖 11；帧及遮罩仍有效时可自由拖框。若目标移动，停用自动吸附并允许在有效帧和遮罩下手动拖框；布局失效则退役会话。恢复自动吸附须重冻结。 |
| 9 不完整 | `T / T / M>?>T`，P 存在属性未知、顺序冲突或目录不一致 | 未知项不得从竞争或遮挡判断中静默删去；不确立 T 可见，清除绿白框；帧、布局、录屏权限和遮罩仍有效时可手动拖框，恢复自动吸附须重冻结。 |
| 10 被排除 AX 的同矩形误配 | `R / R / M>R`；R 是被 AX 域排除条目的 CG 表示；保留的 AXWindow 恰有 R 几何，其真实 CG 缺席或在其他域 | CG 竞争 `{R}`，点上无遮挡，过滤后仍看似一对一；无法证明 R 对应保留 AXWindow。无足够公开证据拒绝误配时不得发布绿框；R 可验证时白框或自由拖框。与透明/屏外竞争是独立问题。 |

白框也必须基于当前可证的窗口及其选区可见性，不能把 AX 配对失败解释为窗口不可见；无法证明白框时，帧、布局、录屏授权及遮罩仍有效即可退到自由拖框；目录不完整还须暂停自动吸附，恢复吸附须重冻结。预览旧框仅为暂态视觉反馈，不是可点击证据，失效时须清除或明显禁用；点击须针对当前点重新取得有效证据。

## 宿主窗口与区域承诺

现有捕获使用空 `excludingWindows`，启动时只尝试隐藏主窗；因此「确认所有常规宿主窗口均不在帧内」需要对每次冻结覆盖所有宿主窗口、异步隐藏完成及帧中缺席建立可验证证据，新增窗口也会破坏该前提。推荐保留常规宿主窗口为遮挡物，并以会话绑定的窗口身份单独排除已验证的遮罩；冻结前后及发布前比较相关状态。遮罩只在冻结后出现，必须证明其确是本会话遮罩并拦截输入，不能用隐藏或穿透来探测。若不能可靠区分遮罩和普通窗口，拒绝可见性证明。此方案也需要验证捕获内容与 CG 目录的一致性，不能单靠进程身份推断帧内容。

建议绿框承诺：整个最终吸附矩形均位于实际冻结显示区域且无任何前方可能遮挡物；只证明鼠标点暴露不足以保证整矩形。AX 窗口/滚动祖先裁剪只约束所属几何，不证明前景可见。跨屏空隙、部分遮挡产生的非矩形剩余区域均不以外接矩形补全；当前矩形接口保守降级。本阶段不采用只选可见子矩形、多区域或仅点可见的弱承诺；AXWindow 根按产品决定仅作窗口级选择。窗口白框也须明确同样的整框承诺，否则仅自由拖框。

## 性能记录设计

仅在排查跟手性时增加按请求序号关联的数值耗时，不记录点、标题、应用名称或其他内容。用单调时钟分别记录：采样到驻留满足、驻留等待、CG 枚举及目录合并、队列等待、RPC 往返、发布前主线程排队及 CG/身份/遮罩复核、从采样到最终决定；注明取消、超时和失败的数值状态，避免把丢弃请求当成功样本。各阶段边界须避免重叠重复求和。现有移动采样 50 ms、同点驻留 100 ms，发布前主线程再次读取 CG；本阶段不调参数。预览可暂留旧框但点击必须有当前证据，移动到父框内部仍须继续探测子元素。

## 待共同裁决

- 接受三个域及版本绑定、完整性和未知状态拒绝的确切语义；明确 alpha、层序及帧一致性可获得的证据边界。
- 决定被排除 AX 条目可能有 CG 表示时如何以公开证据拒绝误配；无法区分时保持白框，弱关联及可能错误吸附须产品负责人明确接受。
- 决定整矩形可见承诺、跨屏空隙、非矩形剩余区域、宿主窗口可否被选中及 AXWindow 根命中；在决策前按上述保守结果处理。
- 约定冻结与发布快照的变化、序号和目录修订失效规则，并用双方相同输入复核各例；绿框不构成帧与 AX 原子一致的保证。

## Task 3 消费端技术裁决记录（2026-11-20，未代签）

对照 mac_acc 的 `g0-candidate-2/CONTRACT.md`、`TASK3_ALIGNMENT.md`、schema、正负样例、cases 和离线校验器。本记录是消费端建议，不是联合签认或产品决定；candidate-1 和 `g0_pending` 继续生效，Task 4 不启动。

| 项 | 消费端意见 | 尚需决定或修正 |
|---|---|---|
| D01 | 技术上接受 `axwindow_rooted_v1` 加 `reject_if_exclusions_v1` 的保守门禁作为候选；完整域不等于可发布。宿主独立检查 excluded_count=0。 | 产品须接受覆盖损失；有排除时 Finder 至多经独立全窗验证后白框。 |
| D02 | 接受 C10A/B 不可区分及命中前拒绝；不把更宽 CG 竞争域视为解决此问题。 | 若产品要求有排除时绿框，须更强公开证据，或另行书面决定弱策略、范围和可能误吸附后果；本稿不接受弱策略。 |
| D03 | 宿主侧技术评审接受三域、整矩形捕获并集和无前方遮挡策略；普通宿主窗口保留，仅验证本会话遮罩后豁免。可用名称为 `cg_visible_normal_v1`、`cg_identity_competition_v1`、`cg_foreground_occlusion_v1`、`captured_unoccluded_rect_v1`、`session_verified_mask_v1`，作为一个版本组合绑定宿主会话。 | 产品已决定覆盖范围和已知分时限制；双方仍需完成合同互审。不能将当前实现当成支持。 |
| D04 | 技术建议 AXWindow 根返回 `no_candidate/window_root_only`，窗口选择另过全窗证据；普通宿主窗口暂不作为可选目标。 | 双方及产品确认 UI 行为；不能保证一定白框。 |
| D05 | 字段和失败设计方向可用，尚不能签认；见下述校验缺口、请求 ID 和失败优先级。 | 双方补齐实际 wire/状态机测试和精确失败、退役与配额规则后重新审核。 |

坐标建议采用全局左上逻辑 points、左上包含右下不包含，边接触不构成正面积遮挡。只验证最终矩形：前景 O 遮住同一窗口的其他部分不妨碍完整露出的控件通过；但整窗白框仍不合格。自由拖框须限定在实际捕获显示区域并集，不能将空洞用外接矩形填上。B/A/P 的相关遮挡物不同即保守拒绝旧帧证据；三次相同仍不能排除采样间瞬变，也不能证明 AX 与冻结像素原子一致。

**新增交叉用例：** J11a：B 为 `O>T`、A 为 `T`、P 为 `M>T`；J11b：B 为 `T`、A 为 `O>T`、P 为 `M>O>T`。两者均不得用 P 的当前状态证明冻结内容，清旧候选；帧和遮罩有效时仍可手动拖框，恢复自动吸附须重冻结。J12：B/A 为 `O>T`、P 为 `M>O>T`，O 遮 T 另一部分但不碰完整候选及查询点；其余门禁成立时可绿，整窗白不成立。J13：B 为 `F>T`、A 为 `T`、P 为 `M>T`，不能把 F 当前缺席当作帧内缺席证据，停止旧帧自动吸附，帧和遮罩有效时可手动拖框；恢复自动吸附须重冻结。这里 M 是捕获后建立的遮罩；F 是普通宿主窗口，不可豁免。

**可复核输入与结果：** [CG 合成输入](fixtures/macos-g0-task3/cg-cases.json) 和 [离线计算器](fixtures/macos-g0-task3/check_cg_cases.py)，执行 `python3 docs/testing/fixtures/macos-g0-task3/check_cg_cases.py`，实测 14/14 通过：01、J12 为 green；03、04、10 为 white；02、05–08 为 free；09、J11a、J11b、J13 为 manual_only（帧和遮罩有效时可手动拖框，恢复自动吸附须重冻结）。输入数组按前到后；屏外对象只参与竞争，不以其数组位置证明层序。为便于跨仓复核，文件统一省略 P 中已验证的 M，假定其验证成功；M 未建立、身份或拦截无法验证均应拒绝，不能由本简化计算器证明。合成器假定候选有效、进程身份和其他协议条件成立，仅计算列明的 CG/排除门禁，变化时保守拒绝整快照；不是运行代码、真实 CG 或逐像素验证。例 10 代表 C10A/B 的同一可观察输入，真值不作为算法输入。

### 协议复核与阻断

- 握手 W00/W01、请求 W02/W05、完整目录 W03/W04、候选 W06、业务失败及 E00–E20 由上游 schema 检查；请求携带修订、域、策略，业务结果回显，协议错误不要求回显。协商不匹配在发请求前停用；请求本身值错应在读取目标前 `invalid_params`。当前 schema 的 windows/probe 请求允许缺少 `id`，但跨消息检查直接索引 ID；必须明确是否禁止通知、ID 字符串长度及响应绑定规则，并补对应正负例，不能默认为有响应。
- available 目录要求三种完整标志、修订和计数，消费端还须检查 `raw_count = windows.length + excluded_count`、ref 唯一同 session/generation、app 启动身份。失败空列表且无可用 revision/计数；candidate 的 excluded_count 必须为 0、回显版本/域/策略和目标身份、引用/修订/几何/tag 与请求及目录一致，点与裁剪几何须合法。失败结果不可带候选几何；原协议 error 保持错误语义，不要求业务回显。应用、引用、版本或请求不匹配一律拒绝，不能沿用旧绿框。
- 上游验证器实测通过 42 个 wire 样例、6 个结构/语义负例、21 个抽象场景及 15 个跨消息变异；它是离线 schema 与有限语义检查。另以其 parser/schema 实测拒绝整数 `1.0`、超安全整数、布尔整数、129 字节 UTF-8 tag、客户端自报 excluded_count、失败携带 bounds、重复键、无效 UTF-8、NaN 和超范围指数。该检查不证明所有整数词法、UTF-8 上限、消息总字节、裁剪或失败优先级已穷尽；应补精确边界和逐失败分支的真实序列化输入，避免仅验证 Python 对象。
- 现有 `validate_exchange` 只连接两条可用目录链，部分变异可能先被 schema 拒绝；并未完整验证握手到目录再到所有业务失败/error 的回显、跨消息计数和请求 ID。需要补充同 schema 合法但跨消息错误的非候选、不同 session/generation、替换启动实例、混用修订/域/策略、计数不自洽、失败携带 revision/几何等逐例检查，并确认错误响应的 ID 对应规则。
- 资源和退役仍是文字/抽象断言：同连接临时及新旧基线峰值原子预留、失败仅回收本请求、跨会话不释放他人资源；修订/域/策略/权限/启动身份、会话代次、CG 版本组合或布局变化时退役缓存和所有在途候选。合同评审应以离线事件序列确定旧请求发出→变化并退役→新请求建立→旧结果迟到的预期，并明确撤权/超时与排除门禁同时发生时的错误优先级。实际锁、回收和不调用 hit-test 的实现测试归 Task 4；当前抽象 `decision` 不能证明运行时行为。
- 遮罩和冻结生命周期的宿主设计及离线反例见下节；实际实现与原生验证归后续阶段。不能仅以这些设计证明运行时行为。

上述阻断解决前，所有候选修订、三域和产品策略均处于待共同决定状态。性能计时使用宿主单调时钟给端到端耗时；跨进程只传各自时长及序号，RPC 内部阶段与总往返不可重复累加。本次未触碰运行实现、真实 AX、GUI 或制品。

## 产品负责人决定（2026-11-20）

产品负责人选择分阶段交付：首阶段只支持能够验证 AXWindow 归属、且整块最终选区可证位于实际捕获区域并无遮挡的控件。有排除条目或存在关联歧义的 Finder，只提供经独立验证的整窗白框；不能证明整窗时仅自由拖框。同时继续研究更强的公开证据，不接受放宽关联后可能错误吸附。

AXWindow 根命中只作窗口级选择，仍需独立通过整窗可见性与稳定性门禁；普通宿主窗口本阶段只作为遮挡物。冻结画面和实时 AX 是分时观察，其非原子性作为已知限制记录，不能描述为原子保证。

此决定明确了 D01–D04 的产品取舍，不代表技术互审已经通过，也不解除 D05 及上文所列技术阻断。须待技术互审通过并收到审核协调端指令后，才能开始 Task 4；在此之前继续 `g0_pending`，不改变运行逻辑或制品。

## 宿主冻结与遮罩生命周期：本地技术签认

2026-11-20 消费端对以下**设计**签认；这不签认 Provider 的 D05，不构成双方联合通过，也不授权 Task 4。产品已接受分时观察的已知限制，不接受由此放宽误吸附门禁。

### 固定顺序及现状

1. 为本次捕获分配不可复用的会话代次和 token，核实采集前条件。现行 G0 在主线程尝试隐藏 `main`，不核实其他宿主窗口缺席；该尝试既不保证成功，也不是将宿主窗口从 CG 中剔除的依据。
2. 取完整目录 B（冻结前），随后基于 B 的显示布局捕获本次帧，再取完整目录 A（冻结后、建立本会话遮罩前）。帧保存每个实际成功捕获的显示区域及布局；捕获失败或显示布局 B/A 不一致则废弃帧，不建立可选会话。B/A 的相关候选及遮挡证据必须一致才能证明冻结目标；对不完整、未知和不可比较按失败处理。与目标无关的变化不必全局阻断，但必须能证明它不影响查询点、最终矩形、竞争或遮挡；无法证明即按相关变化处理。CG 目录和帧仍非原子，B/A 相同不能排除两次之间瞬变。
3. 固定帧后，以当前代次为每个已捕获显示器创建独立遮罩；绑定实际原生窗口身份、创建代次、对应显示器及确切坐标，记录会话所有权。待所有遮罩创建、展示、视口与帧映射就绪，并在主线程证实可见、当前 Space、不透明、alpha=1、完整覆盖对应显示区域、接收输入且层级满足拦截要求，才进入可交互状态。每个查询点还要检查系统实际命中该显示器的对应遮罩；标签、PID、窗口号单独均不足证明属于本会话。建立和就绪失败必须清理本代全部遮罩并退役会话，不交付可操作自由框，避免输入穿透。
4. 探测和点击的 P 是遮罩建立并验证后的发布前完整目录；先验证同一代次、遮罩映射与属性及当前点拦截，再仅从遮挡判断中豁免与本会话映射精确匹配的遮罩。无法从 P 可靠关联原生遮罩身份、遗漏遮罩或同标签窗口被替换时，不能按 PID、标签或矩形猜测豁免：退役会话并清理遮罩。其他宿主窗口包括 Find 必须保留在全量目录和遮挡判断中。P 与 B/A 对目标相关的竞争域、前方遮挡及显示布局做复核，所有条件和当前序号成立才发布。候选和点击都须经过相同完整的当前证据门禁；旧预览不可点击。

现有 `g0_start` 的确按隐藏主窗尝试 → B → `capture` → A → 构建并展示遮罩执行；现有 `overlay_verified` 检查窗口的可见性、Space、不透明、输入、alpha、层级和窗口框，`overlay_receives_point` 检查点命中。现有 `native::snapshot` 过滤整个自身 PID，尚不能识别普通宿主遮挡物或以 CG 全目录证明专属遮罩；上述会话绑定、白框整矩形及变化策略是待实现设计，不是现状保证。P 对应发布闭包中新取得的快照；当前实现还没有完整的本设计发布门禁。

### 失效范围和重冻结

- B/A 显示布局变化或捕获区域缺失：废弃帧，必须开启新代次重新冻结。目录不可用、B/A 相关证据不足或相关项变化时，清除绿白框并停用自动吸附；若冻结帧、布局、录屏授权及全部遮罩仍被独立证明有效，可在当前实际捕获区域手动自由拖框。B、A 或 P 的 CG 目录不完整同样处理。恢复自动吸附须以新代次重冻结并重新验证；上述 CG 证据变化本身不证明帧、布局或遮罩失效。若尚未建立并验证遮罩，不得开始拖框。
- 帧、显示布局或录屏授权失效时，退役会话并禁止拖框；遮罩创建、证明、就绪或拦截失败，或已就绪遮罩被关闭、替换、移动、变透明、离开 Space、失去输入拦截或无法重新证明：立即失效全部候选、禁止点击/拖框，退役本代并清理全部遮罩。只有新代次重新冻结并通过全部遮罩检查后才能恢复；不要把失去拦截当作安全的自由拖框。多屏任一遮罩失败同样退役本会话。
- A 到 P 出现或消失的相关前景遮挡物、目标窗口/竞争域变化，或其状态未知：清除旧绿/白框、使所有旧序号失效；恢复自动吸附须重冻结。有效帧及遮罩下仍允许自由拖框。即使目标此刻已露出，也不能将实时状态回填到旧冻结帧。无关变化只在可证明与当前点和最终矩形等均无关时不触发。
- 仅 AX 目录、权限、Provider 启动实例、修订/域/策略变化，且帧、遮罩和 CG 证据仍独立有效时，退役对应缓存及所有在途候选、清除旧绿框；可重新协商并取新证据。窗口白框仍须独立通过当前整窗门禁；自由框仅在遮罩和帧仍有效且限定捕获区域时可用。若无法独立证明帧、布局、录屏授权及遮罩仍有效，则暂停自由拖框并退役会话。关闭、取消、拖动或新会话使旧序号不可发布；新代次不继承旧 token、窗口映射或缓存。

### 可重放反例与剩余核查

[生命周期输入](fixtures/macos-g0-task3/lifecycle-cases.json) 与 [离线重放器](fixtures/macos-g0-task3/check_lifecycle_cases.py) 固定顺序：L01 正常发布；L02 旧序号迟到不能覆盖新序号；L03 自动吸附证据失效后旧结果不能发布；L04 重冻结新代次后旧结果不能覆盖；L05 创建/证明失败退役；L06 遮罩失效退役；L07 异源结果携带不同遮罩身份时只丢弃该结果、当前已验证遮罩仍有效；L10 当前原生遮罩确被替换时立即退役并清理全部遮罩，即使随后旧 m1 的当前序号结果到达也不得发布；L08 关闭并新建会话后旧结果无效；L09 AX 证据失效后旧结果无效；L11 CG 失效后实际手动拖框成功；L12 跨捕获间隙的拖框失败；L13–L15、L17 分别验证遮罩、布局、录屏权限、帧失效后拖框失败；L16 AX 证据失效仍可手动拖框。L10 的 `mask_replaced` 是原生观察到当前遮罩替换的事件，非结果中身份不匹配的推断；重放器以清空会话遮罩映射模拟清理，实际窗口销毁需实现验证。重放器是设计状态机，不证明并发原子性、原生遮罩、真实截帧或 TCC。CG 14 例仍是冻结/遮挡几何的独立输入，二者共同使用时只有两套门禁均通过才可绿。

**上游 D05 待核清单：** 收到 mac_acc 复修后复核握手和双请求的 ID/通知与字节上限；业务与 error 的失败优先级、回显和无几何规则；目录计数、引用及身份的跨消息约束；域/修订/策略变化的退役语义；配额准入/回滚的合同及可离线事件样例。复核其完整正反例和校验器实际覆盖，完成双方技术互审。实际锁、资源回收、不调用 hit-test 的实现测试属于 Task 4，真实遮罩/帧和 TCC 验证属于后续原生阶段，均不作为 Task 3 草案签认的前置条件。技术互审通过后仍须收到审核协调端指令才开始 Task 4。

## D05 消费端交叉复验（2026-11-20，输入快照）

本节为设计交叉复验，不构成联合签认或 Task 4 运行验收。上游仍在复修；原审核记录的字段/ID 阻断以本节当前结论取代，最终以双方确认的完整合同字节为准。读取自 mac_acc 的 `docs/provider/g0-candidate-2/`，SHA-256：

| 文件 | SHA-256 |
|---|---|
| `CONTRACT.md` | `993b99507e9522bd81a03e7d3e712d1f67ba03475138c657303fc9588e14220a` |
| `TASK3_ALIGNMENT.md` | `2117727ec4cc836f2f2b53f055fedb88e09808cfda763f9b5c6bdd4e426c0ac5` |
| `screenshot.schema.json` | `7fae8c4204b1478c9ce5a3c28de56e5d324832775cc2f6512626eda5bbe89505` |
| `examples.json` | `d6c423b35d3c1ba6d1235ca5f28fe89c3c3dc123efd751aef7ca926a795115a7` |
| `negative-examples.json` | `90c7c366a544fbaa16dc3080c15601959fb1f87ca73ec630a386c91a4c00f6cc` |
| `cases.json` | `8043c077820ea9f92e42c91e2ef373dd3143b68857bbfed791a90fc75e07bb0d` |
| `validate_draft.py` | `16d3e8683711404e179af18ca8e7b757d519453d5d57850f5b860d70252bf569` |
| `d05-fixtures.json` | `27288a90183de0b14ff18b5170dcd360651165a1dce479caca52086607ba43f8` |
| `audit_d05.py` | 初读 `34bfc5d7a494f875ec346f3fff57617df587b79b766450a23138aa73e1041baa`；复验期间变为 `b014a98044d088919a45fca510c03655816efa583603944517ca6103157de4f8`；该版本重跑通过，前后哈希一致。若上游再改最终字节，须补验差异。 |

校验还依赖 mac_acc 的 `scripts/provider/contracts.py`（`6bbcd87cc08728d9638b32c7d01e1022eedcdeccba8b81ac70fcec16c6912e5d`）。上游通用 `docs/provider/CONTRACT.md` 为 `0c54ad9f7d8ba15c661b78486060c884e517ffa7bc310dfe81c900b8643f85d2`，`docs/provider/GEOMETRY.md` 为 `b4a14debb807cabfc51c41c15827817a96b77d319d2205f85070701e7a9bfae3`，用于理解通知及目录源退役的既有语义。

`validate_draft.py` 实测通过 42 个 wire 例、6 个负例、21 个抽象用例、18 个交换变异。更新后的 `audit_d05.py` 重跑通过 25 个业务分支、50 个回显/ID 变异、原始字节边界、通知/error、预算、两种预留顺序和八种退役轨迹；它是设计模型，不能证明实际进程执行。独立 [消费端字节和链复验脚本](fixtures/macos-g0-task3/check_provider_d05.py) 将样例序列化为 UTF-8 原始字节再解析，正向验证 available→candidate 和 available→error；反向验证 tag/启动身份不符、整数小数/指数/布尔/越界、重复键、无效 UTF-8 和 NaN 均拒绝。运行：

```sh
PYTHONPATH=/Users/mobytang/Documents/RengarTang/code/mac_acc/scripts /Users/mobytang/Documents/RengarTang/code/mac_acc/.build/provider-tests/bin/python docs/testing/fixtures/macos-g0-task3/check_provider_d05.py /Users/mobytang/Documents/RengarTang/code/mac_acc
```

**可复现校验缺口：** 将 W03 的 `raw_count` 从 1 改为 2（schema 仍接受），再将 W05 对应 probe 响应设为匹配 ID 的 E00 error；当前 `validate_exchange` 在 probe error 分支先返回，未执行 `semantic_directory`，因此接受整条不自洽链。独立脚本输出 `GAP: exchange accepts inconsistent directory before probe error`。消费者必须在接收 available 目录时就检查计数、ref 唯一及会话代次，后续 error 不应回溯使坏目录有效；上游应补设计检查和反例。该观察针对校验器，未推断 Provider 或宿主运行行为。

**仍需联合写定或对齐：**

1. schema 已区分有 `id` 的请求与不带 `id` 的 notification；`id:null` 仍是有 ID 的请求，不应与 notification 混同。上游 notification fixture 为目录源退役和 probe 临时证据回收提供预期，但 candidate-2 合同正文尚未集中说明其生命周期、无响应、与在途请求及旧基线并发时的次序；需明确是否完全继承通用合同，以及重复 pending ID、非法 envelope、超限 frame 的 ID 回显规则及关联失败响应的类型严格相等。
2. `audit_d05.py` 的优先级是抽象观测状态规则，建议正文写清权限、生命周期失效、取消、超时、基线失效、排除门禁并发时的实际观察时点和优先顺序，尤其已接受的请求在最终 handoff 前发生变化时的输出；不能用单次顺序模型代替合同。资源预留/回滚同理需在合同中明确所有者和生命周期，离线模型只检验所声明的两种次序。
3. 预算从帧接收至最终验证的计时边界、1 MiB 是否包含 LF/CRLF、输入及输出限制、UTF-8 字节长度和整数词法须与通用合同引用明确一致。schema 和 Python 对象验证不能单独约束总帧字节或所有词法；必须保留原始字节边界和失败响应的正反例。
4. 目录业务失败、probe 业务失败和 RPC error 的分支各自保留身份及回显约束；可用目录先做独立语义检查，再判断后续响应。域/修订/策略、Provider 启动实例、权限、CG 组合及宿主序号的退役责任和交叉绑定需双方对最终样例确认。D05 校验中 `ui=white` 只表示至多窗口级回退，不证明宿主整窗可见；CG 不完整在帧与遮罩有效时保留手动拖框，恢复自动吸附须重冻结。

Task 3 的目标是签认字段和事件顺序及离线证据；真实锁、系统 AX 调用、资源回收、遮罩、帧一致性和 TCC 都留给 Task 4 及其后的实际验证。此轮不授权开始 Task 4。

## D05 差异复验及消费端技术签认（2026-11-20）

本节取代上一节对旧快照提出的未决校验缺口和四项合同澄清意见；旧记录保留作审计历史。消费端对以下**设计输入**逐项技术签认，不代替双方联合签认或审核协调端的 Task 4 启动指令。复验开始和结束的 SHA-256 一致：

| 上游文件（`docs/provider/g0-candidate-2/`） | SHA-256 |
|---|---|
| `CONTRACT.md` | `7b2ae3d6920f9f287215cfc429fed2be78375fbdb55d72f603c18e848e99848b` |
| `TASK3_ALIGNMENT.md` | `00f70ff17d46940b4918ea13d02a0bc3878419c418c9e16b08c2e2b2d949d2af` |
| `screenshot.schema.json` | `7fae8c4204b1478c9ce5a3c28de56e5d324832775cc2f6512626eda5bbe89505` |
| `examples.json` | `d6c423b35d3c1ba6d1235ca5f28fe89c3c3dc123efd751aef7ca926a795115a7` |
| `negative-examples.json` | `90c7c366a544fbaa16dc3080c15601959fb1f87ca73ec630a386c91a4c00f6cc` |
| `cases.json` | `8043c077820ea9f92e42c91e2ef373dd3143b68857bbfed791a90fc75e07bb0d` |
| `validate_draft.py` | `fc93215d3a56a4b4cac06dd0c19a1ef1f3493b244e1eb9a0a69b801b0b9116e8` |
| `audit_d05.py` | `550398e1bee3df22c5084bd4b3afe49f9d02f768a5b94d408cc0f66b19654022` |
| `d05-fixtures.json` | `9ccc34039fb8433847587595a3f2b2f3147e6f15a414ed3ac3ca717c2c7cf432` |

共享 `scripts/provider/contracts.py` 的哈希仍为 `6bbcd87cc08728d9638b32c7d01e1022eedcdeccba8b81ac70fcec16c6912e5d`。

- **目录及错误链：接受。** 上游现在在处理后续 probe error 之前验证 available 目录的计数、引用同源和唯一性、可信 source launch。此前 W03 计数错误加 E00 error 的复现已改为本地必须拒绝的回归，并实测通过；上游另覆盖重复 ref 和错误 launch。RPC error 不需业务回显，但不能使先前非法目录有效。
- **ID 与通知：接受。** 几何请求显式带 ID，通知无 ID 且无响应，`id:null` 与无 ID 区分；截图宿主只发有界非空唯一字符串 ID。接受合同关于无接收者的目录源退役、probe 临时证据回收、并发重复 ID、非法信封与同类型回显的规则；不将通知无响应当成成功。
- **预算、字节与失败优先：接受。** 请求预算默认 250 ms、上限 300 ms，目录 2000 ms，业务响应有效预算一致，超时走 error；输入 1 MiB 不含行结尾、输出上限 2 MiB。接受 UTF-8 字节、整数词法及安全整数边界。撤权、身份/代次、取消、超时、基线、排除和命中的优先次序只约束同一裁定点已观察事实，最终 handoff 再复核，不推测未来事件。
- **退役与资源：接受设计。** 缓存绑定域、策略、版本、会话和启动身份；旧结果只能释放自己的资源，不能覆盖新代次。连接共享私有引用包含新旧基线、临时及借用峰值，预留失败仅回滚自身。CG 证据失效与手动自由拖框的区分按本稿宿主生命周期规则执行。
- **版本和产品边界：接受。** `g0-candidate-2`、`axwindow_rooted_v1` 和 `reject_if_exclusions_v1` 作为一组协商；排除计数非零禁止发布绿框。Provider 只证明 AX 窗口归属，宿主独立执行 CG 三域、遮罩及整矩形门禁。冻结/实时 AX 非原子是已接受的限制，不允许据此放宽误吸附门禁。

差异复验结果：上游 `validate_draft.py` 通过 42 wire、6 负例、21 合成用例、18 交换变异；`audit_d05.py` 通过 25 业务分支和 50 回显/ID 变异，以及原始字节、通知、预算、预留和退役模型。本地原始字节正反链和旧 GAP 拒绝回归通过；CG 14/14、生命周期 17/17 通过。以上均为离线设计证据。真实 Child 和 AX getter、锁、资源回收、退役/迟到事件、实际遮罩和权限行为由 Task 4 及后续原生阶段验证，不作为本次设计签认的已完成事项。若上述任何输入再变，须按差异重新复验。

## 联合签认与 Task 4 启动

协调端确认 Task 3 联合审核已签认并正式启动 Task 4：严格关联、整矩形可见、AXWindow 根仅作窗口级回退，CG 自动吸附失效时若帧和遮罩有效保留手动拖框。最终上游 11 项清单 `TASK3_MATERIALS_SHA256SUMS` 的 SHA-256 为 `dc5f5f221dc26f9ba765ab3fb72c8341965640c632c9ec4c0d8d1014b15045d3`，`CONTRACT.md` 为 `aa06639a46604950eb055e6f964f52a699c03500495006a85fcd67394614bc24`；已逐项执行 `shasum -a 256 -c`，11 项均通过。此签认只授权内部 candidate-2 的实现与离线验证，不改变 `g0_pending`；最终嵌入包须另取得真实制品及 manifest pin，GUI、真实 AX/CG/遮罩和 TCC 仍由用户操作。

## Task 4 宿主离线实现：待原审核复审

候选实现仅以 `UIPILOT_G0_CANDIDATE2_DIR` 指向哈希固定的签认输入供 debug 离线测试；该 fixture 编译产物禁止启动验证器，release 和发包脚本拒绝 fixture 或 fixture/包混用。真实 candidate-2 包及 manifest pin 尚未交付，打包入口保持关闭，旧制品不变。

宿主消费路径验证 candidate-2 握手、目录计数及排除策略；CG 保留普通宿主窗口，只在确认会话专属原生遮罩后移除遮罩，按 B/A/P 和显示并集验证整矩形。自动证据失效进入 manual_only，保留已有效的手动框；真实帧、布局、录屏授权或遮罩失效则退役。点击不再使用缓存 AX 框：释放后发送绑定点、代次和序号的独立 probe，复核权限和发布门禁；拖动、撤权、关闭或新请求使旧结果不能发布。白框单独复核整窗。窗口标签和异步清理绑定会话 token，旧会话不能通过 ready、清理或延迟 stop 操作新会话。

离线验证：`cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --features macos-g0-validator macos_g0`（指定上述 fixture 路径）42 项通过；`python3 -m unittest discover -s scripts -p test_macos_g0_builder.py` 7 项通过；直接检查 fixture+包路径及 release fixture 均拒绝。fake Child 使用签认输入经过实际 DTO 和发布门禁；注入 CG 与状态机测试覆盖遮挡、竞争、遮罩替换、同点点击重新探测、权限拒绝、拖动/关闭迟到及旧会话清理。离线测试不证明原生 AppKit 窗口、实际 AX/CG、输入拦截或 TCC，必须由用户在后续制品节点核实。当前更改待原审核复审，仍为 `g0_pending`。

### Task 4 复审补充：采样所有权与相关 CG 变化

发布及失败回退先验证会话 token、采样序号、采样点和当前鼠标状态，过期结果不能清除新会话或新采样的白框。guard 与点击使用同一相关几何检查：完整目录和布局为前提，保留目标同 PID 的完整 layer 0 竞争集合，并检查查询点和最终矩形的前方遮挡；其他 PID 的非覆盖窗口出现或消失不触发 manual_only。指针快速从 A 窗口移动并按下 B 时，先按 A 的原采样点复核 A，退役 A 的证据，再独立为 B 取证。

`AX_directory` 事件输出完整性、原始/排除计数、域、策略及阶段；完整目录中有排除条目时记录 `excluded_identity_gate`，目录失败和窗口关联/发布失败分别记录阶段。离线 Rust 聚焦测试 46 项通过，覆盖上述运行状态函数、无关窗口变化、透明/屏外竞争、遮挡、目录不完整和快速跨窗；原生行为仍待后续用户操作验证。

### stderr 退出收尾复审

原始 `failed_stdout_does_not_discard_later_stderr` 聚焦重跑 20 次通过，但旧实现确有调度竞态：已退出的 Child 的 stderr drain 超过前台 250 ms 就会被取消。现改为前台等待最多 250 ms，未完成时保留 drain 并返回带 `report_id` 的 `pending`；后台再等最多 2 秒，EOF 时标记 `complete`，仍无 EOF 或读取失败则停止并标记 `incomplete`，不把不完整尾部当作完整记录。自有 Child 回收状态和 stderr 收尾状态分开，已回收的 Child 不因等待 stderr 而阻止下一次启动。

普通 Child 的测试仍严格要求最终 EOF 和完整白名单记录；确定性延迟调度测试要求 pending 后最终 complete，继承写端的测试要求前台有界返回并最终明确 incomplete。实际观察时先看 `child_exit.actual.stderr_state` 与 `report_id`；若为 pending，在「完整状态」的 `reaps` 中以相同 `report_id` 查 `finished`、`child_reaped`、`stderr_state`、`stderr_eof` 和 `stderr_diagnostics`。测试日志中的初始 child_exit 不会原地更新，不能把初始快照当最终结果。

### Task 5 制品输入与构建边界

协调端提供的内部包 `0.1.0-g0.4.0-internal.1` 已按 manifest SHA-256 `67cacf01ae14bd2efbdfc6d36c117c1f9b5fa6edf0e3399999843c6374ef07b2` 和上游 helper SHA-256 `83c9e8c44ed4550bfe292724a81e28973f894df9abcca738a4dc044dd00e982c` 固定；全部 SHA256SUMS、文件尺寸和 ad-hoc helper 签名均离线核对。上游 manifest 自报源码 commit `0cfe1309b9b29a54c025628f1fb60d49d7355649`、`dirty=true` 和 input SHA-256 `56ff0e5357bb7c0321272074a28866df2f14e6b6d2cee21f825e21de381734e2`，不将其描述为干净源码。构建脚本只接受该 candidate-2 pin，fixture 环境不能用于发包；实际包合同/schema 和 helper 将分别进入 Resources 与 Helpers。

静态核对发现上游真实 `system.ping` 在几何样例投影之外增加 base protocol 的 `permission.trusted`。宿主先严格验证该字段及其余字段，然后按签认 schema 验证剩余投影，再独立调用 `permission.status`；fake Child 覆盖真实形态、字段缺失/错误/多余和错误修订。本轮未运行上游 helper 或启动宿主。包输入模式下 G0 Rust 测试 48 项通过，builder 测试 9 项通过；最终 .app 及签名/哈希以独立交付清单为准。

### Candidate-2 冻结目录瞬态恢复

用户对 `343d740` 内部包的首次会话观察：手动授权后握手 `trusted=true`，录屏授权后可冻结并自由拖框；B 的 `screen_order_catalog_mismatch=1` 且不完整，A 完整，两个 viewport ready、无 hover，按 manual_only 正确处理。用户第二次显式再冻结仍看到“窗口目录变化或不完整”；目前仅有该界面原文，不推断它发生在 B 或与第一次同因。原人工验收记录中的未提交修改保留原样。

修订将 CG 的 ALL 与 onScreenOnly 原始系统读取相邻执行，随后才解码、查找并复核 PID 启动身份；冻结前后观测双次读取身份，P 热路径每 PID 只查一次并保留原始读取起点的启动时间屏障，发布时另复核目标进程身份。启动时间必须早于原始读取起点，身份改变或时钟异常不能建立完整目录。只对闭集目录/层序 mismatch 在捕获前重试 B，最多 3 次、总预算 300 ms；结构错误不重试。捕获后的 A 只读一次，不用迟到的 A 代替帧证据，B/A 不完整继续手动框选；布局变化、授权或会话撤销不发布候选。P 路径不增加重试或延时。`cg_snapshot_attempt.detail` 按阶段与尝试编号记录闭集原因计数、结果和耗时，不读取标题或正文。离线注入冻结入口覆盖瞬态、持续、无关的零矩形信息、结构错误、预算、A 不完整、布局和取消；仍不能证明 CG、帧与实时 AX 的原子一致性。

原审补充的阻塞采样所有权：冻结采样使用独立单在途租约，租约由实际 blocking 闭包持有，异步等待超时或会话取消不会提前释放；在旧读取实际返回前，新冻结采样立即报 busy，不等待、不启动第二个阻塞读取，也不影响 P 的采样路径。B 的实际读取超预算时，本次还没有经过捕获和遮罩验证的帧，直接结束本次冻结，不制造手动框；如果目录不完整但读取已结束，仍可按既有规则捕获并在验证遮罩后使用 manual_only。A 不重试、不采用后到结果。可控的真实阻塞 fake 已验证超时后重启拒绝、无捕获以及释放后恢复。

### Candidate-2 点击锁定复审

用户在既有验证器中点击 Fixture 按钮时未观察到穿透，随后报告移出后绿框消失。原始事件中序号 9、18、26 均对同一 74×22 矩形记录 `publication.accepted=true`；旧事件没有 hover/click 来源或锁定状态，因此只能证明候选曾被发布，不能证明点击锁定成功，也不能据此断言当时没有任何选框。

本修订让 AppKit 同一会话原生窗口处理 down/drag/up，使用事件自己的屏幕坐标；WebView 不再发送鼠标坐标或决定点击。已验证遮罩在事件点拦截且 viewport 全部就绪后才开始手势；释放时固定原生点、来源窗口及本次序号，再发新的 probe，不复用旧 hover。pending 点击及已锁定选区不被鼠标移动或 hover 覆盖；后续按下/拖动/Esc、撤权或证据失效可退役它。锁定 AX 使用绿色虚线，整窗白框与手动虚线框可区分。权限、CG 完整矩形、遮罩和序号门禁仍适用。`probe_result`、`fallback`、`publication` 带 `source=click/hover`，发布和回退带 `selection_locked` 与闭集 `selection_kind`；原生输入仅记录状态转换，不逐帧记录拖动。

离线测试包括原生状态入口、释放后移到其他坐标/显示器、分数坐标、旧 hover、后续按下/拖动/关闭/撤权、跨屏并集与空隙、早点击后就绪、右/中键占用后清理且不能取消新请求。真实 AppKit 事件路由、输入拦截及 TCC 仍由用户在后续原生节点验证；本轮不启动应用或进行真实 AX/CG/截图。

## 2026-11-23 Finder 对照后的绿框发布评审

本次目录为 3 个原始条目、2 个保留窗口、1 个排除条目，stderr 出现 AXScrollArea。10 次应用级点命中均返回非窗口对象，父链完整，AXWindow 属性与父链终点一致，窗口几何与输入相符。序号 56 的单击通过这段实验路径，正式路径在 `excluded_identity_gate` 停止并锁定整窗白框。对照没有导出对象角色、矩形或跨 API 窗口键。9 次点在裁剪结果内，序号 33 在外。宿主把此记录用于区分命中、关联和裁剪三道判定，10 次观测均不计入 Finder 绿框通过数。[实机记录](2026-11-18-macos-g0-native-delivery.md)

**宿主裁决。** 当前有排除的这组 Finder 点仍缺窗口来源证据。SCWindow.windowID 标识 CG 窗口，AX 的所属窗口属性和完整父链能交叉核对 AX 对象。二者分别成立时，仍需说明目标 AXWindow 为什么对应当前 CG 窗口 R。应用级 hit 的最前语义是上游已列出的研究方向，需解释其在不透明遮罩、应用限定命中、虚拟 AX 对象及分时快照下对 R 的约束。[Apple SCWindow.windowID](https://developer.apple.com/documentation/screencapturekit/scwindow/windowid) · [Apple accessibilityWindow](https://developer.apple.com/documentation/appkit/nsaccessibilityprotocol/accessibilitywindow()) · [上游公开证据研究](/Users/mobytang/Documents/RengarTang/code/mac_acc/docs/provider/g0-candidate-2/PUBLIC_ASSOCIATION_RESEARCH.md)

| 共同评审输入 | 宿主逐例期望 |
| --- | --- |
| C10A：R 来自保留的 AXWindow W。C10B：R 来自排除条目 S，W 的 CG 窗口缺席或在其他域。两例给宿主相同的 PID/启动实例、两侧唯一的同矩形、完整父链和点内结果。 | 两例均拒绝绿框。A/B 是合成的不同真值，不能据本次实测断定 Finder 实际发生了 B。若新规则同时接受 A 和 B，规则不能放行。 |
| 同一点与原始对象矩形固定，最终裁剪右边界分别位于点右侧、正好经过点、位于点左侧。 | 在其余证据成立的正控下只接受第一种。采用左上闭、右下开的逻辑坐标。序号 33 归入点外拒绝，实测没有记录具体边界或原因。白框仍独立复核整窗。 |
| 同矩形屏外或完全透明的 CG 竞争项；其他层级覆盖最终矩形的一部分；或发布前窗口、目录修订、布局、权限、请求所有者失效。 | 前两种分别在竞争和整矩形可见性检查拒绝，失效的旧请求丢弃。上述门禁与来源证明分别成立才允许发布。 |

**可评审的两个子域。**

1. 现有基线子域使用完整目录、零排除和唯一几何关联，保留已签认的弱几何边界。零排除的正控可通过其余门禁。这次 3/2/1 样本落在该域之外。
2. 对有排除的 Finder，候选扩展须给出可审计的公开证据，使所有符合观测的窗口映射都将 W 关联到 R。可以提交直接绑定两个对象的公开来源，或证明一套受限模型的枚举是完备的，并逐一排除替代来源。后一条还须覆盖 W 的 CG 表示缺席、落在其他域、虚拟 AX 窗口及同矩形的 S；不能在建模时删去这些可能性再证明唯一。排除条目的 AX 矩形即使与点不相交，也只有在其确实界定所有可能 CG 表示时才可作排除证明。现有材料尚未给出这种保证。

上游评审输入应列出具体公开字段、语义出处、适用的 Finder 窗口种类及失效条件，并用同一对 C10A/B 说明哪个**可观察值**改变了决定。宿主在冻结前后、发布前绑定 CG 窗口身份、启动实例、竞争集合与层序，并独立复核最终候选矩形覆盖采样点且整块可见。证明只支持某一类窗口，就只协商该子域。缺少证明时维持现行回退和 `g0_pending`。当前工作由联合技术评审推进，不需要用户再次采集相同的 app hit。

可排除两条宿主捷径。已验证遮罩接收的 AppKit 点击提供本次点击的点、序号和遮罩窗口身份。即便已从 CG 层序恢复其下方的 R，也还需要从命中对象的 AXWindow W 到 R 的关联。将目录里唯一的 AXScrollArea 解释为桌面同样缺少前提，角色和计数没有给出它的 CG 来源。两种做法都无法让 C10A/B 产生不同观测。

离线回归分别经过宿主实际的 [关联及发布判定](../../src-tauri/src/macos_g0/model.rs) 与 [候选 DTO 检查](../../src-tauri/src/macos_g0/dto.rs)。前者用合成 3/2/1 目录确认，整块几何通过可见性检查仍会因排除条目拒绝；去掉排除并修正计数后，同一候选通过。后者固定正式合同样例的对象与采样点，只移动裁剪右边界，点在内部时通过，到达边界及越界时拒绝。74 项 G0 单元测试与 14 个合成 CG 场景通过。上述几何仅用于测试，实机序号 33 没有对应的矩形数据。

已比对 [上游针对本次实测的逐项评估](/Users/mobytang/Documents/RengarTang/code/mac_acc/docs/provider/g0-candidate-2/NATIVE_FINDER_EVIDENCE.md#2026-11-23-排除条目与冻结窗口的身份)。两侧判断一致。CG 桌面元素列表差集可以给 CG 对象分类，尚不能把 AXScrollArea 绑定到差集中的具体窗口。合作 Fixture 的本地 NSWindow 窗口号可以提供反例实验真值，不能外推到第三方 Finder。当前没有满足准入条件的 Finder 合同增量。

## 2026-11-23 冻结后悬停派发回放

宿主每 50 ms 观察一次指针。原先每次移动都重启 100 ms 的同点驻留，持续移动时可以一直没有派发。现在首个合格采样点立即派发，此后两次悬停派发至少相隔 150 ms，沿用原调度在理想采样节拍下的持续派发上限。间隔内每次观测到移动都退役旧序号，只保留最新点。点停住后若仍有待发样本，下一次满足间隔的采样会发送一次。

下表在修改前后用同一条宿主采样入口、单槽 watch 通道和合成时钟回放。时间从第一个合格采样算起，单位为 ms，每个时间对应一次写入通道。

| 50 ms 间隔的输入轨迹 | 修前派发时间（次数） | 修后派发时间（次数） |
| --- | --- | --- |
| 同点观察 12 次 | 100（1） | 0（1） |
| 0–450 每次移动，末次采样即结束 | 无（0） | 0、150、300、450（4） |
| 同上，末点继续观察到 600 | 550（1） | 0、150、300、450（4） |
| 0、50、100 取三个点，末点继续观察到 250 | 200（1） | 0、150（2） |

另以合成候选验证父框内移动。新点立即使旧序号失效，父框仅作预览。模拟 worker 忙于前一个请求时，两个派发机会共用同一槽位，worker 恢复后取到最新子控件点。点击以释放点另起序号，可在悬停间隔内立即派发。若点一直移动，worker 返回时新序号或实时光标检查仍可丢弃旧结果。150 ms 冷却期间的新点可能要等到下一次合格采样。

这些数值只度量宿主派发。真实 CG 枚举、AX 往返和画框耗时未测。完整 AX 目录中的非零排除仍进入 `excluded_identity_gate`，本次调度结果没有改变 Finder 窗口关联裁决。[宿主采样与离线回放](../../src-tauri/src/macos_g0/host.rs)

### worker 看见移出，采样器只看见原点

用合成时钟让采样器始终读到 P，worker 单独在两次采样之间读到 Q。修前 P 在 0 ms 派发，待发槽已取空。worker 依实时光标丢弃请求后，50 至 300 ms 的六次采样均因同点去重而跳过，P 没有新请求。此状态可持续到下一次观察到移动。

修后，探测前或发布前若只有光标移出导致当前悬停请求失效，宿主当场退役其序号并清除预览。采样器随后重新观察 P，沿用原派发时钟和全部门禁。探测前移出并立即返回的回放在 150 ms 派发新序号，此后持续停在 P 至 300 ms 只派发这一次。另一条回放中，探测前光标仍在 P，150 ms 后 worker 在发布时看到 Q；下一采样于 200 ms 派发新序号。两例的旧结果都无法发布或覆盖新请求。点击仍绑定释放点，其他输入所有者及权限、遮罩、候选和目录拒绝均不触发这条恢复路径。

本次修复覆盖已经通过窗口关联的候选。实测 Finder 的 3/2/1 目录在探测前就进入 `excluded_identity_gate`，该时序不能解释那次白框。[宿主回放与负控](../../src-tauri/src/macos_g0/host.rs)

## Finder 脚本窗口能否区分 C10A/B（2026-11-23）

**裁决。** 即使额外假定 Finder 脚本窗口的整数 ID 精确等于同一时刻的 CGWindowID，宿主也只能确定点上 CG 窗口 R 对应哪个脚本对象。还缺少从命中对象的远程 AXWindow W 到该脚本对象的独立引用。就这个假设而言，有排除项的 Finder 仍走既有门禁。

| 待核对的一跳 | 静态材料支持的语义 |
| --- | --- |
| Finder 类型 → 脚本对象 | 本机字典中 `desktop window (dktw)` 继承 `Finder window (brow)`，后者继承 `window (cwin)`。仅知道对象属于 Finder window 不能排除桌面子类。`application.desktop` 返回继承自 container 的 `desktop-object (cdsk)`。container 的 `container window` 返回脚本 specifier。字典没有把上述任一对象绑定到 AX 目录中的 AXScrollArea。[Finder.sdef 类与窗口字段](/System/Library/CoreServices/Finder.app/Contents/Resources/Finder.sdef:312) |
| 脚本窗口 → CG 窗口 R | `window.id` 是脚本窗口的只读整数标识，`index` 是前后层序位置，`bounds` 是矩形。字典未承诺 ID 与 CG 共用命名空间，也未规定脚本集合与完整 CG 层序逐项对应。CG 公开键 `kCGWindowNumber` 标识当前用户会话中的窗口，SCWindow 的 `windowID` 明确声明为 CGWindowID。后者给出了可核实的跨 API 关联，但终点仍在 CG 一侧。[Apple CG 窗口号](https://developer.apple.com/documentation/coregraphics/kcgwindownumber) · [SDK 中 SCWindow.windowID 的声明](/Library/Developer/CommandLineTools/SDKs/MacOSX15.2.sdk/System/Library/Frameworks/ScreenCaptureKit.framework/Headers/SCShareableContent.h:54) |
| 命中对象 → 远程 AXWindow W → 脚本窗口 | SDK 把 `kAXWindowAttribute` 的返回值定义为父链中的窗口角色 AXUIElementRef，`AXUIElementGetPid` 给出所属进程。这些值可固定 W 与 Finder 实例。核对的 Finder 字典和公开 AX 客户端声明中，没有从 W 返回 Finder 窗口 specifier、其脚本 ID 或 CGWindowID 的契约。两边的几何、索引或 PID 相同仍允许不同来源。[SDK 的 AXWindow 定义](/Library/Developer/CommandLineTools/SDKs/MacOSX15.2.sdk/System/Library/Frameworks/ApplicationServices.framework/Frameworks/HIServices.framework/Headers/AXAttributeConstants.h:573) · [AX 进程身份](/Library/Developer/CommandLineTools/SDKs/MacOSX15.2.sdk/System/Library/Frameworks/ApplicationServices.framework/Frameworks/HIServices.framework/Headers/AXUIElement.h:374) |

静态来源为 macOS 15.7.4（24G517）、Finder 15.5、Command Line Tools macOS SDK 15.2。本机 Finder.sdef 的 SHA-256 为 `b5f7a14ae310826af7e26de5a433fe1a11627a0bfb409cdcdc6fbe32e144339a`。这些版本界定了本次核对范围。

**离线反例。** 对既有 C10 分别授予同一脚本行（ID 41、index 1、同一 bounds），并授予 ID 与 R 的精确绑定。先固定精确类型为普通浏览窗口，再将两例同时改为桌面窗口。即使 R 已被精确分类为普通浏览窗口，也没有证据把排除项 S 限定为桌面。在每组内，A 的 R 属于保留的 W，B 的 R 属于排除的 S。脚本、CG 和远程 AX 的观测在 A/B 中逐项相同，自然也得到相同的白框。这里检验的是所列公开字段的区分力，B 在真实 Finder 中是否可达仍未证实。[C10 离线计算器](fixtures/macos-g0-task3/check_cg_cases.py)

作为正负对照，只有在合作 Fixture 独立暴露“R 的实际 AX 所有者”这条测试真值时，校验“所有者是 W”才在 A 为真、在 B 为假。这沿用既有受控实验设计，回放中的所有者表由合成器构造。单有本地 NSWindow.windowNumber 的数值相等仍缺少独立归属，Apple 对该属性还专门区分了窗口设备号与窗口服务器全局号。本次没有从 Finder 获取任何此类见证。[已有合作 Fixture 设计](/Users/mobytang/Documents/RengarTang/code/mac_acc/docs/provider/g0-candidate-2/PUBLIC_ASSOCIATION_RESEARCH.md:32) · [Apple NSWindow.windowNumber](https://developer.apple.com/documentation/appkit/nswindow/windownumber)

另以 SDK 15.2 的 ApplicationServices、Carbon 公共头分别引用四个符号，用 `clang -target arm64-apple-macos14.0 -fsyntax-only` 复核。`AXUIElementGetPid` 编译通过，`AXUIElementGetHIObject`、`HIWindowGetCGWindowID`、`HIWindowFromCGWindowID` 均报未声明。后面三个声明受 `!__LP64__` 限制，反向查找还规定其他进程的窗口号返回 NULL，因此旧 Carbon 转换也无法补上远程 Finder 的这一跳。[HIAccessibility.h](/Library/Developer/CommandLineTools/SDKs/MacOSX15.2.sdk/System/Library/Frameworks/Carbon.framework/Frameworks/HIToolbox.framework/Headers/HIAccessibility.h:468) · [MacWindows.h](/Library/Developer/CommandLineTools/SDKs/MacOSX15.2.sdk/System/Library/Frameworks/Carbon.framework/Frameworks/HIToolbox.framework/Headers/MacWindows.h:2117)

## Question for Apple Developer Technical Support

Can a third-party accessibility client use a documented macOS API to obtain the `CGWindowID` corresponding to an `AXWindow` in another application? An application-scoped hit test returns an element whose `AXWindow` attribute and parent chain identify the same window. Its bounds match those of the Core Graphics window selected at that point, but the application also exposes an `AXScrollArea` directly under its accessibility root. If a direct ID lookup is unavailable, what documented API or guarantee, if any, lets the client establish which accessibility object corresponds to the selected Core Graphics window?
