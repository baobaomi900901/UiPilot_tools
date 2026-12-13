# Windows 插件基座能力表

适用 API v1。表中版本为使用该功能的门槛，组合时取最高值并检查形态是否允许组合。当前随包 CLI 的 Windows 目标为 0.22.1，换版本后看 `validate --json` 的 `target.hostVersion`。不能从 CLI 的 npm 版本或某个示例的版本倒推。

## 先选命令和入口

- `schemaVersion` 和 `apiVersion` 都是数字 `1`。`version` 和 `minimumHostVersion` 各用三段数字。`pluginId` 用小写反向域名，最长 64 个字符，只含字母、数字、点和短横线，首尾须为字母或数字。
- `description` 写设置页介绍，`summary` 写匹配提示，`inputRequired:true` 必须有非空 `inputPlaceholder`。`defaultName` 匹配 `^[a-z][a-z0-9-]{0,31}$`，不含斜杠。用户改名、收藏和启动快捷键由宿主管理。
- `command` 不写 `id`。`commands` 与它互斥，Host 0.5.0+，1–16 条，全部是 `mainResult`。各项 `id` 匹配 `^[a-z][a-z0-9-]{0,31}$`，ID 和默认名称分别唯一。按 `invocation.commandId` 用 `switch` 或 `Map` 分派，未知值拒绝。单 `command` 的 `onCommand` 没有该字段，`onAction` 则收到 `default`。多命令共享权限、设置、存储和 Runtime。
- `live` 输入防抖 150 ms，调用限 5 秒。`submit` 由 Enter 触发，限 30 秒。输入已去首尾空白，保留内部空格。外部写入、系统动作等需要用户意图，避免在实时预览里触发。
- 所有界面都声明 `runtime.entry`。主结果不声明窗口或面板入口与 UI 权限。内容页使用包内 HTML 引用本地脚本和 CSS，动态文本用 `textContent`。按输出调用 `window.uipilotPluginPanel` 或 `window.uipilotPluginWindow`，不要把 Runtime 的 `api` 注入页面。

| 需求 | 声明与调用 | 参考实现 |
| --- | --- | --- |
| 展示文字、复制 | 基础示例 0.2.0。`results` 每次 0–20 行，唯一 `id`。复制用 `clipboard.write` 和 `defaultAction: {type:'copyText', text}` | `demo-return` |
| 主结果命名动作 | 0.10.0+ `runtime.resultActions:true`。复制、Runtime、URL、粘贴、进程动作见[操作规范](actions.md) | `assets/quickstart`、`text-snippet` |
| 内嵌面板 | 0.3.0+ `panel.entry`、`ui.panel`。0.3.1+ `focusHostInput()`、`requestHide()` 和基础 Host Key。0.16.0+ `onActions` 与 `setStatus` | `demo-panel`、`notes` |
| 独立窗口 | 基础示例 0.2.0。`window.entry`、`ui.window`。复用单例，`onUpdate` 更新输入和主题 | `demo-win` |
| 内容向 Runtime 发请求 | Panel 0.6.0+ 或 Window 0.9.0+，对应 `runtimeActions:true`。`request({action, payload})` 的 `payload` 必填，可为 `null` | `demo-templates`、`demo-json-workbench` |
| 用户挑选本地文本 | 0.13.0+ Window，`files.openText`。用户触发 `files.openText()`，取消返回 `null`，仅文件名、文本、字节数，严格 UTF-8 含 BOM 最多 8192 字节 | `demo-json-workbench` |

示例按能力选取。可滚动的 Panel **和 Window** 都按现行 UI 规范在包内实现虚拟滚动条，参考 `demo-panel/package/dist/panel.js` 和同目录的 CSS。旧 JSON 工作台用于参考文件选择和草稿处理，不沿用其原生滚动条。

从入门示例改做 Panel 时，换成自己的 ID 和命令，保留 `runtime.entry`，移除 `runtime.resultActions`，将返回值改为 `{requestId,data}`。下面的清单片段适合使用动态菜单和方向键的搜索面板，搜索框 Enter 留给宿主。内容页还需实际注册 `onHostKey`、`onActions` 和 `onUpdate`。

```json
{
  "minimumHostVersion": "0.16.0",
  "command": {
    "defaultName": "catalog",
    "summary": "浏览目录",
    "inputPlaceholder": "搜索条目",
    "inputRequired": false,
    "activationMode": "submit",
    "outputMode": "panel"
  },
  "panel": { "entry": "panel.html", "hostKeys": ["ArrowDown", "ArrowUp"] },
  "permissions": ["ui.panel"]
}
```

## 数据、网络与业务服务

| 需求 | 声明、前置条件与失败边界 | 示例 |
| --- | --- | --- |
| 插件私有数据 | Runtime `api.storage`、内容桥 `storage` 共享 5 MiB JSON，无额外权限。`get/set/remove`。先校验版本、字段、范围，未知或较新版本阻止写入。编辑冲突时保留草稿 | `demo-recovery`、`notes` |
| 插件设置 | `settings` 定义 text、number、boolean、select，Runtime `api.settings.get(key)`。宿主普通设置编辑 0.8.0+。secret 无默认值，只能 `isSecretConfigured(key)` | `demo-settings` |
| HTTPS | 0.3.2+ `network.https` 和 `network.httpsHosts` 一起声明，1–8 个精确小写 DNS 主机名。只在 Runtime 调 `api.network.request`，GET/POST，HTTPS 443，同主机重定向。检查 HTTP 状态、响应格式、固定 `Error.name` | `demo-http` |
| Bearer 引用 | 0.4.0+ `network.credentials` 的 `{id, settingKey, host, type:"bearer"}` 绑定 secret 字段与已声明域名。请求只传 `credential: id`，不再加 Authorization。配置、授权、格式和供应商接受是不同条件 | `demo-credentials` |
| 消息 | `notifications.publish`。Runtime 每个请求 `api.notifications.publish({content})` 或 `schedule({content, delayMs})` 合计成功一次，延迟 1 秒至 24 小时，退出不恢复 | `demo-win` |
| 窗口计时 | Window 需 `ui.window`、`notifications.publish`、`timer.control` 及固定 WAV。每次更新重新订阅 `timer.onStateChanged` 后取 `getState()`，宿主持有倒计时，隐藏继续，退出丢弃 | `pomodoro` |
| 历史摘要、搜索和复制 | Panel 0.3.3+ `clipboard.history.read` 才有 `clipboardHistory`。0.17.0+ `list({query})` 和另授 `clipboard.history.copy` 的 `copy({id})`。变化后重新查询并丢弃迟到结果。粘贴另需 `clipboard.history.paste`，见[真实 Enter 限制](actions.md) | `clipboard-history` |
| 复制当前文本、朗读 | Panel 0.18.0+ `clipboard.write` 对应 `clipboard.writeText({text})`。另授 `speech.speak`，用户明确触发本地 `speech.play({text,language})`，先核对 `voices()`。非空、无 NUL、最多 16 KiB | `translate`、`ocr` |
| 有道翻译 | `network.https`、`openapi.youdao.com`、`credentials.youdaoTranslation` 和已启用的宿主密钥。0.15.0+ 单 `command` 主结果，关闭命名动作。0.18.0+ 单 Panel 仅限 `onPanelAction`；0.19.0+ 扩展语种见 `youdao-languages.json`。`selection.read` 只支持宿主划词翻译入口，选中文字作为 `input` | `translate` |
| 图片识别 | 命令 `inputCapabilities:["image.ocr"]`，`submit` 主结果 0.20.0+，单 Panel 0.21.0+ 还需 `panel.runtimeActions:true`。百度服务需 `network.https`、仅 `aip.baidubce.com`、`credentials.baiduOcr` 与有效宿主配置 | `ocr` |
| 显式分享文本 | 0.22.0+ 单 Panel，`ui.panel` 和顶层 `share` 配置，宿主在 Ctrl+K 注入分享。源 `{version:1,source:true}`，接收方声明 `receivers`。只传 `text/plain`，≤16 KiB 并满足目标上限 | `ocr` → `translate` |
| 进程列表与确认操作 | 0.22.1+ 只用 `submit + mainResult` 单或多命令。`process.list` 调 `api.processes.list()`。可加 `clipboard.write` 或 `process.terminate`，后者必须开命名动作。不能混用图片、网络或其他权限 | `public-plugin-v1.md` 进程专节 |

真实密钥、签名、完整请求及可能回显凭据的响应不进包、测试、日志或错误 UI。普通业务 API 不开放任意 Shell、Tauri、路径读写、后台 JS、模拟输入、浏览器联网或通用 `clipboard.read`。`credentials.deepseek` 当前没有公开业务方法。某项能力不可用时具体指出缺少的入口、配置或授权。

## 异步时序与失效

1. **启动**　内容页尽早注册监听。在第一次 `onUpdate` 注册前装好所需的 `onHostKey`、`onReady`、`onImageChanged` 和 `share.onReceive`。用 `onUpdate` 安装数据和主题，保留当前请求标识。内容 ready 和更新确认各限 5 秒。不要在更新确认或 Host Key 处理期间等待 Runtime 请求。
2. **请求**　Panel 要自动启动请求时用 0.18.0+ 的 `onReady`，匹配 `sessionEpoch` 与 `requestId`，微任务或延时不能证明就绪。Window 等待激活后的用户操作。每个会话重新取桥方法。动作名匹配 `^[a-z][a-z0-9.-]{0,63}$`，禁用 `__proto__`、`prototype`、`constructor`。双向信封均为有限 JSON，紧凑 UTF-8 ≤64 KiB，深度 ≤32，总值 ≤4096。一次只发一个请求，Busy 不排队。
3. **变更**　每次异步返回都比对会话、请求和业务修订，更新、隐藏、撤权或重载后旧响应不能覆盖新数据。十进制 u64 修订按长度再字典序比较，避免转为 Number。保存超时或取消可能已写入，显式重读再决定是否重试。不要让主题刷新触发第二次业务写入。
4. **专用事件**　图片按修订接纳，仅保留一个在途和一个最新待处理项。换图或清图立即作废旧文字。Panel 把快照 ID 放在 `request` 顶层 `imageId`，Runtime 用 `invocation.image.id` 调 `api.services.baidu.ocr({imageId})`，预览只用于展示。分享提供器同步返回文本或 `null`，接收者先接纳到内存并同步返回 `{accepted:true}`，异步工作另起并捕获失败。拒绝时返回 `{accepted:false}`，不得静默转发。
