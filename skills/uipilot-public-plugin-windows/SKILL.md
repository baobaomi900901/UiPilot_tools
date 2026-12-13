---
name: uipilot-public-plugin-windows
description: 为 Windows 开发、修改、诊断和交付 UiPilot 第三方公开插件。用于选择插件能力与权限、编写 plugin.json 和 Runtime、设计主结果或 Panel 的 Ctrl+K 操作、实现独立窗口、测试和打包 .uipilot-plugin。仅处理公开插件 API v1。
---

# UiPilot Windows 插件开发

先确定用户从哪个命令进入、输入什么、按 Enter 得到什么、哪些操作需要明确选择，以及哪些数据应在重开后保留。用这些答案选形态，直接实现可以独立完成的功能。

| 用户要做的事 | 选型 | 从哪里开始 |
| --- | --- | --- |
| 预览、转换、复制、打开链接，或提供多条命令 | `mainResult`，纯计算可用 `live`，其余优先 `submit` | [可运行的大小写转换](assets/quickstart/package/runtime.js)、`demo-multi`、`text-snippet` |
| 在启动器内搜索、浏览列表、编辑并保存 | 单 `command`，`submit + panel`，`ui.panel` | [列表动作与复制](assets/panel-actions/list-actions.js)、`demo-panel` 看滚动，`notes` 看编辑，`demo-templates` 看请求 |
| 需要独立的单例工具窗口、导入文本或计时 | 单 `command`，`submit + window`，`ui.window` | `demo-win`、`demo-json-workbench`、`pomodoro` |

## 找到当前 SDK

技能目录指本文件所在目录。完整分发包的 SDK 根为 `assets/sdk/`，在 UiPilot 源码树使用仓库根。以下 `docs/` 和 `examples/` 均相对此根。两者都没有时仍可运行入门示例的 Node 测试，校验和扩展能力需取得匹配的 SDK 与 CLI。

- **在 UiPilot 仓库内**先按 `AGENTS.md` 读取项目通用技能、`docs/plugin-sdk/public-plugin-developer-guide.md` 和 `docs/ui-guidelines.md`。通过 `docs/plugin-sdk/plugin-examples.md` 选最接近的受维护包，先看其 README、清单、实现和测试。
- **在独立项目内**直接按本技能开发。分发包附上同一套 SDK 资料与精选示例源码，`notes` 等简称对应 `examples/public-plugins/com.uipilot.notes/package/`。教程中指向完整仓库的开发脚本、测试及历史记录无需复制。插件写在用户的项目里，保持技能目录只读。
- 变更清单、桥或打包前，对照 `docs/plugin-sdk/` 下 `public-plugin-v1.md` 的对应版本专节、`uipilot-plugin-v1.schema.json` 和 `uipilot-plugin-api-v1.d.ts`。UI 先读 `docs/ui-guidelines.md`。功能专节和实际目标 Host 优先于早期 MVP 示例，权限枚举和方法存在都不能证明已获授权。

## 做出一条可验证的工作流

1. 用[能力表](references/capabilities.md)确定命令、最低 Host、授权与数据范围。新 Windows 包用 `["windows"]`。维护现有包时保留身份、用户数据和已有平台声明，单独报告未验证的平台。
2. 只移植需要的逻辑。在 `package/` 中放清单和可加载资源，测试、开发依赖、文档和归档放在外面。正式插件换成自己的反向域名 ID、启动键、文案与图标，删去无关权限、域名、服务和测试数据。仓库非正式示例的显示名以 `demo ` 开头。
3. 实现 ES Module `onCommand`，按下表交回本次 `requestId`。先让核心输入和输出通过离线测试，再补授权拒绝、过期会话、坏数据和重开恢复。涉及操作或快捷键时，按 [Ctrl+K 规范](references/actions.md)逐个焦点确定主动作与次动作。
4. 按[交付规范](references/delivery.md)验证用户路径、目录与最终归档。交付功能、配置、可复现测试和未验证项。只请求设计、评审或文档时按所需范围交付。

| 调用 | 需要的导出 | 返回 |
| --- | --- | --- |
| 主结果命令，或 `runtime.resultActions:true` 的 Runtime 动作 | `onCommand`，开启命名动作还必须有 `onAction` | `{requestId, results}` |
| Panel / Window 首次或再次提交 | `onCommand` | `{requestId, data}`，内容页 `onUpdate` 接收 |
| `panel.runtimeActions:true` / `window.runtimeActions:true` | `onPanelAction` / `onWindowAction` | `{requestId, data}`，本次 `request` 只得到 `data` |

## 在空目录试跑

PowerShell 当前目录为技能目录，Node.js 20+。下面将示例复制到一个新目录，运行测试、打包并复验，无需启动 UiPilot 或安装全局 npm 包。

```powershell
$skill = (Get-Location).Path
$work = Join-Path $env:TEMP ("lettercase-" + [guid]::NewGuid())
Copy-Item -LiteralPath "$skill\assets\quickstart" -Destination $work -Recurse
node --test "$work\tests\runtime.test.js"
if ($LASTEXITCODE -ne 0) { throw 'Runtime 测试失败' }
node "$skill\scripts\deliver.mjs" "$work\package" "$work\lettercase.uipilot-plugin"
if ($LASTEXITCODE -ne 0) { throw '交付校验失败' }
```

在 UiPilot 安装副本并授权复制后，输入 `/lettercase Hello` 回车，期望得到 `HELLO`。再按 Enter 复制大写。重新提交后按 Ctrl+K 可选复制原文。正式开发请从副本修改[清单](assets/quickstart/package/plugin.json)、Runtime 和[业务断言](assets/quickstart/tests/runtime.test.js)。

开发 Panel 时，先在技能目录执行 `node --test ./assets/panel-actions/list-actions.test.js`。这个[模拟桥测试](assets/panel-actions/list-actions.test.js)演示焦点、按键、撤权和迟到回调。按[操作规范第 4 节](references/actions.md)接入已有面板。

## 能力缺口

只改插件自己的实现、测试和文档。不要修改宿主、CLI、SDK 合同，也不要绕过公开 API。缺少必要能力时停止依赖它的部分，写 `docs/superpowers/specs/YYYY-MM-DD-<short-slug>-host-capability.md`（独立项目在本项目内交付），列出用户需要、插件场景、现有缺口、期望 API 和验收用例，告知用户可转交宿主开发。
