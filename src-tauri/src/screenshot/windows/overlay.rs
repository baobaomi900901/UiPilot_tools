use super::*;
#[path = "annotation_ui.rs"]
mod annotation_ui;
#[path = "editor.rs"]
mod editor;
#[path = "pin.rs"]
pub(super) mod pin;
#[path = "render_cache.rs"]
mod render_cache;
#[path = "text_input.rs"]
mod text_input;
#[path = "toolbar.rs"]
mod toolbar;
use crate::screenshot::desktop_output::{self, OutputGate, OutputKind, OutputSuccess};
use crate::screenshot::editing::{self, Handle};
use crate::screenshot::selection::{Direction, SelectionInput, SelectionOutcome, SelectionState};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{
            COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_FAILED, WAIT_OBJECT_0,
            WPARAM,
        },
        Graphics::Gdi::*,
        System::{
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::*,
            Threading::{GetCurrentThreadId, INFINITE},
        },
        UI::{
            Controls::DRAWITEMSTRUCT, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*,
        },
    },
};

enum Event {
    Input(SelectionInput),
    Down(HWND, PhysicalPoint, u32),
    Up(PhysicalPoint),
    Cancel(CancelReason),
    CaptureLost,
    Tick,
    ProbeReady,
    PaintFailed,
    Key(u16, bool, bool),
    Button(editor::Button),
    ButtonFocused(editor::Button),
    OutputReady,
    KeyUp(u16),
    Property(toolbar::Property),
    PropertyFocused(usize),
    TextSubmit,
    TextCancel,
    Refresh,
}
const WM_PROBE_READY: u32 = WM_APP + 19;
const WM_OUTPUT_READY: u32 = WM_APP + 20;
struct State {
    pin_size: Option<(u32, u32)>,
    desktop: Arc<capture::Desktop>,
    budget: PixelBudget,
    selection: RefCell<SelectionState>,
    editor: RefCell<Option<editor::Editor>>,
    text: RefCell<Option<ActiveText>>,
    presentation: RefCell<NativePresentation>,
    palette: OverlayPalette,
    locked: Cell<bool>,
    fallback: Cell<bool>,
    target: Cell<Option<crate::screenshot::probe::ProbeTarget>>,
    scope: Cell<Option<crate::screenshot::probe::ProbeScope>>,
    presented_at: Cell<Option<u32>>,
    presented_candidate: Cell<
        Option<(
            Option<PhysicalRect>,
            Option<crate::screenshot::probe::ProbeTarget>,
            Option<crate::screenshot::probe::ProbeScope>,
            bool,
        )>,
    >,
    events: RefCell<VecDeque<Event>>,
    closing: Cell<bool>,
}
struct ActiveText {
    input: text_input::TextInput,
    index: Option<usize>,
}
struct WindowContext {
    state: *const State,
    index: usize,
    cancellation: *const Cancellation,
}
struct OwnedWindow {
    hwnd: HWND,
    _context: Box<WindowContext>,
    session_notifications: bool,
}
impl Drop for OwnedWindow {
    fn drop(&mut self) {
        unsafe {
            if self.session_notifications {
                let _ = WTSUnRegisterSessionNotification(self.hwnd);
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
struct WindowClass {
    name: Vec<u16>,
    instance: HINSTANCE,
    selection_cursor: HCURSOR,
}
impl WindowClass {
    fn register() -> Result<Self, NativeError> {
        unsafe {
            let instance = HINSTANCE(
                GetModuleHandleW(None)
                    .map_err(|_| NativeError::OverlayFailed)?
                    .0,
            );
            let name: Vec<u16> = format!("UiPilotScreenshot-{}", GetCurrentThreadId())
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let selection_cursor =
                LoadCursorW(None, IDC_CROSS).map_err(|_| NativeError::OverlayFailed)?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: PCWSTR(name.as_ptr()),
                hCursor: selection_cursor,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(NativeError::OverlayFailed);
            }
            Ok(Self {
                name,
                instance,
                selection_cursor,
            })
        }
    }
}
impl Drop for WindowClass {
    fn drop(&mut self) {
        unsafe {
            let _ = UnregisterClassW(PCWSTR(self.name.as_ptr()), Some(self.instance));
        }
    }
}
struct DpiContext(DPI_AWARENESS_CONTEXT);
impl DpiContext {
    fn enter() -> Result<Self, NativeError> {
        unsafe {
            let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            if previous.0.is_null() {
                Err(NativeError::OverlayFailed)
            } else {
                Ok(Self(previous))
            }
        }
    }
}
impl Drop for DpiContext {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}
// A separate native pump observes uncoalesced low-level mouse events while GDI
// capture blocks the overlay pump. It never swallows or synthesizes input.
#[derive(Default)]
struct MotionHistory {
    gestures: VecDeque<ObservedGesture>,
    held: bool,
    overflowed: bool,
    next_id: u64,
}
struct ObservedGesture {
    id: u64,
    claimed: bool,
    anchor: PhysicalPoint,
    extent: MotionExtent,
    completed: bool,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct MotionExtent {
    min_x: i64,
    max_x: i64,
    min_y: i64,
    max_y: i64,
}
impl MotionHistory {
    fn record(&mut self, message: u32, _time: u32, point: PhysicalPoint) {
        if message == WM_LBUTTONDOWN {
            // Bounded storage; one native gesture is consumed well before 128
            // new clicks can arrive during a desktop capture.
            if self.gestures.len() == 128 {
                self.gestures.pop_front();
                self.overflowed = true;
            }
            self.gestures.push_back(ObservedGesture {
                id: self.next_id,
                claimed: false,
                anchor: point,
                extent: MotionExtent::default(),
                completed: false,
            });
            self.next_id = self.next_id.checked_add(1).unwrap_or_else(|| {
                self.overflowed = true;
                0
            });
            self.held = true;
        } else if self.held && matches!(message, WM_MOUSEMOVE | WM_LBUTTONUP) {
            if let Some(gesture) = self.gestures.back_mut() {
                let dx = i64::from(point.x) - i64::from(gesture.anchor.x);
                let dy = i64::from(point.y) - i64::from(gesture.anchor.y);
                gesture.extent.min_x = gesture.extent.min_x.min(dx);
                gesture.extent.max_x = gesture.extent.max_x.max(dx);
                gesture.extent.min_y = gesture.extent.min_y.min(dy);
                gesture.extent.max_y = gesture.extent.max_y.max(dy);
            }
            if message == WM_LBUTTONUP {
                if let Some(gesture) = self.gestures.back_mut() {
                    gesture.completed = true;
                }
                self.held = false;
            }
        }
    }
    fn distance(&self, id: u64) -> Option<MotionExtent> {
        self.gestures
            .iter()
            .rev()
            .find(|g| g.id == id)
            .map(|g| g.extent)
    }
    fn claim(&mut self, point: PhysicalPoint) -> Option<u64> {
        // The hook completes before Windows dispatches the corresponding button
        // message. Pair in native event order, not by two queues' timestamps.
        let gesture = self.gestures.iter_mut().find(|g| !g.claimed)?;
        if gesture.anchor != point {
            return None;
        }
        gesture.claimed = true;
        Some(gesture.id)
    }
    fn completed(&mut self, id: u64) -> Option<MotionExtent> {
        let index = self.gestures.iter().position(|g| g.id == id)?;
        let gesture = self.gestures.remove(index)?;
        gesture.completed.then_some(gesture.extent)
    }
}
thread_local! {
    static MOUSE_HISTORY: RefCell<Option<MouseHistoryContext>> = const { RefCell::new(None) };
}
struct MouseHistoryContext {
    history: std::sync::Arc<std::sync::Mutex<MotionHistory>>,
    owner_thread: u32,
    windows: Vec<isize>,
}
unsafe extern "system" fn observe_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let event = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        MOUSE_HISTORY.with(|slot| {
            if let Some(context) = slot.borrow().as_ref() {
                if wparam.0 as u32 == WM_LBUTTONDOWN {
                    let mut info = GUITHREADINFO {
                        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                        ..Default::default()
                    };
                    if GetGUIThreadInfo(context.owner_thread, &mut info).is_err()
                        || !context.windows.contains(&(info.hwndCapture.0 as isize))
                    {
                        return;
                    }
                }
                if let Ok(mut history) = context.history.lock() {
                    history.record(
                        wparam.0 as u32,
                        event.time,
                        PhysicalPoint {
                            x: event.pt.x,
                            y: event.pt.y,
                        },
                    );
                }
            }
        });
    }
    CallNextHookEx(None, code, wparam, lparam)
}
struct MouseObserver {
    history: std::sync::Arc<std::sync::Mutex<MotionHistory>>,
    thread_id: u32,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl MouseObserver {
    fn start(windows: Vec<isize>) -> Result<Self, NativeError> {
        let owner_thread = unsafe { GetCurrentThreadId() };
        let history = std::sync::Arc::new(std::sync::Mutex::new(MotionHistory::default()));
        let worker_history = history.clone();
        let (ready, receiver) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("screenshot-mouse-observer".into())
            .spawn(move || unsafe {
                let _dpi = DpiContext::enter();
                let mut message = MSG::default();
                let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                MOUSE_HISTORY.with(|slot| {
                    *slot.borrow_mut() = Some(MouseHistoryContext {
                        history: worker_history,
                        owner_thread,
                        windows,
                    })
                });
                let instance = GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0));
                let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(observe_mouse), instance, 0);
                match hook {
                    Ok(hook) => {
                        if ready.send(Ok(GetCurrentThreadId())).is_ok() {
                            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                                let _ = TranslateMessage(&message);
                                DispatchMessageW(&message);
                            }
                        }
                        let _ = UnhookWindowsHookEx(hook);
                    }
                    Err(_) => {
                        let _ = ready.send(Err(NativeError::OverlayFailed));
                    }
                }
                MOUSE_HISTORY.with(|slot| slot.borrow_mut().take());
            })
            .map_err(|_| NativeError::OverlayFailed)?;
        let thread_id = receiver.recv().map_err(|_| NativeError::OverlayFailed)??;
        Ok(Self {
            history,
            thread_id,
            thread: Some(thread),
        })
    }
    fn claim(&self, point: PhysicalPoint) -> Option<u64> {
        self.history.lock().ok()?.claim(point)
    }
    fn distance(&self, id: u64) -> Option<MotionExtent> {
        self.history.lock().ok()?.distance(id)
    }
    fn finish(&self, id: u64) -> Option<MotionExtent> {
        self.history.lock().ok()?.completed(id)
    }
}
impl Drop for MouseObserver {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct NativeCapture;
impl CaptureApi for NativeCapture {
    fn acquire(&self, window: usize) -> bool {
        unsafe {
            let hwnd = HWND(window as *mut _);
            SetCapture(hwnd);
            GetCapture() == hwnd
        }
    }
    fn release(&self) {
        unsafe {
            let _ = ReleaseCapture();
        }
    }
}
fn cursor() -> Result<PhysicalPoint, NativeError> {
    unsafe {
        let mut point = POINT::default();
        GetPhysicalCursorPos(&mut point).map_err(|_| NativeError::OverlayFailed)?;
        Ok(PhysicalPoint {
            x: point.x,
            y: point.y,
        })
    }
}
fn bounded_cursor(point: PhysicalPoint, bounds: PhysicalRect) -> PhysicalPoint {
    PhysicalPoint {
        x: point.x.clamp(bounds.left, bounds.right),
        y: point.y.clamp(bounds.top, bounds.bottom),
    }
}
fn pointer_point(point: PhysicalPoint, state: &State) -> PhysicalPoint {
    if let Some(editor) = state.editor.borrow().as_ref() {
        return editor.pointer_point(point);
    }
    let bounds = state.desktop.bounds;
    let mut point = bounded_cursor(point, bounds);
    let endpoint = state.selection.borrow().mode == ScreenshotMode::Region
        && state.selection.borrow().anchor.is_some();
    if endpoint {
        if point.x == bounds.right - 1 {
            point.x = bounds.right;
        }
        if point.y == bounds.bottom - 1 {
            point.y = bounds.bottom;
        }
    }
    point
}
fn client_message_point(lparam: LPARAM) -> PhysicalPoint {
    PhysicalPoint {
        x: (lparam.0 as u16 as i16) as i32,
        y: ((lparam.0 >> 16) as u16 as i16) as i32,
    }
}
unsafe fn message_point(hwnd: HWND, lparam: LPARAM) -> Option<PhysicalPoint> {
    // Captured messages use the owning HWND's client coordinates. Keep the
    // event's historical point even when capture blocked the message pump.
    let event_point = client_message_point(lparam);
    let mut point = POINT {
        x: event_point.x,
        y: event_point.y,
    };
    ClientToScreen(hwnd, &mut point)
        .as_bool()
        .then_some(PhysicalPoint {
            x: point.x,
            y: point.y,
        })
}
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
    }
    let context = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowContext;
    if context.is_null() {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let context = &*context;
    if context.state.is_null() {
        let cancellation = &*context.cancellation;
        match message {
            WM_WTSSESSION_CHANGE => cancellation.cancel(CancelReason::SessionChanged),
            WM_DISPLAYCHANGE | WM_DPICHANGED => cancellation.cancel(CancelReason::DisplayChanged),
            WM_QUERYENDSESSION | WM_ENDSESSION => cancellation.cancel(CancelReason::Shutdown),
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            _ => {}
        }
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let state = &*context.state;
    let event = match message {
        WM_CTLCOLOREDIT => {
            if let Some(brush) = state.text.borrow().as_ref().and_then(|t| {
                t.input
                    .control_colors(HWND(lparam.0 as *mut _), HDC(wparam.0 as *mut _))
            }) {
                return LRESULT(brush.0 as isize);
            }
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        WM_COMMAND
            if toolbar::Property::from_id(wparam.0 & 0xffff).is_some()
                && (wparam.0 >> 16) & 0xffff == BN_SETFOCUS as usize =>
        {
            Some(Event::PropertyFocused((wparam.0 & 0xffff) - 200))
        }
        WM_COMMAND
            if toolbar::Property::from_id(wparam.0 & 0xffff).is_some()
                && (wparam.0 >> 16) & 0xffff == BN_CLICKED as usize =>
        {
            Some(Event::Property(
                toolbar::Property::from_id(wparam.0 & 0xffff).unwrap(),
            ))
        }
        WM_DRAWITEM if toolbar::Property::from_id(wparam.0).is_some() => {
            let property = toolbar::Property::from_id(wparam.0).unwrap();
            let selected = state
                .editor
                .borrow()
                .as_ref()
                .is_some_and(|e| property.selected(e));
            if toolbar::draw_property(
                state.palette,
                property,
                selected,
                &*(lparam.0 as *const DRAWITEMSTRUCT),
            )
            .is_err()
            {
                state.events.borrow_mut().push_back(Event::PaintFailed);
            }
            return LRESULT(1);
        }
        WM_COMMAND
            if toolbar::from_id(wparam.0 & 0xffff).is_some()
                && (wparam.0 >> 16) & 0xffff == BN_CLICKED as usize =>
        {
            Some(Event::Button(toolbar::from_id(wparam.0 & 0xffff).unwrap()))
        }
        WM_COMMAND
            if toolbar::from_id(wparam.0 & 0xffff).is_some()
                && (wparam.0 >> 16) & 0xffff == BN_SETFOCUS as usize =>
        {
            Some(Event::ButtonFocused(
                toolbar::from_id(wparam.0 & 0xffff).unwrap(),
            ))
        }
        WM_DRAWITEM if toolbar::from_id(wparam.0).is_some() => {
            let outputting = state.editor.borrow().as_ref().is_some_and(|e| e.outputting);
            let keyboard_focus = state
                .editor
                .borrow()
                .as_ref()
                .is_some_and(|e| e.keyboard_focus);
            let mut item = *(lparam.0 as *const DRAWITEMSTRUCT);
            if let Some(e) = state.editor.borrow().as_ref() {
                let b = toolbar::from_id(wparam.0).unwrap();
                if !e.enabled(b) {
                    item.itemState.0 |= windows::Win32::UI::Controls::ODS_DISABLED.0;
                }
                if matches!(
                    (b, e.tool),
                    (editor::Button::Mosaic, Some(editor::Tool::Mosaic))
                        | (editor::Button::Text, Some(editor::Tool::Text))
                        | (editor::Button::Rectangle, Some(editor::Tool::Rectangle))
                ) {
                    item.itemState.0 |= windows::Win32::UI::Controls::ODS_SELECTED.0;
                }
            }
            if toolbar::draw(
                state.palette,
                outputting,
                keyboard_focus,
                &item,
                state.pin_size.is_some(),
            )
            .is_err()
            {
                state.events.borrow_mut().push_back(Event::PaintFailed);
            }
            return LRESULT(1);
        }
        WM_SETCURSOR => {
            if state.editor.borrow().is_some() {
                if let Ok(point) = cursor() {
                    update_editor_cursor(state, point);
                }
            } else if let Ok(cross) = LoadCursorW(None, IDC_CROSS) {
                SetCursor(Some(cross));
            }
            return LRESULT(1);
        }
        WM_PAINT => {
            if paint(hwnd, state, context.index).is_err() {
                state.events.borrow_mut().push_back(Event::PaintFailed);
            }
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => message_point(hwnd, lparam)
            .map(|point| Event::Input(SelectionInput::Move(pointer_point(point, state)))),
        WM_LBUTTONDOWN => message_point(hwnd, lparam)
            .map(|point| Event::Down(hwnd, point, GetMessageTime() as u32)),
        WM_LBUTTONUP => {
            message_point(hwnd, lparam).map(|point| Event::Up(pointer_point(point, state)))
        }
        WM_KEYDOWN => {
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            if state.editor.borrow().is_some() {
                if !editor::accepts_key(wparam.0 as u16, lparam.0 & (1 << 30) != 0) {
                    return LRESULT(0);
                }
                state.events.borrow_mut().push_back(Event::Key(
                    wparam.0 as u16,
                    shift,
                    GetKeyState(VK_CONTROL.0 as i32) < 0,
                ));
                return LRESULT(0);
            }
            let input = match wparam.0 as u16 {
                v if v == VK_ESCAPE.0 => Some(SelectionInput::Escape),
                v if v == VK_SPACE.0 => Some(SelectionInput::Space),
                v if v == VK_RETURN.0 => Some(SelectionInput::Enter),
                v if v == VK_LEFT.0 => Some(SelectionInput::Arrow {
                    direction: Direction::Left,
                    shift,
                }),
                v if v == VK_RIGHT.0 => Some(SelectionInput::Arrow {
                    direction: Direction::Right,
                    shift,
                }),
                v if v == VK_UP.0 => Some(SelectionInput::Arrow {
                    direction: Direction::Up,
                    shift,
                }),
                v if v == VK_DOWN.0 => Some(SelectionInput::Arrow {
                    direction: Direction::Down,
                    shift,
                }),
                _ => None,
            };
            input.map(Event::Input)
        }
        WM_CAPTURECHANGED => {
            crate::screenshot::probe::trace(format!("native capture changed to {}", lparam.0));
            Some(Event::CaptureLost)
        }
        WM_CANCELMODE => {
            crate::screenshot::probe::trace("native WM_CANCELMODE");
            Some(Event::Cancel(CancelReason::LostCapture))
        }
        WM_ACTIVATEAPP if wparam.0 == 0 => {
            crate::screenshot::probe::trace("native app deactivated");
            Some(Event::Cancel(CancelReason::LostCapture))
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => Some(Event::Cancel(CancelReason::DisplayChanged)),
        WM_WTSSESSION_CHANGE => Some(Event::Cancel(CancelReason::SessionChanged)),
        WM_CLOSE | WM_QUERYENDSESSION | WM_ENDSESSION => {
            Some(Event::Cancel(CancelReason::Shutdown))
        }
        WM_TIMER => Some(Event::Tick),
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if !state.closing.get() {
                state
                    .events
                    .borrow_mut()
                    .push_back(Event::Cancel(CancelReason::LostCapture));
            }
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        _ => return DefWindowProcW(hwnd, message, wparam, lparam),
    };
    if let Some(event) = event {
        state.events.borrow_mut().push_back(event);
    }
    // A cancellation request must not veto Windows shutdown/logoff.
    LRESULT(if message == WM_QUERYENDSESSION { 1 } else { 0 })
}

fn editor_monitors(state: &State) -> Vec<(PhysicalRect, u32)> {
    state
        .desktop
        .monitors
        .iter()
        .map(|m| (m.rect, m.dpi_x))
        .collect()
}

fn editor_dpi(state: &State, point: PhysicalPoint) -> u32 {
    state
        .desktop
        .monitors
        .iter()
        .find(|m| m.rect.contains(point))
        .map(|m| m.dpi_x)
        .unwrap_or(96)
}

fn text_outline(state: &State, editor: &editor::Editor) -> Option<PhysicalRect> {
    if state.text.borrow().is_some() {
        return None;
    }
    let point = editor.cursor?;
    editor
        .text_target(point, editor_dpi(state, point))
        .map(|(outline, _)| outline)
}

unsafe fn update_editor_cursor(state: &State, point: PhysicalPoint) {
    let editor = state.editor.borrow();
    let Some(editor) = editor.as_ref() else {
        return;
    };
    let handle = if editor.fixed_frame || editor.outputting || editor.tool.is_some() {
        None
    } else {
        editor.geometry.active_handle().or_else(|| {
            editing::hit_handle_on_monitors(editor.geometry.rect(), point, &editor_monitors(state))
        })
    };
    let id = match handle {
        Some(Handle::NorthWest | Handle::SouthEast) => IDC_SIZENWSE,
        Some(Handle::NorthEast | Handle::SouthWest) => IDC_SIZENESW,
        Some(Handle::North | Handle::South) => IDC_SIZENS,
        Some(Handle::East | Handle::West) => IDC_SIZEWE,
        None if state.text.borrow().is_none() => {
            match editor
                .text_target(point, editor_dpi(state, point))
                .map(|(_, part)| part)
            {
                Some(editor::TextPart::Content) => IDC_IBEAM,
                Some(editor::TextPart::Border) => IDC_SIZEALL,
                None => IDC_ARROW,
            }
        }
        None => IDC_ARROW,
    };
    if let Ok(cursor) = LoadCursorW(None, id) {
        SetCursor(Some(cursor));
    }
}

fn toolbar_layout(
    state: &State,
    rect: PhysicalRect,
    monitors: &[(PhysicalRect, u32)],
    property_count: usize,
) -> (usize, annotation_ui::Layout) {
    let target = annotation_ui::monitor_for(rect, monitors);
    let text = state.text.borrow().as_ref().map(|text| text.input.bounds());
    let badge = annotation_ui::size_badge(rect, monitors).map(|(_, badge)| badge);
    let avoid: Vec<_> = [text, badge].into_iter().flatten().collect();
    let (monitor, dpi) = monitors[target];
    (target, annotation_ui::layout(rect, monitor, dpi, property_count, &avoid))
}

fn size_badge(state: &State, selection: PhysicalRect, index: usize) -> Option<PhysicalRect> {
    let monitors = editor_monitors(state);
    let (badge_monitor, badge) = annotation_ui::size_badge(selection, &monitors)?;
    (badge_monitor == index).then_some(badge)
}

unsafe fn clip_pin_editor(
    state: &State,
    hwnd: HWND,
    viewport: PhysicalRect,
    image: PhysicalRect,
    toolbar: Option<PhysicalRect>,
) -> Result<(), NativeError> {
    let mut regions = vec![image];
    regions.extend(toolbar);
    regions.extend(size_badge(state, image, 0));
    if state
        .editor
        .borrow()
        .as_ref()
        .is_some_and(|editor| editor.error.is_some())
    {
        regions.push(annotation_ui::status_label_bounds(
            viewport,
            state.desktop.monitors[0].dpi_x,
            true,
        ));
    }
    let region = damage_region(&regions, viewport)?;
    if SetWindowRgn(hwnd, Some(HRGN(region.0 .0)), true) == 0 {
        return Err(NativeError::OverlayFailed);
    }
    // SetWindowRgn takes ownership after a successful call.
    std::mem::forget(region);
    Ok(())
}

fn sync_editor(
    state: &State,
    windows: &[OwnedWindow],
    buttons: &[toolbar::Toolbar],
    focus: bool,
) -> Result<(), NativeError> {
    let normalize = state
        .editor
        .borrow_mut()
        .as_mut()
        .is_some_and(|e| e.normalize_focus());
    let focus = focus || normalize;
    let (rect, hidden, outputting, focused, tool, enabled) = {
        let ed = state.editor.borrow();
        let Some(e) = ed.as_ref() else {
            return Ok(());
        };
        (
            e.geometry.rect(),
            e.dragging(),
            e.outputting,
            e.focus,
            e.tool,
            editor::Button::ALL.map(|b| e.enabled(b)),
        )
    };
    let toolbar_stamp = {
        let e = state.editor.borrow();
        let e = e.as_ref().unwrap();
        ToolbarStamp {
            rect: if hidden { state.desktop.bounds } else { rect },
            hidden,
            outputting,
            focused: if hidden {
                editor::Focus::Button(editor::Button::Save)
            } else {
                focused
            },
            keyboard: e.keyboard_focus,
            tool,
            brush: e.brush_size,
            font: e.font_size,
            color: e.color,
            avoid: state.text.borrow().as_ref().map(|t| t.input.bounds()),
            error: if state.pin_size.is_some() {
                e.error
            } else {
                None
            },
            enabled,
            palette: palette_key(state.palette),
        }
    };
    let controls_changed = state.presentation.borrow().toolbar.as_ref() != Some(&toolbar_stamp);
    state.presentation.borrow_mut().toolbar = Some(toolbar_stamp);
    if !controls_changed && !focus {
        invalidate_editor_canvas(state, windows);
        return Ok(());
    }
    let monitors = editor_monitors(state);
    let visible_properties = toolbar::Property::ALL
        .into_iter()
        .filter(|p| p.visible(tool))
        .collect::<Vec<_>>();
    let (target, layout) = toolbar_layout(state, rect, &monitors, visible_properties.len());
    unsafe {
        for (index, t) in buttons.iter().enumerate() {
            let monitor = monitors[index].0;
            if state.pin_size.is_some() && controls_changed {
                clip_pin_editor(
                    state,
                    windows[index].hwnd,
                    monitor,
                    rect,
                    (!hidden).then_some(layout.rect),
                )?;
            }
            for (i, b) in t.buttons.iter().enumerate() {
                if index == target && !hidden {
                    let slot = if state.pin_size.is_some() && i >= 6 {
                        6 + (i - 6 + 2) % 3
                    } else {
                        i
                    };
                    let c = layout.cells[slot];
                    if controls_changed {
                        b.theme(state.palette);
                        let _ = EnableWindow(b.hwnd, enabled[i]);
                        SetWindowPos(
                            b.hwnd,
                            None,
                            c.left - monitor.left,
                            c.top - monitor.top,
                            c.right - c.left,
                            c.bottom - c.top,
                            SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        )
                        .map_err(|_| NativeError::OverlayFailed)?;
                    }
                    if focus
                        && !outputting
                        && state.text.borrow().is_none()
                        && focused == editor::Focus::Button(editor::Button::ALL[i])
                    {
                        let _ = SetFocus(Some(b.hwnd));
                    }
                    if controls_changed {
                        let _ = InvalidateRect(Some(b.hwnd), None, false);
                    }
                } else if controls_changed {
                    let _ = ShowWindow(b.hwnd, SW_HIDE);
                }
            }
            for (i, p) in toolbar::Property::ALL.into_iter().enumerate() {
                let b = &t.properties[i];
                if index == target && !hidden {
                    if let Some(pi) = visible_properties.iter().position(|v| *v == p) {
                        let c = layout.cells[9 + pi];
                        if controls_changed {
                            b.theme(state.palette);
                            let _ = EnableWindow(b.hwnd, !outputting);
                            SetWindowPos(
                                b.hwnd,
                                None,
                                c.left - monitor.left,
                                c.top - monitor.top,
                                c.right - c.left,
                                c.bottom - c.top,
                                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                            )
                            .map_err(|_| NativeError::OverlayFailed)?;
                        }
                        if focus
                            && !outputting
                            && focused == editor::Focus::Property(i)
                            && state.text.borrow().is_none()
                        {
                            let _ = SetFocus(Some(b.hwnd));
                        }
                        if controls_changed {
                            let _ = InvalidateRect(Some(b.hwnd), None, false);
                        }
                        continue;
                    }
                }
                if controls_changed {
                    let _ = ShowWindow(b.hwnd, SW_HIDE);
                }
            }
            if focus && !outputting && state.text.borrow().is_none() {
                if let editor::Focus::Handle(h) = focused {
                    if index == target || monitor.contains(h.center(rect)) {
                        let _ = SetFocus(Some(windows[index].hwnd));
                    }
                }
            }
        }
    }
    invalidate_editor_canvas(state, windows);
    Ok(())
}
fn commit_text(state: &State) -> bool {
    let text = state.text.borrow_mut().take();
    let Some(text) = text else {
        return true;
    };
    if text.input.is_composing() {
        *state.text.borrow_mut() = Some(text);
        refocus_text(state);
        return false;
    }
    let result = (|| {
        let content = text.input.content()?;
        if content.trim().is_empty() {
            return Ok(false);
        }
        let raster = text.input.rasterize(&state.budget)?;
        let annotation = crate::screenshot::annotations::TextAnnotation {
            origin: text.input.origin(),
            clip: text.input.clip(),
            content,
            font_size_dip: text.input.font_size_dip(),
            color: text.input.color(),
            raster,
        };
        state
            .editor
            .borrow_mut()
            .as_mut()
            .unwrap()
            .commit_text(
                annotation,
                text.index,
                state.desktop.frames.frames(),
                &state.budget,
            )
            .map_err(|e| e.to_string())
    })();
    if let Err(error) = result {
        state.editor.borrow_mut().as_mut().unwrap().failed(&error);
        *state.text.borrow_mut() = Some(text);
        refocus_text(state);
        return false;
    }
    true
}
fn refocus_text(state: &State) {
    if let Some(text) = state.text.borrow().as_ref() {
        text.input.focus();
    }
    state.events.borrow_mut().push_back(Event::Refresh);
}
fn button_action(state: &State, button: editor::Button) -> editor::Action {
    if button == editor::Button::Cancel {
        return editor::Action::Terminate;
    }
    if !commit_text(state) {
        return editor::Action::None;
    }
    state.editor.borrow_mut().as_mut().unwrap().activate(button)
}
fn terminate(state: &State, cancellation: &Cancellation) {
    state.text.borrow_mut().take();
    cancellation.cancel(CancelReason::User);
}
fn begin_text(state: &State, parents: &[HWND], point: PhysicalPoint) -> bool {
    if !commit_text(state) {
        return false;
    }
    if !state
        .editor
        .borrow()
        .as_ref()
        .unwrap()
        .geometry
        .rect()
        .contains(point)
    {
        return true;
    }
    let result = (|| -> Result<ActiveText, String> {
        let mut ed = state.editor.borrow_mut();
        let e = ed.as_mut().unwrap();
        let snapshot = e.history.snapshot();
        if !e.geometry.rect().contains(point) {
            return Err("InvalidGeometry".into());
        }
        let existing = snapshot.hit_text(point).map(|(i, t)| (i, t.clone()));
        let (origin, clip, size, color, initial, index) = if let Some((i, t)) = existing {
            (
                t.origin,
                t.clip,
                t.font_size_dip,
                t.color,
                t.content,
                Some(i),
            )
        } else {
            (
                point,
                e.geometry.rect(),
                e.font_size,
                e.color,
                String::new(),
                None,
            )
        };
        let background = if let Some(i) = index {
            Arc::new(
                snapshot
                    .compose_preview(
                        state.desktop.frames.frames(),
                        &state.budget,
                        None,
                        None,
                        Some(i),
                    )
                    .map_err(|e| e.to_string())?,
            )
        } else {
            if e.preview.is_none() {
                e.preview_dirty = true;
            }
            e.refresh_preview(state.desktop.frames.frames(), &state.budget)
                .map_err(|e| e.to_string())?;
            e.preview.as_ref().unwrap().clone()
        };
        let origin_monitor = state
            .desktop
            .monitors
            .iter()
            .position(|m| m.rect.contains(origin))
            .unwrap_or(0);
        let dpi = state.desktop.monitors[origin_monitor].dpi_x;
        let hwnd = parents[origin_monitor];
        let background_rect = e.geometry.rect();
        drop(ed);
        let input = text_input::TextInput::create(
            hwnd,
            origin,
            clip,
            dpi,
            size,
            color,
            &initial,
            background,
            background_rect,
        )?;
        Ok(ActiveText { input, index })
    })();
    match result {
        Ok(text) => {
            *state.text.borrow_mut() = Some(text);
            true
        }
        Err(e) => {
            state.editor.borrow_mut().as_mut().unwrap().failed(&e);
            refocus_text(state);
            false
        }
    }
}
fn edit_error(state: &State, error: ScreenshotError) {
    state
        .editor
        .borrow_mut()
        .as_mut()
        .unwrap()
        .failed(&error.to_string());
}
struct OutputFlight {
    gate: Arc<OutputGate>,
    result: std::sync::mpsc::Receiver<Result<OutputSuccess, String>>,
}
fn start_output(
    state: &State,
    cancellation: &Cancellation,
    desktop_directory: Option<std::path::PathBuf>,
    action: editor::Action,
    pins: Arc<pin::PinManager>,
    pin_original: Option<&BudgetedImage>,
) -> Result<Option<OutputFlight>, NativeError> {
    if !commit_text(state) {
        return Ok(None);
    }
    let (rect, snapshot) = {
        let mut editor = state.editor.borrow_mut();
        let Some(editor) = editor.as_mut() else {
            return Ok(None);
        };
        if !editor.begin_output(action) {
            return Ok(None);
        }
        if let Err(error) =
            editor.finish_selection_rendered(state.desktop.frames.frames(), &state.budget)
        {
            editor.failed(&error.to_string());
            return Ok(None);
        }
        (editor.geometry.rect(), editor.history.snapshot())
    };
    let pin_image = match pin_original
        .map(|original| snapshot.compose_pin(original, &state.budget))
        .transpose()
    {
        Ok(image) => image,
        Err(error) => {
            edit_error(state, error);
            return Ok(None);
        }
    };
    let gate = Arc::new(OutputGate::new());
    cancellation.register_output(gate.clone());
    let worker_gate = gate.clone();
    let desktop = state.desktop.clone();
    let budget = state.budget.clone();
    let palette = state.palette;
    let thread_id = unsafe { GetCurrentThreadId() };
    let (sender, result) = std::sync::mpsc::channel();
    let spawn = std::thread::Builder::new()
        .name("screenshot-output".into())
        .spawn(move || {
            let output = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if worker_gate.is_cancelled() {
                    return Err("Cancelled".into());
                }
                let image = match pin_image {
                    Some(image) => image,
                    None => snapshot
                        .compose(desktop.frames.frames(), &budget)
                        .map_err(|e| e.to_string())?,
                };
                if action == editor::Action::Pin {
                    return pins
                        .publish_with_palette(image, rect, &budget, worker_gate, palette)
                        .map(|_| OutputSuccess::Pinned);
                }
                desktop_output::perform(
                    if action == editor::Action::Copy {
                        OutputKind::Copy
                    } else {
                        OutputKind::SaveDesktop
                    },
                    image,
                    &budget,
                    desktop_directory.ok_or_else(|| "DesktopUnavailable".into()),
                    worker_gate,
                )
            }))
            .unwrap_or_else(|_| Err("OutputFailed".into()));
            let _ = sender.send(output);
            unsafe {
                let _ = PostThreadMessageW(thread_id, WM_OUTPUT_READY, WPARAM(0), LPARAM(0));
            }
        });
    if spawn.is_err() {
        state
            .editor
            .borrow_mut()
            .as_mut()
            .unwrap()
            .failed("OutputFailed");
        return Ok(None);
    }
    Ok(Some(OutputFlight { gate, result }))
}

pub(super) fn run(
    mode: ScreenshotMode,
    budget: &PixelBudget,
    palette: OverlayPalette,
    excluded: &[isize],
    provider: Option<std::path::PathBuf>,
    desktop_directory: Option<std::path::PathBuf>,
    pins: Arc<pin::PinManager>,
    cancellation: &Cancellation,
) -> Result<SelectionResult, NativeError> {
    run_session(
        mode,
        budget,
        palette,
        excluded,
        provider,
        desktop_directory,
        pins,
        cancellation,
        None,
    )
}

struct EditPin<'a> {
    owner: HWND,
    displayed: PhysicalRect,
    work_area: PhysicalRect,
    original: &'a BudgetedImage,
    stop: Option<&'a WakeEvent>,
}

pub(super) fn annotate_pin(
    owner: HWND,
    rect: PhysicalRect,
    work_area: PhysicalRect,
    original: &BudgetedImage,
    budget: &PixelBudget,
    palette: OverlayPalette,
    stop: Option<&WakeEvent>,
) -> Result<Option<BudgetedImage>, String> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
    };
    let wake =
        unsafe { CreateEventW(None, true, false, None) }.map_err(|_| "PinFailed".to_owned())?;
    let cancellation = Cancellation {
        wake: Some(WakeEvent(wake)),
        ..Cancellation::default()
    };
    let input = EditPin {
        owner,
        displayed: rect,
        work_area,
        original,
        stop,
    };
    let desktop_directory = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)
            .ok()
            .map(|path| {
                let value = std::ffi::OsString::from_wide(path.as_wide());
                CoTaskMemFree(Some(path.0.cast()));
                std::path::PathBuf::from(value)
            })
    };
    match run_session(
        ScreenshotMode::Region,
        budget,
        palette,
        &[],
        None,
        desktop_directory,
        Arc::new(pin::PinManager::default()),
        &cancellation,
        Some(input),
    ) {
        Ok(SelectionResult::Selected { image, .. }) => Ok(Some(image)),
        Ok(_) => Ok(None),
        Err(NativeError::Pixels(error)) => Err(error.to_string()),
        Err(_) => Err("PinFailed".into()),
    }
}

// Only the pin pixels populate this bounded editing surface.
fn pin_desktop(input: &EditPin<'_>, budget: &PixelBudget) -> Result<capture::Desktop, NativeError> {
    let rect = input.displayed;
    let work = input.work_area;
    let dpi = unsafe { GetDpiForWindow(input.owner) }.max(96);
    let scale = |length| (length * dpi as i32 + 48) / 96;
    let width = (rect.right - rect.left)
        .max(scale(312))
        .min(work.right - work.left);
    let left = (rect.right - width).max(work.left).min(rect.left);
    let canvas = PhysicalRect {
        left,
        top: (rect.top - scale(76)).max(work.top).min(rect.top),
        right: (left + width).max(rect.right),
        bottom: (rect.bottom + scale(76)).min(work.bottom).max(rect.bottom),
    };
    let (width, height) = canvas.dimensions()?;
    let (w, h) = rect.dimensions()?;
    let scaled = crate::screenshot::geometry::scale_image(input.original, w, h, budget)?;
    let mut image = BudgetedImage::allocate(width, height, budget)?;
    let stride = width as usize * 4;
    let row_bytes = w as usize * 4;
    let first = (rect.top - canvas.top) as usize * stride + (rect.left - canvas.left) as usize * 4;
    for (i, row) in scaled.image().pixels.chunks_exact(row_bytes).enumerate() {
        let start = first + i * stride;
        image.pixels_mut()[start..start + row_bytes].copy_from_slice(row);
    }
    Ok(capture::Desktop {
        monitors: vec![capture::Monitor {
            rect: canvas,
            dpi_x: dpi,
            dpi_y: dpi,
        }],
        frames: crate::screenshot::geometry::FrameSet::new(vec![(canvas, image)])?,
        candidates: Vec::new(),
        bounds: canvas,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_session(
    mode: ScreenshotMode,
    budget: &PixelBudget,
    palette: OverlayPalette,
    excluded: &[isize],
    provider: Option<std::path::PathBuf>,
    desktop_directory: Option<std::path::PathBuf>,
    pins: Arc<pin::PinManager>,
    cancellation: &Cancellation,
    edit_pin: Option<EditPin<'_>>,
) -> Result<SelectionResult, NativeError> {
    crate::screenshot::probe::trace(format!("selection starting mode={mode:?}"));
    let _dpi = DpiContext::enter()?;
    if let Some(reason) = cancellation.reason() {
        return Ok(SelectionResult::Cancelled(reason));
    }
    let class = WindowClass::register()?;
    // This hidden receiver is registered before capture, so lock/session/display
    // notifications arriving while GDI runs remain queued and invalidate frames.
    let receiver = unsafe {
        let context = Box::new(WindowContext {
            state: std::ptr::null(),
            index: 0,
            cancellation,
        });
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(class.name.as_ptr()),
            w!("UiPilot 截图会话"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(class.instance),
            Some(&*context as *const _ as *const _),
        )
        .map_err(|_| NativeError::OverlayFailed)?;
        let mut window = OwnedWindow {
            hwnd,
            _context: context,
            session_notifications: false,
        };
        WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION)
            .map_err(|_| NativeError::OverlayFailed)?;
        window.session_notifications = true;
        window
    };
    // The host hides its launcher/preview before dispatch. Refuse visible owned
    // windows rather than silently include them in the frozen desktop.
    if excluded
        .iter()
        .any(|id| unsafe { IsWindowVisible(HWND(*id as *mut _)).as_bool() })
    {
        return Err(NativeError::CaptureFailed);
    }
    let captured = match &edit_pin {
        Some(pin) => pin_desktop(pin, budget),
        None => capture::desktop(excluded, budget, cancellation),
    };
    if let Some(reason) = cancellation.reason() {
        return Ok(SelectionResult::Cancelled(reason));
    }
    let desktop = captured?;
    unsafe {
        let mut message = MSG::default();
        while PeekMessageW(&mut message, Some(receiver.hwnd), 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&message);
        }
    }
    if let Some(reason) = cancellation.reason() {
        return Ok(SelectionResult::Cancelled(reason));
    }
    let display_layout = if edit_pin.is_some() {
        capture::layout()?
    } else {
        desktop.monitors.clone()
    };
    let display_is_current = || capture::layout().is_ok_and(|current| current == display_layout);
    if !display_is_current() {
        return Ok(SelectionResult::Cancelled(CancelReason::DisplayChanged));
    }
    let point = bounded_cursor(cursor()?, desktop.bounds);
    let selection = SelectionState::new(mode, point, desktop.candidates.clone());
    let initial_editor = edit_pin
        .as_ref()
        .map(|pin| {
            let mut editor = editor::Editor::new(pin.displayed, desktop.bounds)
                .ok_or(NativeError::OverlayFailed)?;
            editor.fixed_frame = true;
            editor.focus = editor::Focus::Button(editor::Button::Pin);
            Ok::<_, NativeError>(editor)
        })
        .transpose()?;
    let state = Box::new(State {
        pin_size: edit_pin
            .as_ref()
            .map(|pin| (pin.original.width(), pin.original.height())),
        budget: budget.clone(),
        desktop: Arc::new(desktop),
        selection: RefCell::new(selection),
        editor: RefCell::new(initial_editor),
        text: RefCell::new(None),
        presentation: RefCell::new(NativePresentation::default()),
        palette,
        locked: Cell::new(false),
        fallback: Cell::new(true),
        target: Cell::new(None),
        scope: Cell::new(None),
        presented_at: Cell::new(None),
        presented_candidate: Cell::new(None),
        events: RefCell::new(VecDeque::new()),
        closing: Cell::new(false),
    });
    let windows = collect_overlays(state.desktop.monitors.len(), |index| unsafe {
        let monitor = state.desktop.monitors[index];
        let (width, height) = monitor.rect.dimensions()?;
        let context = Box::new(WindowContext {
            state: &*state,
            index,
            cancellation,
        });
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(class.name.as_ptr()),
            if edit_pin.is_some() {
                w!("UiPilot 贴图标注")
            } else {
                w!("UiPilot 截图选择")
            },
            WS_POPUP | WS_CLIPCHILDREN,
            monitor.rect.left,
            monitor.rect.top,
            width as i32,
            height as i32,
            edit_pin.as_ref().map(|pin| pin.owner),
            None,
            Some(class.instance),
            Some(&*context as *const _ as *const _),
        )
        .map_err(|_| NativeError::OverlayFailed)?;
        let mut window = OwnedWindow {
            hwnd,
            _context: context,
            session_notifications: false,
        };
        WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION)
            .map_err(|_| NativeError::OverlayFailed)?;
        window.session_notifications = true;
        Ok(window)
    })?;
    let mut probe_excluded = excluded.to_vec();
    probe_excluded.extend(windows.iter().map(|w| w.hwnd.0 as isize));
    let mut probe_disabled = provider.is_none();
    let overlay_thread = unsafe { GetCurrentThreadId() };
    let mut probe = provider.map(|path| {
        crate::screenshot::probe::ProbeWorker::start(path, probe_excluded.clone(), move || unsafe {
            let _ = PostThreadMessageW(overlay_thread, WM_PROBE_READY, WPARAM(0), LPARAM(0));
        })
    });
    let mut pending_probe: Option<(u64, PhysicalPoint)> = None;
    let mut applied_sequence = 0;
    let mut observer = if edit_pin.is_none() {
        Some(MouseObserver::start(
            windows.iter().map(|w| w.hwnd.0 as isize).collect(),
        )?)
    } else {
        None
    };
    let buttons = collect_overlays(windows.len(), |index| unsafe {
        if edit_pin.is_some() {
            toolbar::Toolbar::for_pin(windows[index].hwnd)
        } else {
            toolbar::Toolbar::new(windows[index].hwnd)
        }
    })?;
    if let Some(pin) = &edit_pin {
        unsafe {
            clip_pin_editor(
                &state,
                windows[0].hwnd,
                state.desktop.bounds,
                pin.displayed,
                None,
            )?
        };
    }
    let mut output: Option<OutputFlight> = None;
    let mut deferred_cancel = false;
    let mut gesture_id = None;
    // Nothing is visible until the full monitor set exists. Any earlier error
    // unwinds every previously created HWND while contexts and frames still live.
    let mut capture = MouseCapture::new(NativeCapture);
    let result = (|| {
        unsafe {
            for window in &windows {
                let _ = ShowWindow(window.hwnd, SW_SHOW);
                let _ = UpdateWindow(window.hwnd);
            }
            let active = windows
                .iter()
                .find(|window| {
                    state.desktop.monitors[window._context.index]
                        .rect
                        .contains(point)
                })
                .unwrap_or(&windows[0]);
            let _ = SetForegroundWindow(active.hwnd);
            let _ = SetFocus(Some(active.hwnd));
            if GetForegroundWindow() != active.hwnd {
                return Ok(SelectionResult::Cancelled(CancelReason::LostCapture));
            }
            if edit_pin.is_none() {
                capture.acquire(active.hwnd.0 as usize)?;
                // Capture bypasses WM_SETCURSOR delivery. Set the cursor now
                // instead of inheriting the launcher's or target's last cursor.
                SetCursor(Some(class.selection_cursor));
            }
            if SetTimer(Some(active.hwnd), 1, 50, None) == 0 {
                return Err(NativeError::OverlayFailed);
            }
        }
        if edit_pin.is_some() {
            sync_editor(&state, &windows, &buttons, true)?;
        } else {
            present(&state, &windows, &probe_excluded)?;
        }
        if let Some(worker) = probe.as_ref().filter(|_| mode == ScreenshotMode::Region) {
            pending_probe = Some((worker.request(point), point));
        }
        loop {
            if edit_pin
                .as_ref()
                .and_then(|pin| pin.stop)
                .is_some_and(|stop| unsafe {
                    windows::Win32::System::Threading::WaitForSingleObject(stop.0, 0)
                        == WAIT_OBJECT_0
                })
            {
                cancellation.cancel(CancelReason::Shutdown);
            }
            if let Some(flight) = &output {
                let completed = match flight.result.try_recv() {
                    Ok(result) => Some(result),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        Some(Err("OutputFailed".into()))
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                };
                if let Some(completed) = completed {
                    output = None;
                    match completed {
                        Ok(output) => return Ok(SelectionResult::Completed { output }),
                        Err(_) if cancellation.reason().is_some() => {
                            return Ok(SelectionResult::Cancelled(cancellation.reason().unwrap()))
                        }
                        Err(error) => {
                            state.editor.borrow_mut().as_mut().unwrap().failed(&error);
                            sync_editor(&state, &windows, &buttons, true)?;
                        }
                    }
                }
            }
            if let Some(reason) = cancellation.reason() {
                if output.as_ref().is_some_and(|flight| !flight.gate.cancel()) {
                    // Publication already owns the gate. Wait through the native
                    // pump for its actual result; cancellation cannot undo it.
                    deferred_cancel = true;
                    capture.release();
                } else {
                    return Ok(SelectionResult::Cancelled(reason));
                }
            }
            if observer
                .as_ref()
                .is_some_and(|observer| observer.history.lock().map_or(true, |h| h.overflowed))
            {
                return Ok(SelectionResult::Cancelled(CancelReason::LostCapture));
            }
            loop {
                // End the queue borrow before calling native APIs: ReleaseCapture
                // and repaint can synchronously reenter window_proc.
                let event = state.events.borrow_mut().pop_front();
                let Some(event) = event else {
                    break;
                };
                if state.editor.borrow().is_some() {
                    let mut action = editor::Action::None;
                    let mut changed = false;
                    let mut focus = false;
                    match event {
                        Event::Cancel(reason) => cancellation.cancel(reason),
                        Event::PaintFailed => cancellation.cancel(CancelReason::LostCapture),
                        Event::CaptureLost => {
                            if capture.active
                                && unsafe {
                                    GetCapture().0.is_null()
                                        || !windows.iter().any(|w| w.hwnd == GetCapture())
                                }
                            {
                                cancellation.cancel(CancelReason::LostCapture);
                            }
                        }
                        Event::Tick => {
                            if !capture.active {
                                let outside_canvas = cursor().is_ok_and(|point| {
                                    let target = unsafe {
                                        WindowFromPoint(POINT {
                                            x: point.x,
                                            y: point.y,
                                        })
                                    };
                                    !windows.iter().any(|window| window.hwnd == target)
                                });
                                if outside_canvas {
                                    let mut editor = state.editor.borrow_mut();
                                    let editor = editor.as_mut().unwrap();
                                    if !editor.dragging() {
                                        changed = editor.cursor.take().is_some();
                                    }
                                }
                            }
                            if !display_is_current() {
                                cancellation.cancel(CancelReason::DisplayChanged);
                            }
                            if !windows
                                .iter()
                                .any(|w| w.hwnd == unsafe { GetForegroundWindow() })
                                && !state.text.borrow().as_ref().is_some_and(|t| {
                                    t.input.owns_foreground(unsafe { GetForegroundWindow() })
                                })
                            {
                                cancellation.cancel(CancelReason::LostCapture);
                            }
                        }
                        Event::ProbeReady | Event::OutputReady => {}
                        Event::Down(hwnd, point, _) => {
                            if state
                                .text
                                .borrow()
                                .as_ref()
                                .is_some_and(|t| t.input.contains_screen_point(point))
                            {
                                continue;
                            }
                            let was_typing = state.text.borrow().is_some();
                            if commit_text(&state) {
                                changed = was_typing;
                                focus = was_typing;
                                let dpi = editor_dpi(&state, point);
                                let (drag, edit_text) = {
                                    let mut editing = state.editor.borrow_mut();
                                    let e = editing.as_mut().unwrap();
                                    let edit_text = !e.outputting
                                        && !e.dragging()
                                        && (e.tool == Some(editor::Tool::Text)
                                            || e.text_target(point, dpi).is_some_and(
                                                |(_, part)| part == editor::TextPart::Content,
                                            ));
                                    e.drag_tolerance = Some(unsafe {
                                        (
                                            GetSystemMetricsForDpi(SM_CXDRAG, dpi).max(1),
                                            GetSystemMetricsForDpi(SM_CYDRAG, dpi).max(1),
                                        )
                                    });
                                    (e.down(point, &editor_monitors(&state)), edit_text)
                                };
                                if drag {
                                    unsafe {
                                        let _ = SetFocus(Some(hwnd));
                                        update_editor_cursor(&state, point);
                                    }
                                    capture.acquire(hwnd.0 as usize)?;
                                    changed = true;
                                    focus = true;
                                } else if edit_text {
                                    let parents =
                                        windows.iter().map(|w| w.hwnd).collect::<Vec<_>>();
                                    changed |= begin_text(&state, &parents, point);
                                    focus = changed && state.text.borrow().is_none();
                                }
                            }
                        }
                        Event::Up(point) => {
                            changed = state.editor.borrow_mut().as_mut().unwrap().up(point);
                            capture.release();
                            let result = {
                                let mut ed = state.editor.borrow_mut();
                                let e = ed.as_mut().unwrap();
                                e.commit_pending(state.desktop.frames.frames(), &state.budget)
                                    .and_then(|committed| {
                                        e.finish_selection_rendered(
                                            state.desktop.frames.frames(),
                                            &state.budget,
                                        )
                                        .map(|selection| committed || selection)
                                    })
                            };
                            match result {
                                Ok(committed) => changed |= committed,
                                Err(error) => {
                                    edit_error(&state, error);
                                    changed = true;
                                }
                            }
                            focus = changed;
                            unsafe {
                                update_editor_cursor(&state, point);
                            }
                        }
                        Event::Input(SelectionInput::Move(point)) => {
                            changed = state.editor.borrow_mut().as_mut().unwrap().moved(point);
                            // Capture suppresses normal WM_SETCURSOR delivery;
                            // update flipped directions during the drag too.
                            unsafe {
                                update_editor_cursor(&state, point);
                            }
                        }
                        Event::Key(key, shift, ctrl) => {
                            action = state
                                .editor
                                .borrow_mut()
                                .as_mut()
                                .unwrap()
                                .key(key, shift, ctrl);
                            focus = true;
                        }
                        Event::Button(button) => {
                            action = button_action(&state, button);
                        }
                        Event::Refresh => {
                            changed = true;
                        }
                        Event::PropertyFocused(i) => {
                            state.editor.borrow_mut().as_mut().unwrap().focus =
                                editor::Focus::Property(i);
                            changed = true;
                        }
                        Event::Property(p) => {
                            if commit_text(&state) {
                                let mut ed = state.editor.borrow_mut();
                                let e = ed.as_mut().unwrap();
                                if !e.outputting && !e.dragging() {
                                    p.apply(e);
                                    changed = true;
                                }
                            }
                        }
                        Event::KeyUp(key) => {
                            if (37..=40).contains(&key) {
                                let result = state
                                    .editor
                                    .borrow_mut()
                                    .as_mut()
                                    .unwrap()
                                    .finish_selection_rendered(
                                        state.desktop.frames.frames(),
                                        &state.budget,
                                    );
                                if let Err(error) = result {
                                    edit_error(&state, error);
                                }
                                changed = true;
                            }
                        }
                        Event::TextSubmit => {
                            changed = commit_text(&state);
                            focus = changed;
                        }
                        Event::TextCancel => {
                            state.text.borrow_mut().take();
                            changed = true;
                            focus = true;
                        }

                        Event::ButtonFocused(button) => {
                            state
                                .editor
                                .borrow_mut()
                                .as_mut()
                                .unwrap()
                                .focus_button(button);
                            changed = true;
                        }
                        Event::Input(SelectionInput::Escape) => action = editor::Action::Cancel,
                        Event::Input(_) => {}
                    }
                    match action {
                        editor::Action::Terminate => terminate(&state, cancellation),
                        editor::Action::Cancel => {
                            if state.text.borrow().is_some() {
                                state.text.borrow_mut().take();
                                changed = true;
                                focus = true;
                            } else if state.editor.borrow().as_ref().unwrap().dragging() {
                                state.editor.borrow_mut().as_mut().unwrap().cancel_drag();
                                capture.release();
                                changed = true;
                            } else {
                                cancellation.cancel(CancelReason::User);
                            }
                        }
                        editor::Action::Tool(tool) => {
                            if commit_text(&state) {
                                let button = match tool {
                                    editor::Tool::Mosaic => editor::Button::Mosaic,
                                    editor::Tool::Text => editor::Button::Text,
                                    editor::Tool::Rectangle => editor::Button::Rectangle,
                                };
                                state.editor.borrow_mut().as_mut().unwrap().activate(button);
                                changed = true;
                            }
                        }
                        editor::Action::Undo | editor::Action::Redo => {
                            if commit_text(&state) {
                                let result = state.editor.borrow_mut().as_mut().unwrap().travel(
                                    action == editor::Action::Redo,
                                    state.desktop.frames.frames(),
                                    &state.budget,
                                );
                                match result {
                                    Ok(v) => changed = v,
                                    Err(error) => {
                                        edit_error(&state, error);
                                        changed = true;
                                    }
                                }
                            }
                        }
                        editor::Action::Pin if edit_pin.is_some() => {
                            if commit_text(&state) && display_is_current() {
                                let snapshot =
                                    state.editor.borrow().as_ref().unwrap().history.snapshot();
                                match snapshot
                                    .compose_pin(edit_pin.as_ref().unwrap().original, &state.budget)
                                {
                                    Ok(image) => {
                                        let rect = PhysicalRect {
                                            left: 0,
                                            top: 0,
                                            right: image.width() as i32,
                                            bottom: image.height() as i32,
                                        };
                                        return Ok(SelectionResult::Selected { rect, image });
                                    }
                                    Err(error) => {
                                        edit_error(&state, error);
                                        changed = true;
                                    }
                                }
                            }
                        }
                        editor::Action::Save | editor::Action::Copy | editor::Action::Pin => {
                            if cancellation.reason().is_none() {
                                if !display_is_current() {
                                    cancellation.cancel(CancelReason::DisplayChanged);
                                } else if output.is_none() {
                                    output = start_output(
                                        &state,
                                        cancellation,
                                        desktop_directory.clone(),
                                        action,
                                        pins.clone(),
                                        edit_pin.as_ref().map(|pin| pin.original),
                                    )?;
                                    changed = true;
                                }
                            }
                        }
                        editor::Action::Changed => changed = true,
                        editor::Action::None => {}
                    }
                    if changed {
                        let result = {
                            let mut ed = state.editor.borrow_mut();
                            let e = ed.as_mut().unwrap();
                            if !e.geometry.resizing() {
                                e.refresh_preview(state.desktop.frames.frames(), &state.budget)
                            } else {
                                Ok(())
                            }
                        };
                        if let Err(error) = result {
                            state.editor.borrow_mut().as_mut().unwrap().cancel_drag();
                            capture.release();
                            edit_error(&state, error);
                        }
                    }
                    if changed && sync_editor(&state, &windows, &buttons, focus).is_err() {
                        // Once a job owns commit authorization, only its actual
                        // mailbox result may decide success. UI failure requests
                        // cancellation and keeps pumping until that decision.
                        cancellation.cancel(CancelReason::LostCapture);
                    }
                    continue;
                }
                let input = match event {
                    Event::Key(_, _, _)
                    | Event::Button(_)
                    | Event::ButtonFocused(_)
                    | Event::OutputReady
                    | Event::KeyUp(_)
                    | Event::PropertyFocused(_)
                    | Event::Property(_)
                    | Event::TextSubmit
                    | Event::TextCancel
                    | Event::Refresh => continue,
                    Event::Cancel(reason) => return Ok(SelectionResult::Cancelled(reason)),
                    Event::PaintFailed => return Err(NativeError::OverlayFailed),
                    Event::CaptureLost => {
                        if capture.active
                            && unsafe {
                                GetCapture().0.is_null()
                                    || !windows.iter().any(|window| window.hwnd == GetCapture())
                            }
                        {
                            return Ok(SelectionResult::Cancelled(CancelReason::LostCapture));
                        }
                        continue;
                    }
                    Event::Tick | Event::ProbeReady => {
                        if !display_is_current() {
                            return Ok(SelectionResult::Cancelled(CancelReason::DisplayChanged));
                        }
                        unsafe {
                            if capture.active && GetCursor() != class.selection_cursor {
                                SetCursor(Some(class.selection_cursor));
                            }
                        }
                        if !state.locked.get() {
                            let before = (
                                state.selection.borrow().highlight(),
                                state.target.get(),
                                state.scope.get(),
                                state.fallback.get(),
                            );
                            let point = state.selection.borrow().cursor;
                            if mode == ScreenshotMode::Region {
                                if let Some(worker) = probe.as_mut() {
                                    while let Some(reply) = worker.poll() {
                                        if reply.unavailable {
                                            probe_disabled = true;
                                            state.fallback.set(true);
                                        }
                                        if reply_applies(
                                            pending_probe,
                                            applied_sequence,
                                            reply.sequence,
                                            reply.point,
                                            reply.rect,
                                            point,
                                            reply.scope.is_some_and(|scope| {
                                                crate::screenshot::probe::scope_is_current(
                                                    scope,
                                                    point,
                                                    &probe_excluded,
                                                )
                                            }),
                                        ) {
                                            let rect = reply.rect;
                                            state.fallback.set(rect.is_none());
                                            state.target.set(reply.target);
                                            state.scope.set(reply.scope);
                                            state.selection.borrow_mut().set_candidate(point, rect);
                                            applied_sequence = reply.sequence;
                                        }
                                        finish_probe_request(
                                            &mut pending_probe,
                                            &mut applied_sequence,
                                            reply.sequence,
                                            reply.point,
                                        );
                                    }
                                    if !probe_disabled
                                        && pending_probe.is_none_or(|(_, p)| p != point)
                                    {
                                        pending_probe = Some((worker.request(point), point));
                                    }
                                }
                            }
                            if mode == ScreenshotMode::Window {
                                let selected = state.selection.borrow().selected_window().cloned();
                                let target = selected.as_ref().and_then(|w| {
                                    current_window_target(w, &probe_excluded, state.desktop.bounds)
                                });
                                state.target.set(target);
                                let rect = selected.filter(|_| target.is_some()).map(|w| w.rect);
                                state.selection.borrow_mut().set_candidate(point, rect);
                            }
                            refresh_window_fallback(&state, &probe_excluded)?;
                            let after = (
                                state.selection.borrow().highlight(),
                                state.target.get(),
                                state.scope.get(),
                                state.fallback.get(),
                            );
                            if before != after || state.presented_at.get().is_none() {
                                present(&state, &windows, &probe_excluded)?;
                            }
                        }
                        continue;
                    }
                    Event::Down(_hwnd, point, time) => {
                        gesture_id = observer.as_ref().unwrap().claim(point);
                        if gesture_id.is_none() {
                            crate::screenshot::probe::trace(
                                "mouse observer missing ordered gesture",
                            );
                            return Ok(SelectionResult::Cancelled(CancelReason::LostCapture));
                        }
                        let point = pointer_point(point, &state);
                        crate::screenshot::probe::trace(format!(
                            "pointer down highlight={:?}",
                            state.selection.borrow().highlight()
                        ));
                        if let Some((sequence, _)) = pending_probe.take() {
                            applied_sequence = applied_sequence.max(sequence);
                        }
                        if mode == ScreenshotMode::Window {
                            state
                                .selection
                                .borrow_mut()
                                .reduce(SelectionInput::Move(point));
                            if state.selection.borrow().selected_window().map(|w| w.id)
                                != state.target.get().map(|t| t.hwnd)
                            {
                                return Ok(SelectionResult::Cancelled(CancelReason::User));
                            }
                        }
                        if !guard_presented_down(
                            &mut state.selection.borrow_mut(),
                            point,
                            time,
                            state.presented_at.get(),
                        ) {
                            if mode == ScreenshotMode::Window {
                                return Ok(SelectionResult::Cancelled(CancelReason::User));
                            }
                            state.target.set(None);
                            state.scope.set(None);
                        }
                        if mode == ScreenshotMode::Window
                            && !state
                                .target
                                .get()
                                .is_some_and(crate::screenshot::probe::target_is_current)
                        {
                            return Ok(SelectionResult::Cancelled(CancelReason::User));
                        }
                        validate_candidate(&state, point, &probe_excluded);
                        let dpi = state
                            .desktop
                            .monitors
                            .iter()
                            .find(|m| m.rect.contains(point))
                            .map_or(96, |m| m.dpi_x);
                        unsafe {
                            state.selection.borrow_mut().set_drag_tolerance(
                                GetSystemMetricsForDpi(SM_CXDRAG, dpi),
                                GetSystemMetricsForDpi(SM_CYDRAG, dpi),
                            );
                        }
                        SelectionInput::PointerDown(point)
                    }
                    Event::Up(point) => {
                        if mode == ScreenshotMode::Window {
                            state
                                .selection
                                .borrow_mut()
                                .reduce(SelectionInput::Move(point));
                            if state.selection.borrow().selected_window().map(|w| w.id)
                                != state.target.get().map(|t| t.hwnd)
                                || !state
                                    .target
                                    .get()
                                    .is_some_and(crate::screenshot::probe::target_is_current)
                            {
                                return Ok(SelectionResult::Cancelled(CancelReason::User));
                            }
                        }
                        if !capture.active {
                            continue;
                        }
                        if let Some(id) = gesture_id.take() {
                            let Some(extent) = observer.as_ref().unwrap().finish(id) else {
                                crate::screenshot::probe::trace(format!(
                                    "mouse observer missing completed gesture id={id}"
                                ));
                                return Ok(SelectionResult::Cancelled(CancelReason::LostCapture));
                            };
                            observe_extent(&state, extent);
                        }
                        SelectionInput::PointerUp(point)
                    }
                    Event::Input(input) => {
                        if let Some(id) = gesture_id {
                            if let Some(extent) = observer.as_ref().unwrap().distance(id) {
                                observe_extent(&state, extent);
                            }
                        }
                        if invalidates_live_probe(
                            input,
                            state.selection.borrow().cursor,
                            state.locked.get(),
                        ) {
                            if !matches!(input, SelectionInput::Move(_)) {
                                if let Some((sequence, _)) = pending_probe {
                                    applied_sequence = applied_sequence.max(sequence);
                                }
                            }
                            pending_probe = None;
                            if !matches!(input, SelectionInput::Move(p)
                                if state.selection.borrow().highlight().is_some_and(|r| r.contains(p)))
                            {
                                state.target.set(None);
                                state.scope.set(None);
                            }
                        }
                        if input == SelectionInput::Enter
                            && mode == ScreenshotMode::Window
                            && (state.selection.borrow().selected_window().map(|w| w.id)
                                != state.target.get().map(|t| t.hwnd)
                                || !state
                                    .target
                                    .get()
                                    .is_some_and(crate::screenshot::probe::target_is_current))
                        {
                            return Ok(SelectionResult::Cancelled(CancelReason::User));
                        }
                        if input == SelectionInput::Enter && state.selection.borrow().hovering() {
                            let point = state.selection.borrow().cursor;
                            validate_candidate(&state, point, &probe_excluded);
                        }
                        input
                    }
                };
                let unchanged =
                    if matches!(input, SelectionInput::Enter | SelectionInput::PointerUp(_)) {
                        capture::layout().is_ok_and(|current| current == state.desktop.monitors)
                    } else {
                        true
                    };
                let outcome = final_selection(&mut state.selection.borrow_mut(), input, unchanged);
                if matches!(
                    input,
                    SelectionInput::PointerDown(_) | SelectionInput::Space
                ) {
                    state.locked.set(true);
                }
                match outcome {
                    Err(reason) => return Ok(SelectionResult::Cancelled(reason)),
                    Ok(Some(rect)) => {
                        let Some(rect) = rect.intersection(state.desktop.bounds) else {
                            continue;
                        };
                        if let Some(reason) = cancellation.reason() {
                            return Ok(SelectionResult::Cancelled(reason));
                        }
                        if !windows
                            .iter()
                            .any(|window| window.hwnd == unsafe { GetForegroundWindow() })
                        {
                            crate::screenshot::probe::trace(
                                "foreground lost before frame composition",
                            );
                            return Ok(SelectionResult::Cancelled(CancelReason::LostCapture));
                        }
                        *state.editor.borrow_mut() =
                            editor::Editor::new(rect, state.desktop.bounds);
                        if state.editor.borrow().is_none() {
                            return Err(NativeError::OverlayFailed);
                        }
                        // Geometry is now owned by the frozen editing session,
                        // independent of live window positions or late hits.
                        pending_probe = None;
                        state.target.set(None);
                        state.scope.set(None);
                        drop(probe.take());
                        drop(observer.take());
                        gesture_id = None;
                        capture.release();
                        if let Ok(point) = cursor() {
                            unsafe { update_editor_cursor(&state, point) };
                        }
                        sync_editor(&state, &windows, &buttons, true)?;
                        continue;
                    }
                    Ok(None) => {}
                }
                if state.selection.borrow().hovering() && state.locked.get() {
                    state.locked.set(false);
                    state.presented_candidate.set(None);
                    pending_probe = None;
                }
                {
                    let mut selection = state.selection.borrow_mut();
                    selection.cursor = bounded_cursor(selection.cursor, state.desktop.bounds);
                }
                if !state.locked.get() {
                    if state.selection.borrow().hovering() && !probe_disabled {
                        let point = state.selection.borrow().cursor;
                        if let Some(worker) = &probe {
                            if pending_probe.is_none_or(|(_, requested)| requested != point) {
                                pending_probe = Some((worker.request(point), point));
                            }
                        }
                    }
                    present(&state, &windows, &probe_excluded)?;
                } else {
                    unsafe {
                        for window in &windows {
                            let _ = InvalidateRect(Some(window.hwnd), None, false);
                        }
                    }
                }
            }
            unsafe {
                let wake = cancellation
                    .wake
                    .as_ref()
                    .ok_or(NativeError::OverlayFailed)?
                    .0;
                let waited = MsgWaitForMultipleObjectsEx(
                    Some(if deferred_cancel {
                        &[]
                    } else {
                        std::slice::from_ref(&wake)
                    }),
                    INFINITE,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
                if waited == WAIT_FAILED {
                    if output.is_some() {
                        cancellation.cancel(CancelReason::LostCapture);
                        continue;
                    }
                    return Err(NativeError::OverlayFailed);
                }
                if waited == WAIT_OBJECT_0 && !deferred_cancel {
                    continue;
                }
                let mut message = MSG::default();
                // Dispatch one message then process the resulting event before
                // reading more, keeping capture/selection order deterministic.
                if PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    if message.message == WM_LBUTTONDOWN {
                        let was_keyboard =
                            state.editor.borrow_mut().as_mut().is_some_and(|editor| {
                                std::mem::replace(&mut editor.keyboard_focus, false)
                            });
                        if was_keyboard {
                            for toolbar in &buttons {
                                for button in &toolbar.buttons {
                                    let _ = InvalidateRect(Some(button.hwnd), None, false);
                                }
                            }
                        }
                    }
                    if message.message == WM_PROBE_READY {
                        state.events.borrow_mut().push_back(Event::ProbeReady);
                        continue;
                    }
                    if message.message == WM_OUTPUT_READY {
                        state.events.borrow_mut().push_back(Event::OutputReady);
                        continue;
                    }
                    if message.message == WM_QUIT {
                        cancellation.cancel(CancelReason::Shutdown);
                        continue;
                    }
                    let text_owns = state
                        .text
                        .borrow()
                        .as_ref()
                        .is_some_and(|t| t.input.owns_message(message.hwnd));
                    if text_owns {
                        let route = state.text.borrow().as_ref().unwrap().input.route_key(
                            message.message,
                            message.wParam.0 as u16,
                            GetKeyState(VK_CONTROL.0 as i32) < 0,
                        );
                        match route {
                            text_input::KeyRoute::Submit => {
                                state.events.borrow_mut().push_back(Event::TextSubmit);
                                continue;
                            }
                            text_input::KeyRoute::Cancel => {
                                state.events.borrow_mut().push_back(Event::TextCancel);
                                continue;
                            }
                            text_input::KeyRoute::Native => {
                                let _ = TranslateMessage(&message);
                                DispatchMessageW(&message);
                                continue;
                            }
                        }
                    }
                    if message.message == WM_KEYUP && state.editor.borrow().is_some() {
                        state
                            .events
                            .borrow_mut()
                            .push_back(Event::KeyUp(message.wParam.0 as u16));
                    }
                    let is_property =
                        toolbar::Property::from_id(GetDlgCtrlID(message.hwnd) as usize).is_some();
                    if is_property
                        && message.message == WM_KEYDOWN
                        && matches!(message.wParam.0 as u16, 13 | 32)
                    {
                        state.events.borrow_mut().push_back(Event::Property(
                            toolbar::Property::from_id(GetDlgCtrlID(message.hwnd) as usize)
                                .unwrap(),
                        ));
                        continue;
                    }
                    // Child BUTTON focus retains the editor keyboard contract.
                    // Do not translate Tab/Enter into button-specific behavior.
                    if message.message == WM_KEYDOWN && state.editor.borrow().is_some() {
                        if !editor::accepts_key(
                            message.wParam.0 as u16,
                            message.lParam.0 & (1 << 30) != 0,
                        ) {
                            continue;
                        }
                        state.events.borrow_mut().push_back(Event::Key(
                            message.wParam.0 as u16,
                            GetKeyState(VK_SHIFT.0 as i32) < 0,
                            GetKeyState(VK_CONTROL.0 as i32) < 0,
                        ));
                        continue;
                    }
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
    })();
    let result = finish_cancel(result, cancellation.reason());
    let result = finalize_ownership(
        result,
        windows
            .iter()
            .any(|window| window.hwnd == unsafe { GetForegroundWindow() })
            || state
                .text
                .borrow()
                .as_ref()
                .is_some_and(|t| t.input.owns_foreground(unsafe { GetForegroundWindow() })),
    );
    match &result {
        Ok(SelectionResult::Completed { output }) => {
            crate::screenshot::probe::trace(format!("selection output {output:?}"))
        }
        Ok(SelectionResult::Selected { rect, .. }) => {
            crate::screenshot::probe::trace(format!("selection captured {rect:?}"))
        }
        Ok(SelectionResult::Cancelled(reason)) => {
            crate::screenshot::probe::trace(format!("selection cancelled {reason:?}"))
        }
        Err(error) => crate::screenshot::probe::trace(format!("selection failed {error:?}")),
    }
    state.closing.set(true);
    capture.release();
    state.text.borrow_mut().take();
    drop(buttons);
    drop(windows);
    result
}

fn observe_extent(state: &State, extent: MotionExtent) {
    let mut selection = state.selection.borrow_mut();
    selection.observe_motion(extent.min_x, extent.min_y);
    selection.observe_motion(extent.max_x, extent.max_y);
}

fn validate_candidate(state: &State, point: PhysicalPoint, excluded: &[isize]) {
    if state.selection.borrow().hovering()
        && (!state
            .target
            .get()
            .is_some_and(crate::screenshot::probe::target_is_current)
            || !state.scope.get().map_or(state.fallback.get(), |scope| {
                crate::screenshot::probe::scope_is_current(scope, point, excluded)
            }))
    {
        let point = state.selection.borrow().cursor;
        state.selection.borrow_mut().set_candidate(point, None);
        state.target.set(None);
        state.scope.set(None);
    }
}

fn finalize_ownership(
    result: Result<SelectionResult, NativeError>,
    owns_foreground: bool,
) -> Result<SelectionResult, NativeError> {
    match result {
        Ok(SelectionResult::Cancelled(_)) | Ok(SelectionResult::Selected { .. })
            if !owns_foreground =>
        {
            Ok(SelectionResult::Cancelled(CancelReason::LostCapture))
        }
        other => other,
    }
}

fn finish_cancel(
    result: Result<SelectionResult, NativeError>,
    reason: Option<CancelReason>,
) -> Result<SelectionResult, NativeError> {
    // A successfully published file or clipboard change is irreversible. Its
    // actual completion wins over cleanup-time cancellation and focus changes.
    match result {
        Ok(SelectionResult::Completed { .. }) => result,
        other => reason.map_or(other, |reason| Ok(SelectionResult::Cancelled(reason))),
    }
}

fn collect_overlays<T>(
    count: usize,
    mut create: impl FnMut(usize) -> Result<T, NativeError>,
) -> Result<Vec<T>, NativeError> {
    let mut windows = Vec::new();
    windows
        .try_reserve_exact(count)
        .map_err(|_| ScreenshotError::AllocationFailed)?;
    for index in 0..count {
        windows.push(create(index)?);
    }
    Ok(windows)
}
trait CaptureApi {
    fn acquire(&self, window: usize) -> bool;
    fn release(&self);
}
struct MouseCapture<A: CaptureApi> {
    api: A,
    active: bool,
}
impl<A: CaptureApi> MouseCapture<A> {
    fn new(api: A) -> Self {
        Self { api, active: false }
    }
    fn acquire(&mut self, window: usize) -> Result<(), NativeError> {
        self.release();
        self.active = self.api.acquire(window);
        if self.active {
            Ok(())
        } else {
            Err(NativeError::OverlayFailed)
        }
    }
    fn release(&mut self) {
        if self.active {
            self.active = false;
            self.api.release();
        }
    }
}
impl<A: CaptureApi> Drop for MouseCapture<A> {
    fn drop(&mut self) {
        self.release();
    }
}
fn final_selection(
    state: &mut SelectionState,
    input: SelectionInput,
    layout_unchanged: bool,
) -> Result<Option<PhysicalRect>, CancelReason> {
    if !layout_unchanged {
        return Err(CancelReason::DisplayChanged);
    }
    match state.reduce(input) {
        SelectionOutcome::Continue => Ok(None),
        SelectionOutcome::Selected(rect) => Ok(Some(rect)),
        SelectionOutcome::Cancelled => Err(CancelReason::User),
    }
}

fn is_window_preview(
    state: &State,
    selection: &SelectionState,
    selected: Option<PhysicalRect>,
    editing: bool,
) -> bool {
    !editing
        && (selection.mode == ScreenshotMode::Window
            || (selection.hovering()
                && (state.fallback.get()
                    || state
                        .target
                        .get()
                        .is_some_and(|target| Some(target.rect) == selected))))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SceneStamp {
    selected: Option<PhysicalRect>,
    size_badge: Option<PhysicalRect>,
    text_outline: Option<PhysicalRect>,
    window_preview: bool,
    masked: bool,
    editor: bool,
    tool: Option<editor::Tool>,
    focus: Option<editor::Focus>,
    keyboard: bool,
    output: Option<editor::Action>,
    outputting: bool,
    error: Option<&'static str>,
    preview_revision: u64,
    preview_rect: Option<PhysicalRect>,
    cursor: Option<PhysicalPoint>,
    fallback: bool,
    mode: ScreenshotMode,
    palette: [u32; 9],
    dpi: u32,
}
impl SceneStamp {
    fn read(state: &State, index: usize) -> Self {
        let e = state.editor.borrow();
        let e = e.as_ref();
        let s = state.selection.borrow();
        let selected = e.map(|e| e.geometry.rect()).or_else(|| s.highlight());
        Self {
            selected,
            size_badge: selected.and_then(|rect| size_badge(state, rect, index)),
            text_outline: e.and_then(|editor| text_outline(state, editor)),
            window_preview: is_window_preview(state, &s, selected, e.is_some()),
            masked: e.is_some() || s.highlight().is_some() || state.locked.get(),
            editor: e.is_some(),
            tool: e.and_then(|e| e.tool),
            focus: e.map(|e| e.focus),
            keyboard: e.is_some_and(|e| e.keyboard_focus),
            output: e.and_then(|e| e.output_action),
            outputting: e.is_some_and(|e| e.outputting),
            error: e.and_then(|e| e.error),
            preview_revision: e.map_or(0, |e| e.preview_revision),
            preview_rect: e.and_then(|e| e.preview.as_ref().map(|_| e.preview_rect)),
            cursor: (e.is_none() && s.mode == ScreenshotMode::Region && !s.hovering())
                .then_some(s.cursor),
            fallback: state.fallback.get(),
            mode: s.mode,
            palette: palette_key(state.palette),
            dpi: state.desktop.monitors[index].dpi_x,
        }
    }
}
fn palette_key(p: OverlayPalette) -> [u32; 9] {
    [
        p.foreground,
        p.surface,
        p.selection_border,
        p.selection_green,
        p.mask,
        p.mask_opacity as u32,
        p.primary,
        p.primary_foreground,
        p.destructive,
    ]
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct ToolbarStamp {
    rect: PhysicalRect,
    hidden: bool,
    outputting: bool,
    focused: editor::Focus,
    keyboard: bool,
    tool: Option<editor::Tool>,
    brush: u32,
    font: u32,
    color: [u8; 4],
    avoid: Option<PhysicalRect>,
    error: Option<&'static str>,
    enabled: [bool; 9],
    palette: [u32; 9],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BrushVisual {
    point: PhysicalPoint,
    radius: i32,
    clip: PhysicalRect,
}
impl BrushVisual {
    fn bounds(self) -> PhysicalRect {
        PhysicalRect {
            left: self.point.x.saturating_sub(self.radius + 2),
            top: self.point.y.saturating_sub(self.radius + 2),
            right: self.point.x.saturating_add(self.radius + 3),
            bottom: self.point.y.saturating_add(self.radius + 3),
        }
    }
}
#[derive(Default)]
struct NativePresentation {
    monitors: Vec<Option<NativeMonitor>>,
    toolbar: Option<ToolbarStamp>,
    cursor: Option<BrushVisual>,
    scene_updates: u64,
    uploaded_pixels: u64,
}
struct NativeMonitor {
    bright: BackBuffer,
    scene: std::rc::Rc<BackBuffer>,
    stamp: Option<SceneStamp>,
    preview_revision: u64,
    preview_rect: Option<PhysicalRect>,
    pending_rectangle: Option<PhysicalRect>,
}
fn current_brush(state: &State) -> Option<BrushVisual> {
    let ed = state.editor.borrow();
    let e = ed.as_ref()?;
    if e.tool != Some(editor::Tool::Mosaic) {
        return None;
    }
    let point = e.cursor.filter(|p| e.geometry.rect().contains(*p))?;
    let dpi = state
        .desktop
        .monitors
        .iter()
        .find(|m| m.rect.contains(point))
        .map(|m| m.dpi_x)
        .unwrap_or(96);
    Some(BrushVisual {
        point,
        radius: e.brush_radius(dpi) as i32,
        clip: e.geometry.rect(),
    })
}
fn expand_rect(rect: PhysicalRect, n: i32) -> PhysicalRect {
    PhysicalRect {
        left: rect.left.saturating_sub(n),
        top: rect.top.saturating_sub(n),
        right: rect.right.saturating_add(n),
        bottom: rect.bottom.saturating_add(n),
    }
}
fn frame_damage(rect: PhysicalRect) -> Vec<PhysicalRect> {
    let outer = expand_rect(rect, 2);
    let inner = PhysicalRect {
        left: rect.left.saturating_add(2),
        top: rect.top.saturating_add(2),
        right: rect.right.saturating_sub(2),
        bottom: rect.bottom.saturating_sub(2),
    };
    if inner.dimensions().is_ok() {
        render_cache::subtract(outer, inner)
    } else {
        vec![outer]
    }
}
fn scene_damage(
    state: &State,
    index: usize,
    old: Option<&SceneStamp>,
    new: &SceneStamp,
) -> Vec<PhysicalRect> {
    let monitor = state.desktop.monitors[index].rect;
    let Some(old) = old else {
        return vec![monitor];
    };
    if old == new {
        return vec![];
    }
    if old.palette != new.palette
        || old.masked != new.masked
        || old.editor != new.editor
        || old.dpi != new.dpi
    {
        return vec![monitor];
    }
    let mut dirty = render_cache::selection_delta(
        old.selected.and_then(|r| r.intersection(monitor)),
        new.selected.and_then(|r| r.intersection(monitor)),
    );
    for stamp in [old, new] {
        dirty.extend(stamp.size_badge);
        if let Some(rect) = stamp.text_outline {
            dirty.extend(frame_damage(rect));
        }
        if let Some(rect) = stamp.selected {
            dirty.extend(frame_damage(rect));
            if stamp.editor && stamp.tool.is_none() {
                let dpi = state
                    .desktop
                    .monitors
                    .iter()
                    .map(|m| m.dpi_x)
                    .max()
                    .unwrap_or(96);
                for h in Handle::ALL {
                    dirty.push(expand_rect(
                        h.visual_rect(rect, dpi),
                        ((4 * dpi + 48) / 96) as i32,
                    ));
                }
            }
        }
        if let Some(p) = stamp.cursor {
            dirty.push(PhysicalRect {
                left: p.x.saturating_sub(10),
                top: p.y.saturating_sub(10),
                right: p.x.saturating_add(11),
                bottom: p.y.saturating_add(11),
            });
        }
    }
    if old.preview_revision != new.preview_revision {
        let ed = state.editor.borrow();
        let damage = ed.as_ref().and_then(|e| e.preview_damage);
        if old.preview_rect != new.preview_rect {
            dirty.extend(old.preview_rect);
            dirty.extend(new.preview_rect);
        }
        if let Some(damage) = damage {
            dirty.push(damage);
        } else {
            dirty.extend(old.preview_rect);
            dirty.extend(new.preview_rect);
        }
    }
    dirty.push(annotation_ui::status_label_bounds(monitor, new.dpi, true));
    dirty
        .into_iter()
        .filter_map(|r| r.intersection(monitor))
        .collect()
}
unsafe fn damage_region(
    damage: &[PhysicalRect],
    monitor: PhysicalRect,
) -> Result<GdiObject, NativeError> {
    let region = CreateRectRgn(0, 0, 0, 0);
    if region.0.is_null() {
        return Err(NativeError::OverlayFailed);
    }
    let region = GdiObject(HGDIOBJ(region.0));
    for r in damage.iter().filter_map(|r| r.intersection(monitor)) {
        let part = CreateRectRgn(
            r.left - monitor.left,
            r.top - monitor.top,
            r.right - monitor.left,
            r.bottom - monitor.top,
        );
        if part.0.is_null() {
            return Err(NativeError::OverlayFailed);
        }
        let part = GdiObject(HGDIOBJ(part.0));
        CombineRgn(
            Some(HRGN(region.0 .0)),
            Some(HRGN(region.0 .0)),
            Some(HRGN(part.0 .0)),
            RGN_OR,
        );
    }
    Ok(region)
}
unsafe fn upload_rgba_patch(
    dc: HDC,
    source: PhysicalRect,
    pixels: &[u8],
    monitor: PhysicalRect,
    damage: PhysicalRect,
) -> Result<u64, NativeError> {
    let Some(p) = render_cache::upload_patch(source, monitor, damage) else {
        return Ok(0);
    };
    let (w, h) = source.dimensions()?;
    let rw = p.desktop.right - p.desktop.left;
    let rh = p.desktop.bottom - p.desktop.top;
    let header = BITMAPV4HEADER {
        bV4Size: std::mem::size_of::<BITMAPV4HEADER>() as u32,
        bV4Width: w as i32,
        bV4Height: -(h as i32),
        bV4Planes: 1,
        bV4BitCount: 32,
        bV4V4Compression: BI_BITFIELDS,
        bV4RedMask: 0xff,
        bV4GreenMask: 0xff00,
        bV4BlueMask: 0xff0000,
        bV4AlphaMask: 0xff000000,
        ..Default::default()
    };
    if StretchDIBits(
        dc,
        p.dest_x,
        p.dest_y,
        rw,
        rh,
        p.source_x,
        // StretchDIBits addresses a cropped source from the bottom even for
        // a top-down DIB; the full-image upload used zero and hid this rule.
        h as i32 - p.source_y - rh,
        rw,
        rh,
        Some(pixels.as_ptr().cast()),
        &*(&header as *const _ as *const BITMAPINFO),
        DIB_RGB_COLORS,
        SRCCOPY,
    ) == 0
    {
        return Err(NativeError::OverlayFailed);
    }
    Ok(rw as u64 * rh as u64)
}
unsafe fn render_cached_scene(
    reference: HDC,
    state: &State,
    index: usize,
) -> Result<std::rc::Rc<BackBuffer>, NativeError> {
    let monitor = state.desktop.monitors[index];
    let (w, h) = monitor.rect.dimensions()?;
    let stamp = SceneStamp::read(state, index);
    let mut presentation = state.presentation.borrow_mut();
    while presentation.monitors.len() <= index {
        presentation.monitors.push(None);
    }
    let mut cache = match presentation.monitors[index].take() {
        Some(c) => c,
        None => {
            let bright = BackBuffer::new(reference, w, h, &state.budget)?;
            frozen(bright.dc, &state.desktop.frames.frames()[index])?;
            NativeMonitor {
                bright,
                scene: std::rc::Rc::new(BackBuffer::new(reference, w, h, &state.budget)?),
                stamp: None,
                preview_revision: u64::MAX,
                preview_rect: None,
                pending_rectangle: None,
            }
        }
    };
    let mut dirty = scene_damage(state, index, cache.stamp.as_ref(), &stamp);
    let effective = stamp
        .preview_rect
        .and_then(|r| stamp.selected.and_then(|s| r.intersection(s)));
    let revision_changed = cache.preview_revision != stamp.preview_revision;
    let mut rectangle_handled = false;
    if revision_changed && cache.stamp.is_some() {
        let ed = state.editor.borrow();
        if let Some(e) = ed.as_ref() {
            if e.preview_damage != Some(e.geometry.rect()) {
                if let (
                    Some(crate::screenshot::annotations::Annotation::Rectangle {
                        rect,
                        clip,
                        color,
                    }),
                    Some(base),
                ) = (e.pending.as_ref(), e.committed_preview.as_ref())
                {
                    if let Some(rect) = rect
                        .intersection(*clip)
                        .and_then(|r| r.intersection(e.geometry.rect()))
                    {
                        if let Some(old) = cache.pending_rectangle {
                            for restore in render_cache::subtract(old, rect) {
                                presentation.uploaded_pixels += upload_rgba_patch(
                                    cache.bright.dc,
                                    e.preview_rect,
                                    &base.image().pixels,
                                    monitor.rect,
                                    restore,
                                )?;
                                dirty.push(restore);
                            }
                        }
                        if let Some(local) = rect.intersection(monitor.rect) {
                            fill(
                                cache.bright.dc,
                                RECT {
                                    left: local.left - monitor.rect.left,
                                    top: local.top - monitor.rect.top,
                                    right: local.right - monitor.rect.left,
                                    bottom: local.bottom - monitor.rect.top,
                                },
                                (u32::from(color[0]) << 16)
                                    | (u32::from(color[1]) << 8)
                                    | u32::from(color[2]),
                            )?;
                        }
                        cache.pending_rectangle = Some(rect);
                        cache.preview_rect = effective;
                        cache.preview_revision = stamp.preview_revision;
                        rectangle_handled = true;
                    }
                }
            }
        }
    }
    if !rectangle_handled && (revision_changed || cache.preview_rect != effective) {
        cache.pending_rectangle = None;

        if let Some(old_rect) = cache.preview_rect {
            let restore = if let Some(new) = effective {
                render_cache::subtract(old_rect, new)
            } else {
                vec![old_rect]
            };
            for r in restore {
                presentation.uploaded_pixels += upload_rgba_patch(
                    cache.bright.dc,
                    monitor.rect,
                    &state.desktop.frames.frames()[index].image.pixels,
                    monitor.rect,
                    r,
                )?;
                dirty.push(r);
            }
        }
        let ed = state.editor.borrow();
        if let Some(e) = ed.as_ref() {
            if let (Some(image), Some(new_rect)) = (e.preview.as_ref(), effective) {
                let patches = if revision_changed {
                    let damage = if cache.stamp.is_none() || cache.preview_rect != effective {
                        new_rect
                    } else {
                        e.preview_damage.unwrap_or(new_rect)
                    };
                    damage
                        .intersection(new_rect)
                        .into_iter()
                        .collect::<Vec<_>>()
                } else if let Some(old) = cache.preview_rect {
                    render_cache::subtract(new_rect, old)
                } else {
                    vec![new_rect]
                };
                for damage in patches {
                    presentation.uploaded_pixels += upload_rgba_patch(
                        cache.bright.dc,
                        e.preview_rect,
                        &image.image().pixels,
                        monitor.rect,
                        damage,
                    )?;
                    dirty.push(damage);
                }
            }
        }
        cache.preview_rect = effective;
        cache.preview_revision = stamp.preview_revision;
    }
    if !dirty.is_empty() {
        draw_scene(cache.scene.dc, state, index, Some(cache.bright.dc), &dirty)?;
        presentation.scene_updates += 1;
    }
    cache.stamp = Some(stamp);
    let scene = cache.scene.clone();
    presentation.monitors[index] = Some(cache);
    Ok(scene)
}
fn acknowledge_native_preview(state: &State) {
    let revision = state.editor.borrow().as_ref().map(|e| e.preview_revision);
    if let Some(revision) = revision {
        let uploaded = state
            .presentation
            .borrow()
            .monitors
            .iter()
            .flatten()
            .all(|c| c.preview_revision == revision);
        if uploaded {
            if let Some(e) = state.editor.borrow_mut().as_mut() {
                e.acknowledge_preview(revision);
            }
        }
    }
}
fn invalidate_editor_canvas(state: &State, windows: &[OwnedWindow]) {
    let cursor = current_brush(state);
    let mut presentation = state.presentation.borrow_mut();
    let previous = presentation.cursor;
    for (index, window) in windows.iter().enumerate() {
        let stamp = SceneStamp::read(state, index);
        let old = presentation
            .monitors
            .get(index)
            .and_then(|m| m.as_ref())
            .and_then(|m| m.stamp.as_ref());
        let mut damage = scene_damage(state, index, old, &stamp);
        if cursor != previous {
            for c in [previous, cursor].into_iter().flatten() {
                if let Some(r) = c.bounds().intersection(c.clip) {
                    damage.push(r);
                }
            }
        }
        let monitor = state.desktop.monitors[index].rect;
        unsafe {
            for r in damage.into_iter().filter_map(|r| r.intersection(monitor)) {
                let rect = RECT {
                    left: r.left - monitor.left,
                    top: r.top - monitor.top,
                    right: r.right - monitor.left,
                    bottom: r.bottom - monitor.top,
                };
                let _ = InvalidateRect(Some(window.hwnd), Some(&rect), false);
            }
        }
    }
    presentation.cursor = cursor;
}

struct Paint {
    hwnd: HWND,
    dc: HDC,
    paint: PAINTSTRUCT,
}
impl Paint {
    unsafe fn begin(hwnd: HWND) -> Result<Self, NativeError> {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut paint);
        if dc.0.is_null() {
            return Err(NativeError::OverlayFailed);
        }
        Ok(Self { hwnd, dc, paint })
    }
}
impl Drop for Paint {
    fn drop(&mut self) {
        unsafe {
            let _ = EndPaint(self.hwnd, &self.paint);
        }
    }
}
struct GdiObject(HGDIOBJ);
impl Drop for GdiObject {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0);
        }
    }
}
// Draw the frame, shade, hole and border off-screen, then publish one complete
// image. Painting these layers directly exposes a bright desktop between them.
struct BackBuffer {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    _reservation: crate::screenshot::geometry::BudgetReservation,
}
impl BackBuffer {
    unsafe fn new(
        screen: HDC,
        width: u32,
        height: u32,
        budget: &PixelBudget,
    ) -> Result<Self, NativeError> {
        let reservation = budget.reserve(crate::screenshot::geometry::rgba_len(width, height)?)?;
        let dc = CreateCompatibleDC(Some(screen));
        if dc.0.is_null() {
            return Err(NativeError::OverlayFailed);
        }
        let mut bits = std::ptr::null_mut();
        let bitmap = match CreateDIBSection(
            Some(screen),
            &capture::bitmap_info(width as i32, height as i32),
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        ) {
            Ok(bitmap) => bitmap,
            Err(_) => {
                let _ = DeleteDC(dc);
                return Err(NativeError::OverlayFailed);
            }
        };
        let previous = SelectObject(dc, HGDIOBJ(bitmap.0));
        if previous.0.is_null() || previous.0 as isize == -1 {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(dc);
            return Err(NativeError::OverlayFailed);
        }
        Ok(Self {
            dc,
            bitmap,
            previous,
            _reservation: reservation,
        })
    }
}
impl Drop for BackBuffer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}
struct SavedDc(HDC, i32);
impl SavedDc {
    unsafe fn new(dc: HDC) -> Result<Self, NativeError> {
        let saved = SaveDC(dc);
        if saved == 0 {
            Err(NativeError::OverlayFailed)
        } else {
            Ok(Self(dc, saved))
        }
    }
}
impl Drop for SavedDc {
    fn drop(&mut self) {
        unsafe {
            let _ = RestoreDC(self.0, self.1);
        }
    }
}
fn color(rgb: u32) -> COLORREF {
    COLORREF(((rgb >> 16) & 255) | (rgb & 0xff00) | ((rgb & 255) << 16))
}
unsafe fn brush(rgb: u32) -> Result<GdiObject, NativeError> {
    let brush = CreateSolidBrush(color(rgb));
    if brush.0.is_null() {
        Err(NativeError::OverlayFailed)
    } else {
        Ok(GdiObject(HGDIOBJ(brush.0)))
    }
}
unsafe fn fill(dc: HDC, rect: RECT, rgb: u32) -> Result<(), NativeError> {
    let brush = brush(rgb)?;
    if FillRect(dc, &rect, HBRUSH(brush.0 .0)) == 0 {
        Err(NativeError::OverlayFailed)
    } else {
        Ok(())
    }
}
unsafe fn frozen(dc: HDC, frame: &MonitorFrame) -> Result<(), NativeError> {
    let header = BITMAPV4HEADER {
        bV4Size: std::mem::size_of::<BITMAPV4HEADER>() as u32,
        bV4Width: frame.image.width as i32,
        bV4Height: -(frame.image.height as i32),
        bV4Planes: 1,
        bV4BitCount: 32,
        bV4V4Compression: BI_BITFIELDS,
        bV4RedMask: 0x000000ff,
        bV4GreenMask: 0x0000ff00,
        bV4BlueMask: 0x00ff0000,
        bV4AlphaMask: 0xff000000,
        ..Default::default()
    };
    if SetDIBitsToDevice(
        dc,
        0,
        0,
        frame.image.width,
        frame.image.height,
        0,
        0,
        0,
        frame.image.height,
        frame.image.pixels.as_ptr().cast(),
        &header as *const _ as *const BITMAPINFO,
        DIB_RGB_COLORS,
    ) == 0
    {
        return Err(NativeError::OverlayFailed);
    }
    Ok(())
}
fn presentation_changed<T: PartialEq>(previous: Option<T>, current: T) -> bool {
    previous.as_ref() != Some(&current)
}
fn reply_applies(
    pending: Option<(u64, PhysicalPoint)>,
    applied: u64,
    sequence: u64,
    point: PhysicalPoint,
    rect: Option<PhysicalRect>,
    cursor: PhysicalPoint,
    scope_current: bool,
) -> bool {
    let Some((latest, _)) = pending else {
        return false;
    };
    sequence > applied
        && sequence <= latest
        && (rect.is_none() || scope_current)
        && (rect.is_some_and(|rect| rect.contains(cursor))
            || (sequence == latest && point == cursor))
}
fn finish_probe_request(
    pending: &mut Option<(u64, PhysicalPoint)>,
    applied: &mut u64,
    sequence: u64,
    point: PhysicalPoint,
) {
    // Completion is independent of presentation acceptance: a stale-scope hit
    // must free the latest request slot so a stationary cursor can be reprobed.
    if *pending == Some((sequence, point)) {
        *pending = None;
        *applied = (*applied).max(sequence);
    }
}
fn presented_window_target<T>(
    selection: &SelectionState,
    snapshot: impl FnOnce(&WindowCandidate) -> Option<T>,
) -> Option<T> {
    selection.selected_window().and_then(snapshot)
}
fn invalidates_live_probe(input: SelectionInput, cursor: PhysicalPoint, frozen: bool) -> bool {
    !frozen
        && (matches!(input, SelectionInput::Arrow { .. } | SelectionInput::Space)
            || matches!(input, SelectionInput::Move(p) if p != cursor))
}
fn guard_presented_down(
    selection: &mut SelectionState,
    _point: PhysicalPoint,
    time: u32,
    presented: Option<u32>,
) -> bool {
    let accepted = input_after_presentation(time, presented);
    if !accepted {
        selection.set_candidate(selection.cursor, None);
    }
    accepted
}
fn input_after_presentation(time: u32, presented: Option<u32>) -> bool {
    presented.is_some_and(|stamp| (time.wrapping_sub(stamp) as i32) > 0)
}
fn current_window_target(
    w: &WindowCandidate,
    excluded: &[isize],
    bounds: PhysicalRect,
) -> Option<crate::screenshot::probe::ProbeTarget> {
    let target = crate::screenshot::probe::snapshot_target(w.id)?;
    let fresh = capture::window_snapshot(excluded, bounds).ok()?;
    if fresh
        .iter()
        .any(|current| current.id == w.id && current.rect == w.rect)
        && crate::screenshot::probe::target_is_current(target)
    {
        Some(target)
    } else {
        None
    }
}
fn refresh_window_fallback(state: &State, excluded: &[isize]) -> Result<(), NativeError> {
    if state.locked.get() || !state.selection.borrow().hovering() {
        return Ok(());
    }
    let fresh = capture::window_snapshot(excluded, state.desktop.bounds)?;
    let point = state.selection.borrow().cursor;
    if !same_visible_window(&state.desktop.candidates, &fresh, point) {
        state.selection.borrow_mut().set_candidate(point, None);
        state.target.set(None);
        state.scope.set(None);
        state.fallback.set(true);
        return Ok(());
    }
    let candidate = state.selection.borrow().selected_window().cloned();
    if !state.fallback.get()
        && state.selection.borrow().highlight().is_some()
        && state
            .scope
            .get()
            .is_some_and(|scope| crate::screenshot::probe::scope_is_current(scope, point, excluded))
        && state.target.get().is_some_and(|target| {
            candidate
                .as_ref()
                .is_some_and(|window| window.id == target.hwnd)
                && crate::screenshot::probe::target_is_current(target)
        })
    {
        return Ok(());
    }
    let target = candidate
        .as_ref()
        .and_then(|window| current_window_target(window, excluded, state.desktop.bounds));
    let rect = candidate.filter(|_| target.is_some()).map(|w| w.rect);
    state.target.set(target);
    state.scope.set(None);
    state.fallback.set(true);
    let point = state.selection.borrow().cursor;
    state
        .selection
        .borrow_mut()
        .set_probe_candidate(point, None, rect);
    Ok(())
}
fn same_visible_window(
    captured: &[WindowCandidate],
    current: &[WindowCandidate],
    point: PhysicalPoint,
) -> bool {
    let top = |windows: &[WindowCandidate]| {
        windows
            .iter()
            .filter(|w| w.rect.contains(point))
            .min_by_key(|w| w.z_order)
            .map(|w| (w.id, w.rect))
    };
    top(captured).is_some() && top(captured) == top(current)
}
fn present(state: &State, windows: &[OwnedWindow], excluded: &[isize]) -> Result<(), NativeError> {
    refresh_window_fallback(state, excluded)?;
    // Keyboard cycling and live pointer movement publish identity with geometry,
    // without waiting for a subsequent 50ms hover tick. Frozen locks stay owned.
    if !state.locked.get() && state.selection.borrow().mode == ScreenshotMode::Window {
        state
            .target
            .set(presented_window_target(&state.selection.borrow(), |w| {
                current_window_target(w, excluded, state.desktop.bounds)
            }));
    }
    let candidate = (
        state.selection.borrow().highlight(),
        state.target.get(),
        state.scope.get(),
        state.fallback.get(),
    );
    let changed = presentation_changed(state.presented_candidate.get(), candidate);
    if !changed {
        return Ok(());
    }
    if changed {
        state.presented_at.set(None);
        crate::screenshot::probe::trace(format!(
            "present candidate={:?} window_fallback={}",
            candidate.0,
            state.fallback.get()
        ));
    }
    unsafe {
        for window in windows {
            let _ = InvalidateRect(Some(window.hwnd), None, false);
            let _ = UpdateWindow(window.hwnd);
        }
        windows::Win32::Graphics::Dwm::DwmFlush().map_err(|_| NativeError::OverlayFailed)?;
        if changed {
            state.presented_candidate.set(Some(candidate));
            state.presented_at.set(Some(
                windows::Win32::System::SystemInformation::GetTickCount(),
            ));
        }
    }
    Ok(())
}
unsafe fn paint(hwnd: HWND, state: &State, index: usize) -> Result<(), NativeError> {
    let paint = Paint::begin(hwnd)?;
    present_cached_scene(paint.dc, state, index, paint.paint.rcPaint)
}
unsafe fn present_cached_scene(
    dc: HDC,
    state: &State,
    index: usize,
    dirty: RECT,
) -> Result<(), NativeError> {
    let buffer = render_cached_scene(dc, state, index)?;
    if dirty.right > dirty.left && dirty.bottom > dirty.top {
        BitBlt(
            dc,
            dirty.left,
            dirty.top,
            dirty.right - dirty.left,
            dirty.bottom - dirty.top,
            Some(buffer.dc),
            dirty.left,
            dirty.top,
            SRCCOPY,
        )
        .map_err(|_| NativeError::OverlayFailed)?;
    }
    draw_brush_cursor(dc, state, index)?;
    acknowledge_native_preview(state);
    Ok(())
}

/// The native paint path and controlled synthetic-frame fixture share this
/// compositor. Editing controls never modify the immutable capture frames.
unsafe fn render_overlay(
    reference_dc: HDC,
    state: &State,
    index: usize,
) -> Result<BackBuffer, NativeError> {
    let (width, height) = state.desktop.monitors[index].rect.dimensions()?;
    let buffer = BackBuffer::new(reference_dc, width, height, &state.budget)?;
    draw_scene(
        buffer.dc,
        state,
        index,
        None,
        &[state.desktop.monitors[index].rect],
    )?;
    draw_brush_cursor(buffer.dc, state, index)?;
    Ok(buffer)
}
unsafe fn draw_scene(
    dc: HDC,
    state: &State,
    index: usize,
    bright: Option<HDC>,
    damage: &[PhysicalRect],
) -> Result<(), NativeError> {
    let monitor = state.desktop.monitors[index];
    let frame = &state.desktop.frames.frames()[index];
    let selection = state.selection.borrow();
    let editor = state.editor.borrow();
    let editor = editor.as_ref();
    let (width, height) = monitor.rect.dimensions()?;
    let _whole_clip = SavedDc::new(dc)?;
    if bright.is_some() {
        let region = damage_region(damage, monitor.rect)?;
        SelectClipRgn(dc, Some(HRGN(region.0 .0)));
    }
    let selected = editor
        .map(|editor| editor.geometry.rect())
        .or_else(|| selection.highlight());
    let masked = editor.is_some() || selection.highlight().is_some() || state.locked.get();
    if let Some(bright) = bright {
        let _clip = SavedDc::new(dc)?;
        let region = damage_region(damage, monitor.rect)?;
        SelectClipRgn(dc, Some(HRGN(region.0 .0)));
        let outside = if masked {
            if let Some(sel) = selected.and_then(|s| s.intersection(monitor.rect)) {
                render_cache::subtract(monitor.rect, sel)
            } else {
                vec![monitor.rect]
            }
        } else {
            vec![]
        };
        for dirty in damage.iter().filter_map(|d| d.intersection(monitor.rect)) {
            let x = dirty.left - monitor.rect.left;
            let y = dirty.top - monitor.rect.top;
            BitBlt(
                dc,
                x,
                y,
                dirty.right - dirty.left,
                dirty.bottom - dirty.top,
                Some(bright),
                x,
                y,
                SRCCOPY,
            )
            .map_err(|_| NativeError::OverlayFailed)?;
            for shade in outside.iter().filter_map(|r| r.intersection(dirty)) {
                capture::shade(
                    dc,
                    RECT {
                        left: shade.left - monitor.rect.left,
                        top: shade.top - monitor.rect.top,
                        right: shade.right - monitor.rect.left,
                        bottom: shade.bottom - monitor.rect.top,
                    },
                    0,
                    204,
                )?;
            }
        }
    } else {
        frozen(dc, frame)?;
        if masked {
            capture::shade(
                dc,
                RECT {
                    left: 0,
                    top: 0,
                    right: width as i32,
                    bottom: height as i32,
                },
                0,
                204,
            )?;
        }
    }
    let window_preview = is_window_preview(state, &selection, selected, editor.is_some());
    if let Some(selected) = selected.and_then(|selected| selected.intersection(monitor.rect)) {
        let local = RECT {
            left: selected.left - monitor.rect.left,
            top: selected.top - monitor.rect.top,
            right: selected.right - monitor.rect.left,
            bottom: selected.bottom - monitor.rect.top,
        };
        {
            let _saved = SavedDc::new(dc)?;
            IntersectClipRect(dc, local.left, local.top, local.right, local.bottom);
            if bright.is_none() {
                frozen(dc, frame)?;
                if let Some(e) = editor {
                    if let Some(image) = e.preview.as_ref() {
                        draw_annotation_preview(dc, image, e.preview_rect, monitor.rect)?;
                    }
                }
            }
        }
        if !state.pin_size.is_some() {
            draw_selection_outline(dc, local, state.palette, window_preview)?;
        }
    }
    if editor.is_none()
        && selection.mode == ScreenshotMode::Region
        && !selection.hovering()
        && monitor.rect.contains(selection.cursor)
    {
        let x = selection.cursor.x - monitor.rect.left;
        let y = selection.cursor.y - monitor.rect.top;
        // The keyboard crosshair is independent of the system pointer.
        fill(
            dc,
            RECT {
                left: x.saturating_sub(9),
                top: y.saturating_sub(1),
                right: x.saturating_add(10),
                bottom: y.saturating_add(2),
            },
            state.palette.surface,
        )?;
        fill(
            dc,
            RECT {
                left: x.saturating_sub(1),
                top: y.saturating_sub(9),
                right: x.saturating_add(2),
                bottom: y.saturating_add(10),
            },
            state.palette.surface,
        )?;
        fill(
            dc,
            RECT {
                left: x.saturating_sub(8),
                top: y,
                right: x.saturating_add(9),
                bottom: y.saturating_add(1),
            },
            state.palette.foreground,
        )?;
        fill(
            dc,
            RECT {
                left: x,
                top: y.saturating_sub(8),
                right: x.saturating_add(1),
                bottom: y.saturating_add(9),
            },
            state.palette.foreground,
        )?;
    }
    let scale = monitor.dpi_x as f64 / 96.0;
    let px = |value: f64| (value * scale).round().clamp(1.0, i32::MAX as f64) as i32;
    let hint = annotation_ui::status_label_bounds(monitor.rect, monitor.dpi_x, editor.is_some());
    let mut label = RECT {
        left: hint.left - monitor.rect.left,
        top: hint.top - monitor.rect.top,
        right: hint.right - monitor.rect.left,
        bottom: hint.bottom - monitor.rect.top,
    };
    let show_hint = !state.pin_size.is_some() || editor.is_some_and(|e| e.error.is_some());
    if show_hint {
        fill(dc, label, state.palette.surface)?;
    }
    let text = if let Some(editor) = editor {
        if let Some(error) = editor.error {
            error.to_owned()
        } else if editor.outputting {
            let action = match editor.output_action {
                Some(editor::Action::Pin) => "贴图中…",
                Some(editor::Action::Copy) => "复制中…",
                _ => "保存中…",
            };
            format!("{action} · Esc 取消")
        } else {
            "Tab 切换 · Enter 执行 · Ctrl+C 复制 · Esc 取消".into()
        }
    } else if selected.is_some() {
        if state.fallback.get() && selection.hovering() {
            "窗口候选 · Enter 确认 · Esc 取消".into()
        } else {
            "Enter 确认 · Esc 取消".into()
        }
    } else {
        match selection.mode {
            ScreenshotMode::Region if state.fallback.get() => {
                "移动选择窗口或元素 · 拖动框选 · Esc 取消".into()
            }
            ScreenshotMode::Region => "单击元素 / 拖动选择 · Space 起点 · Esc 取消".into(),
            ScreenshotMode::Window => "选择窗口 · 方向键切换 · Esc 取消".into(),
        }
    };
    let font = CreateFontW(
        -px(12.0),
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        DEFAULT_PITCH.0 as u32,
        w!("Inter"),
    );
    if font.0.is_null() {
        return Err(NativeError::OverlayFailed);
    }
    let font = GdiObject(HGDIOBJ(font.0));
    let _saved = SavedDc::new(dc)?;
    SelectObject(dc, font.0);
    SetTextColor(
        dc,
        color(if editor.is_some_and(|editor| editor.error.is_some()) {
            state.palette.destructive
        } else {
            state.palette.foreground
        }),
    );
    SetBkMode(dc, TRANSPARENT);
    label.left += px(8.0);
    label.right -= px(8.0);
    let mut text: Vec<u16> = text.encode_utf16().collect();
    if show_hint {
        DrawTextW(
            dc,
            &mut text,
            &mut label,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
    }
    if let Some(editor) = editor {
        if editor.tool.is_none() && !editor.fixed_frame {
            draw_handles(dc, state, editor, monitor.rect)?;
        }
    }
    if let Some(outline) = editor.and_then(|editor| text_outline(state, editor)) {
        if outline.intersection(monitor.rect).is_some() {
            draw_dashed_outline(
                dc,
                RECT {
                    left: outline.left - monitor.rect.left,
                    top: outline.top - monitor.rect.top,
                    right: outline.right - monitor.rect.left,
                    bottom: outline.bottom - monitor.rect.top,
                },
                0xffffff,
            )?;
        }
    }
    if let Some(rect) = selected {
        if let Some(bounds) = size_badge(state, rect, index) {
            let (width, height) = state.pin_size.unwrap_or(rect.dimensions()?);
            let mut label = RECT {
                left: bounds.left - monitor.rect.left,
                top: bounds.top - monitor.rect.top,
                right: bounds.right - monitor.rect.left,
                bottom: bounds.bottom - monitor.rect.top,
            };
            fill(dc, label, state.palette.surface)?;
            SetTextColor(dc, color(state.palette.foreground));
            let mut text: Vec<_> = format!("{width} × {height} px").encode_utf16().collect();
            DrawTextW(dc, &mut text, &mut label, DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_END_ELLIPSIS);
        }
    }
    Ok(())
}
unsafe fn draw_selection_outline(
    dc: HDC,
    rect: RECT,
    palette: OverlayPalette,
    window_preview: bool,
) -> Result<(), NativeError> {
    if window_preview {
        let border = brush(palette.selection_border)?;
        if FrameRect(dc, &rect, HBRUSH(border.0 .0)) == 0 {
            return Err(NativeError::OverlayFailed);
        }
        let inner = RECT {
            left: rect.left + 1,
            top: rect.top + 1,
            right: rect.right - 1,
            bottom: rect.bottom - 1,
        };
        if inner.right > inner.left && inner.bottom > inner.top {
            FrameRect(dc, &inner, HBRUSH(border.0 .0));
        }
        return Ok(());
    }

    draw_dashed_outline(dc, rect, palette.selection_green)
}

unsafe fn draw_dashed_outline(dc: HDC, rect: RECT, stroke_color: u32) -> Result<(), NativeError> {
    let stroke = LOGBRUSH {
        lbStyle: BS_SOLID,
        lbColor: color(stroke_color),
        lbHatch: 0,
    };
    let pen = ExtCreatePen(
        PS_GEOMETRIC | PS_USERSTYLE | PS_ENDCAP_FLAT | PS_JOIN_MITER,
        2,
        &stroke,
        Some(&[5, 4]),
    );
    if pen.0.is_null() {
        return Err(NativeError::OverlayFailed);
    }
    let pen = GdiObject(HGDIOBJ(pen.0));
    let _saved = SavedDc::new(dc)?;
    SelectObject(dc, pen.0);
    SelectObject(dc, GetStockObject(HOLLOW_BRUSH));
    SetBkMode(dc, TRANSPARENT);
    Rectangle(dc, rect.left, rect.top, rect.right, rect.bottom)
        .ok()
        .map_err(|_| NativeError::OverlayFailed)
}

unsafe fn draw_brush_cursor(dc: HDC, state: &State, index: usize) -> Result<(), NativeError> {
    let monitor = state.desktop.monitors[index];
    let editor = state.editor.borrow();
    let Some(editor) = editor.as_ref() else {
        return Ok(());
    };
    if editor.tool == Some(editor::Tool::Mosaic) {
        if let Some(point) = editor
            .cursor
            .filter(|p| editor.geometry.rect().contains(*p))
        {
            let pen = CreatePen(PS_SOLID, 1, color(state.palette.primary));
            if pen.0.is_null() {
                return Err(NativeError::OverlayFailed);
            }
            let pen = GdiObject(HGDIOBJ(pen.0));
            let _saved = SavedDc::new(dc)?;
            let r = editor.geometry.rect();
            IntersectClipRect(
                dc,
                r.left - monitor.rect.left,
                r.top - monitor.rect.top,
                r.right - monitor.rect.left,
                r.bottom - monitor.rect.top,
            );
            let pointer_dpi = state
                .desktop
                .monitors
                .iter()
                .find(|m| m.rect.contains(point))
                .map(|m| m.dpi_x)
                .unwrap_or(96);
            let radius = editor.brush_radius(pointer_dpi) as i32;
            let x = point.x - monitor.rect.left;
            let y = point.y - monitor.rect.top;
            SelectObject(dc, pen.0);
            SelectObject(dc, GetStockObject(HOLLOW_BRUSH));
            let _ = Ellipse(dc, x - radius, y - radius, x + radius + 1, y + radius + 1);
        }
    }
    Ok(())
}

unsafe fn draw_annotation_preview(
    dc: HDC,
    image: &BudgetedImage,
    rect: PhysicalRect,
    monitor: PhysicalRect,
) -> Result<(), NativeError> {
    let visible = RECT {
        left: rect.left - monitor.left,
        top: rect.top - monitor.top,
        right: rect.right - monitor.left,
        bottom: rect.bottom - monitor.top,
    };
    if !RectVisible(dc, &visible).as_bool() {
        return Ok(());
    }
    #[repr(C)]
    struct RgbaInfo {
        header: BITMAPINFOHEADER,
        masks: [u32; 3],
    }
    let info = RgbaInfo {
        header: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: image.width() as i32,
            biHeight: -(image.height() as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_BITFIELDS.0,
            ..Default::default()
        },
        masks: [0xff, 0xff00, 0xff0000],
    };
    if StretchDIBits(
        dc,
        rect.left - monitor.left,
        rect.top - monitor.top,
        image.width() as i32,
        image.height() as i32,
        0,
        0,
        image.width() as i32,
        image.height() as i32,
        Some(image.image().pixels.as_ptr().cast()),
        &*(&info as *const _ as *const BITMAPINFO),
        DIB_RGB_COLORS,
        SRCCOPY,
    ) == 0
    {
        return Err(NativeError::OverlayFailed);
    }
    Ok(())
}

unsafe fn draw_handles(
    dc: HDC,
    state: &State,
    editor: &editor::Editor,
    monitor: PhysicalRect,
) -> Result<(), NativeError> {
    let rect = editor.geometry.rect();
    for handle in Handle::ALL {
        let center = handle.center(rect);
        let dpi = state
            .desktop
            .monitors
            .iter()
            .find(|m| m.rect.contains(center))
            .or_else(|| {
                state.desktop.monitors.iter().min_by_key(|m| {
                    let dx = i64::from(center.x)
                        - i64::from(center.x.clamp(m.rect.left, m.rect.right - 1));
                    let dy = i64::from(center.y)
                        - i64::from(center.y.clamp(m.rect.top, m.rect.bottom - 1));
                    dx * dx + dy * dy
                })
            })
            .map_or(96, |m| m.dpi_x);
        let visual = handle.visual_rect(rect, dpi);
        let Some(visible) = visual.intersection(monitor) else {
            continue;
        };
        let local = RECT {
            left: visible.left - monitor.left,
            top: visible.top - monitor.top,
            right: visible.right - monitor.left,
            bottom: visible.bottom - monitor.top,
        };
        fill(dc, local, state.palette.primary_foreground)?;
        let border = brush(state.palette.selection_border)?;
        FrameRect(dc, &local, HBRUSH(border.0 .0));
        if editor.focus == editor::Focus::Handle(handle) {
            let thickness = ((2 * dpi + 48) / 96).max(1) as i32;
            let focus = RECT {
                left: local.left - thickness,
                top: local.top - thickness,
                right: local.right + thickness,
                bottom: local.bottom + thickness,
            };
            FrameRect(dc, &focus, HBRUSH(border.0 .0));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};
    #[test]
    fn completed_publication_survives_cleanup_cancellation_and_foreground_loss() {
        let saved = std::path::PathBuf::from("actual-desktop-result.png");
        let result = finish_cancel(
            Ok(SelectionResult::Completed {
                output: OutputSuccess::Saved(saved.clone()),
            }),
            Some(CancelReason::Requested),
        );
        assert!(
            matches!(finalize_ownership(result, false), Ok(SelectionResult::Completed { output: OutputSuccess::Saved(path) }) if path == saved)
        );
    }
    #[test]
    fn unsuccessful_selection_still_obeys_cleanup_cancellation() {
        assert!(matches!(
            finish_cancel(
                Err(NativeError::CaptureFailed),
                Some(CancelReason::SessionChanged)
            ),
            Ok(SelectionResult::Cancelled(CancelReason::SessionChanged))
        ));
    }
    #[test]
    fn hidden_native_toolbar_has_accessible_names_routes_actions_and_renders_both_themes() {
        // All messages target this fixture's hidden HWND; no input is injected
        // into the desktop, provider or any application belonging to the user.
        let _dpi = DpiContext::enter().unwrap();
        let cancellation = Cancellation::default();
        let class = WindowClass::register().unwrap();
        let bounds = PhysicalRect {
            left: 0,
            top: 0,
            right: 400,
            bottom: 300,
        };
        let budget = PixelBudget::new(16 * 1024 * 1024);
        let mut image = BudgetedImage::allocate(400, 300, &budget).unwrap();
        for (index, pixel) in image.pixels_mut().chunks_exact_mut(4).enumerate() {
            let x = index % 400;
            let y = index / 400;
            pixel.copy_from_slice(&[120 + (x / 4) as u8, 110 + (y / 3) as u8, 180, 255]);
        }
        let frames = crate::screenshot::geometry::FrameSet::new(vec![(bounds, image)]).unwrap();
        let mut state = Box::new(State {
            pin_size: None,
            desktop: Arc::new(capture::Desktop {
                monitors: vec![capture::Monitor {
                    rect: bounds,
                    dpi_x: 96,
                    dpi_y: 96,
                }],
                frames,
                candidates: vec![],
                bounds,
            }),
            budget,
            selection: RefCell::new(SelectionState::new(
                ScreenshotMode::Region,
                PhysicalPoint { x: 0, y: 0 },
                vec![],
            )),
            editor: RefCell::new(editor::Editor::new(
                PhysicalRect {
                    left: 50,
                    top: 50,
                    right: 200,
                    bottom: 180,
                },
                bounds,
            )),
            text: RefCell::new(None),
            presentation: RefCell::new(NativePresentation::default()),
            palette: OverlayPalette {
                foreground: 0xffffff,
                surface: 0x202020,
                selection_border: 0x888888,
                selection_green: 0x59d499,
                mask: 0,
                mask_opacity: 128,
                primary: 0xffffff,
                primary_foreground: 0,
                destructive: 0xff0000,
            },
            locked: Cell::new(true),
            fallback: Cell::new(false),
            target: Cell::new(None),
            scope: Cell::new(None),
            presented_at: Cell::new(None),
            presented_candidate: Cell::new(None),
            events: RefCell::new(VecDeque::new()),
            closing: Cell::new(false),
        });
        let context = Box::new(WindowContext {
            state: &*state,
            index: 0,
            cancellation: &cancellation,
        });
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class.name.as_ptr()),
                w!("UiPilot screenshot test fixture"),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                400,
                300,
                None,
                None,
                Some(class.instance),
                Some(&*context as *const _ as *const _),
            )
            .unwrap()
        };
        let window = OwnedWindow {
            hwnd,
            _context: context,
            session_notifications: false,
        };
        let toolbar = unsafe { toolbar::Toolbar::new(hwnd).unwrap() };
        for (index, button) in toolbar.buttons.iter().enumerate() {
            let action = editor::Button::ALL[index];
            let mut caption = [0u16; 32];
            let length = unsafe { GetWindowTextW(button.hwnd, &mut caption) };
            assert_eq!(
                String::from_utf16_lossy(&caption[..length as usize]),
                toolbar::name(action)
            );
            assert_ne!(
                unsafe { GetWindowLongPtrW(button.hwnd, GWL_STYLE) } as u32 & WS_TABSTOP.0,
                0
            );
            unsafe {
                SendMessageW(button.hwnd, BM_CLICK, None, None);
            }
            assert!(state
                .events
                .borrow_mut()
                .drain(..)
                .any(|event| matches!(event, Event::Button(b) if b == action)));
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_COMMAND,
                    Some(WPARAM(toolbar::id(action) | ((BN_SETFOCUS as usize) << 16))),
                    Some(LPARAM(button.hwnd.0 as isize)),
                );
            }
            assert!(
                matches!(state.events.borrow_mut().pop_front(), Some(Event::ButtonFocused(b)) if b == action)
            );
            unsafe {
                assert_eq!(
                    SendMessageW(
                        button.tooltip,
                        windows::Win32::UI::Controls::TTM_GETTOOLCOUNT,
                        None,
                        None
                    )
                    .0,
                    1
                );
            }
        }
        unsafe {
            SendMessageW(
                hwnd,
                WM_KEYDOWN,
                Some(WPARAM(VK_TAB.0 as usize)),
                Some(LPARAM(0)),
            );
        }
        assert!(matches!(
            state.events.borrow_mut().pop_front(),
            Some(Event::Key(9, _, _))
        ));
        let edge_rect = PhysicalRect {
            left: 50,
            top: 50,
            right: 399,
            bottom: 299,
        };
        for down in [
            PhysicalPoint { x: 399, y: 174 },
            PhysicalPoint { x: 224, y: 299 },
            PhysicalPoint { x: 399, y: 299 },
        ] {
            *state.editor.borrow_mut() = editor::Editor::new(edge_rect, bounds);
            assert!(state
                .editor
                .borrow_mut()
                .as_mut()
                .unwrap()
                .down(down, &editor_monitors(&state)));
            let up = pointer_point(down, &state);
            state.editor.borrow_mut().as_mut().unwrap().up(up);
            assert_eq!(
                state.editor.borrow().as_ref().unwrap().geometry.rect(),
                edge_rect,
                "native down/map/up must preserve a stationary edge click"
            );
        }
        let original_rect = PhysicalRect {
            left: 50,
            top: 50,
            right: 200,
            bottom: 180,
        };
        *state.editor.borrow_mut() = editor::Editor::new(original_rect, bounds);
        assert!(state
            .editor
            .borrow_mut()
            .as_mut()
            .unwrap()
            .down(PhysicalPoint { x: 200, y: 115 }, &editor_monitors(&state)));
        assert_eq!(
            pointer_point(PhysicalPoint { x: 399, y: 299 }, &state),
            PhysicalPoint { x: 400, y: 300 },
            "captured editing drag reaches half-open desktop edges"
        );
        let up = pointer_point(PhysicalPoint { x: 399, y: 115 }, &state);
        state.editor.borrow_mut().as_mut().unwrap().up(up);
        assert_eq!(
            state
                .editor
                .borrow()
                .as_ref()
                .unwrap()
                .geometry
                .rect()
                .right,
            400
        );
        *state.editor.borrow_mut() = editor::Editor::new(original_rect, bounds);
        // Keep annotations below the 192 DPI header while testing a compact monitor.
        *state.editor.borrow_mut() = editor::Editor::new(
            PhysicalRect {
                left: 50,
                top: 100,
                right: 350,
                bottom: 280,
            },
            bounds,
        );
        // The controlled invisible HWND exercises the real EDIT -> shared raster -> document path.
        state
            .editor
            .borrow_mut()
            .as_mut()
            .unwrap()
            .activate(editor::Button::Text);
        assert!(begin_text(&state, &[hwnd], PhysicalPoint { x: 60, y: 140 }));
        let input = state.text.borrow().as_ref().unwrap().input.hwnd();
        unsafe {
            SendMessageW(
                input,
                WM_SETTEXT,
                None,
                Some(LPARAM(w!("中文标注\r\n第二行").as_ptr() as isize)),
            );
        }
        assert!(commit_text(&state));
        let original_clip = state
            .editor
            .borrow()
            .as_ref()
            .unwrap()
            .history
            .snapshot()
            .annotations()[0]
            .clip();
        assert!(begin_text(&state, &[hwnd], PhysicalPoint { x: 62, y: 142 }));
        let input = state.text.borrow().as_ref().unwrap().input.hwnd();
        unsafe {
            SendMessageW(
                input,
                WM_SETTEXT,
                None,
                Some(LPARAM(w!("中文修改\r\n第二行").as_ptr() as isize)),
            );
        }
        assert!(commit_text(&state));
        {
            let mut ed = state.editor.borrow_mut();
            let e = ed.as_mut().unwrap();
            assert_eq!(e.history.snapshot().annotations().len(), 1);
            assert_eq!(e.history.snapshot().annotations()[0].clip(), original_clip);
            e.travel(false, state.desktop.frames.frames(), &state.budget)
                .unwrap();
            let snapshot = e.history.snapshot();
            let crate::screenshot::annotations::Annotation::Text(text) =
                snapshot.annotations()[0].as_ref()
            else {
                panic!("text layer")
            };
            assert_eq!(text.content, "中文标注\n第二行");
            e.travel(true, state.desktop.frames.frames(), &state.budget)
                .unwrap();
            e.activate(editor::Button::Rectangle);
            e.down(PhysicalPoint { x: 140, y: 110 }, &editor_monitors(&state));
            e.up(PhysicalPoint { x: 190, y: 130 });
            e.commit_pending(state.desktop.frames.frames(), &state.budget)
                .unwrap();
            e.activate(editor::Button::Mosaic);
            e.down(PhysicalPoint { x: 70, y: 150 }, &editor_monitors(&state));
            e.moved(PhysicalPoint { x: 170, y: 150 });
            e.up(PhysicalPoint { x: 180, y: 150 });
            e.commit_pending(state.desktop.frames.frames(), &state.budget)
                .unwrap();
            e.activate(editor::Button::Mosaic);
            assert_eq!(
                e.preview.as_ref().unwrap().image().pixels,
                e.history
                    .snapshot()
                    .compose(state.desktop.frames.frames(), &state.budget)
                    .unwrap()
                    .image()
                    .pixels
            );
        }
        // An outside canvas Down commits text without inventing an invalid new input/error.
        assert!(begin_text(
            &state,
            &[hwnd],
            PhysicalPoint { x: 300, y: 220 }
        ));
        let text_hwnd = state.text.borrow().as_ref().unwrap().input.hwnd();
        unsafe {
            SendMessageW(
                text_hwnd,
                WM_SETTEXT,
                None,
                Some(LPARAM(w!("框外提交").as_ptr() as isize)),
            );
        }
        assert!(begin_text(&state, &[hwnd], PhysicalPoint { x: 10, y: 290 }));
        assert!(state.text.borrow().is_none());
        assert!(state.editor.borrow().as_ref().unwrap().error.is_none());
        assert_eq!(
            state
                .editor
                .borrow()
                .as_ref()
                .unwrap()
                .history
                .snapshot()
                .annotations()
                .len(),
            4
        );
        state
            .editor
            .borrow_mut()
            .as_mut()
            .unwrap()
            .travel(false, state.desktop.frames.frames(), &state.budget)
            .unwrap();
        for fixture_dpi in [96, 144, 192] {
            Arc::get_mut(&mut state.desktop).unwrap().monitors[0].dpi_x = fixture_dpi;
            for (name, foreground, surface, primary, primary_foreground, selection_border) in [
                ("light", 0x18191a, 0xf8f8f9, 0x000000, 0xffffff, 0x18191a),
                ("dark", 0xffffff, 0x171919, 0xffffff, 0x000000, 0xffffff),
            ] {
                state.palette = OverlayPalette {
                    foreground,
                    surface,
                    primary,
                    primary_foreground,
                    selection_border,
                    selection_green: if name == "dark" { 0x59d499 } else { 0x168c59 },
                    mask: 0,
                    mask_opacity: 128,
                    destructive: 0xc62828,
                };
                unsafe {
                    let buffer = render_overlay(HDC::default(), &state, 0).unwrap();
                    let editor = state.editor.borrow();
                    let editor = editor.as_ref().unwrap();
                    for handle in Handle::ALL {
                        let center = handle.center(editor.geometry.rect());
                        assert_eq!(
                            GetPixel(buffer.dc, center.x, center.y),
                            color(primary_foreground),
                            "all eight native handle centers are visible in {name}"
                        );
                    }
                    let layout =
                        annotation_ui::layout(editor.geometry.rect(), bounds, fixture_dpi, 0, &[]);
                    for (index, button) in toolbar.buttons.iter().enumerate() {
                        let c = layout.cells[index];
                        let left = c.left;
                        let top = c.top;
                        let right = c.right;
                        let bottom = c.bottom;
                        let center = (left + right) / 2;
                        let scale = |v: i32| (v * fixture_dpi as i32 + 48) / 96;
                        let focus_y = bottom - scale(2);
                        let item = DRAWITEMSTRUCT {
                            CtlID: toolbar::id(editor::Button::ALL[index]) as u32,
                            hwndItem: button.hwnd,
                            hDC: buffer.dc,
                            itemState: windows::Win32::UI::Controls::ODS_FOCUS,
                            rcItem: RECT {
                                left,
                                top,
                                right,
                                bottom,
                            },
                            ..Default::default()
                        };
                        let mut item = item;
                        if !editor.enabled(editor::Button::ALL[index]) {
                            item.itemState.0 |= windows::Win32::UI::Controls::ODS_DISABLED.0;
                        }
                        toolbar::draw_at_dpi(state.palette, false, true, &item, fixture_dpi)
                            .unwrap();
                        let background = primary_foreground;
                        assert_eq!(
                            GetPixel(buffer.dc, left + scale(3), (top + bottom) / 2),
                            color(background),
                            "every action uses the same monochrome background in {name}"
                        );
                        for y in top..bottom {
                            for x in left..right {
                                let rgb = GetPixel(buffer.dc, x, y).0;
                                assert_eq!(
                                    rgb & 255,
                                    (rgb >> 8) & 255,
                                    "no colored action in {name}"
                                );
                                assert_eq!(
                                    rgb & 255,
                                    (rgb >> 16) & 255,
                                    "no colored action in {name}"
                                );
                            }
                        }
                        assert_eq!(
                            GetPixel(buffer.dc, center, top),
                            color(background),
                            "toolbar icons must not have an enclosing focus frame in {name}"
                        );
                        assert_eq!(
                            GetPixel(buffer.dc, center, focus_y),
                            color(primary),
                            "keyboard focus uses a short underline in {name}"
                        );
                        let mut different = 0;
                        for y in top + scale(6)..bottom - scale(6) {
                            for x in left + scale(6)..right - scale(6) {
                                if GetPixel(buffer.dc, x, y) != color(background) {
                                    different += 1;
                                }
                            }
                        }
                        assert!(
                            different > 15,
                            "canonical icon must be actually painted for action {index} in {name}"
                        );
                        let item = DRAWITEMSTRUCT {
                            itemState: if index == 2 {
                                windows::Win32::UI::Controls::ODS_FOCUS
                            } else {
                                windows::Win32::UI::Controls::ODS_DEFAULT
                            },
                            ..item
                        };
                        toolbar::draw_at_dpi(state.palette, false, false, &item, fixture_dpi)
                            .unwrap();
                        assert_eq!(
                            GetPixel(buffer.dc, center, focus_y),
                            color(background),
                            "initial or mouse focus must not decorate the icon in {name}"
                        );
                    }
                    // Bright selection and shaded outside are composed from the
                    // fixture's frozen frame, using the production native renderer.
                    assert_eq!(GetPixel(buffer.dc, 100, 240), color(0x91beb4));
                    assert_ne!(GetPixel(buffer.dc, 350, 250), color(0xcf_c1_b4));
                    let _ = GdiFlush();
                    let mut bitmap = BITMAP::default();
                    assert_ne!(
                        GetObjectW(
                            HGDIOBJ(buffer.bitmap.0),
                            std::mem::size_of::<BITMAP>() as i32,
                            Some((&mut bitmap as *mut BITMAP).cast())
                        ),
                        0
                    );
                    let bits =
                        std::slice::from_raw_parts(bitmap.bmBits.cast::<u8>(), 400 * 300 * 4);
                    let mut rgba = bits.to_vec();
                    for pixel in rgba.chunks_exact_mut(4) {
                        pixel.swap(0, 2);
                        pixel[3] = 255;
                    }
                    let png = crate::screenshot::output::encode_png(400, 300, &rgba).unwrap();
                    let artifact = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                        "../.superpowers/sdd/toolbar-pin/native-editor-{name}-{fixture_dpi}.png"
                    ));
                    std::fs::create_dir_all(artifact.parent().unwrap()).unwrap();
                    std::fs::write(artifact, png).unwrap();
                }
                {
                    let mut ed = state.editor.borrow_mut();
                    let e = ed.as_mut().unwrap();
                    e.tool = Some(editor::Tool::Mosaic);
                    e.cursor = Some(PhysicalPoint { x: 260, y: 220 });
                }
                unsafe {
                    let buffer = render_overlay(HDC::default(), &state, 0).unwrap();
                    let ed = state.editor.borrow();
                    let e = ed.as_ref().unwrap();
                    let properties = toolbar::Property::ALL
                        .into_iter()
                        .filter(|p| p.visible(e.tool))
                        .collect::<Vec<_>>();
                    let layout = annotation_ui::layout(
                        e.geometry.rect(),
                        bounds,
                        fixture_dpi,
                        properties.len(),
                        &[],
                    );
                    for (index, button) in toolbar.buttons.iter().enumerate() {
                        let c = layout.cells[index];
                        let mut item = DRAWITEMSTRUCT {
                            CtlID: toolbar::id(editor::Button::ALL[index]) as u32,
                            hwndItem: button.hwnd,
                            hDC: buffer.dc,
                            rcItem: RECT {
                                left: c.left,
                                top: c.top,
                                right: c.right,
                                bottom: c.bottom,
                            },
                            ..Default::default()
                        };
                        if !e.enabled(editor::Button::ALL[index]) {
                            item.itemState.0 |= windows::Win32::UI::Controls::ODS_DISABLED.0;
                        }
                        if index == 0 {
                            item.itemState.0 |= windows::Win32::UI::Controls::ODS_SELECTED.0;
                        }
                        toolbar::draw_at_dpi(state.palette, false, false, &item, fixture_dpi)
                            .unwrap();
                        if index == 0 {
                            let face = GetPixel(buffer.dc, c.left + 2, c.top + 2).0;
                            assert_ne!(
                                face,
                                color(state.palette.primary_foreground).0,
                                "active tool differs visibly from idle"
                            );
                            assert_eq!(face & 255, (face >> 8) & 255);
                            assert_eq!(face & 255, (face >> 16) & 255);
                        }
                    }
                    for (i, p) in properties.into_iter().enumerate() {
                        let c = layout.cells[9 + i];
                        let item = DRAWITEMSTRUCT {
                            hDC: buffer.dc,
                            rcItem: RECT {
                                left: c.left,
                                top: c.top,
                                right: c.right,
                                bottom: c.bottom,
                            },
                            ..Default::default()
                        };
                        toolbar::draw_property_at_dpi(
                            state.palette,
                            p,
                            p.selected(e),
                            &item,
                            fixture_dpi,
                        )
                        .unwrap();
                    }
                    let mut bitmap = BITMAP::default();
                    GetObjectW(
                        HGDIOBJ(buffer.bitmap.0),
                        std::mem::size_of::<BITMAP>() as i32,
                        Some((&mut bitmap as *mut BITMAP).cast()),
                    );
                    let _ = GdiFlush();
                    let mut rgba =
                        std::slice::from_raw_parts(bitmap.bmBits.cast::<u8>(), 400 * 300 * 4)
                            .to_vec();
                    for pixel in rgba.chunks_exact_mut(4) {
                        pixel.swap(0, 2);
                        pixel[3] = 255;
                    }
                    let png = crate::screenshot::output::encode_png(400, 300, &rgba).unwrap();
                    let artifact=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../.superpowers/sdd/toolbar-pin/native-annotations-{name}-{fixture_dpi}.png"));
                    std::fs::write(artifact, png).unwrap();
                }
                state.editor.borrow_mut().as_mut().unwrap().tool = None;
            }
        }
        let temporary = std::env::temp_dir().join(format!(
            "uipilot-overlay-output-{}-{}",
            std::process::id(),
            unsafe { GetCurrentThreadId() }
        ));
        std::fs::create_dir_all(&temporary).unwrap();
        let failed = start_output(
            &state,
            &cancellation,
            Some(temporary.join("missing")),
            editor::Action::Save,
            Arc::new(pin::PinManager::default()),
            None,
        )
        .unwrap()
        .unwrap();
        let error = failed
            .result
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap_err();
        state.editor.borrow_mut().as_mut().unwrap().failed(&error);
        assert_eq!(
            state
                .editor
                .borrow()
                .as_ref()
                .unwrap()
                .history
                .snapshot()
                .annotations()
                .len(),
            3
        );
        assert!(state.editor.borrow().as_ref().unwrap().history.can_undo());
        let output = start_output(
            &state,
            &cancellation,
            Some(temporary.clone()),
            editor::Action::Save,
            Arc::new(pin::PinManager::default()),
            None,
        )
        .unwrap()
        .unwrap();
        let success = output
            .result
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let OutputSuccess::Saved(path) = success else {
            panic!("save fixture should publish a PNG")
        };
        let expected = state
            .editor
            .borrow()
            .as_ref()
            .unwrap()
            .history
            .snapshot()
            .compose(state.desktop.frames.frames(), &state.budget)
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(),crate::screenshot::output::encode_png(expected.width(),expected.height(),&expected.image().pixels).unwrap(),"output contains exactly the shared annotated pixels, excluding handles, status label and real child buttons");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(temporary).unwrap();
        drop(expected);
        // A new input can fail before HWND creation when its composed background is over budget.
        // Exercise that exact text-start path independently of the retained-input submission case.
        let prior = state
            .editor
            .borrow_mut()
            .replace(
                editor::Editor::new(
                    PhysicalRect {
                        left: 50,
                        top: 100,
                        right: 350,
                        bottom: 280,
                    },
                    bounds,
                )
                .unwrap(),
            )
            .unwrap();
        let startup_budget = state
            .budget
            .reserve(16 * 1024 * 1024 - state.budget.used())
            .unwrap();
        state.events.borrow_mut().clear();
        assert!(!begin_text(
            &state,
            &[hwnd],
            PhysicalPoint { x: 300, y: 220 }
        ));
        assert!(state.text.borrow().is_none());
        assert!(state.editor.borrow().as_ref().unwrap().error.is_some());
        assert!(
            state
                .events
                .borrow_mut()
                .drain(..)
                .any(|e| matches!(e, Event::Refresh)),
            "failed text startup schedules the error hint"
        );
        assert!(state
            .editor
            .borrow()
            .as_ref()
            .unwrap()
            .history
            .snapshot()
            .annotations()
            .is_empty());
        drop(startup_budget);
        *state.editor.borrow_mut() = Some(prior);
        {
            let mut ed = state.editor.borrow_mut();
            let e = ed.as_mut().unwrap();
            e.failed("ClipboardBusy");
            e.error = None;
        }
        assert!(begin_text(
            &state,
            &[hwnd],
            PhysicalPoint { x: 300, y: 220 }
        ));
        let text_hwnd = state.text.borrow().as_ref().unwrap().input.hwnd();
        unsafe {
            SendMessageW(
                text_hwnd,
                WM_SETTEXT,
                None,
                Some(LPARAM(w!("待提交中文").as_ptr() as isize)),
            );
        }
        let _exhausted = state
            .budget
            .reserve(16 * 1024 * 1024 - state.budget.used())
            .unwrap();
        state.events.borrow_mut().clear();
        let save_index = editor::Button::ALL
            .iter()
            .position(|b| *b == editor::Button::Save)
            .unwrap();
        unsafe {
            SendMessageW(toolbar.buttons[save_index].hwnd, BM_CLICK, None, None);
        }
        let button = state
            .events
            .borrow_mut()
            .drain(..)
            .find_map(|event| {
                if let Event::Button(b) = event {
                    Some(b)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(button_action(&state, button), editor::Action::None);
        assert_eq!(
            state.text.borrow().as_ref().unwrap().input.hwnd(),
            text_hwnd,
            "failed toolbar submit retains the original input"
        );
        assert!(state.editor.borrow().as_ref().unwrap().error.is_some());
        assert!(
            state
                .events
                .borrow_mut()
                .drain(..)
                .any(|e| matches!(e, Event::Refresh)),
            "failed button submit schedules error repaint"
        );
        assert_eq!(
            state
                .text
                .borrow()
                .as_ref()
                .unwrap()
                .input
                .route_key(WM_KEYDOWN, 13, true),
            text_input::KeyRoute::Submit
        );
        assert!(!commit_text(&state));
        assert!(
            state
                .events
                .borrow_mut()
                .drain(..)
                .any(|e| matches!(e, Event::Refresh)),
            "Ctrl+Enter failure schedules error repaint"
        );
        assert_eq!(
            state
                .editor
                .borrow()
                .as_ref()
                .unwrap()
                .history
                .snapshot()
                .annotations()
                .len(),
            3
        );
        let cancel_index = editor::Button::ALL
            .iter()
            .position(|b| *b == editor::Button::Cancel)
            .unwrap();
        unsafe {
            SendMessageW(toolbar.buttons[cancel_index].hwnd, BM_CLICK, None, None);
        }
        let button = state
            .events
            .borrow_mut()
            .drain(..)
            .find_map(|event| {
                if let Event::Button(b) = event {
                    Some(b)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(
            button_action(&state, button),
            editor::Action::Terminate,
            "explicit cancel bypasses failed text rendering"
        );
        terminate(&state, &cancellation);
        assert_eq!(cancellation.reason(), Some(CancelReason::User));
        assert!(state.text.borrow().is_none());
        state.closing.set(true);
        drop(toolbar);
        drop(window);
    }
    #[test]
    fn rejected_latest_completion_requeues_without_consuming_a_newer_request() {
        let point = PhysicalPoint { x: 20, y: 20 };
        let mut pending = Some((3, point));
        let mut applied = 1;
        finish_probe_request(&mut pending, &mut applied, 2, point);
        assert_eq!(pending, Some((3, point)));
        assert_eq!(applied, 1);
        finish_probe_request(&mut pending, &mut applied, 3, point);
        assert!(
            pending.is_none(),
            "latest completion must allow a fresh request even when its hit was rejected"
        );
        assert_eq!(applied, 3);
    }
    #[test]
    fn overlapping_native_sibling_scope_rejects_historical_hit_but_same_scope_accepts() {
        let queried = PhysicalPoint { x: 20, y: 20 };
        let cursor = PhysicalPoint { x: 40, y: 20 };
        let rect = PhysicalRect {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        assert!(!reply_applies(
            Some((3, cursor)),
            1,
            2,
            queried,
            Some(rect),
            cursor,
            false
        ));
        assert!(reply_applies(
            Some((3, cursor)),
            1,
            2,
            queried,
            Some(rect),
            cursor,
            true
        ));
        assert!(!reply_applies(
            Some((3, cursor)),
            1,
            3,
            cursor,
            Some(rect),
            cursor,
            false
        ));
    }
    #[test]
    fn moving_within_completed_hit_does_not_wait_for_an_exact_stationary_point() {
        let queried = PhysicalPoint { x: 20, y: 20 };
        let cursor = PhysicalPoint { x: 24, y: 22 };
        let rect = PhysicalRect {
            left: 10,
            top: 10,
            right: 30,
            bottom: 30,
        };
        assert!(reply_applies(
            Some((3, cursor)),
            1,
            2,
            queried,
            Some(rect),
            cursor,
            true
        ));
        assert!(!reply_applies(
            Some((3, cursor)),
            2,
            2,
            queried,
            Some(rect),
            cursor,
            true
        ));
        assert!(!reply_applies(
            Some((3, cursor)),
            1,
            2,
            queried,
            None,
            cursor,
            true
        ));
        assert!(!reply_applies(
            None,
            1,
            2,
            queried,
            Some(rect),
            cursor,
            true
        ));
        assert!(!reply_applies(
            Some((3, cursor)),
            1,
            4,
            queried,
            Some(rect),
            cursor,
            true
        ));
        let outside = PhysicalPoint { x: 30, y: 22 };
        assert!(!reply_applies(
            Some((3, outside)),
            1,
            2,
            queried,
            Some(rect),
            outside,
            true
        ));
        assert!(reply_applies(
            Some((3, cursor)),
            2,
            3,
            cursor,
            None,
            cursor,
            true
        ));
    }
    #[test]
    fn captured_candidates_reject_live_movement_and_changed_occlusion() {
        let point = PhysicalPoint { x: 20, y: 20 };
        let rect = PhysicalRect {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        let original = vec![WindowCandidate {
            id: 1,
            rect,
            z_order: 0,
        }];
        assert!(same_visible_window(&original, &original, point));
        let moved = vec![WindowCandidate {
            id: 1,
            rect: PhysicalRect { left: 10, ..rect },
            z_order: 0,
        }];
        assert!(!same_visible_window(&original, &moved, point));
        let popup = vec![
            WindowCandidate {
                id: 2,
                rect,
                z_order: 0,
            },
            WindowCandidate {
                id: 1,
                rect,
                z_order: 1,
            },
        ];
        assert!(!same_visible_window(&original, &popup, point));
        assert!(!same_visible_window(&popup, &original, point));
        assert!(!same_visible_window(&original, &[], point));
    }
    #[test]
    fn unchanged_presentation_keeps_seen_candidate_selectable_during_repaint() {
        let a = (Some(42), Some((0, 0, 100, 100)));
        let b = (Some(43), Some((10, 10, 110, 110)));
        let mut stamp = Some(90);
        // A already seen; mouse move within A requests harmless repaint at 101.
        if presentation_changed(Some(a), a) {
            stamp = Some(101);
        }
        assert!(input_after_presentation(100, stamp));
        if presentation_changed(Some(a), b) {
            stamp = Some(102);
        }
        assert!(!input_after_presentation(100, stamp));
        assert!(presentation_changed(None, a));
        assert!(presentation_changed(Some(a), (None, None)));
        assert!(!presentation_changed(
            Some((None, None)),
            (None::<i32>, None::<(i32, i32, i32, i32)>)
        ));
    }
    #[test]
    fn window_arrow_then_enter_uses_new_presented_identity_without_tick() {
        let p = PhysicalPoint { x: 20, y: 20 };
        let a = PhysicalRect {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        let b = PhysicalRect {
            left: 200,
            top: 0,
            right: 300,
            bottom: 100,
        };
        let mut selection = SelectionState::new(
            ScreenshotMode::Window,
            p,
            vec![
                WindowCandidate {
                    id: 42,
                    rect: a,
                    z_order: 0,
                },
                WindowCandidate {
                    id: 43,
                    rect: b,
                    z_order: 1,
                },
            ],
        );
        selection.reduce(SelectionInput::Arrow {
            direction: Direction::Right,
            shift: false,
        });
        let target = presented_window_target(&selection, |candidate| Some(candidate.id));
        assert_eq!(target, Some(43));
        assert_eq!(
            selection.reduce(SelectionInput::Enter),
            SelectionOutcome::Selected(b)
        );
    }
    #[test]
    fn frozen_window_jitter_preserves_locked_native_target() {
        let p = PhysicalPoint { x: 20, y: 20 };
        let r = PhysicalRect {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        let mut selection = SelectionState::new(
            ScreenshotMode::Window,
            p,
            vec![WindowCandidate {
                id: 42,
                rect: r,
                z_order: 0,
            }],
        );
        let mut target = Some(42);
        selection.reduce(SelectionInput::PointerDown(p));
        let jitter = SelectionInput::Move(PhysicalPoint { x: 21, y: 20 });
        if invalidates_live_probe(jitter, selection.cursor, true) {
            target = None;
        }
        selection.reduce(jitter);
        assert_eq!(target, Some(42));
        assert_eq!(
            selection.reduce(SelectionInput::PointerUp(PhysicalPoint { x: 21, y: 20 })),
            SelectionOutcome::Selected(r)
        );
    }
    #[test]
    fn queued_down_before_candidate_presentation_cannot_lock_it() {
        assert!(!input_after_presentation(100, Some(101)));
        assert!(!input_after_presentation(101, Some(101)));
        assert!(input_after_presentation(102, Some(101)));
        assert!(input_after_presentation(1, Some(u32::MAX)));
    }
    #[test]
    fn tick_reply_then_queued_down_before_paint_never_selects_unseen_rect() {
        let p = PhysicalPoint { x: 20, y: 20 };
        let a = PhysicalRect {
            left: 0,
            top: 0,
            right: 50,
            bottom: 50,
        };
        let b = PhysicalRect {
            left: 10,
            top: 10,
            right: 100,
            bottom: 100,
        };
        let mut selection = SelectionState::new(ScreenshotMode::Region, p, vec![]);
        selection.set_candidate(p, Some(a)); // A presented at tick 90.
        selection.set_candidate(p, Some(b)); // Tick accepts reply, down already queued at 100.
                                             // Synchronous paint/compositor finish at 101, before native queue dispatch.
        assert!(!guard_presented_down(&mut selection, p, 100, Some(101)));
        selection.reduce(SelectionInput::PointerDown(p));
        assert_eq!(
            selection.reduce(SelectionInput::PointerUp(p)),
            SelectionOutcome::Continue
        );
        selection.set_candidate(p, Some(b));
        assert!(guard_presented_down(&mut selection, p, 103, Some(102)));
        selection.reduce(SelectionInput::PointerDown(p));
        assert_eq!(
            selection.reduce(SelectionInput::PointerUp(p)),
            SelectionOutcome::Selected(b)
        );
    }
    #[test]
    fn foreground_loss_during_compose_discards_selected_pixels_before_teardown() {
        let budget = PixelBudget::new(4);
        let result = finalize_ownership(
            Ok(SelectionResult::Selected {
                rect: PhysicalRect {
                    left: 0,
                    top: 0,
                    right: 1,
                    bottom: 1,
                },
                image: BudgetedImage::allocate(1, 1, &budget).unwrap(),
            }),
            false,
        );
        assert!(matches!(
            result,
            Ok(SelectionResult::Cancelled(CancelReason::LostCapture))
        ));
        assert_eq!(budget.used(), 0);
    }
    #[test]
    fn keyboard_endpoint_can_reach_half_open_desktop_edge() {
        let bounds = PhysicalRect {
            left: -10,
            top: -5,
            right: 10,
            bottom: 5,
        };
        assert_eq!(
            bounded_cursor(PhysicalPoint { x: 10, y: 5 }, bounds),
            PhysicalPoint { x: 10, y: 5 }
        );
    }
    #[test]
    fn second_overlay_failure_destroys_first_and_never_leaves_half_overlay_set() {
        struct Owned(Rc<Cell<usize>>);
        impl Drop for Owned {
            fn drop(&mut self) {
                self.0.set(self.0.get() - 1);
            }
        }
        let live = Rc::new(Cell::new(0));
        let result = collect_overlays(2, |index| {
            if index == 1 {
                return Err(NativeError::OverlayFailed);
            }
            live.set(live.get() + 1);
            Ok(Owned(live.clone()))
        });
        assert!(result.is_err());
        assert_eq!(live.get(), 0);
    }
    #[test]
    fn abnormal_scope_exit_releases_mouse_capture_once() {
        struct Api(Rc<Cell<usize>>);
        impl CaptureApi for Api {
            fn acquire(&self, _: usize) -> bool {
                self.0.set(self.0.get() + 1);
                true
            }
            fn release(&self) {
                self.0.set(self.0.get() - 1);
            }
        }
        let live = Rc::new(Cell::new(0));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut capture = MouseCapture::new(Api(live.clone()));
            capture.acquire(1).unwrap();
            panic!("injected native destruction");
        }));
        assert!(result.is_err());
        assert_eq!(live.get(), 0);
    }
    #[test]
    fn layout_change_after_input_selection_returns_only_cancellation() {
        let mut state =
            SelectionState::new(ScreenshotMode::Region, PhysicalPoint { x: 0, y: 0 }, vec![]);
        state.reduce(SelectionInput::Space);
        state.reduce(SelectionInput::Move(PhysicalPoint { x: 10, y: 10 }));
        assert_eq!(
            final_selection(&mut state, SelectionInput::Enter, false),
            Err(CancelReason::DisplayChanged)
        );
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;
    #[test]
    fn claim_native_gesture_without_relying_on_message_timestamp() {
        let mut h = MotionHistory::default();
        let p = PhysicalPoint { x: 10, y: 20 };
        h.record(WM_LBUTTONDOWN, 100, p);
        h.record(WM_MOUSEMOVE, 101, PhysicalPoint { x: 30, y: 20 });
        h.record(WM_LBUTTONUP, 102, p);
        let id = h.claim(p).expect("queued down claims native gesture");
        assert_eq!(h.completed(id).unwrap().max_x, 20);
        h.record(WM_LBUTTONDOWN, 100, p);
        h.record(WM_LBUTTONUP, 103, p);
        let next = h.claim(p).unwrap();
        assert_ne!(id, next);
        assert!(h.completed(next).is_some());
    }
    #[test]
    fn claim_never_skips_an_unmatched_native_press() {
        let mut h = MotionHistory::default();
        h.record(WM_LBUTTONDOWN, 100, PhysicalPoint { x: 10, y: 20 });
        assert!(h.claim(PhysicalPoint { x: 11, y: 20 }).is_none());
        let id = h.claim(PhysicalPoint { x: 10, y: 20 }).unwrap();
        assert!(h.completed(id).is_none());
    }
    #[test]
    fn separate_native_history_preserves_excursion_and_original_down() {
        let mut h = MotionHistory::default();
        let p = PhysicalPoint { x: -100, y: -100 };
        h.record(WM_LBUTTONDOWN, 10, p);
        h.record(WM_MOUSEMOVE, 11, PhysicalPoint { x: -80, y: -130 });
        h.record(WM_MOUSEMOVE, 12, p);
        h.record(WM_LBUTTONUP, 13, p);
        h.record(WM_LBUTTONDOWN, 14, PhysicalPoint { x: 100, y: 100 });
        let first = h.claim(p).unwrap();
        let second = h.claim(PhysicalPoint { x: 100, y: 100 }).unwrap();
        assert_eq!(
            h.distance(first),
            Some(MotionExtent {
                min_x: 0,
                max_x: 20,
                min_y: -30,
                max_y: 0
            })
        );
        assert_eq!(h.distance(second), Some(MotionExtent::default()));
    }
    #[test]
    fn history_overflow_cancels_instead_of_reverting_to_click() {
        let mut h = MotionHistory::default();
        for time in 0..129 {
            h.record(WM_LBUTTONDOWN, time, PhysicalPoint { x: 0, y: 0 });
        }
        assert!(h.overflowed);
    }
    #[test]
    fn captured_message_keeps_negative_historical_client_coordinates() {
        let encoded = (((-200i16 as u16 as u32) << 16) | (-100i16 as u16 as u32)) as isize;
        assert_eq!(
            client_message_point(LPARAM(encoded)),
            PhysicalPoint { x: -100, y: -200 }
        );
    }
}

#[cfg(test)]
mod native_observer_tests {
    use super::*;
    #[test]
    fn observer_native_pump_starts_and_releases_hook_without_input_synthesis() {
        let observer = MouseObserver::start(vec![]).expect("native observer should install");
        assert_ne!(observer.thread_id, 0);
        assert!(observer.history.lock().is_ok());
        drop(observer);
    }
}
#[cfg(test)]
mod native_perf {
    use super::*;
    fn state(width: u32, height: u32) -> Box<State> {
        state_at(width, height, 0, 0)
    }
    fn state_at(width: u32, height: u32, left: i32, top: i32) -> Box<State> {
        let rect = PhysicalRect {
            left,
            top,
            right: left + width as i32,
            bottom: top + height as i32,
        };
        let budget = PixelBudget::default();
        let mut image = BudgetedImage::allocate(width, height, &budget).unwrap();
        for (i, p) in image.pixels_mut().chunks_exact_mut(4).enumerate() {
            let x = i % width as usize;
            let y = i / width as usize;
            p.copy_from_slice(&[(x % 200) as u8, (y % 200) as u8, 150, 255]);
        }
        let frames = crate::screenshot::geometry::FrameSet::new(vec![(rect, image)]).unwrap();
        let mut editor = editor::Editor::new(
            PhysicalRect {
                left: left + 80,
                top: top + 80,
                right: rect.right - 80,
                bottom: rect.bottom - 80,
            },
            rect,
        )
        .unwrap();
        editor.activate(editor::Button::Mosaic);
        editor.cursor = Some(PhysicalPoint { x: 200, y: 200 });
        Box::new(State {
            pin_size: None,
            desktop: Arc::new(capture::Desktop {
                monitors: vec![capture::Monitor {
                    rect,
                    dpi_x: 96,
                    dpi_y: 96,
                }],
                frames,
                candidates: vec![],
                bounds: rect,
            }),
            budget,
            selection: RefCell::new(SelectionState::new(
                ScreenshotMode::Region,
                PhysicalPoint { x: 0, y: 0 },
                vec![],
            )),
            editor: RefCell::new(Some(editor)),
            text: RefCell::new(None),
            presentation: RefCell::new(NativePresentation::default()),
            palette: OverlayPalette {
                foreground: 0xffffff,
                surface: 0x202020,
                selection_border: 0xffffff,
                selection_green: 0x59d499,
                mask: 0,
                mask_opacity: 204,
                primary: 0xffffff,
                primary_foreground: 0,
                destructive: 0xff0000,
            },
            locked: Cell::new(true),
            fallback: Cell::new(false),
            target: Cell::new(None),
            scope: Cell::new(None),
            presented_at: Cell::new(None),
            presented_candidate: Cell::new(None),
            events: RefCell::new(VecDeque::new()),
            closing: Cell::new(false),
        })
    }
    #[test]
    fn provider_preview_draws_green_dashes_while_window_outline_is_solid() {
        let state = state(400, 320);
        state.editor.replace(None);
        state.locked.set(false);
        let point = PhysicalPoint { x: 125, y: 145 };
        {
            let mut selection = state.selection.borrow_mut();
            selection.reduce(SelectionInput::Move(point));
            selection.set_candidate(
                point,
                Some(PhysicalRect {
                    left: 90,
                    top: 120,
                    right: 240,
                    bottom: 240,
                }),
            );
        }
        unsafe {
            let before = SceneStamp::read(&state, 0);
            let element = render_overlay(HDC::default(), &state, 0).unwrap();
            let row = |dc| (100..220).map(|x| GetPixel(dc, x, 120)).collect::<Vec<_>>();
            let pixels = row(element.dc);
            assert!(pixels.contains(&color(state.palette.selection_green)));
            assert!(pixels
                .iter()
                .any(|pixel| *pixel != color(state.palette.selection_green)));

            state.target.set(Some(crate::screenshot::probe::ProbeTarget {
                hwnd: 1,
                pid: 2,
                rect: state.selection.borrow().highlight().unwrap(),
            }));
            let after = SceneStamp::read(&state, 0);
            assert!(!scene_damage(&state, 0, Some(&before), &after).is_empty());
            let fallback = render_overlay(HDC::default(), &state, 0).unwrap();
            assert!(row(fallback.dc)
                .iter()
                .all(|pixel| *pixel == color(state.palette.selection_border)));
        }
    }

    #[test]
    fn text_and_selection_dashes_have_identical_stroke_pixels() {
        let state = state(400, 320);
        let rect = RECT {
            left: 90,
            top: 120,
            right: 240,
            bottom: 240,
        };
        unsafe {
            let selection = BackBuffer::new(HDC::default(), 400, 320, &state.budget).unwrap();
            let text = BackBuffer::new(HDC::default(), 400, 320, &state.budget).unwrap();
            let background = RECT {
                left: 0,
                top: 0,
                right: 400,
                bottom: 320,
            };
            fill(selection.dc, background, 0).unwrap();
            fill(text.dc, background, 0).unwrap();
            draw_selection_outline(selection.dc, rect, state.palette, false).unwrap();
            draw_dashed_outline(text.dc, rect, 0xffffff).unwrap();
            let stroke = |dc, color| {
                (118..124)
                    .flat_map(|y| (100..220).map(move |x| GetPixel(dc, x, y) == color))
                    .collect::<Vec<_>>()
            };
            let green = stroke(selection.dc, color(state.palette.selection_green));
            assert_eq!(green, stroke(text.dc, color(0xffffff)));
            assert!(green.iter().any(|&pixel| pixel));
            assert!(green[2 * 120..3 * 120].iter().any(|&pixel| !pixel));
        }
    }

    #[test]
    #[ignore = "controlled hidden native performance fixture; explicitly run with --ignored --nocapture"]
    fn native_mouse_frame_benchmark() {
        let _dpi = DpiContext::enter().unwrap();
        for (width, height) in [(1920, 1080), (3840, 2160)] {
            let state = state(width, height);
            let cancellation = Cancellation::default();
            let class = WindowClass::register().unwrap();
            let context = Box::new(WindowContext {
                state: &*state,
                index: 0,
                cancellation: &cancellation,
            });
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    PCWSTR(class.name.as_ptr()),
                    w!("hidden native performance fixture"),
                    WS_POPUP | WS_CLIPCHILDREN,
                    0,
                    0,
                    width as i32,
                    height as i32,
                    None,
                    None,
                    Some(class.instance),
                    Some(&*context as *const _ as *const _),
                )
                .unwrap()
            };
            let window = OwnedWindow {
                hwnd,
                _context: context,
                session_notifications: false,
            };
            let toolbar = unsafe { toolbar::Toolbar::new(hwnd).unwrap() };
            let n = 8;
            let start = std::time::Instant::now();
            for _ in 0..n {
                unsafe {
                    let _frame = render_overlay(HDC::default(), &state, 0).unwrap();
                    let _ = GdiFlush();
                }
            }
            let render = start.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
            let back =
                unsafe { BackBuffer::new(HDC::default(), width, height, &state.budget).unwrap() };
            let start = std::time::Instant::now();
            for _ in 0..n {
                unsafe {
                    frozen(back.dc, &state.desktop.frames.frames()[0]).unwrap();
                    let _ = GdiFlush();
                }
            }
            let upload = start.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
            let start = std::time::Instant::now();
            for _ in 0..n {
                capture::shade(
                    back.dc,
                    RECT {
                        left: 0,
                        top: 0,
                        right: width as i32,
                        bottom: height as i32,
                    },
                    0,
                    204,
                )
                .unwrap();
                unsafe {
                    let _ = GdiFlush();
                }
            }
            let shade = start.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
            let start = std::time::Instant::now();
            for i in 0..n {
                state
                    .editor
                    .borrow_mut()
                    .as_mut()
                    .unwrap()
                    .moved(PhysicalPoint {
                        x: 200 + i as i32,
                        y: 200,
                    });
                sync_editor(
                    &state,
                    std::slice::from_ref(&window),
                    std::slice::from_ref(&toolbar),
                    false,
                )
                .unwrap();
                unsafe {
                    let _ = GdiFlush();
                }
            }
            let sync = start.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
            println!("native {width}x{height} debug={} render={render:.3}ms upload={upload:.3}ms shade={shade:.3}ms cursor_sync={sync:.3}ms budget={}MiB",cfg!(debug_assertions),state.budget.used()/1024/1024);
            assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool());
            state.closing.set(true);
            drop(toolbar);
            drop(window);
        }
    }
    unsafe fn assert_cached_matches_reference(state: &State, index: usize) {
        let monitor = state.desktop.monitors[index];
        let (w, h) = monitor.rect.dimensions().unwrap();
        let actual = BackBuffer::new(HDC::default(), w, h, &state.budget).unwrap();
        present_cached_scene(
            actual.dc,
            state,
            index,
            RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            },
        )
        .unwrap();
        let expected = render_overlay(HDC::default(), state, index).unwrap();
        let _ = GdiFlush();
        let pixels = |b: &BackBuffer| {
            let mut bitmap = BITMAP::default();
            assert_ne!(
                GetObjectW(
                    HGDIOBJ(b.bitmap.0),
                    std::mem::size_of::<BITMAP>() as i32,
                    Some((&mut bitmap as *mut BITMAP).cast())
                ),
                0
            );
            std::slice::from_raw_parts(bitmap.bmBits.cast::<u32>(), (w * h) as usize)
                .iter()
                .map(|p| p & 0xffffff)
                .collect::<Vec<_>>()
        };
        let a = pixels(&actual);
        let b = pixels(&expected);
        if let Some(i) = a.iter().zip(&b).position(|(a, b)| a != b) {
            panic!(
                "cached pixel mismatch monitor{index} ({},{}) actual={:x} reference={:x}",
                i % w as usize,
                i / w as usize,
                a[i],
                b[i]
            );
        }
    }
    #[test]
    fn native_cache_reuses_cursor_scene_and_matches_reference_after_partial_edits_and_resize() {
        let _dpi = DpiContext::enter().unwrap();
        let state = state_at(400, 300, -400, -100);
        unsafe {
            assert_cached_matches_reference(&state, 0);
        }
        let updates = state.presentation.borrow().scene_updates;
        state
            .editor
            .borrow_mut()
            .as_mut()
            .unwrap()
            .moved(PhysicalPoint { x: -240, y: 30 });
        unsafe {
            assert_cached_matches_reference(&state, 0);
        }
        assert_eq!(
            state.presentation.borrow().scene_updates,
            updates,
            "idle brush must reuse the native scene"
        );
        {
            let mut ed = state.editor.borrow_mut();
            let e = ed.as_mut().unwrap();
            e.activate(editor::Button::Rectangle);
            e.down(PhysicalPoint { x: -290, y: 5 }, &editor_monitors(&state));
            e.up(PhysicalPoint { x: -180, y: 85 });
            e.commit_pending(state.desktop.frames.frames(), &state.budget)
                .unwrap();
        }
        unsafe {
            assert_cached_matches_reference(&state, 0);
        }
        {
            let mut ed = state.editor.borrow_mut();
            let e = ed.as_mut().unwrap();
            e.activate(editor::Button::Mosaic);
            e.down(PhysicalPoint { x: -270, y: 35 }, &editor_monitors(&state));
            e.refresh_preview(state.desktop.frames.frames(), &state.budget)
                .unwrap();
        }
        unsafe {
            assert_cached_matches_reference(&state, 0);
        }
        let pixels = state.presentation.borrow().uploaded_pixels;
        for point in [
            PhysicalPoint { x: -260, y: 40 },
            PhysicalPoint { x: -400, y: -100 },
            PhysicalPoint { x: -200, y: 50 },
        ] {
            let mut ed = state.editor.borrow_mut();
            let e = ed.as_mut().unwrap();
            e.moved(point);
            e.refresh_preview(state.desktop.frames.frames(), &state.budget)
                .unwrap();
            drop(ed);
            unsafe {
                assert_cached_matches_reference(&state, 0);
            }
        }
        assert!(
            state.presentation.borrow().uploaded_pixels - pixels < 30_000,
            "small stroke updates cannot upload full frames"
        );
        {
            let mut ed = state.editor.borrow_mut();
            let e = ed.as_mut().unwrap();
            e.up(PhysicalPoint { x: -200, y: 50 });
            e.commit_pending(state.desktop.frames.frames(), &state.budget)
                .unwrap();
            e.activate(editor::Button::Mosaic);
            e.geometry = editing::EditingSelection::new(
                PhysicalRect {
                    left: -250,
                    top: 10,
                    right: -90,
                    bottom: 100,
                },
                state.desktop.bounds,
            )
            .unwrap();
        }
        unsafe {
            assert_cached_matches_reference(&state, 0);
        }
        state
            .editor
            .borrow_mut()
            .as_mut()
            .unwrap()
            .finish_selection_rendered(state.desktop.frames.frames(), &state.budget)
            .unwrap();
        unsafe {
            assert_cached_matches_reference(&state, 0);
        }
        state
            .editor
            .borrow_mut()
            .as_mut()
            .unwrap()
            .travel(false, state.desktop.frames.frames(), &state.budget)
            .unwrap();
        unsafe {
            assert_cached_matches_reference(&state, 0);
        }
        state
            .editor
            .borrow_mut()
            .as_mut()
            .unwrap()
            .travel(true, state.desktop.frames.frames(), &state.budget)
            .unwrap();
        unsafe {
            assert_cached_matches_reference(&state, 0);
        }
    }
    #[test]
    fn native_cache_damage_ack_waits_for_two_initialized_monitors() {
        let _dpi = DpiContext::enter().unwrap();
        let mut state = state_at(800, 300, -400, -100);
        let mut frames = vec![];
        let mut monitors = vec![];
        for left in [-400, 0] {
            let r = PhysicalRect {
                left,
                top: -100,
                right: left + 400,
                bottom: 200,
            };
            let mut image = BudgetedImage::allocate(400, 300, &state.budget).unwrap();
            for (i, p) in image.pixels_mut().chunks_exact_mut(4).enumerate() {
                p.copy_from_slice(&[(i % 197) as u8, (i / 400 % 193) as u8, 80, 255]);
            }
            frames.push((r, image));
            monitors.push(capture::Monitor {
                rect: r,
                dpi_x: 96,
                dpi_y: 96,
            });
        }
        let desktop = Arc::get_mut(&mut state.desktop).unwrap();
        desktop.frames = crate::screenshot::geometry::FrameSet::new(frames).unwrap();
        desktop.monitors = monitors;
        unsafe {
            assert_cached_matches_reference(&state, 0);
            assert_cached_matches_reference(&state, 1);
        }
        {
            let mut ed = state.editor.borrow_mut();
            let e = ed.as_mut().unwrap();
            e.down(PhysicalPoint { x: -20, y: 40 }, &editor_monitors(&state));
            e.moved(PhysicalPoint { x: 20, y: 50 });
            e.refresh_preview(state.desktop.frames.frames(), &state.budget)
                .unwrap();
        }
        unsafe {
            assert_cached_matches_reference(&state, 0);
        }
        assert!(
            state
                .editor
                .borrow()
                .as_ref()
                .unwrap()
                .preview_damage
                .is_some(),
            "second initialized cache still needs this damage"
        );
        unsafe {
            assert_cached_matches_reference(&state, 1);
        }
        assert!(state
            .editor
            .borrow()
            .as_ref()
            .unwrap()
            .preview_damage
            .is_none());
    }
    #[test]
    #[ignore = "controlled hidden cached renderer timings; run explicitly"]
    fn native_cached_movement_resize_and_paint_benchmark() {
        let _dpi = DpiContext::enter().unwrap();
        for (w, h) in [(1920, 1080), (3840, 2160)] {
            let state = state(w, h);
            let target = unsafe { BackBuffer::new(HDC::default(), w, h, &state.budget).unwrap() };
            let full = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            unsafe {
                present_cached_scene(target.dc, &state, 0, full).unwrap();
            }
            let n = 32;
            let mut samples = vec![];
            for i in 0..n {
                let t = std::time::Instant::now();
                state
                    .editor
                    .borrow_mut()
                    .as_mut()
                    .unwrap()
                    .moved(PhysicalPoint { x: 200 + i, y: 200 });
                unsafe {
                    present_cached_scene(
                        target.dc,
                        &state,
                        0,
                        RECT {
                            left: 170,
                            top: 170,
                            right: 270,
                            bottom: 230,
                        },
                    )
                    .unwrap();
                    let _ = GdiFlush();
                }
                samples.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            samples.sort_by(f64::total_cmp);
            println!(
                "cached {w}x{h} cursor p50={:.3}ms p95={:.3}ms",
                samples[n as usize / 2],
                samples[n as usize * 95 / 100]
            );
            state
                .editor
                .borrow_mut()
                .as_mut()
                .unwrap()
                .activate(editor::Button::Mosaic);
            let mut samples = vec![];
            for i in 0..n {
                let t = std::time::Instant::now();
                state.editor.borrow_mut().as_mut().unwrap().geometry =
                    editing::EditingSelection::new(
                        PhysicalRect {
                            left: 80,
                            top: 80,
                            right: w as i32 - 80 + i,
                            bottom: h as i32 - 80 + i,
                        },
                        state.desktop.bounds,
                    )
                    .unwrap();
                unsafe {
                    present_cached_scene(target.dc, &state, 0, full).unwrap();
                    let _ = GdiFlush();
                }
                samples.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            samples.sort_by(f64::total_cmp);
            println!(
                "cached {w}x{h} resize p50={:.3}ms p95={:.3}ms",
                samples[n as usize / 2],
                samples[n as usize * 95 / 100]
            );
            state
                .editor
                .borrow_mut()
                .as_mut()
                .unwrap()
                .finish_selection_rendered(state.desktop.frames.frames(), &state.budget)
                .unwrap();
            {
                let mut ed = state.editor.borrow_mut();
                let e = ed.as_mut().unwrap();
                e.activate(editor::Button::Mosaic);
                e.down(PhysicalPoint { x: 200, y: 200 }, &editor_monitors(&state));
                e.refresh_preview(state.desktop.frames.frames(), &state.budget)
                    .unwrap();
            }
            unsafe {
                present_cached_scene(target.dc, &state, 0, full).unwrap();
            }
            let mut samples = vec![];
            let before = state.presentation.borrow().uploaded_pixels;
            for i in 0..n {
                let t = std::time::Instant::now();
                let mut ed = state.editor.borrow_mut();
                let e = ed.as_mut().unwrap();
                e.moved(PhysicalPoint {
                    x: 200 + i * 8,
                    y: 200 + i * 2,
                });
                e.refresh_preview(state.desktop.frames.frames(), &state.budget)
                    .unwrap();
                drop(ed);
                unsafe {
                    present_cached_scene(target.dc, &state, 0, full).unwrap();
                    let _ = GdiFlush();
                }
                samples.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            samples.sort_by(f64::total_cmp);
            println!("cached {w}x{h} mosaicCPU+native p50={:.3}ms p95={:.3}ms uploaded_pixels={} persistent_budget_MiB={}",samples[n as usize/2],samples[n as usize*95/100],state.presentation.borrow().uploaded_pixels-before,state.budget.used()/1024/1024);
            {
                let mut ed = state.editor.borrow_mut();
                let e = ed.as_mut().unwrap();
                e.up(PhysicalPoint { x: 448, y: 262 });
                e.commit_pending(state.desktop.frames.frames(), &state.budget)
                    .unwrap();
                e.activate(editor::Button::Mosaic);
            }
            let mut samples = vec![];
            for i in 0..n {
                let t = std::time::Instant::now();
                state.editor.borrow_mut().as_mut().unwrap().geometry =
                    editing::EditingSelection::new(
                        PhysicalRect {
                            left: 80,
                            top: 80,
                            right: w as i32 - 60 - i,
                            bottom: h as i32 - 60 - i,
                        },
                        state.desktop.bounds,
                    )
                    .unwrap();
                unsafe {
                    present_cached_scene(target.dc, &state, 0, full).unwrap();
                    let _ = GdiFlush();
                }
                samples.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            samples.sort_by(f64::total_cmp);
            println!(
                "cached {w}x{h} resizeWithAnnotations p50={:.3}ms p95={:.3}ms",
                samples[n as usize / 2],
                samples[n as usize * 95 / 100]
            );
            let release = std::time::Instant::now();
            state
                .editor
                .borrow_mut()
                .as_mut()
                .unwrap()
                .finish_selection_rendered(state.desktop.frames.frames(), &state.budget)
                .unwrap();
            println!(
                "cached {w}x{h} resizeReleaseCPU {:.3}ms",
                release.elapsed().as_secs_f64() * 1000.0
            );
            {
                let mut ed = state.editor.borrow_mut();
                let e = ed.as_mut().unwrap();
                e.activate(editor::Button::Rectangle);
                e.down(PhysicalPoint { x: 120, y: 120 }, &editor_monitors(&state));
                e.moved(PhysicalPoint {
                    x: w as i32 - 200,
                    y: h as i32 - 200,
                });
                e.refresh_preview(state.desktop.frames.frames(), &state.budget)
                    .unwrap();
            }
            unsafe {
                present_cached_scene(target.dc, &state, 0, full).unwrap();
            }
            let mut samples = vec![];
            for i in 0..n {
                let t = std::time::Instant::now();
                let mut ed = state.editor.borrow_mut();
                let e = ed.as_mut().unwrap();
                e.moved(PhysicalPoint {
                    x: w as i32 - 200 + i,
                    y: h as i32 - 200 + i,
                });
                e.refresh_preview(state.desktop.frames.frames(), &state.budget)
                    .unwrap();
                drop(ed);
                unsafe {
                    present_cached_scene(target.dc, &state, 0, full).unwrap();
                    let _ = GdiFlush();
                }
                samples.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            samples.sort_by(f64::total_cmp);
            println!(
                "cached {w}x{h} rectangleCPU+native p50={:.3}ms p95={:.3}ms",
                samples[n as usize / 2],
                samples[n as usize * 95 / 100]
            );
        }
    }

    #[test]
    fn native_pending_rectangle_delta_matches_reference_in_both_directions() {
        let _dpi = DpiContext::enter().unwrap();
        let state = state(400, 300);
        {
            let mut ed = state.editor.borrow_mut();
            let e = ed.as_mut().unwrap();
            e.history
                .append(crate::screenshot::annotations::Annotation::Rectangle {
                    rect: PhysicalRect {
                        left: 100,
                        top: 100,
                        right: 260,
                        bottom: 200,
                    },
                    clip: e.geometry.rect(),
                    color: [15, 35, 210, 255],
                })
                .unwrap();
            e.refresh_preview(state.desktop.frames.frames(), &state.budget)
                .unwrap();
        }
        unsafe {
            assert_cached_matches_reference(&state, 0);
        }
        {
            let mut ed = state.editor.borrow_mut();
            let e = ed.as_mut().unwrap();
            e.activate(editor::Button::Rectangle);
            e.down(PhysicalPoint { x: 120, y: 110 }, &editor_monitors(&state));
        }
        for p in [
            PhysicalPoint { x: 230, y: 190 },
            PhysicalPoint { x: 220, y: 180 },
            PhysicalPoint { x: 120, y: 110 },
            PhysicalPoint { x: 90, y: 90 },
            PhysicalPoint { x: 190, y: 170 },
        ] {
            let mut ed = state.editor.borrow_mut();
            let e = ed.as_mut().unwrap();
            e.moved(p);
            e.refresh_preview(state.desktop.frames.frames(), &state.budget)
                .unwrap();
            drop(ed);
            unsafe {
                assert_cached_matches_reference(&state, 0);
            }
        }
        state.editor.borrow_mut().as_mut().unwrap().cancel_drag();
        unsafe {
            assert_cached_matches_reference(&state, 0);
        }
    }
}
