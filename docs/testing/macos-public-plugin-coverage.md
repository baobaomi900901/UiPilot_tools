# 公开插件双平台验收记录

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
