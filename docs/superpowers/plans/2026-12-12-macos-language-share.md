# macOS 内置文字分享实施计划

根据[已确认方案](../specs/2026-12-12-macos-language-share-design.md)，由 Rust 管理交付，React 负责选择和状态切换。使用现有 Tauri、OverlayScrollbars 和 CEF。按任务先写测试再实现、回归和复查，保持原有未提交改动独立。前两项可独立进行，第三项整合前两项。

### Task 1: 插件交付

- [x] 在 src-tauri/src/public_plugins 下扩展 share_macos、management_macos、cef_share_macos 的受信任来源和内置接收者，验证会话、清单、限额、一次领取、取消和过期。运行 Rust share 测试。

### Task 2: 内置页面

- [x] 调整 src/macos-language-page.tsx、src/plugin-share.tsx 及对应测试，实现分享操作和可搜索列表，验证焦点恢复、输入法、空态与键盘事件。运行 Vitest 页面测试。

### Task 3: 主窗口与实机验证

- [x] 接入 src-tauri/src/macos_panel_sharing.rs、主窗口权限、src/main.ts、src/protocol.ts、src/launcher-core.ts 与 src/launcher-view.tsx。验证禁用、无插件环境、过期响应及已接收面板切换。
- [x] 在 src-tauri/src/local_launcher_smoke.rs 更新验收流程。运行前端测试、构建并验证 Mac 安装包。
