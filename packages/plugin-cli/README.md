# @uipilot/plugin-cli

Validate and pack UiPilot public plugins locally without installing UiPilot or Rust.

The package version is `0.1.0`; its current validation target is UiPilot Host `0.20.0`, API v1. Windows bearer credential references require `minimumHostVersion >= 0.4.0` and exact declared secret/host bindings; the CLI validates metadata and never reads stored credentials. Historical feature minima remain unchanged. Browser result actions require Windows, `url.open`, `runtime.resultActions: true`, main-result commands and `minimumHostVersion >= 0.12.0`; validation never opens a URL.

The package requires Node.js 20 or newer. Install the supplied npm tarball:

```text
npm install --global ./uipilot-plugin-cli-0.1.0.tgz
uipilot-plugin validate <source> [--platform windows|macos] [--profile macos-signed] [--json]
uipilot-plugin pack <source-directory> --output <file.uipilot-plugin> [--platform windows|macos] [--json]
```

For example, from your plugin project with a `package/` directory:

```text
uipilot-plugin validate ./package --platform windows
uipilot-plugin pack ./package --output ./com.example.hello.uipilot-plugin --platform windows
uipilot-plugin validate ./com.example.hello.uipilot-plugin --platform windows
```

Then open UiPilot Settings > Plugins > Public plugins and select the plugin archive for local installation and interaction checks. CLI checks do not install plugins, execute Runtime/window code, contact UiPilot, use the network, or modify the source. Validation is read-only; pack writes only the requested archive and its temporary file.

Pack requires an explicit output path ending exactly in `.uipilot-plugin`, outside the source directory. Its parent directory must already exist, and its ancestor directories must be ordinary directories without symlinks or Windows reparse points. Existing output files, directories and links are never overwritten; there is no `--force`. Choose a new filename for another build. The output filesystem must support hard links (typically NTFS on Windows); unsupported filesystems such as FAT/exFAT return `OUTPUT_WRITE_FAILED`. Pack uses one validated snapshot and produces deterministic ZIP bytes with a SHA-256 hash.

`--platform` defaults to Windows on Windows and macOS on macOS; other systems require an explicit selection. Exit codes are `0` for valid/created, `1` for an invalid/unsafe/incompatible package or expected output failure, and `2` for invalid CLI usage or an internal CLI failure.

Use `--json` for stable reports. Validate returns `PluginValidationReportV1` unchanged. Pack success returns `{schemaVersion:1,created:true,output:{path,sha256},validation,warnings?}`; an expected failure returns `{schemaVersion:1,created:false,output:{path},validation?,error:{code,message}}`. Pack error codes are `SOURCE_INVALID`, `PACKAGE_INVALID`, `OUTPUT_INVALID`, `OUTPUT_EXISTS`, and `OUTPUT_WRITE_FAILED`. A `TEMP_CLEANUP_FAILED` warning means the archive was created successfully but its temporary file could not be removed; the exit code remains `0`. Usage/internal errors use `CLI_USAGE`/`CLI_INTERNAL` and exit `2`.

`timer.control` is accepted only for a Windows `submit + window` plugin with a window entry, `ui.window`, `notifications.publish`, and the fixed validated `assets/sounds/timer-alarm.wav` resource.

The package is not yet published to the npm Registry. Registry installation instructions will be added only after publication. These commands support local packaging, validation and installation, without online publishing.


The 0.5.0 Host target accepts both legacy `command` packages and new `commands` arrays (1–16 mainResult commands, including a one-item array). Commands packages require minimumHostVersion >= 0.5.0. The offline multi demo is included in reference-package verification; isolated consumer smoke compares its freshly packed bytes and SHA-256 to the tracked Rust staging fixture. This is local static release verification; actual Host interaction and final independent release review are separate gates.

New Hosts support old packages and validated package rollback. After a normal transaction or required recovery writes internal state schema 2, older schema-1-only Host binaries are not guaranteed to read that data directory. CLI validation does not migrate Host state or promise binary downgrade compatibility. Unified actions/onAction, per-command shortcuts, independent alias collections, multi-command panel/window and M3 remain outside M2-A.

Windows `window.runtimeActions: true` requires legacy `submit + window`, `ui.window`, and `minimumHostVersion >= 0.9.0`. The CLI validates Manifest metadata only; Host readiness verifies `onWindowAction`.

Windows `files.openText` requires Host 0.13.0+, legacy `submit + window`, a window entry and `ui.window`. It is independent of `window.runtimeActions`; validation never opens files or dialogs.


### Signed Mac and shared desktop candidates

To build a Mac-only plugin for the signed host, run `uipilot-plugin pack <source> --output <file.uipilot-plugin> --platform macos --profile macos-signed`. Packing validates both the source snapshot and the generated archive using that profile.

Validate the same archive with `validate <archive> --platform windows --json` and `validate <archive> --platform macos --profile macos-signed --json`. The explicit profile covers dual-platform basic storage Panels, timer Windows, clipboard history Panels with read/copy, legacy routed paste, or combined copy and content-Enter paste (minimum Host 0.22.1) and the installed OCR and translation Panel capability combinations. It checks package resources, manifests and minimum host versions. A signed-profile report includes `target.profile` with the value `macos-signed`. The same profile accepts Mac-only declarations that match these capabilities. Runtime admission requires a verified Mac host, installed grants, and any credentials the service uses. Panel and Window plugins also require their renderer role.

Single-command and named submit MainResult commands can declare `inputCapabilities: ["image.ocr"]` from Host 0.20.0. Image metadata requires no network permission. The host's Baidu OCR service requires separate `credentials.baiduOcr` and `network.https` permissions and the sole hostname `aip.baidubce.com`.

A legacy submit MainResult may call the host's Youdao translation service with `credentials.youdaoTranslation` and `network.https`. Its only destination is `openapi.youdao.com`, and it may also request `clipboard.write`. Use host-owned credentials for this package and omit `network.credentials`, result actions, image inputs, sharing, and presentation roles.

The explicit profile also checks basic submit/live Return (single or named commands), basic Windows with optional notifications, submit-scoped HTTPS/Bearer MainResult, user-invoked result actions (including explicit copy, URL and paste), offline action Panels with optional typed text sharing, action Windows and the file-open Workbench. Clipboard paste actions require submit commands and clipboard.write. These opt-ins apply to the declared surface and current grants.
