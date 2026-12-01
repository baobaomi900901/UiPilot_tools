# mac_acc G0 原生消费方验证器

按用户 2026-11-18 的明确指令恢复最小 G0 验证器开发，完整截图编辑器仍暂停。现有 Mac 分支增加独立 `macos-g0-validator` 内部构建入口，使用同一 UiPilot bundle identity 和普通 `Contents/Helpers/mac-acc-provider`，不合并 main。合同以已校验包的 `contracts/g0-candidate-1` 和 `G0_NATIVE_HANDOFF.md`、`GEOMETRY.md` 为准，不能沿用早期 Issue 草案。

包 manifest 固定 SHA-256 `bf893204d2578c31f19872deef91e1b426caf7154ec2ab393e5653a9768f9cf1`。仅内部集成/验证许可；上游二进制、合同和文档只进入本地构建输出/内部 .app，不上传 Git。保持 `g0_pending`，普通产品截图能力不开放。Rust 1.96.1 / Tauri 2 / AppKit / ScreenCaptureKit；被动入口不申请权限、不查目标 AX、不截图。屏幕/AX/遮罩验收由用户明确操作，禁止 computer use。

全局执行：每项先增加失败用例，再实现、聚焦验证、自查并独立提交；Task 1 → Task 2 → Task 3 → Task 4。不运行真实 Provider/AX/捕获 smoke 来替代用户验收。自动测试仅 fake 子进程、合成几何和离线合同。UI 主线程不等待管道/进程退出。没有 Developer ID 不阻塞内部 ad-hoc 制品，实际 TCC 主体只记录观察，不推断为已冻结。

### Task 1: 严格候选合同消费 DTO

**Files:** `src-tauri/src/macos_g0/{contract,dto}.rs`、`build.rs`、feature gate。

- [x] 构建前固定 manifest 和逐文件哈希；合同从验证包复制到 OUT_DIR，编译期绑定实际 schema/完整样例。
- [x] 严格 UTF-8、重复键、数字词法、有限数、安全整数、字节/深度/帧上限和 schema 全量组合；构造类型化 DTO。
- [x] 覆盖全部上游正例/原始负例，额外验证跨请求身份、ref/revision/几何关系。

**Distinct test coverage:** 整数字段 1.0/1e0/bool、溢出指数/长 token、中文字节边界、未知字段、失败几何、错误状态原因组合；版本/revision/stage 不符拒绝。

**Verify:** `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --features macos-g0-validator macos_g0::contract`。

### Task 2: 几何状态机和私有 Child

**Files:** `macos_g0/{model,process}.rs`、合成子进程 fixture。

**Dependencies:** Task 1。

- [x] 完整 CG/AX 目录双向唯一精确匹配；同一启动身份，序号/布局/目录/遮挡复核，失败清空 AX 而保留自由框选。
- [x] 最多一个执行与一个最新点；按下/拖动/关闭使在途结果失效；目录失败不复用旧源。
- [x] 私有 stdio、持续有界 stderr、收到所需响应才 EOF；3 秒 → terminate → 1 秒 → kill → 跟踪 wait，报告真实退出方式。

**Distinct test coverage:** 新增/同几何/移动/遮挡/掉屏/PID 复用；旧结果晚到不复活；坏帧/断管/慢写/洪泛 stderr/超时/2.9–3 秒退出/忽略 terminate；不按名称终止其他实例。

**Verify:** 相同 cargo 命令过滤 `macos_g0::model`、`macos_g0::process`。

### Task 3: 原生冻结和不透明遮罩验证页面

**Files:** `macos_g0/{native,host}.rs`、G0 页面/样式、专用 ACL/config、构建入口。

**Dependencies:** Tasks 1–2。

- [x] 显式按钮依次触发被动 handshake、冻结/遮罩；无自动申请权限。使用 ScreenCaptureKit 采集，布局和完整 CG 目录在前后校验。
- [x] 每屏原生不透明输入拦截窗口，冻结帧仅在内存供受信任本地页面读取；遮罩不隐藏、不穿透、不激活目标。
- [x] 使用 apps.list → tree.open → screenshot.windows → screenshot.probe，只读几何，不调用标签/正文/旧指认/高亮接口；发布前再次验证实际遮罩状态、CG 域、遮挡与序号。
- [x] 可观察被动权限、合同、阶段、身份/ref/revision、匹配决定、几何/耗时、降级、关闭结果；无目标正文或截图日志。

**Distinct test coverage:** 非 G0/远程页面拒绝；失败和旧序号没有候选；布局坐标负原点/混合比例；界面起始不执行原生测试；Esc 结束并后台回收。

**Verify:** G0 native 编译、前端测试与构建；真实遮罩/焦点/TCC 留给用户。

### Task 4: 内部 .app 交付及首项人工节点

**Files:** 内部构建/嵌入脚本、交付记录；不跟踪受限 Provider 制品。

**Dependencies:** Tasks 1–3 自动验证通过。

- [x] Helpers 普通 CLI + Resources 文档/schema/manifest，核对上游 hash，内到外 ad-hoc 重签并记录嵌入后 hash、签名 identifier/entitlements、源码 commit/dirty。
- [x] 检查最终 .app 签名/架构/资源/哈希，不启动它。交付绝对路径、构建/启动命令和入口。
- [x] 首项人工验收通过。用户从该 .app 启动私有 Provider，确认被动状态、正常退出及无额外窗口或授权提示。后续一次一个动作，保持 g0_pending。

**Distinct test coverage:** 错 manifest/缺文件/错 hash/旧制品/非普通 CLI 拒绝；无额外 entitlement；本地内部包不公开再分发。

**Verify:** 构建脚本离线检查及 `codesign`/`lipo`/`otool`，不进行终端真实 Provider smoke。

16 项 Rust G0 测试、2 项前端队列测试、11 项 Mac ACL/打包边界测试及 4 项构建器测试通过。G0 与默认 Mac all-targets 检查和 G0 TypeScript/Vite 构建通过。首项人工验收见[交付记录](../../testing/2026-11-18-macos-g0-native-delivery.md#首轮用户实测嵌入式被动握手)。下一步准备受控 Fixture 目标，遮罩、真实 AX 与 TCC 归属保留 g0_pending。
