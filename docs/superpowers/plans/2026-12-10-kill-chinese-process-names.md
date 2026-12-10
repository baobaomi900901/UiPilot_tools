# /kill 中文进程名称实施计划

从系统上的应用资源读取中文名称，在内置 /kill 列表中显示并排序。Rust 接口为进程行提供可选显示名称，TypeScript 保留英文进程名作为过滤字段，并通过浏览器的本地化排序执行 [已确认设计](../specs/2026-12-10-kill-chinese-process-names-design.md)。

不引入新依赖。先验证列表行为，再接入原生名称来源。进程枚举与终止继续沿用现有宿主校验。

### Task 1: 搜索和排序

**文件** `src/protocol.ts`、`src/process-control-page.tsx`、`src/launcher.test.tsx`。

- [x] 在进程行中接受可选显示名称，同时支持中文和原进程名搜索。
- [x] 对默认列表和过滤结果应用分组排序，并对单个精确 PID 置顶。
- [x] 验证确认框显示的名称和选择的 PID 一致。

**验证** `npm test -- src/launcher.test.tsx -t 'opens /kill'`。

### Task 2: 读取原生中文名称

**文件** `src-tauri/src/process_launcher.rs`、`src-tauri/src/process_names_windows.rs` 与 `src-tauri/src/apps/` 中的 Mac 名称读取代码。

- [x] 读取应用可执行文件对应的中文资源，并在一次进程快照内按路径复用读取结果。
- [x] 验证 Mac 支持简体优先、繁体回退和缺失资源回退，Windows 通过交叉编译。
- [x] 运行 Mac 宿主测试和本地包验收。
