# macOS installed-plugin Runtime acceptance build

The ordinary launcher keeps plugin execution closed. For a dedicated test account, build the real macOS launcher with the additional Cargo feature `macos-plugin-runtime-acceptance`. Stage a copy using `scripts/stage-macos-plugin-runtime.sh BUILT_UIPILOT.app NEW_INTERNAL.app`. That command embeds a sandboxed arm64 service and signs the new copy. The default identity is ad hoc. A signing operator can set `UIPILOT_XPC_SIGN_IDENTITY` to the intended valid development identity. The script preserves either tracked host entitlement profile and publishes only to a new destination.

Run the actual bundle executable with `--plugin-runtime-preflight` to inspect host/service identity before GUI initialization. An ad-hoc bundle reports `blockedSigningIdentity`, exits 3, and creates zero connections. Ordinary GUI launches always use the closed transport. Only the interactive acceptance build launched with the sole argument `--plugin-runtime-acceptance` and a valid preflight selects the installed-package XPC adapter. Use a test account with disposable plugin data for that separate signed exercise.

### Headless signed transport check

After staging a feature-enabled, genuinely signed candidate, run its executable directly:

```sh
"/path/to/NEW_INTERNAL.app/Contents/MacOS/UiPilot_tools" --plugin-runtime-signed-smoke
```

This command uses a fresh 0700 temporary directory and the built-in copy of the zero-permission demo-settings reference package. It confirms the package through the normal install readiness check, then submits two commands with different synthetic greeting settings. Each command reads the four declared settings over the product data port. Success requires two distinct published request IDs and the expected result from each. Readiness and each command have individual five-second budgets. The native adapter independently checks the authenticated service's finish acknowledgement and normal process exit before delivering each reply. The check removes its temporary inventory on normal return.

Exit 0 with `{"status":"signedSmokePassed","commandsPublished":2}` confirms those specific calls. Exit 2 rejects an ordinary build or extra arguments. Exit 3 with `blockedSigningIdentity` means preflight stopped before any connection or temporary inventory. Exit 4 reports the first failing phase as `installReadiness`, `firstCommand`, `secondCommand`, or `cleanup`. A command phase includes its synthetic settings write, XPC call, clean-exit proof and published result check. The command provides no fixture path or command input. Positive system transport verification requires a suitably signed staged bundle on a Mac. In-process service tests and ad-hoc rejections do not provide that evidence.

The acceptance service validates the immutable module graph and invocation again. Its SDK port supports declared settings, secret presence, and per-plugin storage get/set/remove. Each data frame carries the bound request context and monotonic call ID. Control requests and mutation replies fit 4 KiB. A storage set request or settings/storage value reply can carry the complete 5 MiB JSON quota plus 4 KiB of envelope overhead. Serialized storage contents retain the existing 5 MiB total quota. Installed calls are sequential, checked against the request deadline and limited by monotonic ID exhaustion. The standalone pipe diagnostic retains its 32-call/4 KiB limits. The isolated service configures a 64 MiB QuickJS heap to accommodate simultaneous JavaScript values and their serialized representations. The helper retains its 8 MiB heap; neither limit describes total process RSS. The host retains an admitted reply permit through enqueue. Native Keychain operations run outside the XPC queue, and captured ports can finish draining after cancellation. No secret plaintext enters the service. It runs one request per service process. On a lost connection the evaluator's interrupt checks the retired owner; module parsing remains bounded and completion rechecks ownership. A result is provisional until the host arms a kernel exit-status watch on the authenticated peer, obtains that same connection's finish acknowledgement, sees a normal zero exit and rechecks the request deadline and cancellation. A missing exit watch, interrupted service, late response, or unconfirmed termination discards the result. The OS controls service launch and restart. Ability to observe a launchd-owned signed service and successfully run a subsequent request still require an actual signed test.

Automated tests may exercise the portable evaluator, kernel exit observation against disposable test children, exact entitlements and ad-hoc preflight. These do not establish signed XPC execution or sandbox confinement. Validate the real host and service on a signing machine before any production promotion.

### 单命令 HTTPS 离线验收

在 Mac 上运行 `cargo test --manifest-path src-tauri/Cargo.toml --features macos-plugin-runtime-acceptance --lib official_demo_http`。该测试读取仓库中的原始 Windows demo-http 包和模块，使用服务 ABI、实际请求绑定、宿主 HTTPS broker，以及注入的 DNS 和传输替身。覆盖 GET、POST、未授权域名、受保护请求头和声明后撤权时的 PermissionDeniedError。服务进程没有网络 entitlement。另一个测试 `retiring_during_network_io` 覆盖撤销后迟到的响应。

Windows-only 包仍由 Mac 导入流程拒绝。这个离线入口尚不证明签名 XPC、真实网络或同包双端执行。

签名候选可执行 `node scripts/prepare-macos-https-acceptance.mjs` 生成独立验收包。它保留冻结 Windows demo-http 的 Runtime，使用独立插件 ID、命令和双平台声明。正式示例的兼容性统计保持原口径。只有通过双端签名预检并以 `--plugin-runtime-acceptance` 启动的候选接受新网络包，支持单条 submit/mainResult 和清单列出的精确 HTTPS 主机。界面确认后才可使用；升级新增主机时再次确认。普通模式仍可列出与撤销既有候选授权。

将脚本输出的归档路径放入 `UIPILOT_TEST_HTTPS_ARCHIVE`，运行 `cargo test --manifest-path src-tauri/Cargo.toml --features macos-plugin-runtime-acceptance --lib signed_https_acceptance_archive -- --ignored` 可离线验证归档导入、域名授权、launcher 提交及服务 ABI 返回，测试替代签名就绪状态、XPC 连接与 HTTPS 传输。签名机器上可先在设置导入并核对 httpbin.org，再运行 `/qa-macos-https denied` 检查拒绝其他域名；显式运行 `/qa-macos-https get` 才会向 httpbin.org 发出 GET。
