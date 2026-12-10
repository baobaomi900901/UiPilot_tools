# 内置功能列表实施计划

目标为两端设置页共用启动器图标与命令标题，并提供可持久化的四项开关。React 使用共用行组件，Rust 宿主复用当前设置存储和功能启用判定。设计见 [启动器内置功能的插件列表](../specs/2026-12-10-builtin-launcher-inventory-design.md)。

## 约束

保留现有快捷键配置、公开插件权限及 macOS 截图构建条件。验证使用隔离设置目录和可终止的测试进程。

### Task 1: 宿主开关与入口过滤

**文件** `settings.rs`、`process_launcher.rs`、`commands.rs`、`macos_builtin_management.rs`、`macos_apps.rs`

**依赖** 设计的「状态与边界」

- [x] 把 `/kill` 纳入宿主设置和两端列表，命令仍为固定入口。
- [x] 在发布启动器结果和接收旧进程操作时检查启用状态。

**验证** 启用并收藏 `/kill`，关闭后检查空查询、补全和旧操作，重新加载配置并启用后检查原收藏恢复。运行 macOS Rust 功能测试和 Windows 全目标交叉编译。

### Task 2: 统一四项的设置行

**文件** `builtin-feature-panel.tsx`、`macos-plugin-management.tsx`、`plugin-inventory-view.tsx`、`launcher-view.tsx`、`styles.css` 与两端协议解析

**依赖** Task 1 和设计的「方案」

- [x] 共用启动器图标及设置列表行，以实际命令为标题并显示中文说明。
- [x] 按宿主返回状态显示开关，旧查询或写入失败时沿用原有设置同步流程。

**验证** `npm test -- src/builtin-feature-panel.test.tsx src/macos-plugin-management.test.tsx src/launcher.test.tsx`。构建 macOS 应用并验证启动器与设置页。
