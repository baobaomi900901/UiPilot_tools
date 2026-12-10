# /kill 进程图标实施计划

在 macOS 和 Windows 的进程列表中显示图标。宿主使用当前快照的路径读取本地图标，React 在列表显示后获取图标。见 [进程图标设计](../specs/2026-12-10-kill-process-icons-design.md)。

### Task 1: 宿主提取图标

**文件** `process_launcher.rs`、平台应用图标读取器、宿主命令注册和权限文件

**依赖** 设计的「数据与边界」

- [x] 复用两端的图标解码器，按进程图标、所属应用图标的顺序查找。
- [x] 校验主窗口和快照版本。在快照被替换或功能停用时丢弃结果。

**验证** 运行 Mac Rust 测试和 Windows 全目标交叉编译。验证 macOS 主应用图标及助手回退。

### Task 2: 在列表中显示图标

**文件** `process-control-page.tsx`、`protocol.ts`、`main.ts`、`styles.css`

**依赖** Task 1

- [x] 后台读取当前列表的图标，图标缺失或加载失败时显示通用图标。
- [x] 搜索刷新后的旧响应不影响新进程列表。

**验证** `npm test -- src/launcher.test.tsx -t 'opens /kill as a built-in page'`。使用隔离应用包验证图标、虚拟滚动条和退格键。
