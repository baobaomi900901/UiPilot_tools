# 公开插件双平台验收记录

## 2026-11-24 对标 Windows 0.22

冻结基线 `bccecb1` 的 17 个现行参考包中，3 个声明支持 Windows 和 macOS，即 `demo-return`、`demo-settings`、`demo-multi`。**双端生产宿主同包通过数为 0 / 17。** 下面 11 月 10 日起的记录保留当时的包集合和平台声明。

| 入口 | 已验证范围 | 待验收项 |
| --- | --- | --- |
| 普通 Mac 宿主 | 已安装包管理、授权、改名和收藏、设置、开发目录更新、密钥设置与清除、保留或完全卸载。Launcher 接受粘贴事件提供的图片，可预览、清除并筛选图片接收者。宿主设置提供四种服务的凭据管理。 | 系统钥匙串读写、实际桌面粘贴、服务供应方验证；插件生产执行仍关闭。 |
| 签名主结果验收分支 | 产品 App 内嵌 XPC 服务，主结果发现、提交/live、设置、私有存储、复制准入及受控 HTTPS 已接线。三份原包与设置升级包可经本地服务 ABI 复验。独立 HTTPS 验收包走专用准入，保留原 Windows 示例的平台声明。 | 需要正式身份复验 XPC 双向签名、操作系统沙箱、进程退出及正常启动器往返。本地 ABI 与合成网络测试单独计数。 |
| Panel、Window、OCR 与分享 | 已有图片原图和预览归属、正式 OCR/翻译清单与文本单接收者注册表测试。 | WK 原生媒体静音及回读仍待通过。普通用户的 Panel/Window 加载、OCR 调用与向实际面板交付待验收。 |

以 Windows 0.22 原归档运行 `node scripts/verify-macos-plugin-archives.mjs --service-abi` 可核对服务 ABI。独立 HTTPS 手测包由 `node scripts/prepare-macos-https-acceptance.mjs` 生成。

签名验收分支可从开发目录导入 `tests/fixtures/public-plugins/macos-youdao`，授权后使用 `/qa-macos-youdao` 提交英文。自动测试使用同一清单与入口、合成钥匙串和传输，覆盖正常结果、去除供应方额外字段、撤销后复制失效及在途晚回复。真实供应方、真实钥匙串及签名系统往返待实测。

图片主结果验收代码已接通 Launcher 的显式命令选择、签名服务 ABI 和宿主百度 OCR。只有当前宿主能运行的已安装主结果命令才显示识别按钮。插件收到独立于展示 ID 的请求引用、尺寸及字节数，宿主从确认的原图产生上传表单。测试使用合成 HTTPS/钥匙串核对识别结果、上下文撤销及复制准入。Mac 基线版本 0.19 低于 `image.ocr` 所需的 0.20；冻结 Windows OCR 1.1.0 另要求 0.22、Windows 平台及 Panel。此路径当前没有可在普通 Mac 安装和执行的正式 OCR 包。

Panel 签名候选还包含独立 WKWebView 的私有资源与消息适配。内容控制器处理资源、ready、定向更新、ACK 和已授权文档的剪贴板历史文本查询，供应链输入来自确认的安装快照。Rust 已用固定参考包复核回调及失效，JavaScript 已用隔离文档复核更新时序。原生媒体证明类型尚无生产构造入口；真实 WK 页面加载、静音及焦点仍待单独验收。历史查询在有界后台工作线程借用收集器已授权的同一存储实例，按全文筛选并只返回摘要。存储发生变更时单独唤醒对应文档的订阅者。已用临时数据核对收集中查询、撤权、跨插件隔离、过期回复与缓存修订。原版剪贴板历史 1.2.1 的 HTML 和两个 ES 模块已在 jsdom 中核对首次 Ready/ACK、首行和后续变更。候选支持清单声明的宿主按键、内容操作菜单以及向当前启动器发布有序状态。参考包选中记录后按 Enter 可经私有端口发起显式复制。宿主在提交系统写入前再次检查文档和独立复制授权；自动验收使用合成写入替身。生产收集器启动、真实剪贴板与键盘焦点、WK 显示尚待验收。

签名验收分支的受控 HTTPS 支持已授权的 Bearer 引用。两个 Windows 参考包 `auth-check`、`demo-credentials` 的原始 Runtime 已通过服务 ABI、测试 Keychain 与离线 HTTPS 验证。测试使用显式声明 Mac 的临时安装清单。安装确认列出每个引用的密钥设置与目标域，改变绑定需要重新授权。真实签名通道和供应方仍待手验。

两个源树有 16 个相同插件 ID，其中 12 个清单仅有显示名称差异，4 个包的 HTML 标题也有差异。剪贴板历史、笔记和番茄钟的包文件完全一致。Mac 样例中的翻译为 1.4.3，Windows 基线为 1.5.0；Windows 的 OCR 1.1.0 尚未进入 Mac 样例目录，Mac 仍有历史 note。包版本及显示文本的差异与上表的宿主能力分别核对。

## 历史记录

2026-11-10 核对了仓库中的 17 个参考插件。CLI 以 Windows 为目标接受 17 个，以 macOS 为目标接受 4 个，其余 13 个返回 `PLATFORM_INCOMPATIBLE`。macOS 宿主管理器对实际包目录的安装预览接受 3 个，拒绝 14 个。双端生产宿主同包通过数为 **0 / 17**。

| 参考插件（省略 `com.uipilot.`） | CLI 接受的目标 | macOS 管理器 | 生产验收所需能力或操作 |
| --- | --- | --- | --- |
| auth-check | Windows | 拒绝 | 受控 HTTPS、插件秘密引用与认证状态 |
| clipboard-history | Windows | 拒绝 | 面板、读取与复制历史 |
| demo-credentials | Windows | 拒绝 | 受控 HTTPS、插件秘密引用 |
| demo-http | Windows | 拒绝 | HTTPS 白名单及拒绝路径 |
| demo-multi | Windows、macOS | 可预览 | 实时、提交、共享存储。已有 macOS 诊断证据 |
| demo-panel | Windows | 拒绝 | 面板、键盘焦点和导航 |
| demo-recovery | Windows | 拒绝 | 激活失败及恢复 |
| demo-return | Windows、macOS | 可预览 | 主结果、复制授权及撤销。已有 macOS 诊断证据 |
| demo-settings | Windows、macOS | 可预览 | 设置、重启恢复、兼容升级。已有 macOS 诊断证据 |
| demo-win | Windows | 拒绝 | 独立窗口、延迟通知 |
| json-workbench | Windows | 拒绝 | 独立窗口、受控文件读取 |
| note | Windows、macOS | 拒绝 | 独立窗口隔离、写入与重开读回 |
| notes | Windows | 拒绝 | 面板、笔记保存与恢复 |
| pomodoro | Windows | 拒绝 | 独立窗口、计时器、通知 |
| templates | Windows | 拒绝 | 面板、模板保存、恢复和调用 |
| text-snippet | Windows | 拒绝 | 复制、打开 URL、受控粘贴 |
| translate | Windows | 拒绝 | 面板、选区、受控 HTTPS、宿主凭据、语音与复制 |

CLI 检查由 `npm run verify:local` 的 `reference package validation` 阶段执行。macOS 安装预览使用 `cargo test --locked --offline --manifest-path src-tauri/Cargo.toml --lib --features macos-find-preview,macos-login-item-preview tracked_reference_packages_respect_the_current_management_boundary`。两个入口都读取仓库中的参考插件目录。

三个主结果插件与一份兼容升级归档由 `scripts/verify-macos-plugin-archives.mjs` 记录 SHA-256 和 macOS 诊断结果。Windows 侧使用同一份报告和归档，入口为 `scripts/verify-windows-plugin-archives.mjs`。Windows 归档管理验证已通过；2026-11-13 用户在 Windows ARM64 虚拟机内使用 x64 安装包，完成上述三个主结果插件的安装、运行、设置、升级、启停、命令改名与收藏、权限撤销和恢复验收。macOS 同包真实 QuickJS 诊断已通过，但生产执行仍关闭，双端生产宿主同包通过数仍为 0 / 17。详细包哈希和手工结果见 `docs/releases/2026-11-06-desktop-port-device-checks.md`。旧插件另行验收。


2026-11-14 Mac 管理人工验收补充：`demo-settings` 安装、普通设置保存/重启恢复和 1.0.1 兼容升级保留设置已通过；`demo-multi` 的命令目录、独立收藏、改名及恢复默认、重启保留、名称冲突/格式拒绝已通过。设置图钉、统一底栏提示也已实测。以上是管理能力证据，Mac 生产 Runtime 仍关闭，不增加双端生产运行通过数。候选 `b77d3e4` 的命令设置直达入口待人工验证，详情见设备验收记录。

2026-11-14 模块加载补充：安装快照模块图与真实 QuickJS 诊断共用包路径规则，43 个模块、Unicode/空格路径、循环/live binding、re-export/TLA、源码目录替换隔离与失败后恢复通过。初始化容量单独计入，原 RPC 限额、重复键拒绝与进程取消回收保留；三个示例加兼容升级归档诊断回归通过。具体证据见[模块图计划](../superpowers/plans/2026-11-14-macos-runtime-module-graph.md)。生产运行、签名身份和 OS 沙箱不由此证明，仍为 0 / 17。

2026-11-14 管理接线补充：候选 `4be2d92` 增加 Mac 列表直接启停整个插件；自动验证覆盖多命令包停用/重开/恢复时命令名称、独立收藏、普通设置及撤回权限均保留。列表开关、目录同步与重启的实机检查已安排为下一人工节点，尚未验收。生产 Runtime 继续关闭，双端运行通过数不变。

上述管理候选的后续人工结果：用户确认列表启停、upper/lower 目录同步和独立星标、详情直达与开关状态一致、停用重启保持、已撤回权限在启停和重启后不恢复。9b1540a 修复保存后丢焦点，用户确认复测通过；普通设置示例原问候文本仍保留。进一步主题测试按用户要求暂缓。这些是管理配置验收，不增加双端生产运行通过数。

2026-11-23：已安装插件可从详情重新选择开发目录更新。宿主核对新快照的插件 ID，错选后可重新选择，匹配后仍需确认替换。Mac 主结果调度和 Windows 调度共用命令截止时间，live 为 5 秒，submit 为 30 秒。QuickJS 包入口执行、模块装载及普通设置和私有存储接口已提取到 `src-tauri/plugin-runtime-engine`，三个实际包与兼容升级包的 Mac 诊断均由真实 helper 链接此库。诊断进程独立设有更短的引擎预算。签名 XPC 服务接线、系统沙箱验证及生产插件运行仍待完成。

2026-11-23 密钥状态：Mac 插件详情可显式检查已声明 secret 的状态，插件可通过 `settings.isSecretConfigured(key)` 读取布尔值。管理页查询在锁外执行，返回前复核会话与清单修订；Runtime 每次调用和回复使用原请求的租约。原生适配只按确切插件地址检查 Keychain 项是否存在，不请求密码数据，访问失败显示为无法确认。已用注入后端验证管理、Keychain 调用参数与真实 QuickJS 往返。用户 Keychain 原生访问、管理写入/删除和签名服务执行尚待验收。

2026-11-23 后续增量：Mac 安装详情支持为当前清单声明的 secret 显式设置或确认清除。写入前持久推进清单修订和插件 generation、退休旧请求，跨窗口重置维持写入预留，Keychain 修改在管理锁外执行。保留数据卸载会保留钥匙串中的值；升级移除声明后无法查询该 key。清单仅持久记录曾触及的 key，供后续按准确地址清理。合成后端和临时安装目录覆盖保存/清除、兼容升级、保留卸载与重装、窗口重置及在途写入。完全清除卸载与真实钥匙串读写另行验收。

2026-11-23 完全卸载：移除对话框默认保留私有数据，勾选“同时清除私有存储和钥匙串密钥”后才可确认全部卸载。宿主先持久记录清理待办，停用包并清空授权，再删除该插件已声明或历史记录中的确切 Keychain 地址与私有数据文件，最后移除安装记录。失败或关窗后可从待清理详情显式重试；重启不会自动清理或恢复运行。临时数据测试覆盖升级移除的旧密钥、部分失败后重启、拒绝替换后的链接文件及保留其他插件数据；界面测试覆盖详情切换时旧确认失效和重复点击。实机 Keychain 验收仍待签名条件。

Mac 私有 Panel 候选的分享接收端使用已安装清单的 receiver 声明和宿主选定的文档。初始请求完成 ACK 后，接收端才能领取一次不可变文本，回执绑定该请求及 transferId。异步接收回调按拒绝处理。该部分已做离线桥接验证，普通 Mac 版尚无可验收的原生分享界面。

来源 Panel 的宿主快照入口仅接受已确认请求，可读取保留空白和换行的 text/plain，支持上限 16 KiB。宿主在工作线程核对文档归属后才创建接收者清单。接收端等待当前异步 Ready 成功再领取，替代、关闭或初始化失败会丢弃旧交付。测试使用合成文本和隔离桥。

签名候选中的可信 Panel 控制器支持原生单接收者选择表。表单只接收清单元数据，显示不兼容原因，允许取消；用户明确选中后，宿主复验来源请求并返回绑定目标的打开许可。关闭来源、取消和故障会释放仍在选择中的文本。实际桌面的打开、焦点、键盘和选中目标的冷启动仍须通过 WK 媒体门槛后验收。

QuickJS 服务内核现可独立调度受限的 onPanelAction。冻结 Windows OCR 1.1.0 的原 Runtime 和 providers 模块已通过该服务入口，测试用请求专属图片引用和离线百度回包校验保留换行的识别结果。该测试未经过真实 XPC 或生产 Panel。

OCR 1.1.0 原始页面已在 DOM 测试里通过 Mac 私有桥显示和清除图片预览。候选 Panel 可从 Launcher 确认态接收同一份原图、预览，到新会话后使用独立展示 ID；初始 Ready 后送达图片，清图或关闭使旧 OCR 引用失效。真实 WK、系统剪贴板、供应商和整包生产执行仍待实机验收。

Panel.request 已从私有 WK 消息处理器接至已安装 Runtime 的独立 Panel action 入口。隔离验收使用冻结 OCR 清单、Runtime、合成图片和临时凭据，经真实服务 ABI 调用固定百度代理；并发请求返回 Busy，换图或关闭丢弃迟到结果。实际包仍受 Windows-only、0.22 版本及正式媒体/签名条件限制。
