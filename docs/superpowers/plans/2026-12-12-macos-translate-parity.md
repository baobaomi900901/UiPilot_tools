# macOS 翻译页对齐计划

按[已确认设计](../specs/2026-12-12-macos-translate-parity-design.md)的页面与交互部分，在现有 React、TypeScript 和 OverlayScrollbars 宿主页实现。限 macOS，复用现有服务，使用合成文本测试。

按顺序完成以下工作。各项先验证回归，再实现并复查。按任务隔离变更，已有未提交的宿主内置化代码由原工作区保留。

### Task 1: 选择面板

- [x] 在 src/macos-translation-picker.tsx 和配套样式中实现可搜索的语言与服务选择，验证键盘导航、无匹配和关闭后的焦点。

验证命令为 npm test -- src/macos-translation-picker.test.tsx。

### Task 2: 双栏和提交逻辑

- [x] 在 src/macos-language-page.tsx 和配套样式中接入选择面板，区分命令提交、正文编辑和组词，验证过期响应、双栏滚动与操作区。
- [x] 更新 src-tauri/src/local_launcher_smoke.rs 的送译检查，使用临时配置验证打包后的实际页面。

验证命令为 npm test -- src/macos-language-page.test.tsx 和 npm run build。
