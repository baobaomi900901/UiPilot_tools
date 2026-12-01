// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(all(target_os = "macos", feature = "macos-plugin-renderer-acceptance"))]
mod renderer_preflight;

#[cfg(all(target_os = "macos", feature = "macos-plugin-renderer-acceptance"))]
mod renderer_material;

#[cfg(all(target_os = "macos", feature = "macos-plugin-renderer-acceptance"))]
mod renderer_smoke;

fn main() {
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--plugin-local-qa-validate")) {
        let mut args = std::env::args_os().skip(2);
        let Some(path) = args.next().filter(|_| args.next().is_none()) else {
            println!(r#"{{"status":"invalidArguments"}}"#);
            std::process::exit(2);
        };
        #[cfg(feature = "macos-plugin-local-qa")]
        {
            let (status, report) = uipilot_lib::local_qa_validate_archive(std::path::Path::new(&path));
            println!("{report}");
            std::process::exit(status);
        }
        #[cfg(not(feature = "macos-plugin-local-qa"))]
        {
            let _ = path;
            println!(r#"{{"status":"localQaBuildRequired"}}"#);
            std::process::exit(2);
        }
    }
    #[cfg(target_os = "macos")]
    if std::env::args_os().skip(1).any(|arg| arg == "--plugin-local-qa-window-timing") {
        if std::env::args_os().count() != 2 { std::process::exit(2); }
        #[cfg(not(feature="macos-plugin-local-qa"))]
        std::process::exit(2);
        #[cfg(feature="macos-plugin-local-qa")]
        if !uipilot_lib::enable_local_window_timing() { std::process::exit(3); }
    }
    #[cfg(target_os = "macos")]
    if std::env::args_os().skip(1).any(|arg|arg=="--plugin-local-qa-launcher-smoke") {
        if std::env::args_os().count()!=2 {std::process::exit(2);}
        #[cfg(feature="macos-plugin-local-qa")]
        { std::process::exit(uipilot_lib::local_launcher_smoke()); }
        #[cfg(not(feature="macos-plugin-local-qa"))]
        { std::process::exit(2); }
    }
    #[cfg(target_os = "macos")]
    if let Some(mode @ ("--plugin-runtime-local-qa-preflight" | "--plugin-runtime-local-qa-smoke" | "--plugin-runtime-local-qa-renderer-smoke")) = std::env::args().nth(1).as_deref() {
        if std::env::args_os().count() != 2 { std::process::exit(2); }
        #[cfg(feature = "macos-plugin-local-qa")]
        {
            if mode == "--plugin-runtime-local-qa-renderer-smoke" {
                let (code, report) = uipilot_lib::plugin_runtime_local_qa_renderer_smoke();
                println!("{report}");
                std::process::exit(code);
            }
            if mode == "--plugin-runtime-local-qa-smoke" {
                let (code, report) = uipilot_lib::plugin_runtime_local_qa_smoke();
                println!("{report}");
                std::process::exit(code);
            }
            let eligible = uipilot_lib::plugin_runtime_local_qa_preflight();
            println!("{}", if eligible { r#"{"status":"localQaEligible","connectionsCreated":0}"# } else { r#"{"status":"localQaIdentityRejected","connectionsCreated":0}"# });
            std::process::exit(if eligible { 0 } else { 3 });
        }
        #[cfg(not(feature = "macos-plugin-local-qa"))]
        {
            let _ = mode;
            println!(r#"{{"status":"localQaBuildRequired","connectionsCreated":0}}"#);
            std::process::exit(2);
        }
    }
    #[cfg(target_os = "macos")]
    if std::env::args_os().skip(1).any(|a| a == "--plugin-renderer-signed-installed-smoke") {
        let (status, starts, code) = if std::env::args_os().count() != 2 {
            ("invalidArguments", 0, 2)
        } else {
            #[cfg(feature = "macos-plugin-signed-installed-acceptance")]
            { renderer_smoke::installed::probe() }
            #[cfg(not(feature = "macos-plugin-signed-installed-acceptance"))]
            { ("acceptanceBuildRequired", 0, 2) }
        };
        println!(r#"{{"status":"{status}","rendererStarts":{starts}}}"#);
        std::process::exit(code);
    }
    #[cfg(target_os = "macos")]
    if std::env::args_os().skip(1).any(|arg| arg == "--plugin-renderer-signed-smoke" || arg == "--plugin-renderer-signed-media-smoke" || arg == "--plugin-renderer-signed-templates-smoke" || arg == "--plugin-renderer-signed-templates-runtime-smoke") {
        let (status, starts, code) = if std::env::args_os().count() != 2 {
            ("invalidArguments",0,2)
        } else {
            #[cfg(feature = "macos-plugin-renderer-acceptance")]
            { let mode = match std::env::args().nth(1).as_deref() {
                Some("--plugin-renderer-signed-templates-runtime-smoke") => 3,
                Some("--plugin-renderer-signed-templates-smoke") => 2,
                Some("--plugin-renderer-signed-media-smoke") => 1,
                _ => 0,
            };
            renderer_smoke::run(mode) }
            #[cfg(not(feature = "macos-plugin-renderer-acceptance"))]
            { ("acceptanceBuildRequired",0,2) }
        };
        println!(r#"{{"status":"{status}","rendererStarts":{starts}}}"#);
        std::process::exit(code);
    }
    #[cfg(target_os = "macos")]
    if std::env::args_os().skip(1).any(|arg| arg == "--plugin-renderer-preflight") {
        if std::env::args_os().count() != 2 { std::process::exit(2); }
        #[cfg(feature = "macos-plugin-renderer-acceptance")]
        let (status, code) = renderer_preflight::check();
        #[cfg(not(feature = "macos-plugin-renderer-acceptance"))]
        let (status, code) = ("acceptanceBuildRequired", 2);
        println!(r#"{{"status":"{status}","rendererStarts":0}}"#);
        std::process::exit(code);
    }
    #[cfg(target_os = "macos")]
    if std::env::args_os().skip(1).any(|arg| arg == "--plugin-runtime-signed-smoke") {
        if std::env::args_os().count() != 2 { std::process::exit(2); }
        #[cfg(feature = "macos-plugin-runtime-acceptance")]
        {
            let (code, report) = uipilot_lib::plugin_runtime_signed_smoke();
            println!("{report}");
            std::process::exit(code);
        }
        #[cfg(not(feature = "macos-plugin-runtime-acceptance"))]
        {
            println!(r#"{{"status":"acceptanceBuildRequired","connectionsCreated":0}}"#);
            std::process::exit(2);
        }
    }

    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--plugin-runtime-preflight")) {
        if std::env::args_os().count() != 2 { std::process::exit(2); }
        let eligible = uipilot_lib::plugin_runtime_preflight();
        println!("{}", if eligible {
            r#"{"status":"eligibleNotConnected","connectionsCreated":0}"#
        } else {
            r#"{"status":"blockedSigningIdentity","connectionsCreated":0}"#
        });
        std::process::exit(if eligible { 0 } else { 3 });
    }
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--plugin-runtime-acceptance")) {
        if std::env::args_os().count() != 2 { std::process::exit(2); }
        if !cfg!(feature = "macos-plugin-runtime-acceptance")
            || cfg!(all(feature = "macos-plugin-signed-mainresult", not(feature = "macos-plugin-local-qa"))) {
            eprintln!("this build does not accept the interactive runtime acceptance option");
            std::process::exit(2);
        }
        if !uipilot_lib::plugin_runtime_preflight() {
            println!(r#"{{"status":"blockedSigningIdentity","connectionsCreated":0}}"#);
            std::process::exit(3);
        }
    }
    #[cfg(debug_assertions)]
    eprintln!(
        "[UiPilot dev] 主程序进程已启动（PID {}），正在初始化…",
        std::process::id()
    );
    #[cfg(windows)]
    uipilot_lib::prepare_windows_identity();
    uipilot_lib::run();
}
