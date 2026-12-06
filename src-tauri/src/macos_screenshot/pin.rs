use std::{cell::RefCell, collections::HashMap, io::Cursor, sync::Arc};

use image::{ImageReader, Limits, RgbaImage};
use objc2::{
    rc::{Retained, Weak},
    runtime::AnyObject,
    sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSAlert, NSColor, NSCompositingOperation, NSCursor, NSEvent, NSEventMask, NSEventModifierFlags,
    NSGraphicsContext, NSImage, NSMenu, NSMenuItem, NSRectFillUsingOperation, NSShadow,
    NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindow,
};
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, NSString};
use tauri::{
    AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

use super::{
    choose_save_folder, copy_png, decode_edited_png, encode_png, history_shortcut, main_thread,
    native, save_png, Display, Pixels, SettingsStore, ThemePreference, MAX_EDITED_PNG, OVERLAY,
};

const PREFIX: &str = "mac-pin-";
const EDITOR_PREFIX: &str = "mac-pin-editor-";
const FAILURE: &str = "无法完成贴图操作，请重试。";
const EXPIRED: &str = "此贴图标注会话已结束。";
const SHADOW_MARGIN: f64 = 12.;
const EDGE_WIDTH: f64 = 6.;

thread_local! {
    // Only AppKit's main thread reads or writes this map. Keep the window as
    // the view's owner and avoid traversing raw window handles from completions.
    static PIN_VIEWS: RefCell<HashMap<String, Weak<PinView>>> = RefCell::new(HashMap::new());
}

#[derive(Clone)]
struct Picture {
    png: Arc<Vec<u8>>,
    pixels: Pixels,
}

impl Picture {
    fn same_size(&self, other: &Self) -> bool {
        (self.pixels.width, self.pixels.height) == (other.pixels.width, other.pixels.height)
    }

    fn native_image(&self) -> Result<Retained<NSImage>, String> {
        NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&self.png))
            .filter(|image| image.isValid())
            .ok_or_else(|| FAILURE.into())
    }

    fn transform(&self, action: Transform) -> Result<Self, String> {
        let mut reader =
            ImageReader::with_format(Cursor::new(self.png.as_slice()), image::ImageFormat::Png);
        let mut limits = Limits::default();
        limits.max_image_width = Some(self.pixels.width);
        limits.max_image_height = Some(self.pixels.height);
        limits.max_alloc = Some(512 * 1024 * 1024);
        reader.limits(limits);
        let image = reader.decode().map_err(|_| FAILURE)?.into_rgba8();
        let transformed = action.apply(&image);
        Ok(Self {
            png: Arc::new(encode_png(&transformed)?),
            pixels: Pixels {
                width: transformed.width(),
                height: transformed.height(),
                ..self.pixels
            },
        })
    }
}

#[derive(Clone, Copy)]
enum Transform {
    Left,
    Right,
    Horizontal,
    Vertical,
}

impl Transform {
    fn apply(self, image: &RgbaImage) -> RgbaImage {
        use image::imageops::{flip_horizontal, flip_vertical, rotate270, rotate90};
        match self {
            Self::Left => rotate270(image),
            Self::Right => rotate90(image),
            Self::Horizontal => flip_horizontal(image),
            Self::Vertical => flip_vertical(image),
        }
    }
}

struct Resize {
    initial: NSRect,
    mouse: NSPoint,
    edge: (i8, i8),
    zoom: f64,
    max_zoom: f64,
}

impl Resize {
    fn maximum_zoom(
        initial: NSRect,
        screen: NSRect,
        edge: (i8, i8),
        margin: f64,
        zoom: f64,
    ) -> f64 {
        let available = |direction: i8, origin: f64, size: f64, low: f64, span: f64| match direction
        {
            -1 => origin + size - low,
            1 => low + span - origin,
            _ => 2. * (origin + size / 2. - low).min(low + span - origin - size / 2.),
        };
        let space_x = available(
            edge.0,
            initial.origin.x,
            initial.size.width,
            screen.origin.x,
            screen.size.width,
        );
        let space_y = available(
            edge.1,
            initial.origin.y,
            initial.size.height,
            screen.origin.y,
            screen.size.height,
        );
        let to_scale = |space: f64, extent: f64| (space - 2. * margin) / (extent - 2. * margin);
        let fit = to_scale(space_x, initial.size.width).min(to_scale(space_y, initial.size.height));
        (zoom * fit).clamp(zoom, 8.)
    }

    fn frame(&self, mouse: NSPoint, margin: f64) -> (NSRect, f64) {
        let width = self.initial.size.width - 2. * margin;
        let height = self.initial.size.height - 2. * margin;
        let dx = (mouse.x - self.mouse.x) * f64::from(self.edge.0);
        let dy = (mouse.y - self.mouse.y) * f64::from(self.edge.1);
        let delta = match self.edge {
            (0, _) => dy / height,
            (_, 0) => dx / width,
            _ => (dx * width + dy * height) / (width * width + height * height),
        };
        let zoom = (self.zoom * (1. + delta)).clamp(0.05, self.max_zoom);
        let scale = zoom / self.zoom;
        let size = NSSize::new(width * scale + 2. * margin, height * scale + 2. * margin);
        let anchor = |edge: i8| (1. - f64::from(edge)) / 2.;
        let origin = NSPoint::new(
            self.initial.origin.x + (self.initial.size.width - size.width) * anchor(self.edge.0),
            self.initial.origin.y + (self.initial.size.height - size.height) * anchor(self.edge.1),
        );
        (NSRect::new(origin, size), zoom)
    }
}

struct Editor {
    label: String,
    typing: bool,
    committed: bool,
    monitor: Option<Retained<AnyObject>>,
}

impl Drop for Editor {
    fn drop(&mut self) {
        if let Some(monitor) = &self.monitor {
            unsafe {
                NSEvent::removeMonitor(monitor);
            }
        }
    }
}

struct PinState {
    picture: Picture,
    image: Retained<NSImage>,
    point_scale: f64,
    zoom: f64,
    shadow: bool,
    resize: Option<Resize>,
    busy: bool,
    editor: Option<Editor>,
}

impl PinState {
    fn margin(&self) -> f64 {
        if self.shadow {
            SHADOW_MARGIN
        } else {
            0.
        }
    }
}

struct PinIvars {
    app: AppHandle,
    label: String,
    state: RefCell<PinState>,
}

objc2::define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PinIvars]
    struct PinView;

    impl PinView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool { true }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let (image, shadowed, margin) = {
                let state = self.ivars().state.borrow();
                (state.image.clone(), state.shadow, state.margin())
            };
            let bounds = self.bounds();
            NSColor::clearColor().setFill();
            NSRectFillUsingOperation(bounds, NSCompositingOperation::Copy);
            let Some(context) = NSGraphicsContext::currentContext() else { return; };
            context.saveGraphicsState();
            if shadowed {
                let shadow = NSShadow::new();
                shadow.setShadowColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(0.12, 0.46, 1., 0.9)));
                shadow.setShadowBlurRadius(9.);
                shadow.setShadowOffset(NSSize::new(0., -1.));
                shadow.set();
            }
            image.drawInRect_fromRect_operation_fraction(
                self.image_bounds(margin), NSRect::ZERO, NSCompositingOperation::SourceOver, 1.,
            );
            context.restoreGraphicsState();
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) { self.update_cursor(event); }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if event.modifierFlags().contains(NSEventModifierFlags::Control) {
                let (): () = unsafe { objc2::msg_send![super(self), rightMouseDown: event] };
                return;
            }
            let Some(window) = self.window() else { return; };
            window.makeFirstResponder(Some(self));
            let edge = self.edge(event);
            if edge == (0, 0) {
                window.performWindowDragWithEvent(event);
            } else {
                let mut state = self.ivars().state.borrow_mut();
                let initial = window.frame();
                let max_zoom = window.screen().map(|screen|
                    Resize::maximum_zoom(initial, screen.visibleFrame(), edge, state.margin(), state.zoom)
                ).unwrap_or(8.);
                state.resize = Some(Resize {
                    edge, initial, mouse: NSEvent::mouseLocation(), zoom: state.zoom, max_zoom,
                });
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _event: &NSEvent) {
            let Some(window) = self.window() else { return; };
            let frame = {
                let mut state = self.ivars().state.borrow_mut();
                let Some(resize) = &state.resize else { return; };
                let (frame, zoom) = resize.frame(NSEvent::mouseLocation(), state.margin());
                state.zoom = zoom;
                frame
            };
            window.setFrame_display(frame, false);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) { self.ivars().state.borrow_mut().resize = None; }

        #[unsafe(method_id(menuForEvent:))]
        fn contextual_menu(&self, _event: &NSEvent) -> Option<Retained<NSMenu>> {
            Some(self.menu())
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            let modifiers = NSEventModifierFlags::Command | NSEventModifierFlags::Control
                | NSEventModifierFlags::Option | NSEventModifierFlags::Shift;
            if event.keyCode() == 53 && !event.modifierFlags().intersects(modifiers) {
                if let Some(window) = self.window().filter(|window| !event.isARepeat() && window.isKeyWindow()) {
                    window.close();
                }
            } else {
                let (): () = unsafe { objc2::msg_send![super(self), keyDown: event] };
            }
        }

        #[unsafe(method(performPinAction:))]
        fn perform_pin_action(&self, item: &NSMenuItem) {
            if let Err(error) = self.perform(item.tag()) { self.report_error(&error); }
        }
    }
);

impl PinView {
    fn image_bounds(&self, margin: f64) -> NSRect {
        let bounds = self.bounds();
        NSRect::new(
            NSPoint::new(margin, margin),
            NSSize::new(
                (bounds.size.width - 2. * margin).max(0.),
                (bounds.size.height - 2. * margin).max(0.),
            ),
        )
    }

    fn edge(&self, event: &NSEvent) -> (i8, i8) {
        let p = self.convertPoint_fromView(event.locationInWindow(), None);
        let rect = self.image_bounds(self.ivars().state.borrow().margin());
        let axis = |point: f64, start: f64, length: f64| {
            let band = EDGE_WIDTH.min(length / 3.);
            if point <= start + band {
                -1
            } else if point >= start + length - band {
                1
            } else {
                0
            }
        };
        (
            axis(p.x, rect.origin.x, rect.size.width),
            axis(p.y, rect.origin.y, rect.size.height),
        )
    }

    fn update_cursor(&self, event: &NSEvent) {
        use objc2_app_kit::{
            NSCursorFrameResizeDirections as Directions, NSCursorFrameResizePosition as Position,
        };
        let position = match self.edge(event) {
            (-1, 1) => Position::TopLeft,
            (0, 1) => Position::Top,
            (1, 1) => Position::TopRight,
            (-1, 0) => Position::Left,
            (1, 0) => Position::Right,
            (-1, -1) => Position::BottomLeft,
            (0, -1) => Position::Bottom,
            (1, -1) => Position::BottomRight,
            _ => {
                NSCursor::arrowCursor().set();
                return;
            }
        };
        NSCursor::frameResizeCursorFromPosition_inDirections(position, Directions::All).set();
    }

    fn install_tracking(&self) {
        // InVisibleRect follows the view as AppKit resizes it. A single
        // tracking area is sufficient for the lifetime of this view.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                NSTrackingAreaOptions::MouseMoved
                    | NSTrackingAreaOptions::ActiveAlways
                    | NSTrackingAreaOptions::InVisibleRect,
                Some(self),
                None,
            )
        };
        self.addTrackingArea(&area);
    }

    fn menu_item(&self, title: &str, action: Option<isize>, enabled: bool) -> Retained<NSMenuItem> {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.mtm()),
                &NSString::from_str(title),
                action.map(|_| sel!(performPinAction:)),
                &NSString::from_str(""),
            )
        };
        if let Some(tag) = action {
            item.setTag(tag);
            unsafe {
                item.setTarget(Some(self));
            }
        }
        item.setEnabled(enabled);
        item
    }

    fn menu(&self) -> Retained<NSMenu> {
        let (shadow, zoom, enabled) = {
            let state = self.ivars().state.borrow();
            (
                state.shadow,
                state.zoom,
                !state.busy && state.editor.is_none(),
            )
        };
        let menu = NSMenu::new(self.mtm());
        menu.setAutoenablesItems(false);
        menu.addItem(&self.menu_item("复制图像并关闭", Some(1), enabled));
        let item = self.menu_item("窗口阴影", Some(2), enabled);
        item.setState(if shadow { 1 } else { 0 });
        menu.addItem(&item);
        menu.addItem(&self.menu_item("标注", Some(3), enabled));

        let rotate = NSMenu::new(self.mtm());
        rotate.setAutoenablesItems(false);
        for (label, tag) in [
            ("向左旋转 90°", 10),
            ("向右旋转 90°", 11),
            ("水平翻转", 12),
            ("垂直翻转", 13),
        ] {
            rotate.addItem(&self.menu_item(label, Some(tag), enabled));
        }
        let rotation = self.menu_item("旋转", None, enabled);
        rotation.setSubmenu(Some(&rotate));
        menu.addItem(&rotation);

        let scales = NSMenu::new(self.mtm());
        scales.setAutoenablesItems(false);
        for percent in [25, 50, 100, 200] {
            let item = self.menu_item(&format!("{percent}%"), Some(1000 + percent), enabled);
            if (zoom * 100. - percent as f64).abs() < 0.05 {
                item.setState(1);
            }
            scales.addItem(&item);
        }
        scales.addItem(&NSMenuItem::separatorItem(self.mtm()));
        let current = format!("{:.1}", zoom * 100.);
        let current = current.trim_end_matches(".0");
        scales.addItem(&self.menu_item(&format!("当前比例 {current}%"), None, false));
        let scale = self.menu_item("缩放", None, enabled);
        scale.setSubmenu(Some(&scales));
        menu.addItem(&scale);
        menu.addItem(&self.menu_item("保存…", Some(4), enabled));
        menu.addItem(&NSMenuItem::separatorItem(self.mtm()));
        menu.addItem(&self.menu_item("关闭", Some(5), true));
        menu
    }

    fn perform(&self, action: isize) -> Result<(), String> {
        let window = self.window().ok_or(FAILURE)?;
        if action == 5 {
            window.close();
            return Ok(());
        }
        if self.ivars().state.borrow().busy {
            return Ok(());
        }
        match action {
            1 => {
                let picture = self.ivars().state.borrow().picture.clone();
                copy_png(&picture.png)?;
                window.close();
            }
            2 => {
                let old_margin = {
                    let mut state = self.ivars().state.borrow_mut();
                    let margin = state.margin();
                    state.shadow = !state.shadow;
                    margin
                };
                self.adjust_frame(old_margin);
            }
            3 => self.edit(&window)?,
            4 => self.save(&window)?,
            10..=13 => self.rotate(
                [
                    Transform::Left,
                    Transform::Right,
                    Transform::Horizontal,
                    Transform::Vertical,
                ][(action - 10) as usize],
            ),
            1025 | 1050 | 1100 | 1200 => {
                let margin = {
                    let mut state = self.ivars().state.borrow_mut();
                    state.zoom = (action - 1000) as f64 / 100.;
                    state.margin()
                };
                self.adjust_frame(margin);
            }
            _ => return Err(FAILURE.into()),
        }
        Ok(())
    }

    fn adjust_frame(&self, previous_margin: f64) {
        let Some(window) = self.window() else {
            return;
        };
        let frame = window.frame();
        let (size, margin) = {
            let state = self.ivars().state.borrow();
            let margin = state.margin();
            let scale = state.point_scale * state.zoom;
            (
                NSSize::new(
                    f64::from(state.picture.pixels.width) * scale + 2. * margin,
                    f64::from(state.picture.pixels.height) * scale + 2. * margin,
                ),
                margin,
            )
        };
        let top = frame.origin.y + frame.size.height - previous_margin + margin;
        let next = NSRect::new(
            NSPoint::new(frame.origin.x + previous_margin - margin, top - size.height),
            size,
        );
        if next != frame {
            window.setFrame_display(next, false);
        }
        self.setNeedsDisplay(true);
    }

    fn set_picture(&self, picture: Picture) -> Result<(), String> {
        let image = picture.native_image()?;
        let (resize, margin) = {
            let mut state = self.ivars().state.borrow_mut();
            let resize = !state.picture.same_size(&picture);
            state.image = image;
            state.picture = picture;
            (resize, state.margin())
        };
        if resize {
            self.adjust_frame(margin);
        } else {
            self.setNeedsDisplay(true);
        }
        Ok(())
    }

    fn report_error(&self, message: &str) {
        if let Some(window) = self.window() {
            let alert = NSAlert::new(self.mtm());
            alert.setMessageText(&NSString::from_str(message));
            alert.beginSheetModalForWindow_completionHandler(&window, None);
        }
    }

    fn rotate(&self, action: Transform) {
        let picture = {
            let mut state = self.ivars().state.borrow_mut();
            state.busy = true;
            state.picture.clone()
        };
        let app = self.ivars().app.clone();
        let label = self.ivars().label.clone();
        tauri::async_runtime::spawn(async move {
            let result = tauri::async_runtime::spawn_blocking(move || picture.transform(action))
                .await
                .unwrap_or_else(|_| Err(FAILURE.into()));
            let _ = main_thread(&app, move |app| {
                if let Some(view) = pin_view(&app, &label) {
                    let update = result.and_then(|picture| view.set_picture(picture));
                    view.ivars().state.borrow_mut().busy = false;
                    if let Err(error) = update {
                        view.report_error(&error);
                    }
                }
            })
            .await;
        });
    }

    fn save(&self, parent: &NSWindow) -> Result<(), String> {
        let receive = choose_save_folder(parent)?;
        let picture = {
            let mut state = self.ivars().state.borrow_mut();
            state.busy = true;
            state.picture.clone()
        };
        let app = self.ivars().app.clone();
        let label = self.ivars().label.clone();
        tauri::async_runtime::spawn(async move {
            let result = match receive.await {
                Ok(Ok(Some(directory))) => tauri::async_runtime::spawn_blocking(move || {
                    save_png(&directory, &picture.png, || Ok(()))
                        .map(|_| ())
                        .map_err(|_| "无法将贴图保存到选定文件夹，请检查访问权限。")
                })
                .await
                .unwrap_or(Err("无法保存贴图。")),
                Ok(Ok(None)) => Ok(()),
                Ok(Err(error)) => Err(error),
                Err(_) => Err("无法选择保存文件夹。"),
            };
            let _ = main_thread(&app, move |app| {
                if let Some(view) = pin_view(&app, &label) {
                    view.ivars().state.borrow_mut().busy = false;
                    if let Err(error) = result {
                        view.report_error(error);
                    }
                }
            })
            .await;
        });
        Ok(())
    }

    fn edit(&self, parent: &NSWindow) -> Result<(), String> {
        let ivars = self.ivars();
        let token = ivars.label.strip_prefix(PREFIX).ok_or(FAILURE)?;
        let nonce = native::token().map_err(|_| FAILURE)?;
        let label = format!("{EDITOR_PREFIX}{token}-{nonce}");
        let visible = parent.screen().ok_or(FAILURE)?.visibleFrame();
        let window = WebviewWindowBuilder::new(&ivars.app, &label, WebviewUrl::App(OVERLAY.into()))
            .title("贴图标注")
            .always_on_top(true)
            .focused(true)
            .visible(false)
            .resizable(false)
            .inner_size(
                (visible.size.width - 48.).min(1250.),
                (visible.size.height - 48.).min(900.),
            )
            .build()
            .map_err(|_| "无法打开贴图标注。")?;
        if let Ok(raw) = window.ns_window() {
            if let Some(window) = unsafe { raw.cast::<NSWindow>().as_ref() } {
                let size = window.frame().size;
                window.setFrameTopLeftPoint(NSPoint::new(
                    visible.origin.x + (visible.size.width - size.width) / 2.,
                    visible.origin.y + (visible.size.height + size.height) / 2.,
                ));
            }
        }
        ivars.state.borrow_mut().editor = Some(Editor {
            monitor: install_history_monitor(&ivars.app, &label),
            label: label.clone(),
            typing: false,
            committed: false,
        });

        let app = ivars.app.clone();
        let pin_label = ivars.label.clone();
        window.on_window_event(move |event| {
            if !matches!(event, WindowEvent::Destroyed) {
                return;
            }
            if let Some(view) = pin_view(&app, &pin_label) {
                let editor = {
                    let mut state = view.ivars().state.borrow_mut();
                    if state
                        .editor
                        .as_ref()
                        .is_some_and(|editor| editor.label == label)
                    {
                        state.editor.take()
                    } else {
                        None
                    }
                };
                if editor.is_some() {
                    drop(editor);
                    if let Some(window) = view.window() {
                        window.makeKeyAndOrderFront(None);
                    }
                }
            }
        });
        if window.show().and_then(|()| window.set_focus()).is_err() {
            let _ = window.destroy();
            return Err("无法显示贴图标注。".into());
        }
        parent.orderOut(None);
        Ok(())
    }
}

fn pin_view(app: &AppHandle, label: &str) -> Option<Retained<PinView>> {
    app.get_window(label)?;
    PIN_VIEWS
        .with_borrow(|views| views.get(label)?.load())
        .filter(|view| view.window().is_some())
}

fn editor_view(app: &AppHandle, label: &str) -> Result<Retained<PinView>, String> {
    let (pin_id, _) = label
        .strip_prefix(EDITOR_PREFIX)
        .and_then(|suffix| suffix.split_once('-'))
        .ok_or(EXPIRED)?;
    let view = pin_view(app, &format!("{PREFIX}{pin_id}")).ok_or(EXPIRED)?;
    let matches = view
        .ivars()
        .state
        .borrow()
        .editor
        .as_ref()
        .is_some_and(|editor| editor.label == label && !editor.committed);
    if !matches || app.get_webview_window(label).is_none() {
        return Err(EXPIRED.into());
    }
    Ok(view)
}

fn install_history_monitor(app: &AppHandle, label: &str) -> Option<Retained<AnyObject>> {
    let app = app.clone();
    let label = label.to_owned();
    let block = block2::RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let e = unsafe { event.as_ref() };
        let Some(main) = MainThreadMarker::new() else {
            return event.as_ptr();
        };
        let Some(window) = app.get_webview_window(&label) else {
            return event.as_ptr();
        };
        let target = e
            .window(main)
            .map(|window| Retained::as_ptr(&window) as usize);
        if target.is_none() || window.ns_window().ok().map(|p| p as usize) != target {
            return event.as_ptr();
        }
        let Some(redo) = e
            .charactersIgnoringModifiers()
            .and_then(|characters| history_shortcut(&characters.to_string(), e.modifierFlags()))
        else {
            return event.as_ptr();
        };
        let Ok(view) = editor_view(&app, &label) else {
            return event.as_ptr();
        };
        let typing = view
            .ivars()
            .state
            .borrow()
            .editor
            .as_ref()
            .is_some_and(|editor| editor.typing);
        if !typing
            && (e.isARepeat()
                || window
                    .emit_to(
                        tauri::EventTarget::webview_window(&label),
                        "mac-shot://history",
                        redo,
                    )
                    .is_ok())
        {
            return std::ptr::null_mut();
        }
        event.as_ptr()
    });
    unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &block) }
}

pub(super) fn show(
    app: &AppHandle,
    png: Vec<u8>,
    display: &Display,
    pixels: Pixels,
) -> Result<(), String> {
    let main = MainThreadMarker::new().ok_or(FAILURE)?;
    if app
        .windows()
        .keys()
        .filter(|label| label.starts_with(PREFIX) && !label.starts_with(EDITOR_PREFIX))
        .count()
        >= 8
    {
        return Err("贴图已达到上限，请先关闭一张。".into());
    }
    let picture = Picture {
        png: Arc::new(png),
        pixels,
    };
    let image = picture.native_image()?;
    let sx = display.bounds.width / display.pixel_width as f64;
    let sy = display.bounds.height / display.pixel_height as f64;
    let label = format!("{PREFIX}{}", native::token().map_err(|_| FAILURE)?);
    let window = tauri::window::WindowBuilder::new(app, &label)
        .title("UiPilot 贴图")
        .visible(false)
        .decorations(false)
        .resizable(false)
        .minimizable(false)
        .inner_size(
            f64::from(pixels.width) * sx + 2. * SHADOW_MARGIN,
            f64::from(pixels.height) * sx + 2. * SHADOW_MARGIN,
        )
        .always_on_top(true)
        .build()
        .map_err(|_| FAILURE)?;
    let result = (|| {
        let raw = window.ns_window().map_err(|_| FAILURE)?.cast::<NSWindow>();
        let native_window = unsafe { raw.as_ref() }.ok_or(FAILURE)?;
        let content = native_window.contentView().ok_or(FAILURE)?;
        native_window.setOpaque(false);
        native_window.setBackgroundColor(Some(&NSColor::clearColor()));
        native_window.setHasShadow(false);
        native_window.setAcceptsMouseMovedEvents(true);
        let view = PinView::alloc(main).set_ivars(PinIvars {
            app: app.clone(),
            label: label.clone(),
            state: RefCell::new(PinState {
                picture,
                image,
                point_scale: sx,
                zoom: 1.,
                shadow: true,
                resize: None,
                busy: false,
                editor: None,
            }),
        });
        let view: Retained<PinView> =
            unsafe { objc2::msg_send![super(view), initWithFrame: content.bounds()] };
        native_window.setContentView(Some(&view));
        view.install_tracking();
        PIN_VIEWS.with_borrow_mut(|views| views.insert(label.clone(), Weak::new(&view)));
        let closed = label.clone();
        window.on_window_event(move |event| {
            if matches!(event, WindowEvent::Destroyed) {
                PIN_VIEWS.with_borrow_mut(|views| views.remove(&closed));
            }
        });
        native_window.makeFirstResponder(Some(&view));
        native_window.setFrameTopLeftPoint(NSPoint::new(
            display.bounds.x + f64::from(pixels.x) * sx - SHADOW_MARGIN,
            native::primary_height() - display.bounds.y - f64::from(pixels.y) * sy + SHADOW_MARGIN,
        ));
        window.show().map_err(|_| FAILURE)
    })();
    if result.is_err() {
        PIN_VIEWS.with_borrow_mut(|views| views.remove(&label));
        let _ = window.destroy();
    }
    result.map_err(str::to_owned)
}

#[tauri::command]
pub(crate) async fn mac_pin_edit_theme(window: WebviewWindow) -> Result<ThemePreference, String> {
    let label = window.label().to_owned();
    main_thread(window.app_handle(), move |app| {
        editor_view(&app, &label)?;
        Ok(app.state::<SettingsStore>().snapshot().theme)
    })
    .await?
}

#[tauri::command]
pub(crate) async fn mac_pin_edit_frame(
    window: WebviewWindow,
) -> Result<tauri::ipc::Response, String> {
    let label = window.label().to_owned();
    let png = main_thread(window.app_handle(), move |app| {
        let view = editor_view(&app, &label)?;
        let png = view.ivars().state.borrow().picture.png.clone();
        Ok::<_, String>(png)
    })
    .await??;
    Ok(tauri::ipc::Response::new(png.as_ref().clone()))
}

#[tauri::command]
pub(crate) async fn mac_pin_edit_typing(window: WebviewWindow, active: bool) -> Result<(), String> {
    let label = window.label().to_owned();
    main_thread(window.app_handle(), move |app| {
        let view = editor_view(&app, &label)?;
        let mut state = view.ivars().state.borrow_mut();
        state.editor.as_mut().ok_or(EXPIRED)?.typing = active;
        Ok(())
    })
    .await?
}

#[tauri::command]
pub(crate) async fn mac_pin_edit_apply(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err(FAILURE.into());
    };
    if bytes.is_empty() || bytes.len() > MAX_EDITED_PNG {
        return Err(FAILURE.into());
    }
    let label = window.label().to_owned();
    let owner = label.clone();
    let pixels = main_thread(window.app_handle(), move |app| {
        let view = editor_view(&app, &owner)?;
        let pixels = view.ivars().state.borrow().picture.pixels;
        Ok::<_, String>(pixels)
    })
    .await??;
    let bytes = bytes.clone();
    let png = tauri::async_runtime::spawn_blocking(move || decode_edited_png(&bytes, pixels))
        .await
        .map_err(|_| FAILURE)??;
    main_thread(window.app_handle(), move |app| {
        let view = editor_view(&app, &label)?;
        view.set_picture(Picture {
            pixels,
            png: Arc::new(png),
        })?;
        view.ivars()
            .state
            .borrow_mut()
            .editor
            .as_mut()
            .ok_or(EXPIRED)?
            .committed = true;
        let result = app.get_webview_window(&label).ok_or(EXPIRED)?.destroy();
        if result.is_err() {
            if let Some(editor) = view.ivars().state.borrow_mut().editor.as_mut() {
                editor.committed = false;
            }
        }
        result.map_err(|_| FAILURE.into())
    })
    .await?
}

#[tauri::command]
pub(crate) async fn mac_pin_edit_cancel(window: WebviewWindow) -> Result<(), String> {
    let label = window.label().to_owned();
    main_thread(window.app_handle(), move |app| {
        editor_view(&app, &label)?;
        app.get_webview_window(&label)
            .ok_or(EXPIRED)?
            .destroy()
            .map_err(|_| FAILURE.into())
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn rotates_and_flips_actual_pixels_without_resampling() {
        let original = RgbaImage::from_fn(3, 2, |x, y| Rgba([((y * 3) + x) as u8, 0, 0, 255]));
        let values = |image: RgbaImage| image.pixels().map(|p| p.0[0]).collect::<Vec<_>>();
        let right = Transform::Right.apply(&original);
        assert_eq!(right.dimensions(), (2, 3));
        assert_eq!(values(right), [3, 0, 4, 1, 5, 2]);
        assert_eq!(values(Transform::Left.apply(&original)), [2, 5, 1, 4, 0, 3]);
        assert_eq!(
            values(Transform::Horizontal.apply(&original)),
            [2, 1, 0, 5, 4, 3]
        );
        assert_eq!(
            values(Transform::Vertical.apply(&original)),
            [3, 4, 5, 0, 1, 2]
        );
    }

    #[test]
    fn repeated_horizontal_flips_keep_the_same_window_geometry_and_restore_the_original_pixels() {
        let original = RgbaImage::from_fn(11, 7, |x, y| Rgba([(y * 11 + x) as u8, 20, 30, 255]));
        let start = Picture {
            png: Arc::new(encode_png(&original).unwrap()),
            pixels: Pixels {
                x: 53,
                y: 11,
                width: 11,
                height: 7,
            },
        };
        let mut current = start.clone();
        for _ in 0..40 {
            let next = current.transform(Transform::Horizontal).unwrap();
            assert!(current.same_size(&next));
            assert_ne!(current.png, next.png);
            current = next;
        }
        assert_eq!(current.png, start.png);
        assert!(!current.same_size(&current.transform(Transform::Left).unwrap()));
    }

    #[test]
    fn edge_resize_preserves_image_ratio_and_keeps_the_opposite_edge_fixed() {
        let margin = 12.;
        let initial = NSRect::new(NSPoint::new(10., 20.), NSSize::new(224., 124.));
        let resize = Resize {
            initial,
            mouse: NSPoint::ZERO,
            edge: (1, 0),
            zoom: 1.,
            max_zoom: 2.5,
        };
        let (frame, zoom) = resize.frame(NSPoint::new(200., 0.), margin);
        assert_eq!(zoom, 2.);
        assert_eq!(
            frame,
            NSRect::new(NSPoint::new(10., -30.), NSSize::new(424., 224.))
        );
        let (clamped, zoom) = resize.frame(NSPoint::new(2000., 0.), margin);
        assert_eq!(zoom, 2.5);
        assert_eq!(
            (clamped.size.width - 2. * margin) / (clamped.size.height - 2. * margin),
            2.
        );
    }

    #[test]
    fn edge_drag_limits_expansion_to_the_space_between_the_anchor_and_screen() {
        let screen = NSRect::new(NSPoint::new(0., 0.), NSSize::new(400., 300.));
        let initial = NSRect::new(NSPoint::new(200., 50.), NSSize::new(100., 50.));
        assert_eq!(Resize::maximum_zoom(initial, screen, (1, 0), 0., 1.), 2.);
        assert_eq!(Resize::maximum_zoom(initial, screen, (-1, 0), 0., 1.), 3.);
    }

    #[test]
    fn corner_resize_preserves_the_opposite_corner_with_nonuniform_motion() {
        let initial = NSRect::new(NSPoint::new(40., 80.), NSSize::new(160., 80.));
        let resize = Resize {
            initial,
            mouse: NSPoint::ZERO,
            edge: (-1, -1),
            zoom: 1.,
            max_zoom: 8.,
        };
        let (frame, zoom) = resize.frame(NSPoint::new(-80., 0.), 0.);
        assert_eq!(zoom, 1.4);
        assert_eq!(frame.size.width / frame.size.height, 2.);
        assert_eq!(frame.origin.x + frame.size.width, 200.);
        assert_eq!(frame.origin.y + frame.size.height, 160.);
    }
}
