# macOS 主窗口唤起实施计划

在 Tauri 宿主和 React 启动器之间复用现有回执。遵循[显示与焦点、绘制与取消](../specs/2026-12-11-macos-launcher-reveal-design.md)。覆盖隐藏主窗口的普通唤起，用同一提交交付前后端和权限变更。

### Task 1: 等待当前启动器页面完成绘制

- [x] 在 `macos_host.rs` 测试连续唤起、取消、过期和重复回执，分开准备阶段与可见会话。
- [x] 在 `main.ts` 接入准备事件，仅向主 WebView 授权回执；WebKit 绘制后由主线程验证所有权、显示并聚焦。
- [x] 执行 `npm test -- src/launcher.test.tsx`、`node --test scripts/macos-host-acl.test.mjs` 和 macOS 宿主生命周期测试，在真实宿主验证从隐藏窗口重新唤起。
