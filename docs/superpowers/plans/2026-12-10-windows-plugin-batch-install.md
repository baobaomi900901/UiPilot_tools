# Windows 批量安装插件实施计划

沿用 Windows 的 Tauri 安装命令和 React 权限预览。前端协调一次确认后的顺序安装，Rust 在提交写入时校验清单修订号。产品要求和边界见[设计文档](../specs/2026-12-10-windows-plugin-batch-install-design.md)。

按以下任务顺序集成。每项先补回归测试，复核改动后运行对应检查。测试使用隔离数据和模拟文件选择，真实安装由用户在预览页确认。

### Task 1: 提交时校验清单

- [x] 在 `src-tauri/src/commands.rs` 和 `src-tauri/src/public_plugins/activation.rs` 接收可选的十进制修订号，覆盖准备就绪之前和之后的并发变更，返回本次提交的新修订号。
- [x] 验证设计「提交与结果」中的首次冲突和等待运行时期间冲突。运行 `cargo test --manifest-path src-tauri/Cargo.toml --lib batch_install`。

### Task 2: 多选、确认和结果展示

- [x] 接通 `src/main.ts`、`src/protocol.ts` 的多选和版本传递，在 `src/public-plugin-panel.tsx` 复用单包权限明细，覆盖设计「从选择到确认」的限制、重复项、取消和关闭行为。
- [x] 验证连续提交、失败继续、冲突停止和结果刷新失败。运行前端批量安装和已有安装回归测试，再运行 `npm run build`。
