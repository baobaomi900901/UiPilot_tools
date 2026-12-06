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
use objc2_quartz_core::{CALayer, CATransaction};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Rect, Webview, WebviewBuilder,
    WebviewUrl, WindowEvent,
};

use super::{
    choose_save_folder, copy_png, decode_edited_png, encode_png, history_shortcut, main_thread,
    native, save_png, Display, Pixels, Region, SettingsStore, ThemePreference, MAX_EDITED_PNG,
    OVERLAY,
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

const TOOLBAR_WIDTH: f64 = 344.;
const TOOLBAR_HEIGHT: f64 = 86.;
const SIZE_BADGE_BAND: f64 = 36.;
const SIZE_BADGE_SIDE: f64 = 132.;
const EDITOR_LOAD_ERROR: &str = "无法加载贴图标注工具栏，请重试。";

#[derive(Clone, Copy)]
struct EditorLayout {
    frame: NSRect,
    image: Region,
    toolbar: Region,
    margin: f64,
}

impl EditorLayout {
    fn new(original: NSRect, visible: NSRect, margin: f64) -> Self {
        let image_left = original.origin.x + margin;
        let image_bottom = original.origin.y + margin;
        let image_width = (original.size.width - 2. * margin).max(1.);
        let image_height = (original.size.height - 2. * margin).max(1.);
        let image_right = image_left + image_width;
        let image_top = image_bottom + image_height;
        let screen_left = visible.origin.x + margin;
        let screen_right = visible.origin.x + visible.size.width - margin;
        let width = image_width.max(TOOLBAR_WIDTH);
        let mut left = (image_right - width).max(screen_left).min(image_left);
        let mut right = left + width;
        let room_below = (image_bottom - visible.origin.y - margin).max(0.);
        let room_above = (visible.origin.y + visible.size.height - margin - image_top).max(0.);
        let band_above = room_above.min(SIZE_BADGE_BAND);
        let band_below = room_below.min(SIZE_BADGE_BAND);
        let above = room_below < TOOLBAR_HEIGHT && room_above >= TOOLBAR_HEIGHT;
        let outside_band = if above { band_below } else { band_above };
        let side_space = if outside_band < SIZE_BADGE_BAND {
            (SIZE_BADGE_BAND - image_height).max(0.)
        } else {
            0.
        };
        let (top, bottom, toolbar_top) = if above {
            let top = image_top + (TOOLBAR_HEIGHT + side_space).min(room_above);
            (top, image_bottom - band_below, top)
        } else if room_below >= TOOLBAR_HEIGHT {
            let extension = (TOOLBAR_HEIGHT + side_space).min(room_below);
            (
                image_top + band_above,
                image_bottom - extension,
                image_bottom + TOOLBAR_HEIGHT - extension,
            )
        } else {
            (
                image_top + band_above,
                image_bottom - band_below,
                (image_bottom + TOOLBAR_HEIGHT).min(image_top),
            )
        };
        if outside_band < SIZE_BADGE_BAND {
            // At a display edge, expose an outside side position without moving the image.
            if image_left - screen_left >= SIZE_BADGE_SIDE {
                left = left.min(image_left - SIZE_BADGE_SIDE);
            } else if screen_right - image_right >= SIZE_BADGE_SIDE {
                right = right.max(image_right + SIZE_BADGE_SIDE);
            }
        }
        let width = right - left;
        let height = top - bottom;
        let image_y = top - image_top;
        let toolbar_y = top - toolbar_top;
        let image_x = image_left - left;
        Self {
            frame: NSRect::new(
                NSPoint::new(left - margin, bottom - margin),
                NSSize::new(width + 2. * margin, height + 2. * margin),
            ),
            image: Region {
                left: image_x,
                top: image_y,
                right: image_x + image_width,
                bottom: image_y + image_height,
            },
            toolbar: Region {
                left: 0.,
                right: width,
                top: toolbar_y,
                bottom: toolbar_y + TOOLBAR_HEIGHT,
            },
            margin,
        }
    }

    fn webview_size(self) -> LogicalSize<f64> {
        LogicalSize::new(
            self.frame.size.width - 2. * self.margin,
            self.frame.size.height - 2. * self.margin,
        )
    }

    fn webview_bounds(self) -> Rect {
        Rect {
            position: LogicalPosition::new(self.margin, self.margin).into(),
            size: self.webview_size().into(),
        }
    }

    fn image_in_window(self) -> NSRect {
        let image = self.image;
        NSRect::new(
            NSPoint::new(
                self.margin + image.left,
                self.frame.size.height - self.margin - image.bottom,
            ),
            NSSize::new(image.right - image.left, image.bottom - image.top),
        )
    }
}

#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditorChrome {
    toolbar: Option<Region>,
    size: Option<Region>,
    status: Option<Region>,
}

fn chrome_rect(rect: Region, width: f64, height: f64, flipped: bool) -> Option<NSRect> {
    if ![rect.left, rect.top, rect.right, rect.bottom]
        .into_iter()
        .all(f64::is_finite)
    {
        return None;
    }
    let left = rect.left.clamp(0., width);
    let right = rect.right.clamp(left, width);
    let top = rect.top.clamp(0., height);
    let bottom = rect.bottom.clamp(top, height);
    (right > left && bottom > top).then(|| {
        NSRect::new(
            NSPoint::new(left, if flipped { top } else { height - bottom }),
            NSSize::new(right - left, bottom - top),
        )
    })
}

fn editor_mask(layout: EditorLayout, chrome: EditorChrome, flipped: bool) -> Retained<CALayer> {
    let size = layout.webview_size();
    let mask = CALayer::new();
    let opaque = NSColor::blackColor().CGColor();
    mask.setFrame(NSRect::new(
        NSPoint::ZERO,
        NSSize::new(size.width, size.height),
    ));
    // The mask shares the backing layer's space. chrome_rect already converts
    // DOM coordinates to that space, so leave the mask's geometry unflipped.
    for (rect, radius) in [
        (Some(layout.image), 0.),
        (chrome.toolbar, 6.),
        (chrome.size, 6.),
        (chrome.status, 6.),
    ] {
        if let Some(frame) =
            rect.and_then(|rect| chrome_rect(rect, size.width, size.height, flipped))
        {
            let tile = CALayer::new();
            tile.setFrame(frame);
            tile.setBackgroundColor(Some(&opaque));
            tile.setCornerRadius(radius);
            mask.addSublayer(&tile);
        }
    }
    mask
}

fn clip_editor(child: &Webview, layout: EditorLayout, chrome: EditorChrome) -> Result<(), String> {
    child
        .with_webview(move |handle| {
            let Some(view) = (unsafe { handle.inner().cast::<NSView>().as_ref() }) else {
                return;
            };
            view.setWantsLayer(true);
            let Some(backing) = view.layer() else {
                return;
            };
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            let mask = editor_mask(layout, chrome, backing.isGeometryFlipped());
            // A new, unattached layer is used solely as the alpha mask.
            unsafe {
                backing.setMask(Some(&mask));
            }
            CATransaction::commit();
        })
        .map_err(|_| EDITOR_LOAD_ERROR.into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorPhase {
    Loading,
    Ready,
    Writing,
}

struct Editor {
    label: String,
    original: NSRect,
    layout: EditorLayout,
    phase: EditorPhase,
    typing: bool,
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
            let (image, shadowed, margin, editing_layout) = {
                let state = self.ivars().state.borrow();
                let layout = state.editor.as_ref()
                    .filter(|editor| editor.phase != EditorPhase::Loading)
                    .map(|editor| editor.layout);
                (state.image.clone(), state.shadow, state.margin(), layout)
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
                editing_layout.map_or_else(|| self.image_bounds(margin), EditorLayout::image_in_window),
                NSRect::ZERO, NSCompositingOperation::SourceOver, 1.,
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
            if self.ivars().state.borrow().editor.is_some() { return; }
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
                    let editor = self.ivars().state.borrow().editor.as_ref().map(|editor| (editor.label.clone(), editor.phase));
                    match editor {
                        Some((label, phase)) if phase != EditorPhase::Writing => {
                            if let Err(error) = self.finish_editor(&label) { self.report_error(&error); }
                        }
                        Some(_) => {}
                        None => window.close(),
                    }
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
        let pin = ivars.label.clone();
        let token = pin.strip_prefix(PREFIX).ok_or(FAILURE)?;
        let nonce = native::token().map_err(|_| FAILURE)?;
        let label = format!("{EDITOR_PREFIX}{token}-{nonce}");
        let visible = parent.screen().ok_or(FAILURE)?.visibleFrame();
        let original = parent.frame();
        let margin = ivars.state.borrow().margin();
        let layout = EditorLayout::new(original, visible, margin);
        let window = ivars.app.get_window(&pin).ok_or(EXPIRED)?;
        ivars.state.borrow_mut().editor = Some(Editor {
            label: label.clone(),
            original,
            layout,
            phase: EditorPhase::Loading,
            typing: false,
            monitor: install_history_monitor(&ivars.app, &label),
        });

        let app = ivars.app.clone();
        tauri::async_runtime::spawn(async move {
            let child_label = label.clone();
            // Construct the child on AppKit's queue. Its initial frame is outside
            // the parent so a failed load leaves the original image visible.
            let viewport = layout.webview_size();
            let created = tauri::async_runtime::spawn_blocking(move || {
                window.add_child(
                    WebviewBuilder::new(&child_label, WebviewUrl::App(OVERLAY.into()))
                        .focused(false),
                    LogicalPosition::new(-viewport.width - 2., -viewport.height - 2.),
                    viewport,
                )
            })
            .await;
            if matches!(created, Ok(Ok(_))) {
                tokio::time::sleep(std::time::Duration::from_secs(8)).await;
            }
            let _ = main_thread(&app, move |app| {
                if let Some(view) = pin_view(&app, &pin) {
                    let loading =
                        view.ivars()
                            .state
                            .borrow()
                            .editor
                            .as_ref()
                            .is_some_and(|editor| {
                                editor.label == label && editor.phase == EditorPhase::Loading
                            });
                    if loading {
                        view.fail_editor(&label);
                    }
                }
                // A canceled session may have been retired while add_child
                // was in flight. Close its specific child after attachment.
                if editor_view(&app, &label).is_err() {
                    if let Some(child) = app.get_webview(&label) {
                        let _ = child.close();
                    }
                }
            })
            .await;
        });
        Ok(())
    }

    fn fail_editor(&self, label: &str) {
        let _ = self.finish_editor(label);
        self.report_error(EDITOR_LOAD_ERROR);
    }

    fn finish_editor(&self, label: &str) -> Result<(), String> {
        let ivars = self.ivars();
        let original = ivars
            .state
            .borrow()
            .editor
            .as_ref()
            .filter(|editor| editor.label == label)
            .ok_or(EXPIRED)?
            .original;
        if let Some(child) = ivars.app.get_webview(label) {
            child.close().map_err(|_| FAILURE)?;
        }
        let editor = ivars.state.borrow_mut().editor.take();
        drop(editor);
        if let Some(parent) = self.window() {
            if parent.frame() != original {
                parent.setFrame_display(original, false);
            }
            parent.makeFirstResponder(Some(self));
        }
        self.setNeedsDisplay(true);
        Ok(())
    }
}

fn pin_view(app: &AppHandle, label: &str) -> Option<Retained<PinView>> {
    app.get_window(label)?;
    PIN_VIEWS
        .with_borrow(|views| views.get(label)?.load())
        .filter(|view| view.window().is_some())
}

fn editor_pin_id(label: &str) -> Option<&str> {
    let (pin_id, nonce) = label.strip_prefix(EDITOR_PREFIX)?.split_once('-')?;
    let is_token =
        |part: &str| part.len() == 48 && part.bytes().all(|byte| byte.is_ascii_hexdigit());
    (is_token(pin_id) && is_token(nonce)).then_some(pin_id)
}

pub(crate) fn editor_belongs_to(label: &str, parent: &str) -> bool {
    editor_pin_id(label).is_some_and(|id| parent.strip_prefix(PREFIX) == Some(id))
}

fn editor_view(app: &AppHandle, label: &str) -> Result<Retained<PinView>, String> {
    let child = app.get_webview(label).ok_or(EXPIRED)?;
    let parent = child.window();
    if !editor_belongs_to(label, parent.label()) {
        return Err(EXPIRED.into());
    }
    let view = pin_view(app, parent.label()).ok_or(EXPIRED)?;
    let matches = view
        .ivars()
        .state
        .borrow()
        .editor
        .as_ref()
        .is_some_and(|editor| editor.label == label);
    if !matches {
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
        let Ok(view) = editor_view(&app, &label) else {
            return event.as_ptr();
        };
        let (Some(parent), Some(target)) = (view.window(), e.window(main)) else {
            return event.as_ptr();
        };
        if Retained::as_ptr(&parent) != Retained::as_ptr(&target) {
            return event.as_ptr();
        }
        let Some(redo) = e
            .charactersIgnoringModifiers()
            .and_then(|characters| history_shortcut(&characters.to_string(), e.modifierFlags()))
        else {
            return event.as_ptr();
        };
        let can_undo = view
            .ivars()
            .state
            .borrow()
            .editor
            .as_ref()
            .is_some_and(|editor| !editor.typing && editor.phase == EditorPhase::Ready);
        if can_undo
            && (e.isARepeat()
                || app
                    .emit_to(
                        tauri::EventTarget::webview(&label),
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
    let sx = display.bounds.width / display.pixel_width as f64;
    let sy = display.bounds.height / display.pixel_height as f64;
    show_picture(
        app,
        Picture {
            png: Arc::new(png),
            pixels,
        },
        sx,
        NSPoint::new(
            display.bounds.x + f64::from(pixels.x) * sx,
            native::primary_height() - display.bounds.y - f64::from(pixels.y) * sy,
        ),
    )
}

fn show_picture(
    app: &AppHandle,
    picture: Picture,
    scale: f64,
    top_left: NSPoint,
) -> Result<(), String> {
    let main = MainThreadMarker::new().ok_or(FAILURE)?;
    if app
        .windows()
        .keys()
        .filter(|label| label.starts_with(PREFIX))
        .count()
        >= 8
    {
        return Err("贴图已达到上限，请先关闭一张。".into());
    }
    let pixels = picture.pixels;
    let image = picture.native_image()?;
    let label = format!("{PREFIX}{}", native::token().map_err(|_| FAILURE)?);
    let window = tauri::window::WindowBuilder::new(app, &label)
        .title("UiPilot 贴图")
        .visible(false)
        .decorations(false)
        .resizable(false)
        .minimizable(false)
        .inner_size(
            f64::from(pixels.width) * scale + 2. * SHADOW_MARGIN,
            f64::from(pixels.height) * scale + 2. * SHADOW_MARGIN,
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
                point_scale: scale,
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
            top_left.x - SHADOW_MARGIN,
            top_left.y + SHADOW_MARGIN,
        ));
        window.show().map_err(|_| FAILURE)
    })();
    if result.is_err() {
        PIN_VIEWS.with_borrow_mut(|views| views.remove(&label));
        let _ = window.destroy();
    }
    result.map_err(str::to_owned)
}

#[derive(serde::Serialize)]
pub(crate) struct PinEditorInfo {
    theme: ThemePreference,
    image: Region,
    toolbar: Region,
    viewport: LogicalSize<f64>,
}

#[tauri::command]
pub(crate) async fn mac_pin_edit_info(webview: Webview) -> Result<PinEditorInfo, String> {
    let label = webview.label().to_owned();
    main_thread(webview.app_handle(), move |app| {
        let view = editor_view(&app, &label)?;
        let layout = view
            .ivars()
            .state
            .borrow()
            .editor
            .as_ref()
            .ok_or(EXPIRED)?
            .layout;
        Ok(PinEditorInfo {
            theme: app.state::<SettingsStore>().snapshot().theme,
            image: layout.image,
            toolbar: layout.toolbar,
            viewport: layout.webview_size(),
        })
    })
    .await?
}

#[tauri::command]
pub(crate) async fn mac_pin_edit_frame(webview: Webview) -> Result<tauri::ipc::Response, String> {
    let label = webview.label().to_owned();
    let png = main_thread(webview.app_handle(), move |app| {
        let view = editor_view(&app, &label)?;
        let png = view.ivars().state.borrow().picture.png.clone();
        Ok::<_, String>(png)
    })
    .await??;
    Ok(tauri::ipc::Response::new(png.as_ref().clone()))
}

#[tauri::command]
pub(crate) async fn mac_pin_edit_ready(
    webview: Webview,
    loaded: bool,
    chrome: Option<EditorChrome>,
) -> Result<(), String> {
    let label = webview.label().to_owned();
    main_thread(webview.app_handle(), move |app| {
        let view = editor_view(&app, &label)?;
        let layout = {
            let mut state = view.ivars().state.borrow_mut();
            let editor = state
                .editor
                .as_mut()
                .filter(|editor| editor.phase == EditorPhase::Loading)
                .ok_or(EXPIRED)?;
            editor.phase = EditorPhase::Ready;
            editor.layout
        };
        if !loaded {
            view.fail_editor(&label);
            return Ok(());
        }
        let parent = view.window().ok_or(EXPIRED)?;
        parent.setFrame_display(layout.frame, false);
        parent.makeKeyAndOrderFront(None);
        let child = app.get_webview(&label).ok_or(EXPIRED)?;
        if clip_editor(&child, layout, chrome.unwrap_or_default())
            .and_then(|()| {
                child
                    .set_bounds(layout.webview_bounds())
                    .map_err(|_| EDITOR_LOAD_ERROR.into())
            })
            .is_err()
        {
            view.fail_editor(&label);
            return Err(EDITOR_LOAD_ERROR.into());
        }
        view.setNeedsDisplay(true);
        let _ = child.set_focus();
        Ok(())
    })
    .await?
}

#[tauri::command]
pub(crate) async fn mac_pin_edit_chrome(
    webview: Webview,
    chrome: EditorChrome,
) -> Result<(), String> {
    let label = webview.label().to_owned();
    main_thread(webview.app_handle(), move |app| {
        let view = editor_view(&app, &label)?;
        let layout = view
            .ivars()
            .state
            .borrow()
            .editor
            .as_ref()
            .filter(|editor| editor.phase != EditorPhase::Loading)
            .ok_or(EXPIRED)?
            .layout;
        let child = app.get_webview(&label).ok_or(EXPIRED)?;
        clip_editor(&child, layout, chrome)
    })
    .await?
}

#[tauri::command]
pub(crate) async fn mac_pin_edit_typing(webview: Webview, active: bool) -> Result<(), String> {
    let label = webview.label().to_owned();
    main_thread(webview.app_handle(), move |app| {
        let view = editor_view(&app, &label)?;
        let mut state = view.ivars().state.borrow_mut();
        let editor = state
            .editor
            .as_mut()
            .filter(|editor| editor.phase == EditorPhase::Ready)
            .ok_or(EXPIRED)?;
        editor.typing = active;
        Ok(())
    })
    .await?
}

enum EditorOutput {
    Copy,
    Save,
    Pin,
    Apply,
}

#[tauri::command]
pub(crate) async fn mac_pin_edit_output(
    webview: Webview,
    request: tauri::ipc::Request<'_>,
) -> Result<bool, String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err(FAILURE.into());
    };
    let Some((&kind, png)) = bytes.split_first() else {
        return Err(FAILURE.into());
    };
    if png.len() > MAX_EDITED_PNG {
        return Err(FAILURE.into());
    }
    let action = match kind {
        0 => EditorOutput::Copy,
        1 => EditorOutput::Save,
        2 => EditorOutput::Pin,
        3 => EditorOutput::Apply,
        _ => return Err(FAILURE.into()),
    };
    let label = webview.label().to_owned();
    let owner = label.clone();
    let app = webview.app_handle().clone();
    let original = main_thread(&app, move |app| {
        let view = editor_view(&app, &owner)?;
        let mut state = view.ivars().state.borrow_mut();
        let editor = state
            .editor
            .as_mut()
            .filter(|editor| editor.phase == EditorPhase::Ready)
            .ok_or(EXPIRED)?;
        editor.phase = EditorPhase::Writing;
        editor.typing = false;
        Ok::<_, String>(state.picture.clone())
    })
    .await??;
    let result = (async {
        let picture = if png.is_empty() {
            original
        } else {
            let png = png.to_vec();
            let pixels = original.pixels;
            let png = tauri::async_runtime::spawn_blocking(move || decode_edited_png(&png, pixels))
                .await
                .map_err(|_| FAILURE)??;
            Picture {
                pixels,
                png: Arc::new(png),
            }
        };
        let owner = label.clone();
        match action {
            EditorOutput::Save => {
                let receive = main_thread(&app, move |app| {
                    let window = editor_view(&app, &owner)?.window().ok_or(EXPIRED)?;
                    choose_save_folder(&window).map_err(str::to_owned)
                })
                .await??;
                let Some(directory) = receive.await.map_err(|_| FAILURE)?? else {
                    return Ok(false);
                };
                tauri::async_runtime::spawn_blocking(move || {
                    save_png(&directory, &picture.png, || Ok(()))
                        .map_err(|_| "无法保存贴图，请检查文件夹权限。")
                })
                .await
                .map_err(|_| FAILURE)??;
            }
            _ => {
                main_thread(&app, move |app| {
                    let view = editor_view(&app, &owner)?;
                    match action {
                        EditorOutput::Copy => copy_png(&picture.png),
                        EditorOutput::Apply => view.set_picture(picture),
                        EditorOutput::Pin => {
                            let (scale, position) = {
                                let state = view.ivars().state.borrow();
                                let frame = state.editor.as_ref().ok_or(EXPIRED)?.original;
                                (
                                    state.point_scale * state.zoom,
                                    NSPoint::new(
                                        frame.origin.x + state.margin() + 24.,
                                        frame.origin.y + frame.size.height - state.margin() - 24.,
                                    ),
                                )
                            };
                            show_picture(&app, picture, scale, position)
                        }
                        EditorOutput::Save => unreachable!(),
                    }
                })
                .await??
            }
        }
        Ok::<_, String>(true)
    })
    .await;
    let close = result.as_ref().is_ok_and(|completed| *completed);
    main_thread(&app, move |app| {
        let view = editor_view(&app, &label)?;
        if close {
            view.finish_editor(&label)
        } else {
            view.ivars()
                .state
                .borrow_mut()
                .editor
                .as_mut()
                .ok_or(EXPIRED)?
                .phase = EditorPhase::Ready;
            Ok(())
        }
    })
    .await??;
    result
}

#[tauri::command]
pub(crate) async fn mac_pin_edit_cancel(webview: Webview) -> Result<(), String> {
    let label = webview.label().to_owned();
    main_thread(webview.app_handle(), move |app| {
        let view = editor_view(&app, &label)?;
        let writing = view
            .ivars()
            .state
            .borrow()
            .editor
            .as_ref()
            .is_some_and(|editor| editor.phase == EditorPhase::Writing);
        if writing {
            Err("正在处理贴图，请稍候。".into())
        } else {
            view.finish_editor(&label)
        }
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn inline_toolbar_extends_below_narrow_pin_without_resizing_or_moving_the_image() {
        let original = NSRect::new(NSPoint::new(410., 380.), NSSize::new(144., 104.));
        let screen = NSRect::new(NSPoint::ZERO, NSSize::new(1024., 768.));
        let layout = EditorLayout::new(original, screen, 12.);
        assert_eq!(layout.frame.origin.y, original.origin.y - TOOLBAR_HEIGHT);
        assert_eq!(layout.image.right - layout.image.left, 120.);
        assert_eq!(layout.image.bottom - layout.image.top, 80.);
        assert_eq!(layout.frame.origin.x + layout.image.left, original.origin.x);
        assert_eq!(
            layout.frame.origin.y + layout.frame.size.height - layout.image.top,
            original.origin.y + original.size.height
        );
        assert_eq!(layout.toolbar.top, layout.image.bottom);
    }

    #[test]
    fn inline_toolbar_selects_top_near_screen_bottom_or_overlaps_at_full_screen() {
        let screen = NSRect::new(NSPoint::new(-1200., -500.), NSSize::new(1200., 800.));
        let near_bottom = NSRect::new(screen.origin, NSSize::new(600., 400.));
        let layout = EditorLayout::new(near_bottom, screen, 0.);
        assert_eq!(layout.frame.origin, near_bottom.origin);
        assert_eq!(layout.image.top, TOOLBAR_HEIGHT);
        assert_eq!(layout.toolbar.bottom, layout.image.top);
        let full = EditorLayout::new(screen, screen, 0.);
        assert_eq!(full.frame, screen);
        assert_eq!(full.toolbar.bottom, 800.);
        assert_eq!(full.image.top, 0.);
    }

    #[test]
    fn tiny_pin_exposes_space_outside_the_image_without_moving_it() {
        let screen = NSRect::new(NSPoint::ZERO, NSSize::new(1024., 768.));
        let margin = 12.;
        for (y, toolbar_above) in [(0., true), (400., false)] {
            let original = NSRect::new(NSPoint::new(0., y), NSSize::new(48., 36.));
            let layout = EditorLayout::new(original, screen, margin);
            let image = layout.image_in_window();
            assert_eq!(image.size, NSSize::new(24., 12.));
            assert_eq!(
                layout.frame.origin.x + image.origin.x,
                original.origin.x + margin
            );
            assert_eq!(
                layout.frame.origin.y + image.origin.y,
                original.origin.y + margin
            );
            if toolbar_above {
                assert_eq!(layout.image.bottom - layout.toolbar.bottom, SIZE_BADGE_BAND);
                assert!(layout.webview_size().width - layout.image.right >= SIZE_BADGE_SIDE);
            } else {
                assert_eq!(layout.image.top, SIZE_BADGE_BAND);
                assert_eq!(layout.toolbar.top, layout.image.bottom);
            }
        }
    }

    #[test]
    fn pin_chrome_clip_uses_only_the_measured_rectangles() {
        let rect = Region {
            left: 220.,
            top: 480.,
            right: 530.,
            bottom: 516.,
        };
        let nonflipped = chrome_rect(rect, 550., 540., false).unwrap();
        assert_eq!(
            nonflipped,
            NSRect::new(NSPoint::new(220., 24.), NSSize::new(310., 36.))
        );
        assert_eq!(chrome_rect(rect, 550., 540., true).unwrap().origin.y, 480.);
        let outside = Region {
            left: -20.,
            right: -10.,
            ..rect
        };
        assert!(chrome_rect(outside, 550., 540., false).is_none());
    }

    #[test]
    fn pin_mask_preserves_the_toolbar_and_badge_on_a_flipped_backing_layer() {
        use objc2_app_kit::{NSBitmapImageRep, NSDeviceRGBColorSpace};

        // Asymmetric layout like a narrow pin near the right side of a display.
        let original = NSRect::new(NSPoint::new(600., 320.), NSSize::new(212., 196.));
        let screen = NSRect::new(NSPoint::ZERO, NSSize::new(1024., 768.));
        let layout = EditorLayout::new(original, screen, 12.);
        let size = layout.webview_size();
        let width = size.width as isize;
        let height = size.height as isize;
        let toolbar = Region {
            left: 12.,
            top: layout.toolbar.top + 5.,
            right: 336.,
            bottom: layout.toolbar.top + 41.,
        };
        let badge = Region {
            left: layout.image.left + 6.,
            top: layout.image.top - 29.,
            right: layout.image.left + 96.,
            bottom: layout.image.top - 6.,
        };
        let chrome = EditorChrome {
            toolbar: Some(toolbar),
            size: Some(badge),
            ..Default::default()
        };
        for flipped in [false, true] {
            let backing = CALayer::new();
            backing.setFrame(NSRect::new(
                NSPoint::ZERO,
                NSSize::new(size.width, size.height),
            ));
            backing.setGeometryFlipped(flipped);
            let color = NSColor::whiteColor().CGColor();
            // Same coordinate space as ordinary WebKit content sublayers.
            for rect in [toolbar, badge] {
                let content = CALayer::new();
                let inset = Region {
                    left: rect.left + 4.,
                    top: rect.top + 4.,
                    right: rect.right - 4.,
                    bottom: rect.bottom - 4.,
                };
                content.setFrame(chrome_rect(inset, size.width, size.height, flipped).unwrap());
                content.setBackgroundColor(Some(&color));
                backing.addSublayer(&content);
            }
            let bitmap = unsafe {
                NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                    NSBitmapImageRep::alloc(), std::ptr::null_mut(), width, height, 8, 4, true, false,
                    NSDeviceRGBColorSpace, 0, 0,
                )
            }.unwrap();
            let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap).unwrap();
            let render = || {
                let bytes = (bitmap.bytesPerRow() * height) as usize;
                let data = bitmap.bitmapData();
                unsafe { std::ptr::write_bytes(data, 0, bytes) };
                backing.renderInContext(&context.CGContext());
                unsafe { std::slice::from_raw_parts(data, bytes) }.to_vec()
            };
            let unmasked = render();
            assert!(unmasked.contains(&255));
            let mask = editor_mask(layout, chrome, flipped);
            unsafe { backing.setMask(Some(&mask)) };
            let masked = render();
            assert!(
                masked == unmasked,
                "mask hides content with flipped backing = {flipped}",
            );
        }
    }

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
