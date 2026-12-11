# macOS /find 主目录搜索实施计划

默认范围由 macOS 宿主从系统账户记录取得。继续使用 `NSMetadataQuery` 和现有文件身份校验。见 [主目录范围设计](../specs/2026-12-11-macos-find-home-scope-design.md)。

### Task 1: 建立默认 Spotlight 范围

**文件** `src-tauri/src/macos_find_results.rs`、`src-tauri/src/macos_find_documents.rs`、`src-tauri/src/macos_find_system_qa.rs`

**依赖** 设计的「搜索范围与文件访问」

- [x] 根据当前账户和本地目录身份建立主目录范围，并合并额外授权。
- [x] 只接受已校验的路径别名与范围内候选，跳过嵌套挂载范围。

**独立测试** 无授权的当前用户主目录可产生候选，范围外候选被拒绝。匹配的物理路径与逻辑路径显示同一个结果。额外授权撤销后主目录仍然可用。

**验证** `cargo test --lib macos_find_results`，启用 Mac 文件预览与本地验收功能。

### Task 2: 更新范围提示并验证应用

**文件** `src/find-view.tsx`、`src/find-view.test.tsx`、`src-tauri/src/local_launcher_smoke.rs`

**依赖** Task 1

- [x] 更新范围提示与额外文件夹按钮的描述。
- [x] 在当前账户的临时项目目录中验证索引结果，通过隔离应用验证冷启动搜索。

**验证** `npm test -- src/find-view.test.tsx src/find-core.test.ts`，以及 macOS 应用的隔离启动验收。
