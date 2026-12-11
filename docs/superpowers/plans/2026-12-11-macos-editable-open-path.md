# macOS open 面板路径实现计划

让 `~` 进入带可编辑路径与 Tab 补全的 `open` 面板。React 管理输入、补全和选择，Tauri 宿主读取系统路径并执行文件打开。遵循 [路径浏览设计](../specs/2026-12-11-macos-home-browser-design.md)。

在已有 macOS 渠道和 OverlayScrollbars 面板内完成。先做聚焦回归，再运行 macOS 签名测试包。任务 1 的路径契约是任务 2 的依赖。

### Task 1: 读取及执行绝对路径

**Files:** `src-tauri/src/macos_home_browser.rs`、`src/macos-home-browser-client.ts`。

- [x] 允许读取根目录和可访问的挂载路径，识别完整文件路径。
- [x] 继续校验主 WebView、可见会话与选中对象身份。

**Distinct test coverage:** 根目录和已授权绝对路径、符号链接解析、失效的选中身份、非法路径的拒绝。

**Verify:** `cargo test --manifest-path src-tauri/Cargo.toml --lib macos_home_browser::tests`

### Task 2: 路径编辑与 Tab 补全

**Files:** `src/macos-home-browser.tsx`、`src/launcher-view.tsx`、`src/styles.css`、启动器测试与实机 QA。

**Dependencies:** Task 1，设计中的路径与补全和宿主状态。

- [x] 用 `open` 标签旁的单个输入框编辑和提交绝对路径。
- [x] 保留 Tab 循环的原始候选，更新选中和预览，并隔离迟到目录响应。
- [x] 验证退格到根目录、列表回车、长列表滚动和焦点恢复。

**Distinct test coverage:** 连按四次 Tab 按原始前缀轮替，下一次回到首项；按 Enter 才进入；直接粘贴完整文件路径可以打开；过期目录响应丢弃。

**Verify:** `npm test -- src/launcher.test.tsx -t 'macOS home browser'`、`npm run build` 和 `UIPILOT_HOME_BROWSER_SMOKE=1`。
