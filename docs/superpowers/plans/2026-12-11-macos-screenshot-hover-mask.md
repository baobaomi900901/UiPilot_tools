# macOS 截图元素高亮实施计划

使用截图 WebView 现有 HTML、CSS 和选区状态实现[显示效果与绘制方案](../specs/2026-12-11-macos-screenshot-hover-mask-design.md)。仅涉及 macOS。

### Task 1: 让蒙层跟随可见选框

- [x] 在 `src/macos-screenshot.test.ts` 加入回归用例，以实际样式表检查未命中、悬停和锁定时的蒙层。
- [x] 在 `src/macos-screenshot.css` 将框外阴影用于悬停，保留跨屏合成的背景。检查其他屏幕锁定选区时的背景处理。
- [x] 运行 `npm test -- src/macos-screenshot.test.ts src/macos-shot-editor.test.ts` 和 `npm run build`，用渲染像素核对目标切换和消失。将通过验证的修改作为一个独立提交。
