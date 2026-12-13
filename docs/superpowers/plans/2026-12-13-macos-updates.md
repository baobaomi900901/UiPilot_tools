# macOS 自动更新实施计划

在 Apple Silicon 上复用 Windows 检查、验签、缓存和 React 更新界面，接入 Mac 安装与私有插件事务。跨平台发布以同仓多清单保留 Windows 0.23.4 兼容性。Rust 1.96.1、Tauri 2.13、updater 2.14.1、Node 22、Python 3.10+。依据[宿主设计](../specs/2026-12-13-macos-updates-design.md)与[交付协议](../specs/2026-12-13-cross-platform-releases-design.md)。

## 执行约束

各项先加用例，验证失败原因后最小实现、复测、按任务原子提交并交叉审查。脚本在仓库根或指定子目录执行，cargo 在 src-tauri，使用原生工具链。任务 1、2、3、4 按已确定接口并行，5 消费 1 和 2，6 消费 3，7 汇合前六项。不触发线上写入、输入控制、应用替换或 TCC 更改。安装模拟仅用隔离测试目录、测试信任根和假数据。正式升级、授权弹窗及设备验收需用户单独启动。各项勾选表示本地实施和测试已完成。实际测量、测试替身与未执行的生产验收见[验收报告](../../releases/macos-update-acceptance.md)。

### Task 1: 共享服务、渠道和授权

**Files:** `src-tauri/{Cargo.toml,Cargo.lock,src/platform.rs,src/host_capabilities.rs,src/macos_host.rs,src/atomic_file_macos.rs,src/updates/*,capabilities/macos-main.json,tauri.macos.conf.json}`、`scripts/macos-host-acl.test.mjs`

- [x] 按宿主设计「运行与安装边界」接入 Mac 目标、代理、归档读写、调度和更新服务，隔离平台目录签名域。
- [x] 仅可信 main 读取状态和操作，拒绝外部 URL、路径、任意参数。

**Distinct test coverage:** 无发布与最新版、错误分流、跨平台清单混用、缓存中断、先有旧就绪后新包失败、下载期间取消、未知进程与异常路径保留、非 main 在访问状态前被拒。

**Verify:** `cargo test --locked --lib updates::`、`node --test scripts/macos-host-acl.test.mjs`

### Task 2: Mac 官方插件事务与使用保护

**Files:** `src-tauri/src/{public_plugins*,public_plugins/**,macos_plugin_management*}`

- [x] 按宿主设计「插件事务」适配真实库存、安装身份、预览批准、活跃租约、授权和提交后刷新。
- [x] 复用旧命令及存储，提供主程序安装保护。

**Distinct test coverage:** 先打开窗口再升级应延期，窗口关闭后允许；后台计时、暂停和待确认闹铃均保留；先取得安装权则新调用被拒。同内容只换来源、已安装同版无重复、外部改动后旧 token 失效、写失败不丢数据。

**Verify:** `cargo test --lib official`

### Task 3: GitHub 批次与目录协议

**Files:** `scripts/{github_releases.py,release_batch.py,plugin-catalog.mjs,official-plugins.json,test_cross_platform_release.py,plugin-catalog.test.mjs}`

- [x] 按交付协议「清单与链接」「插件目录合并」「批次、并发和恢复」添加跨平台保留、远端基线占用与恢复。

**Distinct test coverage:** 两台机器同基线只能一方推进。切换响应丢失后先核对已公开状态；旧目录、伪造历史包、异常附件禁止发布。Mac 单发不能影响旧 Windows 版本判断。

**Verify:** `cd scripts && python3 -m unittest test_cross_platform_release test_github_releases test_release_batch test_update_delivery && node --test plugin-catalog.test.mjs`

### Task 4: 双端更新交互

**Files:** `src/{host-capabilities,main,protocol,update-client,use-official-plugin-update,macos-plugin-management-client}.ts`、`src/{launcher-view,update-settings,macos-plugin-management,public-plugin-panel,official-plugin-updates}.tsx` 及相关测试和样式

- [x] 按宿主设计「交互与验收」共用入口、提示与审批，适配两端 DTO。

**Distinct test coverage:** 关闭后迟到 token 被释放，确认期间候选变化不可错装。逐项审批，单项占用继续，库存失效中止；核对双主题、焦点、搜索、长列表和两端入口。

**Verify:** `npm test -- src/update-settings.test.tsx src/public-plugin-recovery.test.tsx src/macos-plugin-management.test.tsx`

### Task 5: Apple 身份和原路径更新

**Files:** `src-tauri/src/updates/{macos*,app_signature.rs,service.rs}`、`src-tauri/src/macos_host.rs`

**Dependencies:** Tasks 1、2，宿主设计「运行与安装边界」「插件事务」。

- [x] 绑定当前 App、签名身份与版本。拦截挂载、转移、篡改和占用。先复核后安装，确认成功才触发宿主关闭和重启。

**Distinct test coverage:** 错误密钥、版本、归档、链接逃逸和架构在替换前失败。拒绝授权或替换失败仍能重试，成功只重启一次，外部数据保持。

**Verify:** `cargo test --locked --lib updates::`

### Task 6: Mac 打包与运维入口

**Files:** `Pack.command`、`scripts/{macos_release.py,package.py,build-desktop.py,test_macos_release.py,test_build_desktop.py}`、`docs/releases/{macos-update-publishing,cross-platform-publishing}.md`、`docs/packaging-tool.md`

**Dependencies:** Task 3，交付协议「主程序签名和安装包」「批次、并发和恢复」。

- [x] 提供本地、签名、公证、草稿、发布和复核菜单，以及协同发版和恢复手册。

**Distinct test coverage:** 本地构建不读取发布凭据；缺证书、错误签名、公证失败不可上传；正式动作显式确认。

**Verify:** `cd scripts && python3 -m unittest test_macos_release test_build_desktop test_update_signing`

### Task 7: 本机隔离验收

**Files:** `src-tauri/src/updates/fixture*.rs`、`scripts/*macos*update*`、`docs/releases/macos-update-acceptance.md`、忽略目录 `artifacts/packages/macos/`

**Dependencies:** Tasks 1–6，宿主设计「交互与验收」、交付协议「验收」。

- [x] 生成隔离测试包，检查挂载副本与签名，记录构建来源、校验和及验收限制。
- [x] 对比基线、全量和聚焦测试，列明需正式身份、联网发布或用户授权的未执行项。

**Distinct test coverage:** 无生产凭据可做签名样本验证，测试包不会接管正式身份或数据，错误样本不能安装。

**Verify:** `npm run build`、`npm test`、`cargo test --locked --lib`、`python3 -m unittest discover -s scripts -p 'test_*.py'`、`hdiutil verify <本轮 DMG>`、`git diff --check`
