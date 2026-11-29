# Mac 插件本机验收构建

该构建用于当前开发机器上验证正常启动器的三种插件形态。通过 `macos-plugin-local-qa` 显式启用，使用临时签名和系统 XPC。默认构建继续使用现有准入规则。

本机包安装到打包时确定的绝对路径。移动、修改嵌套服务、放宽服务授权或破坏资源密封均会导致身份校验失败。App 包只承载代码与固定资源。本机构建使用独立身份 `com.uipilot.launcher.local-qa`，插件安装、用户设置、存储和日志位于其独立的应用数据目录，不读取或迁移普通版库存。

## 代码身份与运行范围

- 宿主和嵌入式 XPC 服务分别验证静态签名、当前运行代码、角色标识和 CodeDirectory 哈希。宿主资源密封覆盖嵌套代码，运行中宿主的哈希须与深度验证后的磁盘代码一致。
- XPC 每条连接只配置一次系统代码签名要求，限制对端为本次已验证角色的精确代码哈希。
- 服务保留 App Sandbox，额外只读路径恰好为该 App 包。该范围允许服务验证宿主与嵌套代码，不允许读取 App 外的用户设置或插件数据。插件数据调用继续由宿主逐请求授权。
- 本机 XPC 服务是可信调度器，每条请求通过私有 socket 交给全新的 `PluginEngine`。工作进程仅有 App Sandbox 和继承授权。宿主在进程仍挂起时核对其父进程、精确代码哈希及权限，并安装内核退出观察后才允许继续。调度器与宿主分别确认工作进程正常退出，随后发布结果。调度器保持运行以避免 launchd 对短命服务的重启节流。
- CEF 子进程需要单独通过代码身份、媒体隔离、文档身份和呈现会话验证。XPC 连接成功不会使 Panel 或 Window 自动可用。
- Apple 团队签名构建的要求独立保留。本机验收结果单独记录。

## 构建与无界面检查

使用仓库既有 arm64 工具链及缓存依赖，从仓库根目录运行。

```sh
npm run tauri -- build --target aarch64-apple-darwin --bundles app \
  --features macos-plugin-local-qa \
  --config src-tauri/tauri.macos-internal.conf.json -- --locked
python3 scripts/stage-macos-plugin-local-qa.py "$SOURCE_APP" "$NEW_FIXED_PATH_APP"
"$NEW_FIXED_PATH_APP/Contents/MacOS/UiPilot_tools" --plugin-runtime-local-qa-preflight
"$NEW_FIXED_PATH_APP/Contents/MacOS/UiPilot_tools" --plugin-runtime-local-qa-smoke
```

目标路径必须尚不存在。组包完成后运行精确路径检查。Smoke 使用临时插件库存、受控文件和本地监听端口，验证真实 XPC 往返及系统拒绝。正常启动器通过身份检查后使用同一 XPC 传输。

包含 CEF 组件时，组包增加 `--cef-archive <固定版本官方归档> --cmake <cmake 可执行文件>`。同包呈现器检查使用以下命令，依次验证真实 Panel 与 Window 子进程的身份、媒体隔离、空白页握手和回收，不执行插件命令。

```sh
"$NEW_FIXED_PATH_APP/Contents/MacOS/UiPilot_tools" --plugin-runtime-local-qa-renderer-smoke
```

## 本轮正常启动器范围

- `mainResult` 沿用宿主结果列表及受控结果动作。
- 基础 `panel` 使用正常结果项进入、宿主顶部输入和底栏，提供文档更新、私有存储、声明的 Host Keys、焦点返回、隐藏及状态桥。
- 基础 `window` 经正常提交和一次性窗口移交，提供更新、文档 ACK、私有存储、同插件同代窗口复用、固定／关闭、内容输入和通知。
- 本机 CEF 呈现器暂只接收基础 Panel／Window 清单。Panel Runtime actions、Window Runtime actions／文本文件选择、图片、共享和业务服务等扩展仍保留原有独立测试路径，不因基础形态就绪而宣称已接入。

验证包使用冻结 Windows Demo 的 Runtime 和页面。Return 包原样不变；Panel 和 Window 只增加 `supportedPlatforms` 中的 `macos`，其余清单字段、Runtime、HTML、CSS、JS 和图标字节与冻结基线相同。实际归档与哈希随验收包记录。Windows 原版仅声明 Windows 的包继续拒绝在 Mac 安装。

正常窗口的外观、鼠标、输入法、真实焦点、失焦隐藏和系统通知最终需要用户实际操作验收。无界面握手、受控页面回放或测试注入不替代这些结果。

## 必须等待 Apple 身份的部分

| 项目 | 依赖 |
| --- | --- |
| 正式团队身份下的 XPC 双向校验 | 有效的 Apple 代码签名证书 |
| 数据保护钥匙串密钥的保存、重启保留和清除 | 对应证书、有效 macOS 描述文件及钥匙串授权 |
| Developer ID 分发与公证 | 有效 Developer ID 签名身份及公证凭据 |

基本命令处理、结果动作、页面桥接、呈现和输入的开发与本机验收，可随该构建逐项完成。实际通过范围以交接记录和正常启动器的人工结果为准。
