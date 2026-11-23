# Mac XPC 固定包执行候选

在 macOS arm64 上运行 `./build.sh`。构建需要锁定的 Rust/QuickJS 依赖、Xcode 命令行工具和 Python 3。脚本将独立的 host 与 service 放入临时 App。默认使用 ad-hoc 签名校验包结构，也可显式传入 `UIPILOT_XPC_SIGN_IDENTITY`。构建脚本只运行本地 C 调用测试与 host 的连接前预检。

候选使用独立签名 identifier，复用 boundary probe 的签名预检、对端要求、固定 ping/pong 与单次 owner。只有 service 链接 QuickJS 执行库。通过签名与对端检查并接到有效 ping 时，service 才调用无参数 C 函数，运行编译期固定的 demo-return 原始入口，并验证结果的完整 JSON 值。候选不从消息取源码、参数或路径，也不执行返回的复制动作。收到 pong 仅能验证这一固定包路径。

本地 C 调用测试在单独的普通进程运行。签名与 entitlement 由最终包验证器核对。ad-hoc 场景下 host 预检必须报告 blockedSigningIdentity 与零连接。真实身份、XPC 服务实际运行、沙箱效果、多插件进程隔离、终止回收和请求级数据往返需分别验收。正式 App 继续使用关闭的 Runtime 构造器。
