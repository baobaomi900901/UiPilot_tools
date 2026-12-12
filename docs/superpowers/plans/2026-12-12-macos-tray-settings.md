# macOS 状态栏菜单实施计划

根据[菜单设计](../specs/2026-12-12-macos-tray-settings-design.md)，在 macOS 宿主的 Tauri 菜单与窗口状态中传递目标页面，复用前端既有设置路由。

### Task 1: 接通菜单目标和隐藏窗口准备

- [x] 修改 `macos_host.rs` 和 `macos_hotkey.rs`，覆盖菜单顺序、启动前排队、设置置顶和菜单名称恢复。
- [x] 在 `local_launcher_smoke.rs` 验证隐藏时直接打开通用设置，以及返回主界面的输入焦点。
- [x] 运行 `cargo test --lib macos_host::` 和本机签名 App 冒烟测试，通过后单独提交。
