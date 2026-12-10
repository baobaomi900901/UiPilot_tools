//! Native CG observations and capture behind an explicit screenshot entry point.
use super::{
    dto::{Point, Rect},
    model::{self, AlphaCoverage, AlphaFrame, CgWindow, Display, SurfaceCandidate, Snapshot},
};
use block2::RcBlock;
use core_foundation::{
    array::{CFArray, CFArrayRef},
    base::{CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    dictionary::{CFDictionary, CFDictionaryRef},
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use objc2::AnyThread;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSEvent, NSWindow,
    NSWindowCollectionBehavior as Behavior,
};
use objc2_core_graphics::{CGColor, CGDataProvider, CGImage, CGImageAlphaInfo};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSPoint, NSRect, NSSize};
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    mem,
    sync::{Arc, Mutex},
};
use tauri::WebviewWindow;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGWindowListCopyWindowInfo(options: u32, relative: u32) -> CFArrayRef;
    fn CGWindowLevelForKey(key: i32) -> i32;
    fn CGRectMakeWithDictionaryRepresentation(dict: CFDictionaryRef, rect: *mut NSRect) -> bool;
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> NSRect;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayRotation(display: u32) -> f64;
    fn CGDisplayCopyDisplayMode(display: u32) -> CFTypeRef;
    fn CGDisplayModeGetPixelWidth(mode: CFTypeRef) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: CFTypeRef) -> usize;
    static kCGWindowNumber: CFStringRef;
    static kCGWindowOwnerPID: CFStringRef;
    static kCGWindowBounds: CFStringRef;
    static kCGWindowLayer: CFStringRef;
    static kCGWindowAlpha: CFStringRef;
    static kCGWindowIsOnscreen: CFStringRef;
}
fn launch_details(pid: u32) -> Option<(String, u128)> {
    if pid == 0 || pid > i32::MAX as u32 { return None; }
    let mut info: libc::proc_bsdinfo = unsafe { mem::zeroed() };
    let size = unsafe { libc::proc_pidinfo(pid as i32, libc::PROC_PIDTBSDINFO, 0,
        (&mut info as *mut libc::proc_bsdinfo).cast(), mem::size_of_val(&info) as i32) };
    if size as usize != mem::size_of_val(&info) || info.pbi_pid != pid || info.pbi_start_tvsec == 0
        || info.pbi_start_tvusec >= 1_000_000 { return None; }
    let start = u128::from(info.pbi_start_tvsec).checked_mul(1_000_000)?
        .checked_add(u128::from(info.pbi_start_tvusec))?;
    Some((format!("p{pid}-{}-{}", info.pbi_start_tvsec, info.pbi_start_tvusec), start))
}
pub fn launch_id(pid: u32) -> Option<String> { launch_details(pid).map(|(id, _)| id) }

fn is_system_finder_path(path: &std::path::Path) -> bool {
    path == std::path::Path::new("/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder")
}
/// The executable path is read between two identity checks, so PID reuse fails closed.
pub fn is_same_system_finder(pid: u32, expected_launch: &str) -> bool {
    same_running_image(pid, expected_launch, is_system_finder_path)
}

pub fn is_same_notification_center(pid: u32, expected_launch: &str) -> bool {
    same_running_image(pid, expected_launch, |path| path == std::path::Path::new(
        "/System/Library/CoreServices/NotificationCenter.app/Contents/MacOS/NotificationCenter"))
}

fn same_running_image(pid: u32, expected_launch: &str, matches: impl FnOnce(&std::path::Path) -> bool) -> bool {
    launch_id(pid).as_deref() == Some(expected_launch)
        && running_image_matches(pid, matches)
        && launch_id(pid).as_deref() == Some(expected_launch)
}

fn running_image_matches(pid: u32, matches: impl FnOnce(&std::path::Path) -> bool) -> bool {
    if pid == 0 || pid > i32::MAX as u32 { return false; }
    let mut buffer = [0u8; 4096];
    let len = unsafe { libc::proc_pidpath(pid as i32, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if len <= 0 || len as usize >= buffer.len() { return false; }
    use std::os::unix::ffi::OsStrExt;
    let end = buffer[..len as usize].iter().position(|b| *b == 0).unwrap_or(len as usize);
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(&buffer[..end]));
    matches(path)
}

fn reconcile_identity(first: Option<(String, u128)>, second: Option<(String, u128)>, captured_micros: u128,
    diagnostics: &mut BTreeMap<String, usize>) -> Option<String> {
    match (first, second) {
        (Some((id, start)), Some((again, start_again))) if id == again && start == start_again && start < captured_micros => Some(id),
        (None, None) => None,
        (Some((_, start)), _) if start >= captured_micros => {
            *diagnostics.entry("process_identity_started_during_snapshot".into()).or_default() += 1; None
        }
        _ => { *diagnostics.entry("process_identity_changed".into()).or_default() += 1; None }
    }
}

pub fn preflight() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}
fn rect(r: NSRect) -> Rect {
    Rect {
        x: r.origin.x,
        y: r.origin.y,
        width: r.size.width,
        height: r.size.height,
    }
}
pub fn layout() -> Result<Vec<Display>, String> {
    unsafe {
        let mut ids = [0; 16];
        let mut count = 0;
        if CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) != 0
            || count == 0
            || count >= 16
        {
            return Err("display directory incomplete".into());
        }
        let mut result = Vec::new();
        let mut total = 0usize;
        for id in &ids[..count as usize] {
            let raw = CGDisplayCopyDisplayMode(*id);
            if raw.is_null() {
                return Err("display mode unavailable".into());
            }
            let mode = CFType::wrap_under_create_rule(raw);
            let bounds = rect(CGDisplayBounds(*id));
            let w = CGDisplayModeGetPixelWidth(mode.as_CFTypeRef());
            let h = CGDisplayModeGetPixelHeight(mode.as_CFTypeRef());
            let rotation = CGDisplayRotation(*id);
            if !bounds.valid()
                || w == 0
                || h == 0
                || w > 16384
                || h > 16384
                || !rotation.is_finite()
            {
                return Err("display geometry unsupported".into());
            }
            total = total
                .checked_add(w.checked_mul(h).ok_or("pixel budget")?)
                .ok_or("pixel budget")?;
            if total > 64_000_000 {
                return Err("capture pixel budget exceeded".into());
            }
            result.push(Display {
                id: *id,
                bounds,
                pixel_width: w,
                pixel_height: h,
                rotation,
            });
        }
        result.sort_by_key(|d| d.id);
        Ok(result)
    }
}
fn window_alpha(value: f64) -> Option<f64> {
    // WindowServer can report an opaque window one Float32 step above 1.0.
    (0.0..=1.0 + f64::from(f32::EPSILON))
        .contains(&value)
        .then(|| value.min(1.0))
}

fn decode_window(d: &CFDictionary<CFString, CFType>) -> Result<Option<CgWindow>, &'static str> {
    let get = |key| {
        d.find(&unsafe { CFString::wrap_under_get_rule(key) })
            .map(|v| v.clone())
    };
    let int = |key| {
        get(key)
            .and_then(|v| v.downcast::<CFNumber>())
            .and_then(|v| v.to_i64())
    };
    let pid = int(unsafe { kCGWindowOwnerPID })
        .filter(|pid| (0..=i32::MAX as i64).contains(pid))
        .ok_or("invalid_owner_pid")? as u32;
    // The SDK exposes the ID in a signed 32-bit CFNumber. Keep its bit pattern.
    let id = int(unsafe { kCGWindowNumber })
        .filter(|id| *id != 0 && (i32::MIN as i64..=u32::MAX as i64).contains(id))
        .ok_or("invalid_window_id")? as u32;
    let layer = int(unsafe { kCGWindowLayer })
        .and_then(|v| i32::try_from(v).ok())
        .ok_or("invalid_layer")?;
    let alpha = get(unsafe { kCGWindowAlpha })
        .and_then(|v| v.downcast::<CFNumber>())
        .and_then(|v| v.to_f64())
        .and_then(window_alpha)
        .ok_or("invalid_alpha")?;
    let bounds = get(unsafe { kCGWindowBounds })
        .and_then(|v| v.downcast::<CFDictionary>())
        .ok_or("missing_bounds")?;
    let mut r = NSRect::new(NSPoint::new(0., 0.), NSSize::new(0., 0.));
    if !unsafe { CGRectMakeWithDictionaryRepresentation(bounds.as_concrete_TypeRef(), &mut r) }
        || !model::valid_cg_bounds(rect(r))
    {
        return Err("invalid_bounds");
    }
    // CGWindow.h specifies that an absent IsOnscreen key means false.
    let onscreen = match get(unsafe { kCGWindowIsOnscreen }) {
        None => false,
        Some(v) => v
            .downcast::<CFBoolean>()
            .ok_or("invalid_onscreen_flag")?
            .into(),
    };
    Ok(Some(CgWindow {
        id,
        pid,
        launch_id: None,
        bounds: rect(r),
        layer,
        onscreen,
        alpha,
    }))
}

fn window_list(
    list: &CFArray<CFDictionary<CFString, CFType>>,
    diagnostics: &mut BTreeMap<String, usize>,
) -> Result<Vec<CgWindow>, String> {
    if list.len() > 4096 { return Err("CG window directory limit".into()); }
    let mut windows = Vec::new();
    let mut ids = HashSet::new();
    for dictionary in list.iter() {
        let window = match decode_window(&dictionary) {
            Ok(Some(window)) => window,
            Ok(None) => continue,
            Err(reason) => { *diagnostics.entry(reason.into()).or_default() += 1; continue; }
        };
        if !ids.insert(window.id) {
            *diagnostics.entry("duplicate_window_id".into()).or_default() += 1;
            continue;
        }
        windows.push(window);
    }
    Ok(windows)
}

fn is_window_server_path(path: &std::path::Path) -> bool {
    matches!(path.to_str(), Some(
        "/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/WindowServer"
        | "/System/Library/PrivateFrameworks/SkyLight.framework/Resources/WindowServer"
    ))
}

fn exclude_system_cursor(
    all: &mut Vec<CgWindow>,
    onscreen: &mut Vec<CgWindow>,
    level: i32,
    verified_window_server: impl Fn(u32) -> bool,
) {
    let owner = all.iter().chain(onscreen.iter())
        .find(|window| window.layer == level && verified_window_server(window.pid))
        .map(|window| window.pid);
    let keep = |window: &CgWindow| window.layer != level || Some(window.pid) != owner;
    all.retain(keep);
    onscreen.retain(keep);
}

pub fn snapshot() -> Result<Snapshot, String> { snapshot_impl(false) }
/// Freeze observations additionally recheck every process identity; hot-path P
/// performs one lookup per PID and retains the start-time barrier.
pub fn snapshot_for_freeze() -> Result<Snapshot, String> { snapshot_impl(true) }
fn snapshot_impl(recheck_identities: bool) -> Result<Snapshot, String> {
    use std::time::{Instant, SystemTime, UNIX_EPOCH};
    const ALL: u32 = 0;
    const ON_SCREEN_ONLY: u32 = 1 << 0;
    let displays = layout()?;
    let clock = Instant::now();
    let wall = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| "system clock unavailable")?;
    // Retain both raw snapshots before any CF decoding or PID enrichment.
    let all_raw = unsafe { CGWindowListCopyWindowInfo(ALL, 0) };
    if all_raw.is_null() { return Err("CG window directory unavailable".into()); }
    let all = unsafe { CFArray::<CFDictionary<CFString, CFType>>::wrap_under_create_rule(all_raw) };
    let onscreen_raw = unsafe { CGWindowListCopyWindowInfo(ON_SCREEN_ONLY, 0) };
    if onscreen_raw.is_null() { return Err("CG window directory unavailable".into()); }
    let onscreen = unsafe { CFArray::<CFDictionary<CFString, CFType>>::wrap_under_create_rule(onscreen_raw) };
    let mut diagnostics = BTreeMap::new();
    let mut all = window_list(&all, &mut diagnostics)?;
    let mut onscreen = window_list(&onscreen, &mut diagnostics)?;
    let mut identities: HashMap<u32, Option<(String, u128)>> = HashMap::new();
    for window in all.iter().chain(onscreen.iter()) {
        identities.entry(window.pid).or_insert_with(|| launch_details(window.pid));
    }
    let captured_micros = wall.as_micros();
    let mut verified = HashMap::new();
    for (pid, first) in identities {
        let second = if recheck_identities { launch_details(pid) } else { first.clone() };
        let value = reconcile_identity(first, second, captured_micros, &mut diagnostics);
        verified.insert(pid, value);
    }
    for window in all.iter_mut().chain(onscreen.iter_mut()) {
        window.launch_id = verified.get(&window.pid).cloned().flatten();
    }
    // Frozen frames omit the cursor. WindowServer can still list its moving
    // surface at the cursor level, where it would mask every target under it.
    const CURSOR_LEVEL_KEY: i32 = 19; // kCGCursorWindowLevelKey
    let cursor_level = unsafe { CGWindowLevelForKey(CURSOR_LEVEL_KEY) };
    exclude_system_cursor(&mut all, &mut onscreen, cursor_level, |pid| {
        running_image_matches(pid, is_window_server_path)
    });
    let elapsed_wall = SystemTime::now().duration_since(UNIX_EPOCH).ok()
        .and_then(|end| end.checked_sub(wall));
    if elapsed_wall.is_none_or(|elapsed| elapsed.abs_diff(clock.elapsed()) > std::time::Duration::from_millis(100)) {
        diagnostics.insert("process_identity_clock_unstable".into(), 1);
    }
    let all = all.into_iter().map(|window| (window.id, window)).collect();
    let (windows, mismatches) = model::order_cg_windows(all, onscreen);
    mismatches.add_diagnostics(&mut diagnostics);
    let complete = diagnostics.is_empty();
    let empty = windows.iter().filter(|w| w.bounds.width == 0. || w.bounds.height == 0.).count();
    if empty > 0 { diagnostics.insert("empty_bounds_retained".into(), empty); }
    Ok(Snapshot { complete, displays, windows, cg_diagnostics: diagnostics })
}

static CAPTURE_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
struct CaptureLease;
impl Drop for CaptureLease {
    fn drop(&mut self) {
        CAPTURE_PENDING.store(false, std::sync::atomic::Ordering::Release);
    }
}
fn alpha_offset(alpha: CGImageAlphaInfo, bitmap: u32) -> Option<usize> {
    let first = match alpha {
        CGImageAlphaInfo::PremultipliedFirst | CGImageAlphaInfo::First => true,
        CGImageAlphaInfo::PremultipliedLast | CGImageAlphaInfo::Last => false,
        _ => return None,
    };
    // Accept only a specified byte order for the four 8-bit components.
    match bitmap & !0x1f {
        0x4000 => Some(if first { 0 } else { 3 }),
        0x2000 => Some(if first { 3 } else { 0 }),
        _ => None,
    }
}

fn image_alpha(image: &CGImage, display: &Display) -> Result<AlphaFrame, &'static str> {
    let image = Some(image);
    let width = CGImage::width(image);
    let height = CGImage::height(image);
    let stride = CGImage::bytes_per_row(image);
    if (width, height) != (display.pixel_width, display.pixel_height)
        || CGImage::bits_per_component(image) != 8 || CGImage::bits_per_pixel(image) != 32
        || stride.checked_mul(height).is_none_or(|size| size > 72 * 1024 * 1024) {
        return Err("pixel_layout");
    }
    let bitmap = CGImage::bitmap_info(image).bits();
    let offset = alpha_offset(CGImage::alpha_info(image),bitmap).ok_or("alpha_layout")?;
    let layout = match (bitmap & !0x1f, offset) {
        (0x2000,3) => "bgra8_le",
        (0x2000,0) => "abgr8_le",
        (0x4000,3) => "rgba8_be",
        (0x4000,0) => "argb8_be",
        _ => return Err("alpha_layout"),
    };
    let provider = CGImage::data_provider(image).ok_or("pixel_unavailable")?;
    let data = CGDataProvider::data(Some(&provider)).ok_or("pixel_unavailable")?;
    let ptr = data.byte_ptr();
    let len = usize::try_from(data.length()).map_err(|_| "pixel_layout")?;
    if ptr.is_null() || stride.checked_mul(height) != Some(len) { return Err("pixel_layout"); }
    // CFData owns this immutable buffer for the entire scan.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let coverage = AlphaCoverage::from_alpha(width,height,stride,offset,bytes).ok_or("pixel_layout")?;
    Ok(AlphaFrame {coverage,layout})
}

fn matches_surface_pixels(content: Rect, scale: f64, display: &Display) -> bool {
    content.width == display.bounds.width && content.height == display.bounds.height
        && ((content.x == 0. && content.y == 0.) || (content.x == display.bounds.x && content.y == display.bounds.y))
        && content.width * scale == display.pixel_width as f64
        && content.height * scale == display.pixel_height as f64
}

pub async fn capture_surface_alpha(surface: SurfaceCandidate, live: impl Fn() -> bool + Send + Sync + 'static)
    -> Result<AlphaFrame, &'static str> {
    let live = Arc::new(live);
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    if !live() || !preflight() { return Err("capture_not_live"); }
    CAPTURE_PENDING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| "capture_busy")?;
    let lease = Arc::new(CaptureLease);
    let (tx, rx) = tokio::sync::oneshot::channel();
    {
    let sender = Arc::new(Mutex::new(Some(tx)));
    let done = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        let Some(tx) = sender.lock().unwrap().take() else { return; };
        if tx.is_closed() { return; }
        if !live() || !preflight() { let _ = tx.send(Err("capture_not_live")); return; }
        if !error.is_null() || content.is_null() { let _ = tx.send(Err("unavailable")); return; }
        let descriptor = &surface.window;
        let windows = unsafe { (&*content).windows() };
        let mut matching = windows.iter().filter(|w| unsafe { w.windowID() == descriptor.id });
        let Some(window) = matching.next() else { let _ = tx.send(Err("not_shareable")); return; };
        let valid = unsafe {
            let frame = window.frame();
            matching.next().is_none() && window.isOnScreen()
                && window.windowLayer() == descriptor.layer as isize
                && rect(frame) == descriptor.bounds
                && window.owningApplication().is_some_and(|app| app.processID() == descriptor.pid as i32)
        };
        let same_process = || descriptor.launch_id.as_deref().is_some_and(|id|
            is_same_notification_center(descriptor.pid, id));
        if !valid || !same_process() { let _ = tx.send(Err("surface_changed")); return; }
        let filter = unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window) };
        let content = unsafe { rect(filter.contentRect()) };
        let scale = f64::from(unsafe { filter.pointPixelScale() });
        let d = &surface.display;
        if !matches_surface_pixels(content, scale, d) {
            let _ = tx.send(Err("content_mapping")); return;
        }
        let clear = CGColor::new_generic_rgb(0., 0., 0., 0.);
        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            config.setWidth(d.pixel_width);
            config.setHeight(d.pixel_height);
            config.setScalesToFit(false);
            config.setPixelFormat(u32::from_be_bytes(*b"BGRA"));
            config.setCaptureResolution(SCCaptureResolutionType::Best);
            config.setBackgroundColor(&clear);
            config.setShouldBeOpaque(false);
            config.setIgnoreGlobalClipSingleWindow(true);
            config.setIgnoreShadowsSingleWindow(false);
            config.setIncludeChildWindows(true);
            config.setShowsCursor(false);
            config.setCapturesAudio(false);
        }
        let held = (filter.clone(), config.clone(), lease.clone());
        let d = d.clone();
        let window = descriptor.clone();
        let live = live.clone();
        let sender = Mutex::new(Some(tx));
        let cb = RcBlock::new(move |image: *mut CGImage, err: *mut NSError| {
            let _keep_alive = &held;
            let Some(tx) = sender.lock().unwrap().take() else { return; };
            if tx.is_closed() { return; }
            let result = if !live() || !preflight() {
                Err("capture_not_live")
            } else if !window.launch_id.as_deref().is_some_and(|id|
                is_same_notification_center(window.pid, id)) {
                Err("surface_changed")
            } else if !err.is_null() || image.is_null() {
                Err("unavailable")
            } else {
                image_alpha(unsafe { &*image }, &d)
            };
            let _ = tx.send(result);
        });
        unsafe { SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(&filter, &config, Some(&cb)); }
    });
    unsafe { SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(false, true, &done); }
    }
    tokio::time::timeout(Duration::from_millis(400), rx).await
        .map_err(|_| "capture_timeout")?.map_err(|_| "callback_closed")?
}

pub async fn capture(displays: Vec<Display>) -> Result<Vec<(u32, Vec<u8>)>, String> {
    if !preflight() {
        return Err("screen recording not granted; enable it manually in System Settings".into());
    }
    if CAPTURE_PENDING
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_err()
    {
        return Err("previous native capture callback pending; no automatic retry".into());
    }
    let lease = Arc::new(CaptureLease);
    let (tx, rx) = tokio::sync::oneshot::channel();
    {
        let sender = Arc::new(Mutex::new(Some(tx)));
        let done = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                let fail = |message: &str| {
                    if let Some(tx) = sender.lock().unwrap().take() {
                        let _ = tx.send(Err(message.into()));
                    }
                };
                if !error.is_null() || content.is_null() {
                    fail("ScreenCaptureKit content unavailable");
                    return;
                }
                // Callback pointers are borrowed only during this invocation. No target titles
                // or SCWindow properties are read; only SCDisplay IDs are used.
                let available = unsafe { (&*content).displays() };
                let aggregate = Arc::new(Mutex::new((displays.len(), Vec::new(), 0usize)));
                for d in &displays {
                    let Some(display) = available.iter().find(|v| unsafe { v.displayID() } == d.id)
                    else {
                        fail("capture display missing");
                        return;
                    };
                    let filter = unsafe {
                        SCContentFilter::initWithDisplay_excludingWindows(
                            SCContentFilter::alloc(),
                            &display,
                            &NSArray::<SCWindow>::new(),
                        )
                    };
                    let config = unsafe { SCStreamConfiguration::new() };
                    unsafe {
                        config.setWidth(d.pixel_width);
                        config.setHeight(d.pixel_height);
                        config.setShowsCursor(false);
                        config.setCapturesAudio(false);
                        config.setScalesToFit(true);
                    }
                    let sender = sender.clone();
                    let aggregate = aggregate.clone();
                    let descriptor = d.clone();
                    let held_filter = filter.clone();
                    let held_config = config.clone();
                    let pending = lease.clone();
                    let callback = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
                        let _keep_alive = (&held_filter, &held_config, &pending);
                        let result = (|| {
                            if !error.is_null() || image.is_null() {
                                return Err("capture image unavailable".to_string());
                            }
                            let bitmap = NSBitmapImageRep::initWithCGImage(
                                NSBitmapImageRep::alloc(),
                                unsafe { &*image },
                            );
                            if bitmap.pixelsWide() as usize != descriptor.pixel_width
                                || bitmap.pixelsHigh() as usize != descriptor.pixel_height
                            {
                                return Err("capture pixel layout mismatch".into());
                            }
                            // Empty typed properties, no file URL: encode one captured frame in memory.
                            let data = unsafe {
                                bitmap.representationUsingType_properties(
                                    NSBitmapImageFileType::PNG,
                                    &NSDictionary::new(),
                                )
                            }
                            .ok_or("PNG encode failed")?;
                            if data.len() > 64 * 1024 * 1024 {
                                return Err("frame byte limit".into());
                            }
                            Ok((descriptor.id, data.to_vec()))
                        })();
                        match result {
                            Err(e) => {
                                if let Some(tx) = sender.lock().unwrap().take() {
                                    let _ = tx.send(Err(e));
                                }
                            }
                            Ok(frame) => {
                                let mut a = aggregate.lock().unwrap();
                                a.2 += frame.1.len();
                                if a.2 > 128 * 1024 * 1024 {
                                    if let Some(tx) = sender.lock().unwrap().take() {
                                        let _ = tx.send(Err("total frame byte limit".into()));
                                    }
                                    return;
                                }
                                a.1.push(frame);
                                a.0 -= 1;
                                if a.0 == 0 {
                                    if let Some(tx) = sender.lock().unwrap().take() {
                                        let _ = tx.send(Ok(mem::take(&mut a.1)));
                                    }
                                }
                            }
                        }
                    });
                    unsafe {
                        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                            &filter,
                            &config,
                            Some(&callback),
                        );
                    }
                }
            },
        );
        unsafe {
            SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(false,false,&done);
        }
    }
    tokio::time::timeout(std::time::Duration::from_secs(10), rx)
        .await
        .map_err(|_| "capture deadline")?
        .map_err(|_| "capture callback closed".to_string())?
}

pub fn configure_overlay(window: &WebviewWindow, d: &Display) -> Result<(), String> {
    let _main = objc2::MainThreadMarker::new().ok_or("overlay requires main thread")?;
    let raw = window
        .ns_window()
        .map_err(|_| "overlay window missing")?
        .cast::<NSWindow>();
    let native = unsafe { raw.as_ref() }.ok_or("overlay native pointer")?;
    native.setOpaque(true);
    native.setBackgroundColor(Some(&NSColor::blackColor()));
    native.setAlphaValue(1.);
    native.setHasShadow(false);
    native.setIgnoresMouseEvents(false);
    native.setAcceptsMouseMovedEvents(true);
    native.setCollectionBehavior(
        Behavior::CanJoinAllSpaces
            | Behavior::CanJoinAllApplications
            | Behavior::FullScreenAuxiliary,
    );
    native.setLevel(1000);
    let primary = unsafe { CGDisplayBounds(CGMainDisplayID()) };
    let b = d.bounds;
    native.setFrame_display(
        NSRect::new(
            NSPoint::new(b.x, primary.size.height - b.y - b.height),
            NSSize::new(b.width, b.height),
        ),
        true,
    );
    Ok(())
}
pub fn overlay_verified(window: &WebviewWindow, d: &Display) -> bool {
    if objc2::MainThreadMarker::new().is_none() {
        return false;
    }
    let Ok(raw) = window.ns_window() else {
        return false;
    };
    let Some(native) = (unsafe { raw.cast::<NSWindow>().as_ref() }) else {
        return false;
    };
    let primary = unsafe { CGDisplayBounds(CGMainDisplayID()) };
    let f = native.frame();
    let expected = Rect {
        x: d.bounds.x,
        y: primary.size.height - d.bounds.y - d.bounds.height,
        width: d.bounds.width,
        height: d.bounds.height,
    };
    native.isVisible()
        && native.isOnActiveSpace()
        && native.isOpaque()
        && !native.ignoresMouseEvents()
        && native.alphaValue() == 1.
        && native.level() >= 1000
        && rect(f) == expected
}

/// The session retains this native identity and verifies it again before use.
pub fn overlay_identity(window: &WebviewWindow, display: &Display) -> Option<u32> {
    if !overlay_verified(window, display) { return None; }
    let raw = window.ns_window().ok()?.cast::<NSWindow>();
    let native = unsafe { raw.as_ref() }?;
    let id = native.windowNumber();
    u32::try_from(id).ok().filter(|id| *id != 0)
}

fn global_event_point(screen: NSPoint, primary_height: f64) -> Option<Point> {
    let point = Point { x: screen.x, y: primary_height - screen.y };
    (point.x.is_finite() && point.y.is_finite()).then_some(point)
}
/// Use the event's own location, not a later cursor sample or WebView coordinates.
pub fn event_point(event: &NSEvent) -> Option<Point> {
    let main = objc2::MainThreadMarker::new()?;
    let window = event.window(main)?;
    let screen = window.convertPointToScreen(event.locationInWindow());
    let primary = unsafe { CGDisplayBounds(CGMainDisplayID()) };
    global_event_point(screen, primary.size.height)
}

pub fn pointer_location() -> Point {
    let pointer = NSEvent::mouseLocation();
    let primary = unsafe { CGDisplayBounds(CGMainDisplayID()) };
    Point {
        x: pointer.x,
        y: primary.size.height - pointer.y,
    }
}

/// Ask AppKit which window would get a click at this point. This checks only
/// our overlay; the underlying target is still matched by CG/AX geometry.
pub fn overlay_receives_point(window: &WebviewWindow, display: &Display, point: Point) -> bool {
    let Some(main) = objc2::MainThreadMarker::new() else {
        return false;
    };
    if !display.bounds.contains(point) || !overlay_verified(window, display) {
        return false;
    }
    let Ok(raw) = window.ns_window() else {
        return false;
    };
    let Some(native) = (unsafe { raw.cast::<NSWindow>().as_ref() }) else {
        return false;
    };
    let primary = unsafe { CGDisplayBounds(CGMainDisplayID()) };
    let screen_point = NSPoint::new(point.x, primary.size.height - point.y);
    let own_window = native.windowNumber();
    own_window > 0
        && NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(screen_point, 0, main)
            == own_window
}
pub fn token() -> Result<String, String> {
    let mut bytes = [0u8; 24];
    if unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
        return Err("session entropy unavailable".into());
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn configure_dashboard(window: &WebviewWindow) -> Result<(), String> {
    let _main = objc2::MainThreadMarker::new().ok_or("dashboard requires main thread")?;
    let p = window
        .ns_window()
        .map_err(|_| "dashboard window missing")?
        .cast::<NSWindow>();
    let w = unsafe { p.as_ref() }.ok_or("dashboard native pointer")?;
    w.setCollectionBehavior(
        Behavior::CanJoinAllSpaces
            | Behavior::CanJoinAllApplications
            | Behavior::FullScreenAuxiliary,
    );
    w.setLevel(3);
    Ok(())
}

#[cfg(test)]
mod sampling_identity_tests {
    #[test]
    fn finder_path_rejects_bundle_identifier_impersonation() {
        assert!(super::is_system_finder_path(std::path::Path::new("/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder")));
        assert!(!super::is_system_finder_path(std::path::Path::new("/Applications/Fake.app/Contents/MacOS/Finder")));
        assert!(!super::is_system_finder_path(std::path::Path::new("/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder-copy")));
    }

    use super::*;
    #[test]
    fn window_server_alpha_roundoff_keeps_opaque_window_in_catalog() {
        let opaque_roundoff = 1.0 + f64::from(f32::EPSILON);
        assert_eq!(window_alpha(opaque_roundoff), Some(1.0));
        assert_eq!(window_alpha(0.5), Some(0.5));
        for invalid in [1.0 + 2.0 * f64::from(f32::EPSILON), -f64::EPSILON, f64::NAN, f64::INFINITY] {
            assert_eq!(window_alpha(invalid), None);
        }
    }

    #[test]
    fn system_cursor_does_not_cover_a_target_or_hide_other_overlays() {
        const CURSOR: i32 = 2_147_483_630;
        let window = |id, pid, layer, x| CgWindow {
            id,
            pid,
            layer,
            launch_id: Some(format!("p{pid}")),
            onscreen: true,
            alpha: 1.,
            bounds: Rect { x, y: 0., width: 20., height: 20. },
        };
        let mut cursor = window(1, 10, CURSOR, 0.);
        cursor.launch_id = None; // The caller cannot read WindowServer's start time.
        let target = window(2, 20, 0, 0.);
        let foreign = window(3, 30, CURSOR, 30.);
        let system_overlay = window(4, 10, 25, 60.);
        let mut all = vec![cursor.clone(), target, foreign, system_overlay];
        let mut onscreen = all.clone();
        onscreen[0].bounds.x = 1.; // The cursor can move between observations.
        exclude_system_cursor(&mut all, &mut onscreen, CURSOR, |pid| pid == 10);
        let (windows, mismatch) = model::order_cg_windows(
            all.into_iter().map(|window| (window.id, window)).collect(),
            onscreen,
        );
        assert_eq!(mismatch.total(), 0);
        let snapshot = Snapshot {
            complete: true,
            displays: vec![],
            windows,
            cg_diagnostics: BTreeMap::new(),
        };
        assert_eq!(model::stable_window_at(&snapshot, &snapshot, Point { x: 5., y: 5. }).unwrap().id, 2);
        for x in [35., 65.] {
            assert_eq!(model::stable_window_at_reason(&snapshot, &snapshot, Point { x, y: 5. }), Err("front_layer_nonzero"));
        }
        assert!(!is_window_server_path(std::path::Path::new("/Applications/Fake.app/WindowServer")));
    }

    #[test]
    fn native_event_coordinates_keep_fractional_screen_position() {
        assert_eq!(global_event_point(NSPoint::new(-100.25, 40.75), 1000.), Some(Point { x: -100.25, y: 959.25 }));
        assert!(global_event_point(NSPoint::new(f64::NAN, 0.), 1000.).is_none());
    }
    #[test]
    fn reused_or_new_pid_is_not_bound_to_an_earlier_raw_catalog() {
        let mut reasons = BTreeMap::new();
        let identity = |name: &str, start| Some((name.to_owned(), start));
        assert_eq!(reconcile_identity(identity("old",90),identity("old",90),100,&mut reasons).as_deref(),Some("old"));
        assert!(reconcile_identity(identity("old",90),identity("new",101),100,&mut reasons).is_none());
        assert_eq!(reasons["process_identity_changed"],1);
        assert!(reconcile_identity(identity("new",100),identity("new",100),100,&mut reasons).is_none());
        assert_eq!(reasons["process_identity_started_during_snapshot"],1);
    }
}
