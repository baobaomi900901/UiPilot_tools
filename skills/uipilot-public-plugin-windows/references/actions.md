# Windows 插件 Ctrl+K 操作规范

**先写一张焦点表。** 每个焦点都要能回答三件事。Enter 会做什么？Ctrl+K 里哪些操作针对当前对象？菜单关闭后焦点回到哪里？把答案放进插件测试或交付说明，按真实业务删减。本文的排序和命名是插件设计约定，字段、版本和授权以 API v1 为准。

## 1. 分清三条接入路径

| 表面 | 谁提供菜单 | 插件提供什么 |
| --- | --- | --- |
| 主结果 `mainResult` | 宿主负责底栏“操作 Ctrl+K”、结果菜单、默认键和执行状态 | Runtime 返回可序列化的结果与动作，不能带函数 |
| 内嵌 `panel` | Host 0.16.0+ 负责入口、菜单、键盘、分组和焦点恢复 | 内容页注册一个同步 `onActions`，返回局部回调。菜单自身不需要 `panel.runtimeActions` |
| 独立 `window` | 当前 Window 桥没有宿主 Ctrl+K 菜单 | 用有可访问名称的内容按钮和局部快捷键。`window.runtimeActions` 只提供请求桥。要求统一宿主菜单时提能力请求 |

不要在 Panel 内再画底栏、弹第二个菜单或全局截获 Ctrl+K。旧 `demo-templates` 的 ActionPanel 只参考业务流程。主结果的 `subtitle` 只描述内容或状态。已有命令启动快捷键、Host Key 路由、内容页键盘监听、菜单展示文字分开处理。

## 2. 按打开前的焦点组织操作

| 焦点或状态 | 菜单关闭时的 Enter | 当前对象 `context` | 通用操作 `global` |
| --- | --- | --- | --- |
| 宿主参数输入框 | 提交搜索 | 宿主按条件补“搜索”。插件可提供“进入列表” | 新建条目等面板级动作 |
| 结果列表中的条目 | 执行选中项主动作，如打开条目 | 打开条目、复制标题、重命名、删除条目 | 新建条目，宿主可补“返回主输入框” |
| 正文编辑器 | 保留换行和输入法 | 保存正文、复制全文，确有选区才给“复制选中内容” | 与当前草稿兼容的操作 |
| 空列表、无选择 | 不误执行首行 | 隐去无关项，或给出“请先选择条目”等禁用原因 | 可用的新建、返回搜索等 |
| 弹窗、确认框 | 由对话框处理 | provider 返回 `null`，不把键盘传到背景 | 不展示 |
| 正在保存、权限失效 | 禁止重复提交 | 暂时不可用的动作保留位置并说明原因 | 仅保留可安全执行的操作 |

- 默认顺序为安全主动作、其他常用动作、修改动作、危险动作。标题用“动词 + 对象”，让用户看出范围与后果，例如“复制全文”“粘贴到原应用”“删除条目”。不把快捷键、使用说明或密钥写入标题。标题、按钮、菜单与真实行为一致。
- 主动作明确时放在首个可用位置。没有自然默认值时让用户选择。删除、覆盖、清空、强制终止不设为默认，执行前明确对象和后果，给出取消路径。主结果没有通用确认框，必要时先返回确认步骤或改用 Panel。取消、关闭、Esc 保留原对象、选区与未保存草稿。
- 菜单打开后焦点落在首个可用项，↑↓ 和 Tab / Shift+Tab 跳过禁用项，Home / End 到首尾，Enter 或空格执行一次。Esc 或再次 Ctrl+K 只关闭菜单并恢复原焦点和选区。选择动作后允许业务把焦点交给新编辑器。菜单键不能穿透到列表。输入法组词、长按重复不触发提交。
- 用户点击、键盘与菜单调用同一业务函数，复用校验和进行中保护。鼠标与方向键更新同一个活动项。无法由菜单取得真实手势授权的动作保留专用入口。

## 3. 主结果接法

只需一个复制动作时可用旧式 `defaultAction: {type:'copyText', text}`。多动作从 [quickstart 实现](../assets/quickstart/package/runtime.js) 开始。Host 0.10.0+ 清单设 `runtime.resultActions: true`，即使全是宿主执行的静态动作也同时导出 `onCommand` 和 `onAction`。

- 每行 `{id,title,subtitle?,detail?,actions,defaultActionId?}`。`actions` 为 0–8 项，不能与 `defaultAction` 同行。`[]` 仅展示信息。有动作且省略 `defaultActionId` 时 Enter 打开菜单，显式设置则必须指向本行某项。不要填 `null`。Enter 标签由宿主提供。
- 结果 ID 在整个响应内唯一，非空且 ≤128 UTF-8 字节。动作 ID 在行内唯一，匹配 `^[a-z][a-z0-9-]{0,31}$`。动作标题 1–80 个 Unicode 标量，不能全是空白或包含控制字符。主结果动作只传 `id`、`title`、`type` 和下表的专用字段。无 `shortcut`、`icon`、`disabledReason` 或 `run`。不适用的动作省略，必要时用信息行解释。
- 每次至多 20 行，结果标题 ≤256、摘要 ≤512 个 Unicode 标量，详情 ≤16 KiB。整个命名动作响应紧凑 JSON ≤64 KiB、深度 ≤32、总值 ≤4096，非法字段或越界可使整批结果失败。

| 动作类型 | 额外字段 | 前提与执行者 |
| --- | --- | --- |
| `copyText` | `text`，无 NUL，≤16 KiB | `clipboard.write`，宿主复制 |
| `runtime` | `payload` 必填，可为 `null` | 调 `onAction`。按业务核对 `commandId/resultId/actionId`、payload 和数据修订，使用这次的新 `requestId` 返回完整 `results` |
| `openUrl` | `url` | 0.12.0+ `url.open`，宿主请求浏览器打开合法 HTTP(S) 链接 |
| `pasteText` | `text`，无 NUL，1–8192 UTF-8 字节 | 0.14.0+ `clipboard.write` 和 `clipboard.paste`，显式请求宿主复制并粘贴到原应用 |
| `terminateProcess` | `target` 为本次列表中的原项，`force` 为布尔值 | 0.22.1+ `process.list` 和 `process.terminate`，由宿主确认、重新验证并执行。取消确认可重选 |

**一次结果快照只能受理一次动作，范围跨行。** 受理前 Busy 或拒绝不消耗，受理后即使失败或结果不确定也不要重放兄弟动作。Runtime 成功返回的新结果整体替换原快照。输入、视图、会话或授权变化可能使来源失效，核对实际状态后由用户重新运行。单纯滚动或切换选中行不会刷新快照。不要把请求已受理写成外部应用已完成操作。

## 4. Panel 接法

启动时注册一次 `window.uipilotPluginPanel.onActions(provider)`，保存解除注册函数供销毁时清理。提供器在菜单抢焦点前同步执行，只读取当前状态，不发请求或写数据。`source` 为 `hostInput` 或 `content`，仅在后者用 `document.activeElement` 细分列表和编辑区。返回 `{context?,global?}` 或 `null`，不能返回 Promise。

- 两组各 ≤12 项。必填 `id/title/run`，跨组 ID 唯一，匹配 `^[a-z][a-z0-9-]{0,63}$`，禁用 `host-` 前缀。`title/shortcut/disabledReason` 最长分别为 80/32/160 个 Unicode 标量，非空白且无控制字符。可选 `icon` 使用 `PluginPanelContextAction` 枚举，如 `edit`、`copy`、`save`、`plus`、`trash`。有 `disabledReason` 的项不能执行。
- `run` 可异步。执行前复核打开菜单时捕获的会话、查询、对象 ID 和修订，再检查忙碌和模态。权限仍由所调 API 检查。确认弹窗结束、异步返回时再次核对，旧回调不能写新对象。
- 异步工作开始前保存当前会话的 `panel.setStatus` 引用。反馈调用 `setStatus({message, tone})`，`tone` 为 `info/success/error`，纯文本最多 512 字符，不显示原始异常。空消息清除提示，旧计时器不能抹掉新提示。
- 宿主按来源补搜索或返回输入框，声明 `share` 后还能注入分享。不要重复插入或借用宿主内部入口。搜索只对这次未改变的输入有效，插件只在提交后的 `onUpdate.input` 取得参数。

### 可复用的列表操作

[列表动作模块](../assets/panel-actions/list-actions.js)演示方向键选中、Enter 查看详情、Ctrl+K 复制及状态反馈。配套[模拟桥测试](../assets/panel-actions/list-actions.test.js)在 Node 中独立运行。模块适合由列表容器持有焦点并用 `aria-activedescendant` 指向选中行的界面。

1. 使用[面板清单片段](capabilities.md)，因复制功能将最低 Host 提升到 `0.18.0`，权限设为 `["ui.panel","clipboard.write"]`。保留 `hostKeys: ["ArrowDown","ArrowUp"]`，由模块统一注册 Host Key 与菜单。
2. 仅复制 `list-actions.js` 到内容脚本同目录。按下面片段连接插件自身的状态和渲染逻辑。`read` 返回 `{sessionEpoch, revision, modal, selected}`，`selected` 为 `null` 或 `{id, text}`。`sessionEpoch` 来自本次更新，`revision` 在查询、选择、编辑或替换数据时递增。
3. `move(1)` 与 `move(-1)` 更新选中项，聚焦列表并滚到当前行。`open(id)` 与点击共用查看逻辑。宿主输入的 Enter 仍交给搜索。列表的 Ctrl+F 返回搜索框等其他行为由内容页补齐。

```js
import { bindListActions } from './list-actions.js'

const panel = window.uipilotPluginPanel
const list = document.querySelector('[role="listbox"]')
const dispose = bindListActions(panel, list, {
  read: readListState, move: moveSelection, open: showDetails,
})
panel.onUpdate(renderUpdate)
window.addEventListener('pagehide', dispose, { once: true })
```

## 5. 把显示和真实按键对齐

- `shortcut` 仅展示。仅在相应焦点确实有可用按键时填写。Ctrl+K 由宿主处理，不能加进 `panel.hostKeys`。Ctrl+F 回到适用的搜索框，Ctrl+S 等内容键只在对应编辑区处理。保留系统编辑、Ctrl+T 图钉和宿主的浏览器刷新拦截。
- `panel.hostKeys` 的允许值是 `ArrowDown`、`ArrowUp`、`Primary+N`（0.3.1+），`Tab`、`Shift+Tab`、`Enter`（0.3.3+），`Delete`（0.16.0+）。Ctrl+N 收到 `key:"n"` 和 `ctrlKey:true`。非空时 ready 前恰好注册一次 `onHostKey`，为空时不能注册。事件串行，2 秒内完成，解除监听会结束会话。显式 `hostKeyFocus` 需 0.3.4+，`host` 保持输入焦点，默认 `content` 移交面板。
- 搜索型 Panel 通常省略 Host Key `Enter`，保证搜索框提交搜索。内容列表只在行获得焦点时处理无修饰、非 IME、非重复、未消费的 Enter。Delete 仅在宿主输入为空时转发，内容区也要保护可编辑控件和模态。Esc 如需阻止宿主隐藏，在当前事件内同步 `preventDefault()`。
- **剪贴板历史是手势例外。** 0.22.1+ `clipboardHistory.pasteSelected({id})` 只能在获得焦点的内容区真实普通 Enter 的 keydown 中同步发起。菜单 Enter、合成事件、异步回调不能代替。旧 `paste({id,routeSequence})` 只接受本次路由 Enter 的票据。两者需历史读取和粘贴授权。菜单可用独立获授权的 `copy({id})`，不模拟粘贴，不重复隐藏或重试。

## 6. 最小回归用例

| 操作 | 可观察结果 |
| --- | --- |
| 依次在搜索框、列表、编辑器按 Enter 和 Ctrl+K | 分别提交、执行主动作、换行。菜单内容随焦点变化，宿主项无重复 |
| 选择文字，打开菜单，用 ↑↓ 导航后 Esc 或 Ctrl+K | 跳过禁用项，焦点和选区恢复，未执行动作 |
| 捕获 A 的 `run`，切换 B、刷新查询或切换会话，再调用旧回调 | A、B 都没有写入，旧状态不覆盖新界面 |
| 打开删除确认后取消，尝试 IME、长按、连续点击、忙碌或撤权 | 无误删、无重复提交，草稿保留，错误可理解 |
| 主结果复制后再尝试另一行，或在 Panel 中快速换项后收到迟到回复 | 旧快照不重放，需显式重新运行。Panel 忽略迟到结果 |

离线测试捕获 provider、注入选中对象和假服务，断言调用次数及参数。菜单的跨 WebView 焦点、真实按键、长菜单滚动、双主题与系统效果在 Windows Host 单列验收。
