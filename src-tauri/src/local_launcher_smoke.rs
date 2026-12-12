//! Fixed, user-invoked local-QA driver. No web command reaches this module.
use crate::public_plugins::management_macos::{ManagementState, SourceKind};
use std::{fs, path::PathBuf, sync::{Arc, Mutex, OnceLock}, time::{Duration, Instant}};
use tauri::{AppHandle, Manager, WebviewWindow};

#[path = "local_history_smoke.rs"]
pub(crate) mod history;

#[path = "local_pomodoro_smoke.rs"]
pub(crate) mod pomodoro;

#[path = "local_provider_smoke.rs"]
pub(crate) mod providers;
#[path = "local_workbench_smoke.rs"]
pub(crate) mod workbench;
#[path = "local_storage_smoke.rs"]
pub(crate) mod storage;
#[path = "local_share_smoke.rs"]
pub(crate) mod share;

static LOCKED_AT_START: OnceLock<bool> = OnceLock::new();
fn session_locked() -> bool {
    use core_foundation::{base::{CFType, TCFType}, boolean::CFBoolean, dictionary::{CFDictionary, CFDictionaryRef}, string::CFString};
    #[link(name="CoreGraphics",kind="framework")]
    unsafe extern "C" { fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef; }
    let raw = unsafe { CGSessionCopyCurrentDictionary() };
    if raw.is_null() { return false; }
    let session = unsafe { CFDictionary::<CFString,CFType>::wrap_under_create_rule(raw) };
    session.find(&CFString::new("CGSSessionScreenIsLocked"))
        .and_then(|value| value.downcast::<CFBoolean>()).is_some_and(bool::from)
}
pub(crate) fn locked_ipc() -> bool {
    active() && LOCKED_AT_START.get() == Some(&true) && session_locked()
}
static OUTCOME:std::sync::atomic::AtomicI32=std::sync::atomic::AtomicI32::new(3);
static ROOT: OnceLock<PathBuf> = OnceLock::new();
static DIRECTORY: Mutex<Option<tempfile::TempDir>> = Mutex::new(None);
pub(crate) fn panel_timing(stage: &'static str) {
    if active() {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let micros = START.get_or_init(std::time::Instant::now).elapsed().as_micros();
        println!("{{\"panelTiming\":\"{stage}\",\"tUs\":{micros}}}");
    }
}
pub(crate) fn active()->bool { ROOT.get().is_some() }
pub(crate) fn identifier()->Option<&'static str> { ROOT.get()?.file_name()?.to_str() }
pub(crate) fn finish()->! {
    cleanup();
    std::process::exit(OUTCOME.load(std::sync::atomic::Ordering::Acquire));
}
pub(crate) fn cleanup() {
    if let Some(dir)=DIRECTORY.lock().unwrap().take() { let _=dir.close(); }
}
pub fn run()->i32 {
    if !crate::plugin_runtime_local_qa_preflight() ||
       !crate::public_plugins::panel_native_macos::cef_launcher::probe() {
        println!("{{\"status\":\"launcherSmokeRejected\",\"stage\":\"preflight\"}}");return 3;
    }
    let Some(home)=std::env::home_dir() else {return 3};
    let Ok(dir)=tempfile::Builder::new().prefix("com.uipilot.launcher.local-qa.smoke-")
        .tempdir_in(home.join("Library/Application Support")) else {return 3};
    if ROOT.set(dir.path().to_owned()).is_err() {return 3;}
    let _ = LOCKED_AT_START.set(session_locked());
    *DIRECTORY.lock().unwrap()=Some(dir);
    crate::macos_host::run();
    cleanup();OUTCOME.load(std::sync::atomic::Ordering::Acquire)
}
const PACKAGES:[(&str,&[u8]);3]=[
 ("com.uipilot.demo-return",include_bytes!("../tests/fixtures/launcher-local-qa/com.uipilot.demo-return-1.0.2-mac-qa.uipilot-plugin")),
 ("com.uipilot.demo-panel",include_bytes!("../tests/fixtures/launcher-local-qa/com.uipilot.demo-panel-1.0.6-mac-qa.uipilot-plugin")),
 ("com.uipilot.demo-win",include_bytes!("../tests/fixtures/launcher-local-qa/com.uipilot.demo-win-1.0.4-mac-qa.uipilot-plugin")),
];
fn install(app:&AppHandle)->Option<()> {
    let root=ROOT.get()?;
    if app.path().app_data_dir().ok()?.canonicalize().ok()?!=root.canonicalize().ok()? {return None;}
    let release_directory = std::env::var_os("UIPILOT_QA_BUSINESS_ARCHIVES").map(PathBuf::from);
    if workbench::selected() {
        install_archive(app, root, workbench::PLUGIN, &workbench::archive()?)?;
        return workbench::grant_file(app, false);
    }
    if storage::selected() {
        let notes = match &release_directory {
            Some(dir) => release_archive(dir, "com.uipilot.notes")?,
            None => storage::notes_archive()?,
        };
        let notes = storage::custom_entry_archive(&notes, "panel")?;
        install_archive(app,root,"com.uipilot.notes",&notes)?;
        let (plugin, archive) = PACKAGES[2];
        return install_archive(app,root,plugin,&storage::custom_entry_archive(archive, "window")?);
    }
    if share::selected() {
        for (plugin, archive) in share::archives()? { install_archive(app, root, plugin, &archive)?; }
        return Some(());
    }
    let fixtures: &[(&str, &[u8])] = if providers::selected() {
        let (plugin, archive) = share::archives()?.into_iter().next()?;
        install_archive(app,root,plugin,&archive)?;
        providers::PACKAGES
    } else if history::selected() {
        &[("com.uipilot.clipboard-history", include_bytes!("../tests/fixtures/launcher-local-qa/com.uipilot.clipboard-history-1.2.1-mac-qa.uipilot-plugin"))]
    } else if pomodoro::selected() {
        &[("com.uipilot.pomodoro", include_bytes!("../tests/fixtures/launcher-local-qa/pomodoro-1.2.0-local-qa.uipilot-plugin"))]
    } else { &PACKAGES };
    for &(plugin, bytes) in fixtures {
        if let Some(directory) = &release_directory {
            install_archive(app, root, plugin, &release_archive(directory, plugin)?)?;
        } else {
            install_archive(app, root, plugin, bytes)?;
        }
    }
    Some(())
}
// Only the explicit local-QA smoke can automatically consent to these release archives.
fn release_archive(directory: &std::path::Path, plugin: &str) -> Option<Vec<u8>> {
    use sha2::{Digest, Sha256};
    use std::{io::Read, os::unix::fs::OpenOptionsExt};
    let prefix = format!("{plugin}-");
    let (digest, filename) = include_str!(concat!(
        "../../docs/releases/desktop-business-", env!("CARGO_PKG_VERSION"), ".SHA256SUMS"
    ))
        .lines().filter_map(|line| line.split_once("  "))
        .find(|(_, name)| name.starts_with(&prefix))?;
    let mut bytes = Vec::new();
    let file = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(directory.join(filename)).ok()?;
    let metadata = file.metadata().ok()?;
    const LIMIT: u64 = 16 * 1024 * 1024;
    if !metadata.is_file() || metadata.len() > LIMIT { return None; }
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    (format!("{:x}", Sha256::digest(&bytes)) == digest).then_some(bytes)
}

fn install_archive(app: &AppHandle, root: &std::path::Path, plugin: &str, bytes: &[u8]) -> Option<()> {
    let host=app.state::<Arc<ManagementState>>();
    let path = root.join(format!("{plugin}.uipilot-plugin"));
    fs::write(&path, bytes).ok()?;
    stage(plugin);
    let preview = host.with(root, |management| {
        let revision = management.list()?.revision;
        let selection = management.reserve(SourceKind::Archive, &revision)?;
        management.selected(selection, Some(&path))
    }).map_err(|e| eprintln!("fixture selection: {e:?}")).ok()??;
    if preview.plugin.plugin_id != plugin { return None; }
    host.commit_install(root, host.epoch().ok()?, &preview.token, &preview.expected_revision, preview.required_permissions)
        .map_err(|e| eprintln!("fixture install: {e:?}")).ok()?;
    use sha2::{Digest, Sha256};
    println!("{}", serde_json::json!({"installedArchive":plugin,"sha256":format!("{:x}", Sha256::digest(bytes))}));
    Some(())
}
fn wait(mut condition:impl FnMut()->bool)->bool {
    let deadline=Instant::now()+Duration::from_secs(15);
    while Instant::now()<deadline {
        if condition() {return true;}
        std::thread::sleep(Duration::from_millis(80));
    }
    false
}
fn evaluate(main:&WebviewWindow, code:&str)->bool {
    let (tx,rx)=std::sync::mpsc::sync_channel(1);
    main.eval_with_callback(format!("(()=>{{{code}}})()"),move |value|{let _=tx.try_send(value=="true");}).is_ok() &&
        rx.recv_timeout(Duration::from_secs(2)).ok()==Some(true)
}
fn input(main:&WebviewWindow,prefix:&str,text:&str)->bool {
    wait(||evaluate(main,&format!("const e=document.querySelector('input[id^={prefix}]');if(!e||e.disabled)return false;e.focus();e.select();let trusted=false;const observe=v=>{{trusted=v.isTrusted&&v instanceof InputEvent}};e.addEventListener('input',observe,{{once:true}});const inserted=document.execCommand('insertText',false,'{text}');e.removeEventListener('input',observe);return inserted&&trusted&&e.value==='{text}'")))
}
fn enter(main:&WebviewWindow,prefix:&str)->bool {
    evaluate(main,&format!("const e=document.querySelector('input[id^={prefix}]');if(!e||e.disabled)return false;e.dispatchEvent(new KeyboardEvent('keydown',{{key:'Enter',code:'Enter',bubbles:true,cancelable:true}}));return true"))
}
fn stage(name:&str) {println!("{{\"launcherSmokeStage\":\"{name}\"}}");}

fn hide_and_observe_reopen(main: &WebviewWindow, old: u64) -> bool {
    evaluate(main, &format!(r"
        document.addEventListener('visibilitychange', function firstVisible() {{
            if (document.hidden) return;
            document.removeEventListener('visibilitychange', firstVisible);
            document.body.dataset.reopenedView = document.querySelector('.settings-view') ? 'settings'
                : document.querySelector('input[id^=launcher-query-]:enabled') ? 'launcher' : 'empty';
        }});
        window.__TAURI_INTERNALS__.invoke('hide_launcher', {{invocationId: '{old}'}});
        return true;
    ")) && wait(|| !main.is_visible().unwrap_or(true) && evaluate(main, "return document.hidden"))
}

fn launcher_reveal_drive(app: &AppHandle, main: &WebviewWindow, show: impl Fn() -> bool) -> Result<(), &'static str> {
    if !show() || !evaluate(main, r#"
        const settings = document.querySelector('button[aria-label="打开设置"]');
        if (!settings) return false;
        settings.click();
        return true;
    "#) || !wait(|| evaluate(main, "return !!document.querySelector('.settings-view')")) {
        return Err("revealOpenSettings");
    }
    let old = crate::macos_host::visible_invocation(app).ok_or("revealSettingsOwner")?;
    if !hide_and_observe_reopen(main, old) { return Err("revealHideSettings"); }
    let handle = app.clone();
    app.run_on_main_thread(move || {
        crate::macos_host::show(&handle);
        crate::macos_host::show(&handle);
    }).map_err(|_| "revealQueue")?;
    if !wait(|| crate::macos_host::visible_invocation(app) == Some(old + 2)
        && main.is_visible().unwrap_or(false) && main.is_focused().unwrap_or(false)
        && evaluate(main, r"
            return document.body.dataset.reopenedView === 'launcher'
                && document.activeElement?.matches('input[id^=launcher-query-]:enabled');
        ")) {
        return Err("revealFirstVisibleView");
    }
    stage("reopenedFromSettingsWithLatestLauncherFocused");

    let menu = crate::macos_host::tray_menu(app).map_err(|_| "trayMenu")?;
    let items = menu.items().map_err(|_| "trayItems")?;
    let expected = [("show", "打开主界面"), ("settings", "打开设置"), ("quit", "退出")];
    if items.len() != expected.len() || !items.iter().zip(expected).all(|(item, (id, title))| {
        item.id().as_ref() == id && item.as_menuitem().and_then(|entry| entry.text().ok()).as_deref() == Some(title)
    }) { return Err("trayMenuOrder"); }
    let owner = crate::macos_host::visible_invocation(app).ok_or("trayLauncherOwner")?;
    if !hide_and_observe_reopen(main, owner) { return Err("trayHideLauncher"); }
    crate::macos_host::tray_menu_action(app, items[1].id().as_ref());
    if !wait(|| main.is_visible().unwrap_or(false) && main.is_focused().unwrap_or(false) && evaluate(main, r#"
        return document.body.dataset.reopenedView === 'settings'
            && !!document.querySelector('[role="tab"][aria-selected="true"][aria-controls$="-panel-general"]')
            && !!document.querySelector('button[aria-label="置顶设置窗口"]:not(:disabled)');
    "#)) {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let _ = main.eval_with_callback(r#"JSON.stringify({
          first: document.body.dataset.reopenedView, hidden: document.hidden,
          settings: !!document.querySelector('.settings-view'), tab: document.querySelector('[role=tab][aria-selected=true]')?.textContent,
          pin: document.querySelector('.settings-header button[aria-pressed]')?.getAttribute('aria-label')
        })"#, move |v| { let _ = tx.try_send(v); });
        println!("tray settings verification: visible={:?} focused={:?} owner={:?} page={:?}",
            main.is_visible(), main.is_focused(), crate::macos_host::visible_invocation(app), rx.recv_timeout(Duration::from_secs(2)));
        return Err("trayGeneralSettings");
    }
    crate::macos_host::tray_menu_action(app, items[0].id().as_ref());
    if !wait(|| evaluate(main, "return document.activeElement?.matches('input[id^=launcher-query-]:enabled')")) {
        return Err("trayLauncherFocus");
    }
    stage("traySettingsFirstVisibleAndLauncherFocused");
    Ok(())
}

#[cfg(all(feature = "macos-find-preview", not(feature = "macos-find-system-qa")))]
fn find_home_drive(app: &AppHandle, main: &WebviewWindow, show: impl Fn() -> bool) -> Result<(), &'static str> {
    let home = PathBuf::from(objc2::rc::autoreleasepool(|_| objc2_foundation::NSHomeDirectory().to_string()));
    let fixture = tempfile::Builder::new().prefix("uipilot-find-home-").tempdir_in(&home)
        .map_err(|_| "findHomeFixture")?;
    let name = format!("UiPilotFindHomeScope{}.txt", std::process::id());
    let path = fixture.path().join(&name);
    fs::write(&path, "UiPilot Spotlight fixture").map_err(|_| "findHomeFixture")?;
    let query = format!(r#"kMDItemFSName == "{name}""#);
    if !wait(|| std::process::Command::new("/usr/bin/mdfind")
        .arg("-onlyin").arg(fixture.path()).arg(&query).output().ok()
        .is_some_and(|output| output.status.success() && String::from_utf8_lossy(&output.stdout).lines()
            .any(|line| line == path.to_string_lossy()))) {
        return Err("findHomeSpotlightIndex");
    }
    if !show() || !input(main, "launcher-query-", &format!("/find {name}")) {
        return Err("findHomeEntry");
    }
    // The explicit /find query submits directly, without a launcher result row.
    if !enter(main, "launcher-query-") { return Err("findHomeSubmit"); }
    if !wait(|| app.get_webview_window("find").is_some_and(|find| find.is_visible().unwrap_or(false) &&
        evaluate(&find, &format!(r"
            const result=[...document.querySelectorAll('#find-results .result-title')].some(item=>item.textContent==='{name}');
            const scope=document.querySelector('.find-footer')?.textContent.includes('当前用户主目录');
            const header=document.querySelector('.find-header');
            const field=header?.querySelector('input');
            return result && scope && header.querySelectorAll('button').length===2 &&
                field.getBoundingClientRect().width>=header.getBoundingClientRect().width-90;
        ")))) {
        return Err("findHomeResult");
    }
    stage("findHomeIndexedFileWithoutGrant");
    let find = app.get_webview_window("find").ok_or("findHomeWindow")?;
    if !evaluate(&find, r"
        const input=document.querySelector('.find-header input');
        input.focus();
        return !input.dispatchEvent(new KeyboardEvent('keydown',{key:'k',metaKey:true,bubbles:true,cancelable:true}));
    ") || !wait(|| evaluate(&find, r"
        const actions=[...document.querySelectorAll('.uipilot-context-action-label')].map(el=>el.textContent);
        return actions.includes('固定窗口') && !actions.includes('添加搜索文件夹') && !actions.includes('仅本次搜索文件夹');
    ")) {
        return Err("findHomeActionsMenu");
    }
    stage("findHomeActionsWithoutNewFolder");
    Ok(())
}

fn home_browser_drive(main: &WebviewWindow, show: impl Fn() -> bool) -> Result<(), &'static str> {
    let (_, home) = crate::macos_find_results::account_home().map_err(|_| "homeBrowserAccount")?;
    let fixture = tempfile::Builder::new().prefix(".uipilot-browser-qa-")
        .tempdir_in(&home).map_err(|_| "homeBrowserFixture")?;
    let fixture_path = fixture.path().to_str().ok_or("homeBrowserFixture")?;
    let fixture_js = serde_json::to_string(fixture_path).map_err(|_| "homeBrowserFixture")?;
    for index in 0..120 {
        fs::write(fixture.path().join(format!("item-{index:03}.txt")), b"UiPilot")
            .map_err(|_| "homeBrowserFixture")?;
    }
    for directory in ["Desktop", "Documents", "dotnet", "Downloads"] {
        fs::create_dir(fixture.path().join(directory)).map_err(|_| "homeBrowserFixture")?;
    }
    let child = fixture.path().join("Desktop/Child");
    fs::create_dir(&child).map_err(|_| "homeBrowserFixture")?;
    fs::write(child.join("entry.txt"), b"UiPilot").map_err(|_| "homeBrowserFixture")?;
    fs::write(fixture.path().join("样本.png"), include_bytes!("../icons/32x32.png"))
        .map_err(|_| "homeBrowserFixture")?;
    if !show() { return Err("homeBrowserLauncherVisible"); }
    if !evaluate(main, "
        const field = document.querySelector('input[id^=launcher-query-]');
        field.focus();field.select();
        let trusted = false;
        field.addEventListener('input', event => { trusted = event.isTrusted; }, {once:true});
        return document.execCommand('insertText', false, '~') && trusted;
    ") {
        return Err("homeBrowserTrustedInput");
    }
    if !wait(|| evaluate(main, "
        const field = document.querySelector('#mac-home-query');
        const tag = document.querySelector('.mac-home-browser .panel-command-tag > span');
        return field?.value?.startsWith('/') && field?.value?.endsWith('/') &&
            tag?.textContent === 'open' && !document.querySelector('.launcher-view');
    ")) {
        return Err("homeBrowserOpenTagAndEditablePath");
    }
    if !evaluate(main, "return document.activeElement?.id === 'mac-home-query';") {
        return Err("homeBrowserInputFocus");
    }
    stage("homeBrowserImmediateEntry");

    if !input(main, "mac-home-query", fixture_path) || !enter(main, "mac-home-query") ||
        !wait(|| evaluate(main, &format!("
            return document.querySelector('#mac-home-query')?.value === {fixture_js} + '/' &&
                document.querySelectorAll('#mac-home-list [role=option]').length === 125;
        "))) {
        return Err("homeBrowserAbsoluteDirectory");
    }
    if !wait(|| evaluate(main, "
        const scroll = document.querySelector('.mac-home-scroll');
        const viewport = scroll?.querySelector('[data-overlayscrollbars-viewport]');
        if (!viewport || viewport.scrollHeight <= viewport.clientHeight ||
            !scroll.querySelector('.os-scrollbar-vertical .os-scrollbar-handle')) return false;
        viewport.scrollTop = viewport.scrollHeight;
        return viewport.scrollTop > 0;
    ")) {
        return Err("homeBrowserScrollbar");
    }
    stage("homeBrowserLongListScrollable");

    if !input(main, "mac-home-query", &format!("{fixture_path}/d")) || !wait(|| evaluate(main, "
        return document.querySelectorAll('#mac-home-list [role=option]').length === 4;
    ")) {
        return Err("homeBrowserCompletionCandidates");
    }
    for name in ["Desktop", "Documents", "dotnet", "Downloads", "Desktop"] {
        if !evaluate(main, "
            const field = document.getElementById('mac-home-query');
            return !field.dispatchEvent(new KeyboardEvent('keydown',{key:'Tab',bubbles:true,cancelable:true}));
        ") || !wait(|| evaluate(main, &format!("
            const field = document.getElementById('mac-home-query');
            const row = document.querySelector('#mac-home-list [aria-selected=true]');
            return field.value === {fixture_js} + '/{name}' && row?.textContent === '{name}';
        "))) {
            return Err("homeBrowserTabCycle");
        }
    }
    if !enter(main, "mac-home-query") || !wait(|| evaluate(main, &format!("
        return document.querySelector('#mac-home-query')?.value === {fixture_js} + '/Desktop/';
    "))) {
        return Err("homeBrowserCompletedDirectoryEnter");
    }
    stage("homeBrowserTabCycleAndEnter");
    if !enter(main, "mac-home-query") || !wait(|| evaluate(main, &format!("
        const input = document.querySelector('#mac-home-query');
        return input.value === {fixture_js} + '/Desktop/Child/' && document.activeElement === input;
    "))) {
        return Err("homeBrowserRepeatedInputEnter");
    }
    stage("homeBrowserRepeatedInputEnter");

    if !input(main, "mac-home-query", &format!("{fixture_path}/")) || !wait(|| evaluate(main, "
        const row = [...document.querySelectorAll('#mac-home-list [role=option]')]
            .find(row => row.textContent === 'Desktop');
        if (!row) return false;
        row.focus();
        row.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true,cancelable:true}));
        return true;
    ")) || !wait(|| evaluate(main, &format!("
        return document.querySelector('#mac-home-query').value === {fixture_js} + '/Desktop/' &&
            document.activeElement?.matches('#mac-home-list [role=option]') &&
            document.activeElement?.textContent === 'Child';
    "))) {
        return Err("homeBrowserRetainsResultFocus");
    }
    if !evaluate(main, "
        document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true,cancelable:true}));
        return true;
    ") || !wait(|| evaluate(main, &format!("
        return document.querySelector('#mac-home-query').value === {fixture_js} + '/Desktop/Child/' &&
            document.activeElement?.matches('#mac-home-list [role=option]') &&
            document.activeElement?.textContent === 'entry.txt';
    "))) {
        return Err("homeBrowserRepeatedResultEnter");
    }
    stage("homeBrowserRepeatedResultEnter");

    if !input(main, "mac-home-query", &format!("{fixture_path}/样")) || !wait(|| evaluate(main, "
        const selected = document.querySelector('#mac-home-list [aria-selected=true]');
        return selected?.textContent === '样本.png' && !!selected.querySelector('img') &&
            !!document.querySelector('.mac-home-detail .find-preview-thumbnail');
    ")) {
        return Err("homeBrowserPreview");
    }
    stage("homeBrowserFilteredNativePreview");

    if !evaluate(main, "
        const field = document.getElementById('mac-home-query');
        field.setSelectionRange(1, field.value.length);
        return document.execCommand('delete', false) && field.value === '/';
    ") || !wait(|| evaluate(main, "
        const field = document.querySelector('#mac-home-query');
        const rows = [...document.querySelectorAll('#mac-home-list [role=option]')];
        return field?.value === '/' && rows.some(row => row.textContent === 'Users');
    ")) {
        return Err("homeBrowserRootDirectory");
    }
    stage("homeBrowserRootDirectory");
    let parent = home.parent().and_then(|path| path.to_str()).ok_or("homeBrowserAccount")?;
    let parent = format!("{}/", parent.trim_end_matches('/'));
    let account = home.file_name().and_then(|name| name.to_str()).ok_or("homeBrowserAccount")?;
    let expected_path = serde_json::to_string(&parent).map_err(|_| "homeBrowserAccount")?;
    let expected_account = serde_json::to_string(account).map_err(|_| "homeBrowserAccount")?;
    if !input(main, "mac-home-query", &parent) || !wait(|| evaluate(main, &format!("
        const field = document.querySelector('#mac-home-query');
        const rows = [...document.querySelectorAll('#mac-home-list [role=option]')];
        return field?.value === {expected_path} && document.activeElement === field &&
            rows.some(row => row.textContent === {expected_account});
    "))) {
        return Err("homeBrowserTrailingSlash");
    }
    stage("homeBrowserTrailingSlash");
    if !evaluate(main, "
        const field = document.getElementById('mac-home-query');
        field.select();
        return document.execCommand('delete', false) && field.value === '' && document.activeElement === field;
    ") || !evaluate(main, "
        const field = document.getElementById('mac-home-query');
        return field.value === '' && !field.dispatchEvent(new KeyboardEvent('keydown',{
            key:'Backspace',bubbles:true,cancelable:true
        }));
    ") || !wait(|| evaluate(main, "
        return document.activeElement?.matches('input[id^=launcher-query-]') &&
            document.activeElement.value === '' &&
            !document.querySelector('.mac-home-browser');
    ")) {
        return Err("homeBrowserEmptyBackspace");
    }
    stage("homeBrowserEmptyBackspaceReturnedToLauncher");
    Ok(())
}

// Uses the temporary QA profile without provider credentials or official language plugins.
fn language_drive(app: &AppHandle, main: &WebviewWindow, show: impl Fn() -> bool) -> Result<(), &'static str> {
    if !show() || !wait(|| evaluate(main, "return !!document.querySelector('#launcher-results [data-result-icon-kind=ocr]') && !!document.querySelector('#launcher-results [data-result-icon-kind=translate]')")) {
        return Err("languageLauncherEntries");
    }
    let paste_image = |width: u32| evaluate(main, &format!(r#"
        const input = document.querySelector('input[aria-label=待识别图片]') ?? document.querySelector('input[role=combobox]');
        const canvas = document.createElement('canvas');
        canvas.width = {width};
        canvas.height = 48;
        canvas.getContext('2d').fillRect(0, 0, canvas.width, canvas.height);
        const bytes = Uint8Array.from(atob(canvas.toDataURL().split(',')[1]), ch => ch.charCodeAt(0));
        const data = new DataTransfer();
        data.items.add(new File([bytes], 'fixture.png', {{type:'image/png'}}));
        const event = new Event('paste', {{bubbles:true, cancelable:true}});
        Object.defineProperty(event, 'clipboardData', {{value:data}});
        input.dispatchEvent(event); return event.defaultPrevented;
    "#));
    let previews_ready = |width: u32| wait(|| evaluate(main, &format!(r#"
        const thumb = document.querySelector('.panel-input-row img');
        const preview = document.querySelector('.mac-language-preview img');
        const header = document.querySelector('input[aria-label=待识别图片]');
        return header?.value === '' && header === document.activeElement
            && thumb?.naturalWidth === {width} && preview?.naturalWidth === {width} && thumb.src === preview.src
            && document.querySelector('textarea[aria-label=编辑识别结果]')?.readOnly === false;
    "#)));
    if !paste_image(64) || !wait(|| evaluate(main, "return [...document.querySelectorAll('.launcher-image-command .result-title')].some(row=>row.textContent==='/ocr')")) {
        return Err("languagePasteEntry");
    }
    if !enter(main, "launcher-query-") || !previews_ready(64) {
        return Err("languageOcrImage");
    }
    if !evaluate(main, "document.execCommand('insertText',false,'ignored'); return document.activeElement.value === ''")
        || !paste_image(96) || !previews_ready(96) {
        return Err("languageOcrReplace");
    }
    if !evaluate(main, r#"
        return !document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Backspace',bubbles:true,cancelable:true}));
    "#) || !wait(|| evaluate(main, "return !!document.querySelector('.mac-language-choose') && !document.querySelector('.panel-input-row img, .mac-language-preview img')"))
        || !paste_image(64) || !previews_ready(64) {
        return Err("languageOcrClear");
    }
    stage("builtinLanguageOcrPreviewReplaceClear");
    let chooser = || evaluate(main, r#"
        const picker = document.querySelector('.plugin-share-surface');
        const search = picker?.querySelector('input');
        return !!search && search === document.activeElement && !!picker.querySelector('[role=option]')
            && !picker.textContent.includes('QaShareEdited');
    "#);
    if !evaluate(main, r#"
        const result = document.querySelector('textarea[aria-label=编辑识别结果]');
        result.focus(); return document.execCommand('insertText',false,'QaShareEdited');
    "#) || !wait(|| evaluate(main, r#"
        const button = document.querySelector('button[aria-label=分享识别结果]');
        if (!button || button.disabled) return false;
        const field = document.querySelector('textarea[aria-label=编辑识别结果]');
        field.focus(); field.setSelectionRange(1,3);
        field.dispatchEvent(new KeyboardEvent('keydown',{key:'k',metaKey:true,bubbles:true,cancelable:true}));
        const share = [...document.querySelectorAll('.uipilot-context-action')].find(b=>b.textContent==='分享');
        if (!share) return false;
        share.click(); return true;
    "#)) || !wait(chooser) {
        return Err("languageShareMenu");
    }
    if !evaluate(main, r#"
        document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}));
        return true;
    "#) || !wait(|| evaluate(main, r#"
        const field = document.querySelector('textarea[aria-label=编辑识别结果]');
        return !document.querySelector('.plugin-share-surface') && field===document.activeElement
            && field.value==='QaShareEdited' && field.selectionStart===1 && field.selectionEnd===3;
    "#)) {
        return Err("languageShareRestore");
    }
    stage("builtinLanguageShareCancelAndRestore");
    if !evaluate(main, "document.querySelector('button[aria-label=分享识别结果]').click();return true")
        || !wait(chooser) {
        return Err("languageShareRetry");
    }
    if share::selected() {
        return share::select_plugin_receiver(app, main);
    }
    if !evaluate(main, r#"
        const search = document.activeElement;
        return document.execCommand('insertText',false,'翻译') && search.value === '翻译';
    "#) || !wait(|| evaluate(main, r#"
        const row = document.querySelector('.plugin-share-receivers [role=option]');
        if (!row?.querySelector('[data-result-icon-kind=translate]') ||
            row.querySelector('.result-title')?.textContent!=='/translate' ||
            row.querySelector('.result-subtitle')?.textContent!=='翻译文字' ||
            row.textContent.includes('字节')) return false;
        document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true,cancelable:true}));
        return true;
    "#)) || !wait(|| evaluate(main, r#"
        const item = document.activeElement;
        if (!item.matches('[role=option][aria-selected=true]')) return false;
        item.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true,cancelable:true}));
        return true;
    "#)) || !share::translation_open(main) {
        return Err("languageEditedOcrToTranslation");
    }
    stage("builtinLanguagePasteAndEditedTranslation");
    Ok(())
}

fn builtin_inventory_drive(main: &WebviewWindow, show: impl Fn() -> bool) -> Result<(), &'static str> {
    use crate::settings::{BuiltinFeature, SettingsStore};
    let features = [
        (BuiltinFeature::WebSearch, "webSearch", "/web-search", "网页搜索"),
        (BuiltinFeature::Quicklinks, "quicklinks", "/quicklinks", "快速链接"),
        (BuiltinFeature::Screenshot, "screenshot", "/screenshot", "区域截图"),
        (BuiltinFeature::Kill, "kill", "/kill", "终止进程"),
        (BuiltinFeature::Ocr, "ocr", "/ocr", "文字识别"),
        (BuiltinFeature::Translate, "translate", "/translate", "翻译"),
    ];
    let launcher_shows = |kind: &str, visible: bool| evaluate(main, &format!(r"
        return Boolean(document.querySelector('#launcher-results [data-result-icon-kind={kind}]'))==={visible};
    "));
    let ready = || evaluate(main, r"
        return Boolean(document.querySelector('#launcher-results [data-result-icon-kind=find]')) &&
            !document.querySelector('.launcher-view .ant-spin-spinning');
    ");
    let click = |selector: &str| evaluate(main, &format!(r"
        const button=document.querySelector('{selector}');
        if(!button || button.disabled || button.getAttribute('aria-disabled')==='true')return false;
        button.click();return true;
    "));
    let open_inventory = || {
        click("button[aria-label=\"打开设置\"]") && wait(|| evaluate(main, r"
            const tab=[...document.querySelectorAll('[role=tab]')].find(el=>el.textContent.trim()==='插件');
            if(!tab)return false;
            tab.click();return true;
        "))
    };
    if !show() || !wait(|| ready() && features.iter().all(|(_, kind, _, _)| launcher_shows(kind, true))) {
        return Err("builtinInventoryInitialLauncher");
    }
    if !open_inventory() {
        return Err("builtinInventorySettings");
    }
    for (_, kind, command, name) in features {
        if !wait(|| evaluate(main, &format!(r"
            const row=document.querySelector('[data-builtin-feature={kind}]');
            return row?.querySelector('h3')?.textContent==='{command}' &&
                row.querySelector('.public-plugin-builtin-description')?.textContent==='{name}' &&
                Boolean(row.querySelector('[data-result-icon-kind={kind}] svg'));
        "))) {
            return Err("builtinInventoryRow");
        }
    }
    stage("builtinInventorySixRows");
    let change_switches = |enabled| {
        features.iter().all(|(_, kind, _, _)| {
            let selector = format!("[data-builtin-feature={kind}] [role=\"switch\"]");
            wait(|| click(&selector)) && wait(|| evaluate(main, &format!(r"
                const toggle=document.querySelector('{selector}');
                return toggle?.getAttribute('aria-checked')==='{enabled}' && toggle.getAttribute('aria-disabled')!=='true';
            ")))
        })
    };
    if !change_switches(false) {
        return Err("builtinInventoryDisable");
    }
    let saved = SettingsStore::load(ROOT.get().ok_or("builtinInventorySettingsRoot")?)
        .map_err(|_| "builtinInventorySettingsReload")?.snapshot();
    if features.iter().any(|(feature, _, _, _)| saved.builtin_feature_enabled(*feature)) {
        return Err("builtinInventoryPersistence");
    }
    stage("builtinInventoryDisabledStateReloaded");
    if !click("button[aria-label=\"返回主界面\"]") ||
        !wait(|| ready() && features.iter().all(|(_, kind, _, _)| launcher_shows(kind, false))) {
        return Err("builtinInventoryHiddenFromLauncher");
    }
    stage("builtinInventoryHiddenFromLauncher");
    if !open_inventory() || !change_switches(true) ||
        !click("button[aria-label=\"返回主界面\"]") ||
        !wait(|| ready() && features.iter().all(|(_, kind, _, _)| launcher_shows(kind, true))) {
        return Err("builtinInventoryRestoredLauncher");
    }
    stage("builtinInventoryRestoredLauncher");
    Ok(())
}

fn process_control_drive(main: &WebviewWindow, show: impl Fn() -> bool) -> Result<(), &'static str> {
    use std::os::unix::process::ExitStatusExt;
    struct Fixture(std::process::Child);
    impl Drop for Fixture {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }
    let make_fixture = || -> Option<PathBuf> {
        let owner = ROOT.get()?.join("ProcessOwner.app/Contents");
        let contents = owner.join("Helpers/ProcessFixture.app/Contents");
        let executable = contents.join("MacOS/fixture-sleep");
        let resources = contents.join("Resources/English.lproj");
        fs::create_dir_all(executable.parent()?).ok()?;
        fs::create_dir_all(&resources).ok()?;
        fs::copy("/bin/sleep", &executable).ok()?;
        let info = [
            ("CFBundleIdentifier", "com.uipilot.smoke.process-fixture"),
            ("CFBundleExecutable", "fixture-sleep"),
            ("CFBundlePackageType", "APPL"),
            ("CFBundleDisplayName", "Process Fixture"),
        ].into_iter().map(|(key, value)| (key.to_owned(), plist::Value::from(value))).collect();
        plist::Value::Dictionary(info).to_file_xml(contents.join("Info.plist")).ok()?;
        fs::create_dir_all(owner.join("MacOS")).ok()?;
        fs::create_dir_all(owner.join("Resources")).ok()?;
        fs::copy("/bin/sleep", owner.join("MacOS/fixture-owner")).ok()?;
        fs::write(owner.join("Resources/fixture.png"), include_bytes!("../icons/32x32.png")).ok()?;
        let owner_info = [
            ("CFBundleIdentifier", "com.uipilot.smoke.process-owner"),
            ("CFBundleExecutable", "fixture-owner"),
            ("CFBundlePackageType", "APPL"),
            ("CFBundleIconFile", "fixture.png"),
        ].into_iter().map(|(key, value)| (key.to_owned(), plist::Value::from(value))).collect();
        plist::Value::Dictionary(owner_info).to_file_xml(owner.join("Info.plist")).ok()?;
        let localized: Vec<u8> = std::iter::once(0xfeffu16)
            .chain(r#""CFBundleDisplayName" = "测试进程";"#.encode_utf16())
            .flat_map(u16::to_le_bytes).collect();
        fs::write(resources.join("InfoPlist.strings"), localized).ok()?;
        executable.canonicalize().ok()
    };
    let executable = make_fixture().ok_or("processControlFixture")?;
    let mut child = Fixture(std::process::Command::new(executable).arg("60")
        .spawn().map_err(|_| "processControlFixture")?);
    let pid = child.0.id();
    if !show() || !wait(|| evaluate(main, r"
        const query=document.querySelector('input[id^=launcher-query-]');
        const catalog=document.getElementById('launcher-all-title')?.parentElement;
        return query?.value==='' && Boolean(catalog?.querySelector('[data-result-icon-kind=kill]'));
    ")) {
        return Err("processControlEmptyCatalog");
    }
    stage("processControlInEmptyCatalog");
    if !input(main, "launcher-query-", &format!("/kill {pid}"))
        || !wait(|| evaluate(main, "return document.querySelector('[role=option][aria-selected=true]')?.textContent.includes('/kill')===true"))
        || !enter(main, "launcher-query-") {
        return Err("processControlEntry");
    }
    if !wait(|| evaluate(main, &format!(r"
        const page=document.querySelector('.process-control-page');
        const row=page?.querySelector('[role=option][aria-selected=true]');
        return !document.querySelector('.launcher-view') && row?.children[1]?.textContent==='{pid}' &&
            row.children[0].textContent==='测试进程' && row.children[2].textContent.endsWith('/ProcessFixture.app/Contents/MacOS/fixture-sleep');" ))) {
        return Err("processControlSnapshot");
    }
    if !wait(|| evaluate(main, r"
        const image=document.querySelector('.process-control-list [aria-selected=true] .process-control-icon img');
        return Boolean(image?.complete && image.naturalWidth>0 && !image.hidden);
    ")) {
        return Err("processControlOwnerIcon");
    }
    stage("processControlOwnerIcon");
    if !evaluate(main, r"
        const input=document.getElementById('kill-filter');
        if (!input) return false;
        input.focus();
        input.select();
        return document.execCommand('delete');
    ") || !wait(|| evaluate(main, r"
        const scroll=document.querySelector('.process-control-scroll');
        const viewport=scroll?.querySelector('[data-overlayscrollbars-viewport]');
        return Boolean(scroll?.querySelector('.os-scrollbar-vertical.os-scrollbar-visible.os-theme-uipilot')) &&
            viewport.scrollHeight > viewport.clientHeight;
    ")) {
        return Err("processControlScrollbar");
    }
    stage("processControlScrollbarVisible");
    let click = |text| evaluate(main, &format!(
        r"const b=[...document.querySelectorAll('.process-control-dialog button')].find(e=>e.textContent.replace(/\s/g,'')==='{text}');if(!b||b.disabled)return false;b.click();return true"
    ));
    if !input(main, "kill-filter", "测试进程") || !wait(|| evaluate(main, &format!(
        "return document.querySelector('.process-control-page [aria-selected=true]')?.children[1]?.textContent==='{pid}'"
    ))) || !enter(main, "kill-filter") || !wait(|| evaluate(main, &format!(r"
        return document.activeElement?.id==='kill-filter' && !document.querySelector('.process-control-dialog[open]') &&
            document.querySelector('.process-control-page [aria-selected=true]')?.children[1]?.textContent==='{pid}' &&
            document.querySelector('.process-control-list')?.getAttribute('aria-busy')==='false';
    "))) {
        return Err("processControlSearchEnter");
    }
    stage("processControlSearchEnteredWithoutConfirmation");
    if !evaluate(main, r"
        const field=document.getElementById('kill-filter');
        const value=field.value;
        field.setSelectionRange(value.length,value.length);
        const arrow=(key,code)=>!field.dispatchEvent(new KeyboardEvent('keydown',{key,code,bubbles:true,cancelable:true}));
        const fallback=(data)=>!field.dispatchEvent(new InputEvent('beforeinput',{data,inputType:'insertText',bubbles:true,cancelable:true}));
        return arrow('\uf702','ArrowLeft') && field.selectionStart===value.length-1 && fallback('\uf702') &&
            arrow('\uf703','ArrowRight') && field.selectionStart===value.length && fallback('\uf703') &&
            field.value===value;
    ") {
        return Err("processControlSearchNavigation");
    }
    stage("processControlSearchNavigationKeptText");
    let operations = || evaluate(main, r"
        return !document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'k',code:'KeyK',metaKey:true,bubbles:true,cancelable:true}));
    ");
    let menu_has = |title: &str, absent: &str| evaluate(main, &format!(r"
        const actions=[...document.querySelectorAll('.uipilot-context-action-label')].map(el=>el.textContent);
        return actions.includes('{title}') && !actions.includes('{absent}');
    "));
    if !operations() || !wait(|| menu_has("搜索进程", "终止进程")) || !operations() || !evaluate(main, &format!(r"
        const field=document.getElementById('kill-filter');
        if(document.activeElement!==field) return false;
        const down=new KeyboardEvent('keydown',{{key:'\uf701',code:'ArrowDown',bubbles:true,cancelable:true}});
        const fallback=new InputEvent('beforeinput',{{data:'\uf701',inputType:'insertText',bubbles:true,cancelable:true}});
        return !field.dispatchEvent(down) && !field.dispatchEvent(fallback) && field.value==='测试进程' &&
            document.activeElement?.matches('.process-control-list [role=option]') &&
            document.activeElement.children[1].textContent==='{pid}';
    ")) || !operations() || !wait(|| menu_has("终止进程", "搜索进程")) || !operations() {
        return Err("processControlFocusedActions");
    }
    stage("processControlFocusedActions");
    if !evaluate(main, r"
        const row=document.activeElement;
        if(!row?.matches('.process-control-list [role=option]'))return false;
        return !row.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',code:'Enter',bubbles:true,cancelable:true}));
    ") || !wait(|| evaluate(main, &format!(
        "return document.querySelector('.process-control-dialog')?.textContent.includes('测试进程（PID {pid}）')===true"
    ))) || child.0.try_wait().ok().flatten().is_some() || !click("确认终止") {
        return Err("processControlConfirmation");
    }
    if !wait(|| child.0.try_wait().ok().flatten().is_some_and(|status| status.signal() == Some(libc::SIGTERM))) {
        return Err("processControlExit");
    }
    stage("processControlStoppedOwnFixture");
    if !wait(|| evaluate(main, r"
        const input=document.activeElement;
        return input?.id==='kill-filter' && !document.querySelector('.process-control-dialog[open]');
    ")) || !evaluate(main, r"
        const input=document.activeElement;
        input.setSelectionRange(0,0);
        return !input.dispatchEvent(new KeyboardEvent('keydown',{key:'Backspace',code:'Backspace',bubbles:true,cancelable:true}));
    ") || !wait(|| evaluate(main, r"
        return document.activeElement?.matches('input[id^=launcher-query-]') && !document.querySelector('.process-control-page');
    ")) {
        return Err("processControlBackspace");
    }
    stage("processControlBackspaceReturnedToLauncher");
    Ok(())
}

#[cfg(feature = "macos-screenshot-elements")]
fn screenshot_selected() -> bool {
    std::env::var("UIPILOT_SCREENSHOT_SMOKE").as_deref() == Ok("1")
}
#[cfg(feature = "macos-screenshot-elements")]
pub(crate) fn screenshot_tracing() -> bool {
    active() && screenshot_selected()
}
#[cfg(feature = "macos-screenshot-elements")]
pub(crate) fn screenshot_trace(reason: &str) {
    if screenshot_tracing() {
        static SEEN: OnceLock<Mutex<std::collections::BTreeSet<String>>> = OnceLock::new();
        if SEEN.get_or_init(Default::default).lock().unwrap().insert(reason.to_owned()) {
            println!("{}", serde_json::json!({"screenshotSmokeStage": reason}));
        }
    }
}
#[cfg(feature = "macos-screenshot-elements")]
fn screenshot_drive(app: &AppHandle, main: &WebviewWindow, show: impl Fn() -> bool) -> Result<(), &'static str> {
    if !show() || !input(main, "launcher-query-", "/screenshot") {
        return Err("screenshotQuery");
    }
    if !wait(|| evaluate(main, "const e=document.querySelector('[role=option][aria-selected=true]');return !!e&&e.textContent.includes('截图')"))
        || !enter(main, "launcher-query-")
    {
        return Err("screenshotDispatch");
    }
    stage("screenshotDispatched");
    let visible = || app.webview_windows().into_iter()
        .find(|(label, window)| label.starts_with("mac-shot-") && window.is_visible().unwrap_or(false))
        .map(|(_, window)| window);
    if !wait(|| visible().is_some_and(|window| evaluate(&window, "return !!document.querySelector('#capture')"))) {
        return Err("screenshotOverlay");
    }
    stage("screenshotOverlay");
    if std::env::var("UIPILOT_SCREENSHOT_SPAN_SMOKE").as_deref() == Ok("1") {
        return screenshot_span_drive(app);
    }
    if !wait(|| visible().is_some_and(|window| evaluate(&window, "return document.querySelector('#capture')?.hasAttribute('data-hover')===true"))) {
        return Err("screenshotNoHover");
    }
    stage("screenshotHoverRendered");
    Ok(())
}
#[cfg(feature = "macos-screenshot-elements")]
fn screenshot_span_drive(app: &AppHandle) -> Result<(), &'static str> {
    let displays = crate::macos_capture::layout().map_err(|_| "screenshotSpanLayout")?;
    let [first, second, ..] = displays.as_slice() else { return Err("screenshotSpanDisplays"); };
    let a = first.bounds;
    let b = second.bounds;
    let (ax, ay) = (a.x + a.width / 2., a.y + a.height / 2.);
    let (bx, by) = (b.x + b.width / 2., b.y + b.height / 2.);
    let region = serde_json::json!({
        "left": ax.min(bx) - a.x - 24., "right": ax.max(bx) - a.x + 24.,
        "top": ay.min(by) - a.y - 24., "bottom": ay.max(by) - a.y + 24.,
    });
    let root = ROOT.get().ok_or("screenshotSpanDirectory")?;
    let folder = root.join("screenshots");
    std::fs::create_dir(&folder).map_err(|_| "screenshotSpanDirectory")?;
    app.state::<crate::settings::SettingsStore>().set_screenshot_save_directory(Some(folder.clone()))
        .map_err(|_| "screenshotSpanDirectory")?;
    let choose = || app.webview_windows().into_iter()
        .find(|(label, window)| label.starts_with(&format!("mac-shot-{}-", first.id)) && window.is_visible().unwrap_or(false))
        .map(|(_, window)| window);
    if !wait(|| choose().is_some_and(|window| evaluate(&window, "return document.activeElement?.id==='capture'"))) {
        return Err("screenshotSpanOverlay");
    }
    let window = choose().ok_or("screenshotSpanOverlay")?;
    if !evaluate(&window, &format!(r"
        const state=document.querySelector('#capture');
        window.__TAURI_INTERNALS__.invoke('mac_shot_span',{{region:{region},commit:true}}).then(
        pixels=>{{if(!pixels||pixels.width<=48&&pixels.height<=48)throw Error('span dimensions');
        state.dataset.spanResult='selected';
        return window.__TAURI_INTERNALS__.invoke('mac_shot_output',{{action:'save'}});}}).catch(error=>{{state.dataset.spanResult=String(error);}});
        return true;")) {
        return Err("screenshotSpanDispatch");
    }
    if !wait(|| std::fs::read_dir(&folder).ok().is_some_and(|mut rows| rows.any(|entry| entry.ok()
        .and_then(|entry| std::fs::read(entry.path()).ok()).is_some_and(|bytes| bytes.starts_with(b"\x89PNG\r\n\x1a\n"))))) {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let _ = window.eval_with_callback("document.querySelector('#capture')?.dataset.spanResult || 'no result'", move |value| { let _ = tx.try_send(value); });
        if let Ok(value) = rx.recv_timeout(Duration::from_secs(2)) {
            println!("{}", serde_json::json!({"screenshotSpanDiagnostic":value}));
        }
        return Err("screenshotSpanOutput");
    }
    stage("screenshotSpanPngSaved");
    Ok(())
}
fn query_arrows(app: &AppHandle, main: &WebviewWindow) -> Result<(), &'static str> {
    if !active() || locked_ipc() { return Err("queryArrowOwner"); }
    let invocation = crate::macos_host::visible_invocation(app).ok_or("queryArrowOwner")?;
    if !input(main,"launcher-query-","demo") { return Err("queryArrowInput"); }
    let prefix = "const e=document.activeElement;if(!e?.matches('input[id^=launcher-query-]')||e.value!=='demo')return false;";
    if !wait(|| evaluate(main, &format!("{prefix}const opts=[...document.querySelectorAll('#launcher-results [role=option]')];return opts.length>=2 && opts[0].id===e.getAttribute('aria-activedescendant')"))) {
        return Err("queryArrowResults");
    }
    for (code, caret, index) in [(123,3,0),(124,4,0),(125,4,1),(126,4,0)] {
        let host = app.clone();
        let (tx,rx)=std::sync::mpsc::sync_channel(1);
        main.with_webview(move |web| {
            unsafe extern "C" { fn uipilot_smoke_wk_key(web:*mut std::ffi::c_void, code:u16)->bool; }
            let current=crate::macos_host::visible_invocation(&host)==Some(invocation);
            let _=tx.try_send(current && unsafe { uipilot_smoke_wk_key(web.inner(),code) });
        }).map_err(|_|"queryArrowDispatch")?;
        if rx.recv_timeout(Duration::from_secs(2)).ok()!=Some(true) { return Err("queryArrowDispatch"); }
        let check=format!("{prefix}const row=document.querySelectorAll('#launcher-results [role=option]')[{index}];return row?.id===e.getAttribute('aria-activedescendant') && e.selectionStart==={caret} && e.selectionEnd==={caret}");
        if !wait(|| evaluate(main, &check)) { return Err("queryArrowSelection"); }
    }
    stage("mainQueryArrows");
    Ok(())
}

fn measure_window(app: &AppHandle, case: &str, submit: Instant, after: u64) -> Option<(u64, usize)> {
    use crate::public_plugins::panel_native_macos::cef_launcher::smoke_visible_window;
    let mut visible = None;
    while submit.elapsed() < Duration::from_secs(15) {
        if let Some((epoch, shell, painted)) = smoke_visible_window(app, after, false) {
            let elapsed = submit.elapsed().as_micros();
            let first_visible = visible.get_or_insert(elapsed);
            if painted {
                println!("{{\"windowLaunchCase\":\"{case}\",\"visibleUs\":{first_visible},\"paintedUs\":{elapsed}}}");
                return Some((epoch, shell));
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

fn drive(app:&AppHandle)->Result<(),&'static str>{
    install(app).ok_or("install")?;
    stage("installed");
    let main=app.get_webview_window("main").ok_or("main")?;
    let show=|| {
        let old=crate::macos_host::visible_invocation(app);
        let host = app.clone();
        if app.run_on_main_thread(move || {
            let Some(thread) = objc2::MainThreadMarker::new() else { return; };
            let own = objc2_app_kit::NSApplication::sharedApplication(thread);
            #[allow(deprecated)]
            if !locked_ipc() { own.activateIgnoringOtherApps(true); }
            crate::macos_host::show(&host);
        }).is_err() { return false; }
        wait(||crate::macos_host::visible_invocation(app).is_some_and(|id|Some(id)!=old) &&
            main.is_visible().unwrap_or(false) && (main.is_focused().unwrap_or(false) || locked_ipc()) &&
            evaluate(&main,"return !!document.querySelector('input[id^=launcher-query-]:enabled')"))
    };
    if std::env::var("UIPILOT_BUILTIN_LANGUAGE_SMOKE").as_deref() == Ok("1") {
        return language_drive(app, &main, show);
    }
    if std::env::var("UIPILOT_LAUNCHER_REVEAL_SMOKE").as_deref() == Ok("1") {
        return launcher_reveal_drive(app, &main, show);
    }
    #[cfg(all(feature = "macos-find-preview", not(feature = "macos-find-system-qa")))]
    if std::env::var("UIPILOT_FIND_HOME_SMOKE").as_deref() == Ok("1") {
        return find_home_drive(app, &main, show);
    }
    #[cfg(feature = "macos-screenshot-elements")]
    if screenshot_selected() { return screenshot_drive(app, &main, show); }
    if std::env::var("UIPILOT_BUILTIN_INVENTORY_SMOKE").as_deref() == Ok("1") {
        return builtin_inventory_drive(&main, show);
    }
    if std::env::var("UIPILOT_PROCESS_CONTROL_SMOKE").as_deref() == Ok("1") {
        return process_control_drive(&main, show);
    }
    if std::env::var("UIPILOT_HOME_BROWSER_SMOKE").as_deref() == Ok("1") {
        return home_browser_drive(&main, show);
    }
    if providers::selected() { return providers::drive(app,&main,show); }
    if workbench::selected() { return workbench::drive(app, &main, show); }
    if storage::selected() { return storage::drive(app, &main, show); }
    if share::selected() { return share::drive(app, &main, show); }
    if history::selected() { return history::drive(app,&main,show); }
    if pomodoro::selected() {
        return pomodoro::drive(app, &main, show);
    }
    let mut panel_hidden_by_escape = false;
    for (name,query) in [("return","demo-return"),("panel","demo-panel"),("window","/demo-win QaWindow")] {
        if !show() { return Err("queryInput"); }
        if name=="return" && !locked_ipc() { query_arrows(app,&main)?; }
        if name=="window" && panel_hidden_by_escape {
            if !wait(|| evaluate(&main, "const input=document.activeElement;return input?.matches('input[id^=launcher-query-]:enabled')&&input.value===''&&!document.querySelector('.panel-suffix-input')")) {
                return Err("panelEscapeReopen");
            }
            stage("panelEscapeHideAndReopen");
        }
        if !input(&main,"launcher-query-",query) {return Err("queryInput");}
        let command=query.split_whitespace().next().unwrap().trim_start_matches('/');
        let choose=format!("const e=document.querySelector('[role=option][aria-selected=true]');return !!e&&e.textContent.toLowerCase().includes('{command}')");
        if !wait(||evaluate(&main,&choose)) {return Err(match name{"return"=>"returnDiscovery","panel"=>"panelDiscovery",_=>"windowDiscovery"});}
        let submitted = Instant::now();
        if !enter(&main,"launcher-query-") {return Err("selection");}
        match name {
            "return"=>{
                if !wait(||evaluate(&main,"return !!document.querySelector('input[id^=launcher-main-result-suffix-]:enabled')")) {return Err("returnCapsule");}
                stage("returnCapsule");
                if !input(&main,"launcher-main-result-suffix-","QaReturn") {return Err("returnTextEntry");}
                stage("returnTextEntry");
                if !enter(&main,"launcher-main-result-suffix-") {return Err("returnSubmit");}
                stage("returnSubmit");
                if !wait(||evaluate(&main,"return Array.from(document.querySelectorAll('[role=option]')).some(e=>e.textContent.includes('QaReturn')&&e.textContent.includes('Demo return result'))")) {
                    println!("{{\"returnWindow\":true,\"visible\":{},\"focused\":{},\"invocation\":{}}}",
                        main.is_visible().unwrap_or(false), main.is_focused().unwrap_or(false),
                        crate::macos_host::visible_invocation(app).is_some());
                    let flags=[
                        ("capsule", "return !!document.querySelector('[id^=launcher-main-result-suffix-]')"),
                        ("argument","return document.querySelector('[id^=launcher-main-result-suffix-]')?.value==='QaReturn'"),
                        ("row","return !!document.querySelector('[role=option]')"),
                        ("returnedTitle","return [...document.querySelectorAll('.result-title')].some(e=>e.textContent.includes('QaReturn'))"),
                        ("returnedSubtitle","return [...document.querySelectorAll('.result-subtitle')].some(e=>e.textContent.includes('Demo return result'))"),
                        ("noResults","return document.body.textContent.includes('没有结果')"),
                    ];
                    for (flag,js) in flags {println!("{{\"launcherSmokeCheck\":\"{flag}\",\"observed\":{}}}", evaluate(&main,js));}
                    return Err("mainResult");
                }
            }
            "panel"|"window"=>{
                let window=name=="window";
                if window && !locked_ipc() {
                    use crate::public_plugins::panel_native_macos::cef_launcher::smoke_visible_window;
                    let (first, shell) = measure_window(app, "first", submitted, 0).ok_or("windowFirstPaint")?;
                    let submit_window = |query| {
                        if !show() || !input(&main, "launcher-query-", query) || !wait(|| evaluate(&main, &choose)) {
                            return Err("windowRediscovery");
                        }
                        let submitted = Instant::now();
                        enter(&main, "launcher-query-").then_some(submitted).ok_or("windowResubmit")
                    };
                    let (reused, reused_shell) = measure_window(app, "reuse", submit_window("/demo-win QaWindowReuse")?, first)
                        .ok_or("windowReusePaint")?;
                    if reused_shell != shell { return Err("windowReusedShell"); }
                    if smoke_visible_window(app, first, true).map(|(epoch, _, _)| epoch) != Some(reused) {
                        return Err("windowExplicitClose");
                    }
                    let (reopened, reopened_shell) = measure_window(app, "reopen", submit_window("/demo-win QaWindowReopen")?, reused)
                        .ok_or("windowReopenPaint")?;
                    // Measure the common case where the user reads the window before issuing another command.
                    std::thread::sleep(Duration::from_secs(3));
                    let later_submitted = submit_window("/demo-win QaWindowLater")?;
                    let (_, later_shell) = measure_window(app, "reuseAfterPause", later_submitted, reopened)
                        .ok_or("windowLaterReusePaint")?;
                    if later_shell != reopened_shell { return Err("windowLaterReusedShell"); }
                    let messages = app.state::<Arc<crate::macos_messages::Messages>>();
                    if !wait(|| messages.smoke_has_window_message("QaWindowLater")) {
                        return Err("windowNotificationMissing");
                    }
                    let delivered = later_submitted.elapsed();
                    if delivered < Duration::from_secs(10) {
                        return Err("windowNotificationEarly");
                    }
                    println!("{{\"windowNotificationObservedUs\":{}}}", delivered.as_micros());
                    stage("windowNotificationDelivered");
                    stage("windowReuseAndReopen");
                    stage(name);
                    continue;
                }
                if !window {
                    if !wait(||evaluate(&main,"return !!document.querySelector('input[id^=launcher-panel-suffix-]:enabled')")) {
                        return Err("panelMount");
                    }
                    stage("panelMount");
                }
                if !wait(||crate::public_plugins::panel_native_macos::cef_launcher::smoke_painted(app,window)) {
                    crate::public_plugins::panel_native_macos::cef_launcher::smoke_paint_state(app,window);
                    return Err(if window{"windowAckPaint"}else{"panelAckPaint"});
                }
                if !window && !locked_ipc() {
                    if !input(&main, "launcher-panel-suffix-", "QaCaret") ||
                        !evaluate(&main, "const e=document.activeElement;if(!e?.matches('input[id^=launcher-panel-suffix-]'))return false;e.setSelectionRange(1,3);return e.selectionStart===1&&e.selectionEnd===3") {
                        return Err("panelCommandFCaretSetup");
                    }
                    let epoch = crate::public_plugins::panel_native_macos::cef_launcher::smoke_return_focus(app)
                        .ok_or("panelCommandFFocusAck")?;
                    let check = format!("const el=document.activeElement; return document.hasFocus() && el?.matches('input[id^=launcher-panel-suffix-]:enabled') && el.dataset.panelEpoch === '{epoch}' && el.value === 'QaCaret' && el.selectionStart === el.value.length && el.selectionEnd === el.value.length");
                    if !evaluate(&main, &check) { return Err("panelCommandFSuffix"); }
                    stage("panelCommandFFocusedSuffix");
                    for (right, caret) in [(false, 6), (true, 7)] {
                        if !crate::public_plugins::panel_native_macos::cef_launcher::smoke_suffix_arrow(app, epoch, right) {
                            return Err("panelSuffixNativeArrow");
                        }
                        let check = format!("const el=document.activeElement;return el?.dataset.panelEpoch === '{epoch}' && el.value === 'QaCaret' && el.selectionStart === {caret} && el.selectionEnd === {caret}");
                        if !wait(|| evaluate(&main, &check)) { return Err("panelSuffixArrowCaret"); }
                    }
                    stage("panelSuffixArrows");
                    if !evaluate(&main, "const e=document.activeElement;if(!e?.matches('.panel-suffix-input'))return false;const d=e.dataset;window.addEventListener('keydown',k=>{d.qaMenuKey=k.key.toLowerCase()==='k'?'yes':'no';d.qaMenuMeta=k.metaKey?'yes':'no';d.qaMenuTrusted=k.isTrusted?'yes':'no';d.qaMenuTarget=k.target===e?'yes':'no';queueMicrotask(()=>d.qaMenuHandled=k.defaultPrevented?'yes':'no')},{capture:true,once:true});return true") { return Err("panelMenuKeyObserver"); }
                    if !crate::public_plugins::panel_native_macos::cef_launcher::smoke_menu_submit(app, epoch) {
                        for flag in ["Key", "Meta", "Trusted", "Target", "Handled"] {
                            let seen = evaluate(&main, &format!("return document.querySelector('.panel-suffix-input')?.dataset.qaMenu{flag} === 'yes'"));
                            println!("{{\"menuKeyFlag\":\"{flag}\",\"passed\":{seen}}}");
                        }
                        let ipc_error = evaluate(&main,"return document.querySelector('.launcher-status-region')?.textContent?.includes('操作面板暂不可用') === true");
                        println!("{{\"menuIpcError\":{ipc_error}}}");
                        return Err("panelMenuSubmit");
                    }
                    stage("panelMenuSubmit");
                    if !crate::public_plugins::panel_native_macos::cef_launcher::smoke_panel_escape(app, epoch) {
                        return Err("panelEscapeDispatch");
                    }
                    if !wait(|| !main.is_visible().unwrap_or(true) && crate::macos_host::visible_invocation(app).is_none()) {
                        return Err("panelEscapeHide");
                    }
                    panel_hidden_by_escape = true;
                }
            }
            _=>unreachable!()
        }
        stage(name);
    }
    Ok(())
}
pub(crate) fn start(app:AppHandle) {
    std::thread::spawn(move ||{
        let result=drive(&app);
        if history::selected() { history::release(&app); }
        match result { Ok(()) if LOCKED_AT_START.get() == Some(&true) =>
                println!("{{\"status\":\"launcherSmokePassed\",\"scope\":\"lockedSessionIpc\",\"focusTested\":false}}"),
            Ok(())=>println!("{{\"status\":\"launcherSmokePassed\",\"scope\":\"focusedLauncher\",\"focusTested\":true}}"),
            Err(stage)=>println!("{{\"status\":\"launcherSmokeFailed\",\"stage\":\"{stage}\"}}") }
        let code=if result.is_ok(){0}else{3};
        OUTCOME.store(code,std::sync::atomic::Ordering::Release);
        app.exit(code);
    });
}
