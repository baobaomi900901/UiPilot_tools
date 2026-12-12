# macOS 统一密钥授权

按[设计](../specs/2026-12-12-macos-credential-unlock-design.md)在现有 Rust 宿主和 React 设置页工作。使用 ring、系统钥匙串与已有私有文件事务。按顺序先跑失败测试、实施、验证、复核，保留未提交改动，不混合提交。

### Task 1: 密钥和迁移
- [x] 在 src-tauri/src/credentials/macos.rs、macos_tests.rs 和 macos_keychain 中实现设计「迁移与使用」。验证授权失败时保留旧记录、并发访问不弹窗、替换密文被拒绝。
- 验证 `cargo test --offline --manifest-path src-tauri/Cargo.toml --lib --features macos-plugin-local-qa,macos-find-preview,macos-screenshot-elements,macos-login-item-preview credentials::macos`。

### Task 2: 启动和设置
- [x] 依赖任务 1。在 macos_host.rs 接入后台授权，仅向主窗口开放重试，在 src/credential-settings.tsx 接入操作和状态。遵循设计「范围」。
- 验证 `npm test -- src/credential-settings.test.tsx src/credential-client.test.ts` 和 `node --test scripts/macos-host-acl.test.mjs`。

### Task 3: 验收
- [x] 依赖任务 2。依照设计「验收」验证隔离凭据重启、前端回归、安装包和桌面冒烟测试。
- 验证 `npm test -- --maxWorkers=2` 及 `python3 scripts/build-desktop.py macos --edition test --screenshot-components reuse`。
