//! Native display capture and the opaque backing for the Mac screenshot preview.
use block2::RcBlock;
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use objc2::{AnyThread, MainThreadOnly};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSImage,
    NSImageScaling, NSImageView, NSView, NSWindow, NSWindowCollectionBehavior as Behavior,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSError, NSPoint, NSRect, NSSize};
use objc2_screen_capture_kit::{SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow};
use serde::{Deserialize, Serialize};
use std::{mem, sync::{Arc, Mutex}};
use tauri::WebviewWindow;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> NSRect;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayRotation(display: u32) -> f64;
    fn CGDisplayCopyDisplayMode(display: u32) -> CFTypeRef;
    fn CGDisplayModeGetPixelWidth(mode: CFTypeRef) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: CFTypeRef) -> usize;
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl Rect {
    pub fn valid(self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|n| n.is_finite() && n.abs() < 10_000_000.)
            && self.width > 0.
            && self.height > 0.
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Display {
    pub id: u32,
    pub bounds: Rect,
    pub pixel_width: usize,
    pub pixel_height: usize,
    pub rotation: f64,
}
pub(crate) fn primary_height() -> f64 {
    unsafe { CGDisplayBounds(CGMainDisplayID()) }.size.height
}

pub fn preflight() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}
pub(crate) fn rect(r: NSRect) -> Rect {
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

static CAPTURE_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
struct CaptureLease;
impl Drop for CaptureLease {
    fn drop(&mut self) {
        CAPTURE_PENDING.store(false, std::sync::atomic::Ordering::Release);
    }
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

// The cover belongs to this window's content hierarchy, including on partial
// startup failure. No process-wide retained image or second window is needed.
const FRAME_COVER_TAG: isize = 0x47304652;

// Tauri owns this content view. Borrow it only for the synchronous AppKit
// operation on the main thread. Round-tripping through NSWindow.contentView()
// while removing the cover can over-release TaoView in optimized arm64 builds.
fn overlay_content<'a>(window: &'a WebviewWindow, _main: objc2::MainThreadMarker) -> Result<&'a NSView, String> {
    let raw = window.ns_view().map_err(|_| "overlay content missing")?;
    // SAFETY: The caller is on the main thread with a live overlay. Neither
    // caller closes the window or yields to the event loop during the borrow.
    unsafe { raw.cast::<NSView>().as_ref() }.ok_or_else(|| "overlay content missing".into())
}

pub fn configure_overlay(window: &WebviewWindow, d: &Display, png: &[u8]) -> Result<(), String> {
    let main = objc2::MainThreadMarker::new().ok_or("overlay requires main thread")?;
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
    let content = overlay_content(window, main)?;
    let frame = content.bounds();
    if frame.size != NSSize::new(b.width, b.height) {
        return Err("overlay backing viewport mismatch".into());
    }
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png))
        .filter(|image| image.isValid()).ok_or("frozen backing decode failed")?;
    let cover = NSImageView::initWithFrame(NSImageView::alloc(main), frame);
    cover.setImageScaling(NSImageScaling::ScaleAxesIndependently);
    cover.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    cover.setImage(Some(&image));
    cover.setTag(FRAME_COVER_TAG);
    content.addSubview(&cover);
    native.display();
    Ok(())
}

pub fn focus_overlay(window: &WebviewWindow) -> Result<(), String> {
    let main = objc2::MainThreadMarker::new().ok_or("overlay focus requires main thread")?;
    let raw = window.ns_window().map_err(|_| "overlay window missing")?.cast::<NSWindow>();
    let native = unsafe { raw.as_ref() }.ok_or("overlay native pointer")?;
    if !native.isVisible() || !native.canBecomeKeyWindow() {
        return Err("overlay cannot receive keyboard events".into());
    }
    native.makeKeyAndOrderFront(None);
    let application = objc2_app_kit::NSApplication::sharedApplication(main);
    if !application.isActive() { application.activate(); }
    Ok(())
}

pub fn reveal_overlay_page(window: &WebviewWindow) -> Result<(), String> {
    let main = objc2::MainThreadMarker::new().ok_or("overlay requires main thread")?;
    let content = overlay_content(window, main)?;
    let cover = content.viewWithTag(FRAME_COVER_TAG)
        .ok_or("frozen backing missing")?;
    cover.removeFromSuperview();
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


pub fn token() -> Result<String, String> {
    let mut bytes = [0u8; 24];
    if unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
        return Err("session entropy unavailable".into());
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
