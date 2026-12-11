# Windows 内置 OCR 和翻译实施计划

Windows 程序随宿主提供两项可管理的面板功能。宿主使用既有面板协议和稳定命令身份，使图像、翻译、选区和分享复用当前的服务。实现依据是[已确认的设计](../specs/2026-12-11-windows-builtin-ocr-translate-design.md)。

## 共同约束

Rust/Tauri 负责可信业务资源、注册、授权、供应商调用和持久化，TypeScript/React 负责设置与启动器交互。公开插件包仍提供 macOS 的实现。每项任务以独立回归用例驱动，完成后核对差异并独立提交。验证使用隔离的配置、合成图文与测试凭据。

### Task 1: 注册宿主拥有的运行资源

- [x] 在 `src-tauri/src/public_plugins/` 和 Windows 启动路径接入嵌入资源，按已确认设计的「宿主与插件边界」「Windows 升级」绑定身份、恢复设置、保留磁盘旧包。
- [x] 验证全新安装、重复启动、旧包与用户授予的权限及禁止覆盖内置代码。
- 验证命令 `cargo test --manifest-path src-tauri/Cargo.toml --lib builtin`。

### Task 2: 内置设置和结果管理

- [x] 在 `src-tauri/src/settings.rs`、`commands.rs`、`src/protocol.ts`、`src/launcher-core.ts` 和设置列表接入内置类型、启停、命令名、收藏与快捷键。使用同一套有效配置及快捷键注册。
- [x] 检查粘贴图片、普通命令、右键收藏和第三方同类插件共存，验证 macOS 插件激活继续工作。
- 验证命令 `npm test -- src/launcher.test.tsx -t favorite` 和 `cargo test --manifest-path src-tauri/Cargo.toml --lib builtin`。

### Task 3: 服务权限和划词

- [x] 为内置项接入百度/有道授权、服务开关及划词快捷键。复用 `selection_translation.rs`、`translation-selection-hotkey.tsx` 与既有授权控件。遵循设计中的「用户入口」「Windows 升级」。
- [x] 验证新装默认划词未授权、旧授权恢复和停用后的清理。
- 验证命令 `npm test -- src/translation-selection-hotkey.test.tsx` 和 `cargo test --manifest-path src-tauri/Cargo.toml --lib selection_translation`。

### Task 4: 跨任务集成

- [x] 在前三项完成后验证 Windows 生产构建及面板入口，重点检查分享、配置缺失、旧包去重与迟到结果。对照设计「验收」核查测试覆盖。
- 验证命令 `npm run build`、`cargo build --locked --manifest-path src-tauri/Cargo.toml --bin uipilot`；区分真实平台验收与模拟服务结果。

## 验证记录

Windows 临时配置实测覆盖零插件启动、两个面板、带参数翻译、缺密钥提示、设置详情和命令管理。真实云服务成功响应使用测试替身覆盖。前端相关测试通过 616 项，面板资源测试通过 146 项。原生测试通过 2084 项，14 项标记忽略，9 项在迁移前的 main 上也失败。
