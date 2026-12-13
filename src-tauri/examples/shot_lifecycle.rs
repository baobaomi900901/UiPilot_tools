//! Run on a Mac with a desktop session. The original crash only occurred in
//! optimized builds. No screen capture permission or clipboard access is needed.
//! cargo run --release --example shot_lifecycle --features macos-screenshot-preview

#[cfg(all(target_os = "macos", feature = "macos-screenshot-preview"))]
#[allow(dead_code)]
#[path = "../src/macos_capture.rs"]
mod capture;

#[cfg(all(target_os = "macos", feature = "macos-screenshot-preview"))]
fn main() {
    use std::{sync::mpsc, thread, time::Duration};
    use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

    let mut context = tauri::test::mock_context::<tauri::Wry, _>(tauri::test::noop_assets());
    context.config_mut().identifier = "com.uipilot.test.overlaylife".into();
    let blank = || WebviewUrl::External("about:blank".parse().unwrap());
    tauri::Builder::default()
        .setup(move |app| {
            // Keep the event loop alive after the last screenshot window closes.
            WebviewWindowBuilder::new(app, "holder", blank())
                .visible(false)
                .build()?;
            let handle = app.handle().clone();
            // A failed worker assertion must fail the process, not leave an
            // invisible app waiting for events forever.
            let hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                hook(info);
                std::process::exit(1);
            }));
            thread::spawn(move || {
                let (tx, rx) = mpsc::channel();
                // A new event loop turn drains AppKit's autorelease pool. Include
                // cancellation during startup as well as single and paired overlays.
                for (round, count) in [1, 2, 2, 1, 2].into_iter().enumerate() {
                    let app = handle.clone();
                    let ack = tx.clone();
                    handle
                        .run_on_main_thread(move || {
                            for n in 0..count {
                                let window = WebviewWindowBuilder::new(
                                    &app,
                                    format!("shot-{round}-{n}"),
                                    blank(),
                                )
                                .decorations(false)
                                .resizable(false)
                                .visible(false)
                                .focused(false)
                                .focusable(true)
                                .always_on_top(true)
                                .shadow(false)
                                .accept_first_mouse(true)
                                .build()
                                .unwrap();
                                let mut display = capture::layout().unwrap().remove(0);
                                display.bounds.width = 140.;
                                display.bounds.height = 90.;
                                display.bounds.y += 88.;
                                display.bounds.x += 120. + n as f64 * 146.;
                                capture::configure_overlay(
                                    &window,
                                    &display,
                                    include_bytes!("../icons/32x32.png"),
                                )
                                .unwrap();
                                window.show().unwrap();
                                if n == count - 1 {
                                    capture::focus_overlay(&window).unwrap();
                                }
                                if round != 2 {
                                    capture::reveal_overlay_page(&window).unwrap();
                                }
                            }
                            ack.send(()).unwrap();
                        })
                        .unwrap();
                    rx.recv_timeout(Duration::from_secs(8)).unwrap();
                    thread::sleep(Duration::from_millis(300));
                    let app = handle.clone();
                    let ack = tx.clone();
                    handle
                        .run_on_main_thread(move || {
                            for n in 0..count {
                                let label = format!("shot-{round}-{n}");
                                app.get_webview_window(&label).unwrap().destroy().unwrap();
                            }
                            ack.send(()).unwrap();
                        })
                        .unwrap();
                    rx.recv_timeout(Duration::from_secs(8)).unwrap();
                    thread::sleep(Duration::from_millis(300));
                    assert_eq!(handle.webview_windows().len(), 1);
                    eprintln!("Overlay cycle {} passed", round + 1);
                }
                handle.exit(0);
            });
            Ok(())
        })
        .run(context)
        .unwrap();
}

#[cfg(not(all(target_os = "macos", feature = "macos-screenshot-preview")))]
fn main() {
    eprintln!("Requires macOS and --features macos-screenshot-preview");
    std::process::exit(2);
}
