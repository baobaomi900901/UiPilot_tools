# Windows 插件功能交付规范

把一项功能写成能复现的用户路径，至少包括入口、示例输入、预期输出、失败后的状态和恢复方式。按需求保留适用项。区分源码开发、可安装归档和真实宿主验收。

## 1. 交付目录和内容

```text
my-plugin/
  README.md
  package.json               开发和测试用，原生 JS 可用 {"private":true,"type":"module"}
  tests/runtime.test.js
  package/
    plugin.json              安装时选择这一层
    runtime.js               由 runtime.entry 指向
    panel.html / window.html 按形态二选一，另带本地 JS、CSS
    icon.png                 可选
```

- README 给出插件 ID、版本、最低 Host、命令与一个有效输入，列出适用焦点的 Enter、Ctrl+K、退出及保存行为。逐项解释权限、网络主机、会发送或保存什么、如何配置与撤权、异常如何恢复。记录升级或卸载对数据的影响。
- `package/` 仅放根 `plugin.json`、本地 `.js/.html/.css` 及允许的资源。清单使用严格 JSON，建议写 UTF-8 无 BOM。路径相对，最多 8 层，文件名仅一个扩展名，不含符号链接或重解析点。可选根 `icon.png` 是唯一静态 128×128 PNG，≤128 KiB。`timer.control` 必须且仅可附 `assets/sounds/timer-alarm.wav`，按 API v1 检查 PCM、大小与时长。其他包不要带 WAV。
- 不把 README、测试、源码映射、node_modules、密钥或历史归档装进插件。外部依赖在开发期处理成允许的本地资源，确认有权分发。`.uipilot-plugin` 由生产 CLI 生成，根层直接是 `plugin.json`。

## 2. 离线验证

1. 从清单实际入口导入模块，检查 `onCommand` 和每个已开启的动作导出。用确定输入断言业务内容、请求 ID、默认动作、无结果、边界值和异常。多命令测试重排、未知 ID、改启动键。使用 [Node 测试范例](../assets/quickstart/tests/runtime.test.js)。
2. 按能力模拟撤权、缺少配置、非 2xx、无效响应、持久化冲突与较新数据版本。验证重试前重读、取消后无旧结果覆盖，不能仅断言函数存在。测试只用假服务、合成数据和临时存储。真实密钥和真实用户数据不进夹具。
3. Panel / Window 用模拟桥验证重复打开、主题刷新、监听注册、过期回调和忙碌。动作菜单按[焦点矩阵](actions.md)覆盖。已有 TypeScript 工程执行自身类型检查，引用 `docs/plugin-sdk/uipilot-plugin-api-v1.d.ts` 核对 DTO。仓库示例若提供 `tests/sdk-contract.ts`，可从仓库根执行 `node node_modules/typescript/bin/tsc --ignoreConfig --noEmit --strict <测试文件路径>`。

## 3. Windows 校验和打包

在插件开发根目录执行。`$skill` 指向已解压的技能目录，Node.js ≥20。首次使用仓库源码且没有最新 CLI 时，先在 UiPilot 仓库根执行 `npm.cmd run build --workspace @uipilot/plugin-cli`。分发版已附独立 CLI，无需安装 Rust 或 npm 依赖。

```powershell
node --test .\tests\runtime.test.js
if ($LASTEXITCODE -ne 0) { throw 'Runtime 测试失败' }
$manifest = Get-Content -Raw -Encoding UTF8 .\package\plugin.json | ConvertFrom-Json
$out = ".\$($manifest.pluginId)-$($manifest.version).uipilot-plugin"
node "$skill\scripts\deliver.mjs" .\package $out
if ($LASTEXITCODE -ne 0) { throw '交付校验失败，请查看 CLI 报告' }
```

用实际测试入口覆盖全部相关用例。脚本省略第二参数时只校验目录或归档，给出 `--json` 报告。传入输出路径后依次执行目录校验、打包、归档校验和 SHA-256 比对。成功后记录实际路径、摘要、目标版本和警告。已有官方独立 CLI 时也可逐步运行以下等价的静态检查，每步失败即停。

```powershell
uipilot-plugin.cmd validate .\package --platform windows --json
if ($LASTEXITCODE -ne 0) { throw '目录校验失败' }
uipilot-plugin.cmd pack .\package --output $out --platform windows --json
if ($LASTEXITCODE -ne 0) { throw '打包失败' }
uipilot-plugin.cmd validate $out --platform windows --json
if ($LASTEXITCODE -ne 0) { throw '归档校验失败' }
Get-FileHash -LiteralPath $out -Algorithm SHA256
```

- 输出必须在源包外，父目录已存在，路径不含链接或重解析点，文件系统支持硬链接（通常使用 NTFS）。已有文件不会被覆盖，重跑换新文件名。`TEMP_CLEANUP_FAILED` 时先核验已有归档。
- CLI 退出码 0 表示通过，1 查看 `issues` 或 `error`，2 检查调用参数或工具环境。`API_INCOMPATIBLE` 对照能力组合、`minimumHostVersion` 与 `target.hostVersion`。`SOURCE_INVALID` 检查安装层级、路径与 Windows 文件属性读取权限。不能通过调低版本或绕开验证解决能力缺口。
- 若出现 `spawn EPERM` 或 `spawnSync ... EPERM`，先确认运行环境允许 Node 启动测试子进程及 CLI 的 Windows 文件属性检查。按环境权限要求在获准的 Windows 终端重跑原命令。没有得到成功报告就标记待验证，保留错误信息。
- CLI 不加载 JS、不授予权限、不访问供应商。目录有效但安装失败时先查 ESM 路径、导出、内容 ready、权限和命令名冲突。反复故障可使插件停用，在插件详情核对诊断并修复后重新启用。

## 4. 在真实 Windows Host 验收

在获准的测试环境中分别验证开发目录和交付归档。记录 Host 版本、插件版本、目标文件与结果。避免在用户真实数据上测试破坏性操作。

| 场景 | 操作与预期 |
| --- | --- |
| 安装与启动 | 设置 → 插件 → 选择开发目录，选 `package/` 或通过选择插件包选归档，核对身份、权限、域名、凭据引用并确认。按实际启动键运行 README 示例 |
| 开发迭代与升级 | 安装的是快照。0.7.0+ 同 ID 同版本在详情重新载入开发目录，刷新列表不读源文件。发布提高插件版本，重新安装确认。验证启动键覆盖、设置、保留数据和撤权状态 |
| 主结果 | Enter 与 Ctrl+K 路径一致，纯信息无执行项，动作消费后显式重新运行。链接、粘贴等按真实目标逐项核验 |
| 内容区 | 亮暗主题均检查。Panel 使用宿主输入、分隔线和状态栏，Window 使用宿主标题栏。按更新设置 `data-theme`，用 `--uipilot-color-*` 和 `--uipilot-font-family`。检查加载、空、无结果、忙碌、错误、焦点与禁用状态，图标按钮有可访问名称 |
| 滚动与键盘 | 足够多的项目和长文本，包内虚拟滚动条固定在容器边缘，滑块最小 24px，列表右侧预留至少 14px。滚轮、拖动、点轨、键盘到末项均不遮挡。搜索区与结果区分别测 Enter，并测 Tab、方向键、IME、Ctrl+K、Esc、选区恢复及模态取消 |
| 生命周期 | 失焦隐藏、关闭重开、重新提交、停启、重启恢复。断开服务或撤权再重新授权，旧请求失效，新操作按授权工作。保存失败后保留草稿并核对实际数据 |

## 5. 交付记录模板

按实情填“通过 / 失败 / 待验收 / 不适用”，说明观察依据。未运行的原生交互、外部服务和系统效果要列明。

```text
插件与环境    ID、插件版本、最低 Host、Windows 实测版本、CLI target
功能路径      命令和输入 → 结果 → Enter / Ctrl+K → 用户能看到的变化
权限与数据    每项用途、新增授权、所需配置、存储及升级处理
开发与分发    源目录、可安装 package 路径、归档路径、SHA-256
离线验证      测试命令与结果、类型检查、目录与归档报告
宿主验收      已通过的场景、实际失败、待验收及复现步骤
```
