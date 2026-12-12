# macOS OCR 双预览与键盘交互

按[已确认设计](../specs/2026-12-12-macos-ocr-preview-design.md)在 React 内置页使用本地图片驱动两处预览。沿用现有 Rust 宿主接口和虚拟滚动。保留工作区既有改动，按顺序先验证失败测试，再实现和回归，避免将未提交的宿主改动混入单独提交。

### Task 1: 图片状态与输入

- [x] 在 src/macos-language-page.test.tsx 覆盖超时、替换和退格，在 src/macos-language-page.tsx 和同名 CSS 落实预览和输入行为。

### Task 2: 桌面验证

- [x] 更新 src-tauri/src/local_launcher_smoke.rs，在 macOS 测试包验证图片解码和分享流程，运行前端回归及安装包校验。
