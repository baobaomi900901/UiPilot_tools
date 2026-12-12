# macOS 分享接收者样式统一

按[已确认设计](../specs/2026-12-12-macos-share-rows-design.md)在现有 React 与 Rust 宿主中复用结果行。保留工作区已有未提交改动，先验证失败测试，再实现并复查。前两项独立，最后整体验收。

### Task 1: 接收者元数据

- [x] 在 src-tauri/src/public_plugins/share_macos.rs 返回命令名与已安装图标，运行 share_macos_tests 验证。

### Task 2: 结果行复用

- [x] 在 src/launcher-view.tsx 和 src/plugin-share.tsx 复用标题、图标和副标题，统一行样式，更新 src/protocol.ts 及 src/macos-language-page.test.tsx，检查禁用与回退。

### Task 3: 验证

- [x] 在双主题下检查结果行和虚拟滚动，回归主界面和分享键盘流程，验证安装包。
