# Windows 0.23.3 发版审查

对比本地 main 的 0743339 与 60abfdf 共 19 个提交，按 [更新设计](../superpowers/specs/2026-12-12-github-releases-background-update-design.md) 和 [发布设计](../superpowers/specs/2026-12-12-desktop-and-official-plugin-release-design.md) 复查。以下状态包含审查后修正。

## Standards

- 已修正 [界面规范](../ui-guidelines.md) 第 6.4 节的反馈位置。插件管理检查和下载反馈由 public-plugin-panel.tsx 传给 launcher-view.tsx 的底栏。
- 已修正第 10 节的控件语义。update-settings.tsx 不再用状态角色覆盖错误按钮。
- 三项维护建议。官方 ID 分散在 scripts/official-plugins.json、updates/catalog.rs 和 activation/official.rs，扩展时应检查三处。service.rs 使用字符串状态，可考虑以枚举约束。检查结果 a 和 p 已改为 app_feed 和 plugin_feed。
- 发布风险见下节草稿残件。该项按功能要求计数。

## Spec

1. 发布设计第 77 行。草稿同名残件会阻塞续传。已限定为重新核验身份后的本批次空 starter 残件，并测试拒绝清理异常附件。
2. 更新设计第 36、39 行。已有就绪包且关闭自动下载时，原先无法手动下载更高版。现保留已就绪入口直到新包验证成功。
3. 发布设计第 134 行。已在公开、恢复前核验签名目录沿用的历史包，检查固定链接、长度和摘要。
4. 更新设计第 74 行。启动时清理已确认所属进程退出的原子写入临时文件。保留所属进程仍在运行、状态未知及非目标文件。
5. 更新设计第 86 行。未启用更新的开发版和便携版暂无应用内手动下载入口，仍从 [主程序发布页](https://github.com/baobaomi900901/mtools_releases/releases) 获取。此次仅发布 Windows x64 正式安装版。

另复现 GitHub 已切换 Latest、匿名入口仍返回上一份清单的问题。新流程仅在确认为上次基线时等待缓存刷新，避免重复发布。

## 回归记录

- Rust 库 2120 通过、15 忽略、9 失败。使用合并前 0743339 临时源码快照及相同 Provider 逐项复测，失败名单一致。涉及启动器目录顺序 3 项、凭据权限 1 项、文件查找监听 1 项、插件面板 2 项、截图 2 项。未改动这些用例的断言。
- 前端全量 1149 通过、18 跳过。插件目录 Node 测试 4 项通过。Python 发版相关 56 项通过、1 项跳过。主工作区未提交的批量安装改动另做合并预演，类型检查和 38 项插件面板测试通过，不纳入发布提交。
- 实机和待验收项目见 [发布手册](windows-update-publishing.md)。未执行完整双主题、跨地区或多用户实机测试。

规范轴 2 项明确问题均已改正，另有 3 项维护建议。功能轴 5 项发现，其中草稿恢复和更高版本下载两个高优先级问题均已修复，开发版和便携版手动入口仍待补充。
