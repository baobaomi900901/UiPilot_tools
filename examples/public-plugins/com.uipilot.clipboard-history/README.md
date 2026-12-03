# UiPilot 剪贴板历史插件

Windows 和 macOS 的插件 1.3.1 使用同一份归档。面板展示宿主管理的最近 50 条文本、图片和文件记录。单张图片最多 10 MiB，图片总量最多 500 MiB。

## 安装与权限

版本 1.3.1 需要具备公开 Panel 桥的 UiPilot 0.22.1 或更新版本。在「设置 → 插件」安装插件包或选择本目录的 `package/` 开发目录，运行 `/clipboard-history`。

清单声明 `ui.panel`、`clipboard.history.read`、`clipboard.history.copy` 和 `clipboard.history.paste`。读取、菜单复制与列表粘贴使用各自的权限。从 1.2.2 升级时，检查并开启新增的历史粘贴权限。宿主负责采集、查询、持久化和完整记录写入。插件只接收摘要，不会获得完整文本、原图或完整文件路径。

## 搜索、粘贴与复制

- 在顶部搜索框输入关键词，按 Enter 查询。搜索匹配完整文本或文件组内任一文件名，最多 512 个 Unicode 字符。图片出现在空查询中。Tab / Shift+Tab 切换分类。
- 主输入框有焦点时，当前记录仅保留淡底色。按 ↓ 进入列表后，当前记录显示高亮边框。用 ↑ / ↓ 移动或点击选中记录。列表获得焦点时按 Enter，宿主将完整记录写入剪贴板，收起启动器，恢复唤出前的目标窗口，并尝试粘贴一次。确认输入法候选、长按重复及带修饰键的 Enter 都保留各自的行为。
- 收起前若所需权限关闭、原窗口不可用、记录失效或写入失败，可在面板查看原因。宿主接受请求后，粘贴结果以目标应用实际插入的内容为准。
- 在列表中打开操作菜单（Windows Ctrl+K，Mac ⌘K），选择「复制到剪贴板」可保留当前面板与焦点。Windows Ctrl+F 或 Mac ⌘F 返回顶部搜索框。

## 浏览器预览

启动仓库 Vite 服务：

```powershell
npm.cmd run dev:vite -- --host 127.0.0.1 --port 14321
```

打开：

- 深色：`http://127.0.0.1:14321/examples/public-plugins/com.uipilot.clipboard-history/preview.html`
- 浅色：`http://127.0.0.1:14321/examples/public-plugins/com.uipilot.clipboard-history/preview.html?theme=light`

预览复用正式 Panel HTML、CSS 和 JavaScript，模拟宿主摘要、按键、菜单复制与粘贴受理回执，不读取或写入系统剪贴板。

## 验证

```powershell
node --test --experimental-test-isolation=none examples/public-plugins/com.uipilot.clipboard-history/tests/*.test.js
npm exec tsc -- --ignoreConfig --noEmit --strict examples/public-plugins/com.uipilot.clipboard-history/tests/sdk-contract.ts
node packages/plugin-cli/dist/cli.mjs validate examples/public-plugins/com.uipilot.clipboard-history/package --platform windows
```

安装独立 CLI 后，在插件目录中可使用等价命令：`uipilot-plugin validate .\package --platform windows`。

两端在原窗口的已有草稿中实测 Enter 插入一次，并核对光标位置、菜单复制和失败反馈。基础剪贴板与焦点操作按[宿主人工验收清单](../../../docs/superpowers/checklists/2026-08-30-clipboard-history-host-manual-acceptance.md)操作。
