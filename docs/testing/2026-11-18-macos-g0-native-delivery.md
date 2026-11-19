# G0 内部原生验证器交付记录 — 2026-11-18

已生成可供用户启动的内部验证器。构建过程没有启动真实 Provider 或 `.app`，没有执行真实 AX、截图、遮罩、TCC 或 GUI 操作。交付后用户已运行首轮嵌入式被动握手，日志观察见下文；真实遮罩、TCC 归属及联合合同冻结保持 **g0_pending**。

- 最终 `.app`：`/Users/mobytang/Documents/UiPilot-G0-Native-final-internal/UiPilot_tools.app`
- 完整制品元数据/哈希清单：`/Users/mobytang/Documents/UiPilot-G0-Native-final-internal/delivery.json`
- 构建日志：`/Users/mobytang/Documents/UiPilot-G0-Native-final-internal/build.log`
- 宿主源码 commit：`64da80c27ccbe7447ced7e70acb8d44a8af4b8f9`；构建时 dirty：`false`。本记录是制品生成后的文档提交，不改变该源码标识。
- 分支：`codex/macos-port-plan`。本地 main 仍为 `bccecb134ed06e9692a8322be9d8a9b39e03c4a3`，未合入 Mac 分支。
- 宿主：arm64，最低 macOS 15.7.4；构建机 macOS 15.7.4 / 24G517 / Apple M1 Pro。

## 签名与哈希

| 项目 | 实际值 |
| --- | --- |
| 宿主 identifier / 签名 / Team | `com.uipilot.launcher` / `adhoc` / 未设置 |
| Helper identifier / 签名 / Team | `dev.macacc.provider` / `adhoc` / 未设置 |
| 宿主、Helper entitlements | 均为空，无额外授权 |
| 上游 manifest SHA-256 | `bf893204d2578c31f19872deef91e1b426caf7154ec2ab393e5653a9768f9cf1` |
| 上游 helper SHA-256 | `9124e10cd88464f129a4aecf3173023d3f3261ed12290d383978212d31b3d071` |
| 嵌入重签后 helper SHA-256 | `9124e10cd88464f129a4aecf3173023d3f3261ed12290d383978212d31b3d071` |
| 最终宿主可执行文件 SHA-256 | `40104225ffb307e57d015ae3d025bd0471766250862365108ac74f76069784df` |

上游包逐文件/大小/完整 inventory/SHA256SUMS 校验通过。普通 CLI 位于 `Contents/Helpers/mac-acc-provider`；原文档、schema、样例、manifest、许可说明位于 `Contents/Resources/mac-acc-provider`，不另造 helper.app。内到外重签、最终 codesign deep/strict、arm64/minOS/资源和动态依赖检查通过；交付后再次逐文件复核全部 26 个文件哈希，与 delivery.json 相符。相同 identifier 的确定性 ad-hoc 重签没有改变 helper 字节，两个阶段仍分别核验并记录，不能据此推断 TCC 已通过。

上游审核包来源：commit `b561e804e00b3306e144383fb9baf7cdfdc79719`、dirty `true`、input SHA-256 `3a9ec9008cd13ced1c307afdc9bdb04a0dd74ae8cd3db326a29c2220297bcd4a`。按用户指定的审核内部制品固定 manifest 消费，不把上游 dirty 制品写成 clean。只允许 UiPilot 内部集成与验证，未向 Git 或公共分发渠道上传受限包内容。

## 自动检查与未验收项

- 16 项 Rust G0 测试通过：完整合同正/负例、词法/UTF-8/未知字段/非有限数、DTO 语义与失败无几何、精确双向唯一关联、迟到/拖动/关闭撤销、私有 Child 的坏帧/错误 ID/超限/慢写/stderr 洪泛/超时/3 秒退出边界/强杀回收，以及仅 ping + status 的 fake 被动握手。
- 2 项前端有界输入队列测试通过；TypeScript / G0 Vite 构建通过。
- 11 项 Mac ACL/打包边界测试、4 项构建器测试通过；G0 和默认 Mac all-targets 检查通过。
- 普通产品 screenshot capability 未开放，完整截图编辑器未扩展；主分支合并仍暂停。
- 真实 `.app` 首轮被动握手、实际 TCC 宿主归属和首个遮罩内 AX 命中已有实测记录。同应用另一窗口、全屏空间和撤权等场景待验收。历史上报了 DPR 1 和 2 两种遮罩视口数据，用户确认手头没有 1× 屏幕。

## 首轮用户实测：嵌入式被动握手

用户打开最终交付 `.app`、点击「1. 被动握手」并回传完整状态 JSON。未使用终端 Provider smoke 或 computer use。

| 观察项 | 回传结果 |
| --- | --- |
| 宿主实际路径/哈希 | 与本次交付记录一致；PID `70390` |
| Child | PID `70515`；路径为该 `.app/Contents/Helpers/mac-acc-provider` |
| 合同 | protocol `1` / `g0-candidate-1` / `app_hit_test` / `g0_pending` |
| 被动 AX 状态 | `ping_trusted=false`、`trusted=false` |
| EOF 后退出 | `normal_exit`，code `0`，signal `null`，耗时 `11 ms` |
| 终止/强杀 | `terminate_requested=false`、`force_kill_requested=false` |
| stderr / 回收 | `0` 字节；`reaps=[]`；`active=false`、`busy=false` |
| 原生本地输入 guard | `true`，不代表遮罩拦截输入已验收 |
| 额外窗口 / 系统授权提示 | 用户确认本次均未看到 |

首轮验收通过。实际宿主启动嵌入 CLI，取得 `trusted=false`，随后正常回收 Child，用户未观察到额外窗口或授权提示。TCC 归属、遮罩、真实 AX 和合同冻结保留 `g0_pending`。

## 首次遮罩入口：录屏权限预检拒绝

用户打开 `dist/Mac ACC Fixture.app` 后，点击 G0 的「2. 冻结屏幕并显示遮罩」。界面报告 `screen recording unavailable; enable manually in System Settings, then reopen this app`。宿主在录屏预检处停止，尚未采集冻结帧或创建遮罩。后续先由用户在系统设置中为本次 G0 宿主启用录屏权限，再安排重开和复测。

用户添加录屏权限并重新打开同一 G0 宿主。重开的被动握手仍报告 `AX trusted=false`，随后用户观察到屏幕冻结。已记录录屏授权后的冻结画面观察。遮罩输入拦截、自由框选和 AX 探测结果仍待验证。

用户再次点击冻结按钮，收到 `layout/window directory changed during freeze; retry explicitly`。原版将布局与目录当成一个快照全量比较，提示无法区分哪一项变化。修订版在目录变化或不完整时保留冻结遮罩和自由框选，只有显示器布局变化会使坐标映射失效并中止冻结。该修订待用户在新制品中复测。

修订制品为 `/Users/mobytang/Documents/UiPilot-G0-Native-cde7e81-internal/UiPilot_tools.app`。同目录的 `delivery.json` 记录源码 `cde7e81d25b7fd47833592eb5af3445786de8f33`、dirty `false`、宿主 SHA-256 `634b2595df28f291478a9a8e99c5b06b2c6cfea96a1dab6a37e305d6deec7a88`、签名和完整哈希。上游及重签后的 helper 哈希与首版相同。17 项 G0 Rust 测试、2 项输入队列测试及 11 项 ACL 和制品校验测试通过。新制品通过深度严格签名与 26 个文件的哈希校验，原生复测保留 `g0_pending`。

复测请使用 `/Users/mobytang/Documents/UiPilot-G0-Validator-0eff13e-internal/UiPilot G0 Validator.app`。文件名和 macOS 显示名均改为 `UiPilot G0 Validator`，G0 继续使用 `com.uipilot.launcher` 验证宿主身份。输出目录的 `delivery.json` 记录源码 `0eff13ee4419c387cf1b7a7295fcd638f8ae53c0`、dirty `false`、宿主 SHA-256 `595fd936d3ca833e90ea5b5f42d5257d25c9590090206ba452b04a062168f169` 及制品签名和哈希。名称、签名和全量文件哈希校验通过。新版实际录屏权限从运行时观察。

用户为改名后的验证器添加录屏权限，系统设置列表显示 `UiPilot_tools`。新版被动握手报告 `AX trusted=false`。第一次显式冻结时，用户看到冻结画面，可以按住左键拖出矩形。按 Esc 后看到 macOS 的直接屏幕和音频访问提示，标签为 `UiPilot_tools`。已确认本次采集和自由框选可用，尚未确认 Esc 返回状态页或输入拦截效果。

这条提示记在显式采集流程，单独区别于首轮无提示的被动握手。实现使用 ScreenCaptureKit 直接采集每屏单帧，配置关闭音频。Esc 路径负责结束遮罩。当前证据只说明用户在按 Esc 后看到提示，无法定位系统触发提示的确切时刻。

用户回报误点了系统提示中的「允许」。重启 G0 之后再次点击冻结按钮，未看到相同提示。用户随后按了一次 Esc，遮罩关闭并返回 G0 页面，提示没有再次出现。已确认本次的遮罩退出行为。下一步由用户为 G0 宿主手动开启辅助功能权限，再观察嵌入 Provider 的被动权限状态。AX 归属及联合验收保留 `g0_pending`。

用户为本次 G0 验证器开启辅助功能权限，系统设置列表显示 `UiPilot_tools`。随后重新点击被动握手，新启动的私有 Child 仍返回 `AX trusted=false`。

macOS `tccd` 在 11:13:46 的两次辅助功能查询中记录请求者为嵌入的 `dev.macacc.provider`（PID `85896`），责任进程为重命名版 G0 宿主（PID `85305`），授权主体为 `com.uipilot.launcher`。系统解析到本次真实 G0 `.app` 路径，随后因已有代码签名要求无法匹配而拒绝辅助功能访问。已有记录 CDHash 为 `261ea3f004dad031ae47540f934a94e54937e0cd`，当前 G0 为 `02a76ebd387138e4a2e6b7738c7878eb54c896b6`，当前 `/Applications/UiPilot_tools.app` 为 `9ac039b19704d9c19d4b27df7800b8027b9018b2`，均经日志或签名读回核对。

用户移除旧辅助功能条目，从当前 G0 制品重新添加并开启权限，随后被动握手返回 `AX trusted=true`。11:24:06 的 `tccd` 消息 `87323.1` 将新 Provider 的请求归到同一 G0 宿主，并记录 `authValue=2`、`error=(null)`。本制品的普通嵌入 CLI 已观察到实际 TCC 归属、签名不匹配的拒绝及重授后的允许。实际撤权和遮罩下 AX 命中待验证，联合阶段保持 `g0_pending`。

授权后进入遮罩，用户看到「冻结时窗口目录变化或不完整，可拖动框选」。左键单击后提示进入自由框选或锁定选择。日志确认 `cg_geometry_block=cg_directory_incomplete`，冻结前后 `cg_complete` 均为 `false`，保留窗口数分别为 374 和 376。此次没有启动探测 Child。两块屏幕的 CSS 视口均通过尺寸检查，分别为 2560×1080、DPR 1 和 1800×1169、DPR 2。第二块坐标 x=-1800 的布局被识别。真实 AX 命中仍待验证。

目录修订版为 `/Users/mobytang/Documents/UiPilot-G0-Validator-7bd28df-internal/UiPilot G0 Validator.app`，源码 `7bd28df5d7d83079fed8eabc5d61beb94e4b5fdb`，dirty `false`。该版保留合法的零面积 CG 条目，以屏上目录核对遮挡顺序，并在冻结前后及探测前后核对查询点和目标进程的完整候选域。`frame_frozen` 新增 `cg_before_diagnostics` 和 `cg_after_diagnostics`，用于区分缺失、格式异常、顺序不一致及合法零面积条目。19 项 G0 测试、严格签名和 26 个文件的哈希校验通过。新版宿主 CDHash 为 `e5c3edd39a4cbd7950d6450af4e1d07531977d7c`，实际授权、目录完整性及原生命中在新版复测。

用户为目录修订版完成授权，嵌入式握手显示 `AX trusted=true`。冻结时用户观察到短暂黑屏，随后显示冻结的桌面和「遮罩已就绪」提示。此提示表示冻结前后目录通过完整性检查、显示器布局一致且各遮罩视口就绪。用户尚未点击或拖动，具体命中和输入拦截待验证。后续换包时，用户自行对新 `.app` 授予辅助功能和录屏权限。

用户悬停于 Fixture 按钮后，界面没有变化。回传日志中 10 次冻结有 9 次 CG 目录完整，且 Provider 握手和应用目录成功。另一次因屏上目录交叉检查发现单条不一致而降级。所有记录均没有 `AX_directory`、`probe_result`、`publication` 或 `fallback`，说明各次会话没有产生可观察的悬停探测结果。修订版用 AppKit 鼠标位置替换 WebView 悬停输入，在发布前复核位置和遮罩输入归属，供下次实测。

悬停修订版 `/Users/mobytang/Documents/UiPilot-G0-Validator-28e9db3-internal/UiPilot G0 Validator.app` 来自源码 `28e9db3030840d2dfcab3fa6ef7c2e39df1fbc13`，dirty `false`。宿主 CDHash `0ab87bb681226b2bd0478dff87d752cd1c9e82b0`，可执行文件 SHA-256 `4d3c9c67818fb2a9d1e9d852078b7ff34b5d71b83581a76208344c18b0e894d1`。19 项 G0 和 2 项前端输入测试通过，最终 `.app` 严格签名及 26 个文件哈希通过。实际悬停和候选发布仍待人工复测。

## 首个遮罩内 AX 命中

用户为 `28e9db3` 授权后完成被动握手，状态为 `AX trusted=true`。在不透明遮罩下悬停于 Fixture 按钮，用户看到绿色框与按钮重合。宿主 PID `27606`，探测 Child PID `27617`。冻结前后公开 CG 目录完整，分别有 392 和 394 项，两次均保留 9 个零面积项。双屏视口通过校验，命中点位于负坐标的 2× 屏幕。

- AppKit 记录 23 个悬停点。首点 `overlay_intercepts=true`，5 次最终发布均记录 `opaque_intercepting=true`。
- 同一目标进程 `p73547-1794966685-589730` 的 AX 目录有两扇窗口，`session_id=s1-1`、`generation=1`、`directory_revision=1`。本轮已发布结果均属于窗口 `r1-2`。
- 请求序号 23 的点为 `(-745.6796875, 167.47265625)`。窗口框 `(-885, 44, 885, 655)`，候选及裁剪框均为 `(-782, 155, 74, 22)`，Provider 耗时 `12.520875 ms`，预算 `250 ms`。
- 序号 23 的 `accepted=true`，`association=unique_geometry`。Provider 报告 `ax_window` 归属已核验，`api_hit_test`、`tree_complete=false`。冻结帧标记 `frozen_frame_atomic=false`。
- 本轮收到 6 个候选，序号 6 在发布复核时被丢弃。其日志未区分具体复核失败条件。按 Esc 结束后，Child 以退出码 `0` 正常退出，耗时 `7 ms`，无终止、强杀或 stderr。

已确认受控按钮的原生 AX 几何可在这轮不透明遮罩内成功发布。联合合同保留 `g0_pending`。

用户在同进程第二扇窗口悬停，确认绿色框再次与按钮重合。第二个探测 Child PID `32380` 的 AX 目录仍有两扇窗口。序号 17 的窗口框为 `(3097, 611, 360, 208)`，候选框为 `(3133, 711, 208, 22)`，耗时 `17.919208 ms`，宿主发布时记录 `accepted=true`、`opaque_intercepting=true`。本会话中的 `r1-2` 属于新 Child 的引用空间，窗口边界与首轮不同。两块视口在这轮都报告 DPR 2。4 个候选中 3 个通过发布复核，按 Esc 后 Child 以 `0` 正常退出。

日志面板版 `/Users/mobytang/Documents/UiPilot-G0-Validator-53f4259-internal/UiPilot G0 Validator.app` 来自源码 `53f4259d34f7817b574a28f9f3b4ef6ae9340826`，dirty `false`。宿主可执行文件 SHA-256 为 `0b2013226c32429a2e5bece0226c0f326972e7db8f71d15b53e095bb37f3f0b4`。19 项 Rust、5 项前端和 6 项 Mac ACL 测试通过，严格签名及 26 个文件哈希通过。联合阶段保持 `g0_pending`。

日志面板实机通过。用户点击被动握手，在文本域看到 `passive_observed` 和 `child_exit`。搜索 `event` 后显示「匹配 1 / 4」，定位到第一处。按 Enter 后显示「匹配 2 / 4」，定位到第二处。点击「清空日志」后文本域清空，搜索保留 `event`，计数变为「匹配 0 / 0」。

用户关闭当前日志面板版 G0 宿主的辅助功能开关，录屏权限保留。随后重新运行嵌入式被动握手，确认新 Child 的 `AX trusted=false`。实机确认仍可冻结屏幕，悬停按钮时绿色 AX 框不出现。用户在遮罩空白区域拖出矩形，松开后选框保留。辅助功能撤权后的自由框选降级通过，测试发生在撤权后的新遮罩会话。

2026-11-19，用户按 Esc 返回 G0 页面，为同一制品重新开启辅助功能权限，再次嵌入式握手恢复 `AX trusted=true`。本轮证明了授权、撤权、遮罩降级和重新授权。接下来复测已显示 AX 候选后拖动框选，观察旧候选是否撤销。联合阶段仍为 `g0_pending`。

用户确认从绿色 AX 框拖动时可切换为自由选框，松开后新选框保留。同时报告偶尔需要先点空白区域才能拖框。此前遮罩 WebView 使用默认的首次按键处理，未获焦的窗口可能消费按下事件来取得焦点。修订版在每块屏幕的遮罩启用 AppKit 对首个按下事件的接收，待实机确认用户可以从悬停直接开始拖动。

首次按下修订版为 `/Users/mobytang/Documents/UiPilot-G0-Validator-fc62e0a-internal/UiPilot G0 Validator.app`。制品源码 `fc62e0aaab60bb02c7b8719b6ab6d354dc935847`，dirty `false`。宿主可执行文件 SHA-256 为 `c8c740b2753e84f32004ad48b49db44c05236d2298f493cf856b02eefa757a96`。Release 编译、严格签名和 26 个文件的哈希校验通过，首次拖动待实机复测。

用户还观察到悬停时先出现白色窗口框，随后切换为绿色元素框。原实现会在探测发出时立即绘制窗口框。修订版把显示推迟到当前悬停得到结论：AX 通过显示绿色，确认降级才显示白色。过期结果无法改变当前选框。

合并两项交互修订的 `.app` 为 `/Users/mobytang/Documents/UiPilot-G0-Validator-8a070c4-internal/UiPilot G0 Validator.app`。源码 `8a070c4517f3cf43c5eb82db0399cfbbc97a2ce5`，dirty `false`。宿主可执行文件 SHA-256 为 `4e2381244d466b819a553660408b35d74077c8dc2ae384dda0104e8dd9ce02d4`。20 项 G0 测试、严格签名与 26 个文件哈希通过。首次拖动和悬停外观待实机复测。

用户报告在 Fixture 绿框内移动会导致重绘，访达只显示白色窗口框。防抖版保留同窗口内覆盖当前点的绿框预览，停稳至少 100 ms 后才重新探测，允许切换到子元素。可选候选仍随鼠标移动撤销。访达降级阶段待日志确认，`AX_directory_rejected` 与 `window_association_rejected` 可区分 AX 目录拒绝和窗口匹配失败。

防抖版为 `/Users/mobytang/Documents/UiPilot-G0-Validator-e5b15a3-internal/UiPilot G0 Validator.app`，源码 `e5b15a315834eacbafe47134f6f48e6c8fb3c9d5`，dirty `false`。宿主可执行文件 SHA-256 为 `a1b4847db3b2f0d73a2ba76f6fc72f1324fcf6eceefac6434f5d5a8250281626`。22 项 Rust、5 项前端、11 项 ACL 和制品测试通过。最终 `.app` 通过深度严格签名、26 个文件及嵌入前后 helper 哈希校验，详细证据见同目录 `delivery.json`。真实悬停与访达实测待确认，联合阶段保持 `g0_pending`。

### 访达目录失败证据（2026-11-19）

用户在独立目录诊断宿主 `883f4e62ae84390a6a6914e6d716b39a98e22c21` 中复现。Provider `0.1.0-g0.3.1-directory-diagnostics.1` 的 manifest SHA-256 为 `37bd4025043ac19f866c774e1313fdf96948c815a5147426354019e14aadfddc`。宿主 PID 3206，遮罩 Child PID 3231，握手 `trusted=true`，冻结前后 CG 目录均完整，首个采样 `overlay_intercepts=true`。目标进程 `p727-1794900642-838627` 在序号 8、13、18、19 返回 `incomplete / window_geometry_unavailable`。

Child 以退出码 0 正常关闭，`stderr_eof=true`，63 字节中收集到一条去重诊断 `directory.AXRole.identity / unexpected_role`。Provider 源码对应角色读取和类型检查通过后，条目未匹配 `kAXWindowRole` 的分支。记录未包含实际角色或条目标识，CG 目录也不能据此关联具体 AX 条目。本轮确认了目录拒绝阶段及宿主诊断收集，下一步由 Provider 识别该类条目并建立可证明的分类规则。访达的完整目录与绿框发布仍为 `g0_pending`。

用户重新授予新版角色诊断宿主 `ce407ffc1c9aa27fbd7cbf03cd213a3fb404ffe4` 辅助功能权限。遮罩会话的宿主 PID 为 26720，Child PID 为 26761，握手 `trusted=true`，冻结前后 CG 目录完整且各 423 项，首个采样 `overlay_intercepts=true`。同一访达进程在序号 3、7 返回 `incomplete / window_geometry_unavailable`，界面显示白框。Child 以退出码 0 正常关闭，`stderr_eof=true`，160 字节中记录原两键诊断以及 `{"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":"AXScrollArea"}`。该角色只标识遍历中遇到的拒绝条目。下一步由 Provider 核实它与候选窗口的归属关系；目录完整和绿框验收仍为 `g0_pending`。

用户在归属诊断宿主 `d9d4a61e2002e670c93bfb3ec4947a84b697fc15`、Provider `diagnostics.3` 下再次复现。宿主 PID 50634，Child PID 50669，握手 `trusted=true`，冻结前后 CG 目录完整（421、423 项），首个采样 `overlay_intercepts=true`。同一访达进程在序号 4、9、10、13 返回 `incomplete / window_geometry_unavailable`。正常退出后从 269 字节 stderr 收集到角色和归属诊断，其中 `{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","ancestry_class":"application_ancestor"}` 表明这次公开同 PID 父链抵达与目标 Finder AXApplication 对象相等的节点，沿途未观察到 AXWindow。归属记录为 Child 去重，不能推断条目数量、桌面语义或足以排除的候选域。目录和绿框验收保持 `g0_pending`。

## 构建、启动与首项人工节点

详细命令及状态含义见 [G0 使用说明](macos-g0-native-validator.md)。本次构建命令：

```sh
python3 scripts/build-macos-g0-validator.py \
  --provider-package /Users/mobytang/Documents/RengarTang/code/mac_acc/dist/mac-acc-provider-0.1.0-g0.3.1-internal-reviewed \
  --output /Users/mobytang/Documents/UiPilot-G0-Native-final-internal
```

输出目录已存在，重建应指定新的内部目录。用户可自行从 Finder 打开最终 `.app`，或运行：

```sh
open -n "/Users/mobytang/Documents/UiPilot-G0-Native-final-internal/UiPilot_tools.app"
```

**第一次只点击「1. 被动握手」一次。** 观察 `passive_observed` 的 trusted/合同结果与 `child_exit.actual` 的 code/signal/mode，并回报是否出现额外 GUI 或授权提示。此时不安排冻结/遮罩或修改系统权限。页面已显示实际宿主路径/哈希/PID、嵌入 Provider 路径/PID、签名元数据和回收状态。后续真实测试在收到本步结果后，一次一个动作安排；不使用 computer use，不用终端直接运行 Provider 充当嵌入式验收。
