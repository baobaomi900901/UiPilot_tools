//! Host-owned pin workers. Hidden preparation owns all pixels before the gate
//! authorizes publication. Each worker pumps independently of screenshot sessions.
use super::*;
use std::{
    path::PathBuf,
    sync::{mpsc, Mutex},
};
use windows::Win32::{
    Foundation::{ERROR_CANCELLED, SIZE},
    System::{
        Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        },
        Threading::WaitForSingleObject,
    },
    UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    },
};

#[derive(Default)]
pub(crate) struct PinManager {
    state: Mutex<ManagerState>,
}
#[derive(Default)]
struct ManagerState {
    stopped: bool,
    pins: Vec<PinHandle>,
}
struct PinHandle {
    stop: Arc<WakeEvent>,
    thread: std::thread::JoinHandle<()>,
}
impl PinManager {
    #[cfg(test)]
    pub(crate) fn publish(
        &self,
        image: BudgetedImage,
        rect: PhysicalRect,
        budget: &PixelBudget,
        gate: Arc<OutputGate>,
    ) -> Result<(), String> {
        self.publish_with_palette(
            image,
            rect,
            budget,
            gate,
            crate::screenshot::window::palette("dark"),
        )
    }
    pub(super) fn publish_with_palette(
        &self,
        image: BudgetedImage,
        rect: PhysicalRect,
        budget: &PixelBudget,
        gate: Arc<OutputGate>,
        palette: OverlayPalette,
    ) -> Result<(), String> {
        self.publish_prepared(image, rect, budget, gate, palette, |_, _| {})
    }
    fn publish_prepared(
        &self,
        image: BudgetedImage,
        rect: PhysicalRect,
        budget: &PixelBudget,
        gate: Arc<OutputGate>,
        palette: OverlayPalette,
        before_commit: impl FnOnce(isize, isize),
    ) -> Result<(), String> {
        gate.begin()?;
        let _finish = desktop_output::FinishJob(&gate);
        if gate.is_cancelled() {
            return Err("Cancelled".into());
        }
        let budget = budget.clone();
        let stop = Arc::new(WakeEvent(
            unsafe { CreateEventW(None, true, false, None) }.map_err(|_| "PinFailed".to_owned())?,
        ));
        let worker_stop = stop.clone();
        let (ready, prepared) = mpsc::sync_channel(1);
        let (commit, decision) = mpsc::sync_channel(1);
        let (ack, published) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("screenshot-pin".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                    let _dpi = DpiContext::enter().map_err(|_| "PinFailed".to_owned())?;
                    let mut message = MSG::default();
                    let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                    let pin = PreparedPin::new(rect, image, &budget, Some(worker_stop.clone()))?;
                    pin.context.palette.set(palette);
                    ready
                        .send(Ok((pin.image.0 as isize, pin.shadow.0 as isize)))
                        .map_err(|_| "Cancelled".to_owned())?;
                    if decision.recv() != Ok(true) {
                        return Err("Cancelled".into());
                    }
                    pin.show()?;
                    ack.send(Ok(())).map_err(|_| "Cancelled".to_owned())?;
                    loop {
                        let wait = MsgWaitForMultipleObjectsEx(
                            Some(std::slice::from_ref(&worker_stop.0)),
                            INFINITE,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        );
                        if wait == WAIT_OBJECT_0 || wait == WAIT_FAILED {
                            break;
                        }
                        if PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                            if message.message == WM_QUIT {
                                break;
                            }
                            let _ = TranslateMessage(&message);
                            DispatchMessageW(&message);
                        }
                        if let Some(action) = pin.context.action.take() {
                            if IsWindow(Some(pin.image)).as_bool()
                                && apply_pin_action(pin.image, &pin.context, action).is_err()
                            {
                                show_pin_error(pin.image, &pin.context);
                            }
                        }
                    }
                    Ok::<_, String>(())
                }))
                .unwrap_or_else(|_| Err("PinFailed".into()));
                if let Err(error) = result {
                    let _ = ready.send(Err(error.clone()));
                    let _ = ack.send(Err(error));
                }
            })
            .map_err(|_| "PinFailed".to_owned())?;
        let (image, shadow) = match prepared.recv().unwrap_or_else(|_| Err("PinFailed".into())) {
            Ok(id) => id,
            Err(error) => {
                let _ = thread.join();
                return Err(error);
            }
        };
        before_commit(image, shadow);
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        // Reaping completed workers also bounds manager records after repeated
        // individual closes. Joining finished workers never waits for native UI.
        let mut index = 0;
        while index < state.pins.len() {
            if state.pins[index].thread.is_finished() {
                let _ = state.pins.swap_remove(index).thread.join();
            } else {
                index += 1;
            }
        }
        // Shutdown and publication serialize here. Cancellation uses the same
        // output gate as save/copy and can still win during all preparation.
        let authorization = if state.stopped {
            Err("Cancelled".into())
        } else if state.pins.try_reserve(1).is_err() {
            Err("ResourceLimit".into())
        } else {
            gate.authorize_commit()
        };
        if let Err(error) = authorization {
            let _ = commit.send(false);
            drop(state);
            let _ = thread.join();
            return Err(error);
        }
        if commit.send(true).is_err() {
            drop(state);
            let _ = thread.join();
            return Err("PinFailed".into());
        }
        let result = published.recv().unwrap_or_else(|_| Err("PinFailed".into()));
        if result.is_ok() {
            state.pins.push(PinHandle { stop, thread });
        } else {
            drop(state);
            let _ = thread.join();
        }
        result
    }
    /// Called by host cleanup, including when publication is still preparing.
    /// The stopped flag prevents a staged worker from publishing afterwards.
    pub(crate) fn stop(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.stopped = true;
        for pin in &state.pins {
            unsafe {
                let _ = SetEvent(pin.stop.0);
            }
        }
    }
    pub(crate) fn shutdown(&self) {
        self.stop();
        let pins = std::mem::take(&mut self.state.lock().unwrap_or_else(|p| p.into_inner()).pins);
        for pin in pins {
            let _ = pin.thread.join();
        }
    }
}
impl Drop for PinManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

const SHADOW_PAD: i32 = 32;
fn shadow_alpha(x: i32, y: i32, width: i32, height: i32) -> u8 {
    if (0..width).contains(&x) && (0..height).contains(&y) {
        return 0;
    }
    let dx = (x - x.clamp(0, width - 1)) as f64;
    let dy = (y - y.clamp(8, height + 7)) as f64;
    (68.0 * (-(dx * dx + dy * dy) / 98.0).exp()).round() as u8
}
struct PinClass {
    name: Vec<u16>,
    instance: HINSTANCE,
}
impl PinClass {
    unsafe fn new() -> Result<Self, String> {
        let instance = HINSTANCE(
            GetModuleHandleW(None)
                .map_err(|_| "PinFailed".to_owned())?
                .0,
        );
        let name: Vec<u16> = format!("UiPilotScreenshotPin-{}", GetCurrentThreadId())
            .encode_utf16()
            .chain(Some(0))
            .collect();
        if RegisterClassW(&WNDCLASSW {
            hInstance: instance,
            lpszClassName: PCWSTR(name.as_ptr()),
            lpfnWndProc: Some(pin_proc),
            hCursor: LoadCursorW(None, IDC_ARROW).map_err(|_| "PinFailed".to_owned())?,
            ..Default::default()
        }) == 0
        {
            return Err("PinFailed".into());
        }
        Ok(Self { name, instance })
    }
}
impl Drop for PinClass {
    fn drop(&mut self) {
        unsafe {
            let _ = UnregisterClassW(PCWSTR(self.name.as_ptr()), Some(self.instance));
        }
    }
}
struct PinPicture {
    pixels: BudgetedImage,
    buffer: BackBuffer,
}

struct PinContext {
    picture: RefCell<PinPicture>,
    action: Cell<Option<usize>>,
    editing: Cell<bool>,
    palette: Cell<OverlayPalette>,
    shadow: Cell<HWND>,
    shadow_buffer: RefCell<BackBuffer>,
    shadow_enabled: Cell<bool>,
    zoom: Cell<f64>,
    resize: Cell<Option<PinResize>>,
    budget: PixelBudget,
    dialog: RefCell<Option<IFileOpenDialog>>,
    output: RefCell<Option<PinOutput>>,
    stop: Option<Arc<WakeEvent>>,
}

struct PinOutput {
    gate: Arc<OutputGate>,
    result: mpsc::Receiver<Result<OutputSuccess, String>>,
}
impl Drop for PinOutput {
    fn drop(&mut self) {
        self.gate.cancel();
    }
}
struct PreparedPin {
    image: HWND,
    shadow: HWND,
    context: Box<PinContext>,
    _class: PinClass,
}
impl PreparedPin {
    unsafe fn new(
        rect: PhysicalRect,
        image: BudgetedImage,
        budget: &PixelBudget,
        stop: Option<Arc<WakeEvent>>,
    ) -> Result<Self, String> {
        let (width, height) = rect.dimensions().map_err(|e| e.to_string())?;
        if (width, height) != (image.width(), image.height()) {
            return Err("PinFailed".into());
        }
        let picture = pin_picture(image, budget)?;
        let shadow_buffer = pin_shadow(width, height, budget)?;
        let class = PinClass::new()?;
        let context = Box::new(PinContext {
            picture: RefCell::new(picture),
            action: Cell::new(None),
            editing: Cell::new(false),
            palette: Cell::new(crate::screenshot::window::palette("dark")),
            shadow: Cell::new(HWND::default()),
            shadow_buffer: RefCell::new(shadow_buffer),
            shadow_enabled: Cell::new(true),
            zoom: Cell::new(1.),
            resize: Cell::new(None),
            budget: budget.clone(),
            dialog: RefCell::new(None),
            output: RefCell::new(None),
            stop,
        });
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(class.name.as_ptr()),
            w!("UiPilot 贴图"),
            WS_POPUP,
            rect.left,
            rect.top,
            width as i32,
            height as i32,
            None,
            None,
            Some(class.instance),
            Some(&*context as *const _ as *const _),
        )
        .map_err(|_| "PinFailed".to_owned())?;
        let mut pin = Self {
            image: hwnd,
            shadow: HWND::default(),
            context,
            _class: class,
        };
        // A layered WS_EX_TRANSPARENT window passes hit testing through even
        // to unrelated threads/processes; HTTRANSPARENT alone does not.
        pin.shadow = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            PCWSTR(pin._class.name.as_ptr()),
            w!("UiPilot 贴图阴影"),
            WS_POPUP,
            rect.left.saturating_sub(SHADOW_PAD),
            rect.top.saturating_sub(SHADOW_PAD),
            width as i32 + SHADOW_PAD * 2,
            height as i32 + SHADOW_PAD * 2,
            Some(pin.image),
            None,
            Some(pin._class.instance),
            None,
        )
        .map_err(|_| "PinFailed".to_owned())?;
        pin.context.shadow.set(pin.shadow);
        apply_shadow(pin.shadow, &pin.context.shadow_buffer.borrow(), rect)?;
        Ok(pin)
    }
    unsafe fn show(&self) -> Result<(), String> {
        // Publication never activates the pin or takes overlay capture. Its
        // image becomes focusable through an ordinary later user click.
        SetWindowPos(
            self.shadow,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
        .map_err(|_| "PinFailed".to_owned())?;
        SetWindowPos(
            self.image,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
        .map_err(|_| "PinFailed".to_owned())?;
        if !IsWindowVisible(self.image).as_bool() {
            return Err("PinFailed".into());
        }
        let _ = UpdateWindow(self.image);
        Ok(())
    }
}
impl Drop for PreparedPin {
    fn drop(&mut self) {
        unsafe {
            if !self.shadow.0.is_null() {
                let _ = DestroyWindow(self.shadow);
            }
            let _ = DestroyWindow(self.image);
        }
    }
}
fn pin_error(error: NativeError) -> String {
    match error {
        NativeError::Pixels(error) => error.to_string(),
        _ => "PinFailed".into(),
    }
}
unsafe fn bitmap_bytes<'a>(
    buffer: &'a mut BackBuffer,
    width: u32,
    height: u32,
) -> Result<&'a mut [u8], String> {
    let mut bitmap = BITMAP::default();
    if GetObjectW(
        HGDIOBJ(buffer.bitmap.0),
        std::mem::size_of::<BITMAP>() as i32,
        Some((&mut bitmap as *mut BITMAP).cast()),
    ) == 0
        || bitmap.bmBits.is_null()
    {
        return Err("PinFailed".into());
    }
    Ok(std::slice::from_raw_parts_mut(
        bitmap.bmBits.cast(),
        crate::screenshot::geometry::rgba_len(width, height).map_err(|e| e.to_string())?,
    ))
}
const MENU_STOP_TIMER: usize = 1;

fn pin_stopping(context: &PinContext) -> bool {
    context.stop.as_ref().is_some_and(|stop| unsafe {
        WaitForSingleObject(stop.0, 0) == WAIT_OBJECT_0
    })
}

struct Popup(HMENU);
impl Popup {
    unsafe fn new() -> windows::core::Result<Self> {
        CreatePopupMenu().map(Self)
    }
    unsafe fn add(
        &self,
        id: usize,
        text: PCWSTR,
        flags: MENU_ITEM_FLAGS,
    ) -> windows::core::Result<()> {
        AppendMenuW(self.0, MF_STRING | flags, id, text)
    }
    unsafe fn submenu(&self, menu: Popup, title: PCWSTR) -> windows::core::Result<()> {
        AppendMenuW(self.0, MF_POPUP, menu.0 .0 as usize, title)?;
        std::mem::forget(menu);
        Ok(())
    }
}
impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

const COPY: usize = 1;
const SHADOW: usize = 2;
const ANNOTATE: usize = 3;
const SAVE: usize = 4;
const CLOSE: usize = 5;
const ROTATE_FIRST: usize = 10;
const ZOOM_FIRST: usize = 20;
const ZOOMS: [u32; 4] = [25, 50, 100, 200];
const OUTPUT_TIMER: usize = 2;
const ERROR_TIMER: usize = 3;

unsafe fn show_pin_error(hwnd: HWND, context: &PinContext) {
    if pin_stopping(context) || SetTimer(Some(hwnd), ERROR_TIMER, 100, None) == 0 {
        return;
    }
    MessageBoxW(
        Some(hwnd),
        w!("无法完成贴图操作，请重试。"),
        w!("UiPilot 贴图"),
        MB_OK | MB_ICONERROR,
    );
    let _ = KillTimer(Some(hwnd), ERROR_TIMER);
}

unsafe fn pin_menu(context: &PinContext) -> windows::core::Result<Popup> {
    let menu = Popup::new()?;
    let busy = context.output.borrow().is_some();
    let available = if busy { MF_GRAYED } else { MF_ENABLED };
    menu.add(COPY, w!("复制图像并关闭"), available)?;
    menu.add(
        SHADOW,
        w!("窗口阴影"),
        if context.shadow_enabled.get() {
            MF_CHECKED
        } else {
            MF_UNCHECKED
        },
    )?;
    menu.add(ANNOTATE, w!("标注"), available)?;

    let rotate = Popup::new()?;
    for (i, title) in [
        w!("左转 90°"),
        w!("右转 90°"),
        w!("水平翻转"),
        w!("垂直翻转"),
    ]
    .into_iter()
    .enumerate()
    {
        rotate.add(ROTATE_FIRST + i, title, available)?;
    }
    menu.submenu(rotate, w!("旋转"))?;

    let zoom = Popup::new()?;
    let ratio = (context.zoom.get() * 100.).round() as u32;
    for (i, (level, title)) in ZOOMS
        .into_iter()
        .zip([w!("25%"), w!("50%"), w!("100%"), w!("200%")])
        .enumerate()
    {
        zoom.add(
            ZOOM_FIRST + i,
            title,
            if ratio == level {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            },
        )?;
    }
    AppendMenuW(zoom.0, MF_SEPARATOR, 0, PCWSTR::null())?;
    let current: Vec<_> = format!("当前比例 {ratio}%")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    zoom.add(0, PCWSTR(current.as_ptr()), MF_GRAYED)?;
    menu.submenu(zoom, w!("缩放"))?;
    menu.add(SAVE, w!("保存 PNG…"), available)?;
    AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null())?;
    menu.add(CLOSE, w!("关闭贴图"), MF_ENABLED)?;
    Ok(menu)
}

unsafe fn show_pin_menu(hwnd: HWND, context: &PinContext, point: POINT) {
    if context.editing.get() || pin_stopping(context) {
        return;
    }
    let Ok(menu) = pin_menu(context) else {
        return;
    };
    if SetTimer(Some(hwnd), MENU_STOP_TIMER, 100, None) == 0 {
        return;
    }
    let _ = SetForegroundWindow(hwnd);
    let action = TrackPopupMenuEx(
        menu.0,
        (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
        point.x,
        point.y,
        hwnd,
        None,
    )
    .0 as usize;
    let _ = KillTimer(Some(hwnd), MENU_STOP_TIMER);
    drop(menu);
    if action != 0 && !pin_stopping(context) {
        context.action.set(Some(action));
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
    const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Horizontal, Self::Vertical];
    fn apply(self, input: &BudgetedImage, budget: &PixelBudget) -> Result<BudgetedImage, String> {
        let (w, h) = (input.width(), input.height());
        let (width, height) = match self {
            Self::Left | Self::Right => (h, w),
            Self::Horizontal | Self::Vertical => (w, h),
        };
        let mut output =
            BudgetedImage::allocate(width, height, budget).map_err(|e| e.to_string())?;
        let source = &input.image().pixels;
        for (index, pixel) in output.pixels_mut().chunks_exact_mut(4).enumerate() {
            let (x, y) = (index as u32 % width, index as u32 / width);
            let (sx, sy) = match self {
                Self::Left => (w - y - 1, x),
                Self::Right => (y, h - x - 1),
                Self::Horizontal => (w - x - 1, y),
                Self::Vertical => (x, h - y - 1),
            };
            let offset = (sy as usize * w as usize + sx as usize) * 4;
            pixel.copy_from_slice(&source[offset..offset + 4]);
        }
        Ok(output)
    }
}

fn physical(rect: RECT) -> PhysicalRect {
    PhysicalRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

unsafe fn window_rect(hwnd: HWND) -> Result<PhysicalRect, String> {
    let mut rect = RECT::default();
    GetWindowRect(hwnd, &mut rect).map_err(|_| "PinFailed".to_owned())?;
    Ok(physical(rect))
}

unsafe fn work_area(hwnd: HWND) -> Result<PhysicalRect, String> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info)
        .ok()
        .map_err(|_| "PinFailed".to_owned())?;
    Ok(physical(info.rcWork))
}

fn fit_zoom(width: u32, height: u32, area: PhysicalRect, requested: f64) -> (f64, i32, i32) {
    let ratio = requested
        .min(f64::from(area.right - area.left) / f64::from(width))
        .min(f64::from(area.bottom - area.top) / f64::from(height));
    let scaled = |size| (f64::from(size) * ratio).round().max(1.) as i32;
    (ratio, scaled(width), scaled(height))
}

#[derive(Clone, Copy)]
struct PinResize {
    initial: PhysicalRect,
    area: PhysicalRect,
    pointer: PhysicalPoint,
    edge: (i32, i32),
    zoom: f64,
}

fn edge_for_hit(code: u32) -> Option<(i32, i32)> {
    Some(match code {
        HTLEFT => (-1, 0),
        HTRIGHT => (1, 0),
        HTTOP => (0, -1),
        HTBOTTOM => (0, 1),
        HTTOPLEFT => (-1, -1),
        HTTOPRIGHT => (1, -1),
        HTBOTTOMLEFT => (-1, 1),
        HTBOTTOMRIGHT => (1, 1),
        _ => return None,
    })
}

fn pin_hit(rect: PhysicalRect, pointer: PhysicalPoint, dpi: u32) -> u32 {
    let gap = ((6 * dpi + 48) / 96) as i32;
    let direction = |point, start: i32, end: i32| {
        let edge = gap.min((end - start) / 3);
        if point < start + edge {
            -1
        } else if point >= end - edge {
            1
        } else {
            0
        }
    };
    match (
        direction(pointer.x, rect.left, rect.right),
        direction(pointer.y, rect.top, rect.bottom),
    ) {
        (-1, 0) => HTLEFT,
        (1, 0) => HTRIGHT,
        (0, -1) => HTTOP,
        (0, 1) => HTBOTTOM,
        (-1, -1) => HTTOPLEFT,
        (1, -1) => HTTOPRIGHT,
        (-1, 1) => HTBOTTOMLEFT,
        (1, 1) => HTBOTTOMRIGHT,
        _ => HTCAPTION,
    }
}

impl PinResize {
    fn at(self, point: PhysicalPoint) -> (PhysicalRect, f64) {
        let rect = self.initial;
        let area = self.area;
        let (w, h) = (
            f64::from(rect.right - rect.left),
            f64::from(rect.bottom - rect.top),
        );
        let (sx, sy) = self.edge;
        let dx = f64::from(point.x - self.pointer.x) * f64::from(sx);
        let dy = f64::from(point.y - self.pointer.y) * f64::from(sy);
        let delta = match self.edge {
            (0, _) => dy / h,
            (_, 0) => dx / w,
            _ => (dx * w + dy * h) / (w * w + h * h),
        };
        let room = |edge, lo: i32, hi: i32, min: i32, max: i32| match edge {
            -1 => f64::from(hi - min),
            1 => f64::from(max - lo),
            _ => f64::from((lo - min).min(max - hi)) * 2. + f64::from(hi - lo),
        };
        let limit = (room(sx, rect.left, rect.right, area.left, area.right) / w)
            .min(room(sy, rect.top, rect.bottom, area.top, area.bottom) / h)
            .min(8. / self.zoom)
            .max(1.);
        let scale = (1. + delta).clamp((0.10 / self.zoom).min(1.), limit);
        let width = (w * scale).round().max(1.) as i32;
        let height = (h * scale).round().max(1.) as i32;
        let left = rect.left + (rect.right - rect.left - width) * (1 - sx) / 2;
        let top = rect.top + (rect.bottom - rect.top - height) * (1 - sy) / 2;
        (
            PhysicalRect {
                left,
                top,
                right: left + width,
                bottom: top + height,
            },
            self.zoom * scale,
        )
    }
}

unsafe fn finish_pin_resize(hwnd: HWND, context: &PinContext, commit: bool) {
    let Some(resize) = context.resize.take() else {
        return;
    };
    if GetCapture() == hwnd {
        let _ = ReleaseCapture();
    }
    let result = (|| -> Result<bool, String> {
        if !commit {
            return Ok(false);
        }
        let (rect, zoom) = resize.at(cursor().map_err(pin_error)?);
        let (w, h) = rect.dimensions().map_err(|e| e.to_string())?;
        let shadow = pin_shadow(w, h, &context.budget)?;
        position(hwnd, rect)?;
        apply_shadow(context.shadow.get(), &shadow, rect)?;
        context.shadow_buffer.replace(shadow);
        context.zoom.set(zoom);
        Ok(true)
    })();
    if result != Ok(true) {
        let _ = position(hwnd, resize.initial);
    }
    if context.shadow_enabled.get() {
        let _ = ShowWindow(context.shadow.get(), SW_SHOWNOACTIVATE);
    }
    let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe fn position(hwnd: HWND, rect: PhysicalRect) -> Result<(), String> {
    SetWindowPos(
        hwnd,
        None,
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
        SWP_NOZORDER | SWP_NOACTIVATE,
    )
    .map_err(|_| "PinFailed".into())
}

unsafe fn update_pin(
    hwnd: HWND,
    context: &PinContext,
    pixels: Option<BudgetedImage>,
    zoom: f64,
) -> Result<(), String> {
    let old = window_rect(hwnd)?;
    if zoom == context.zoom.get()
        && pixels.as_ref().is_some_and(|image| {
            let picture = context.picture.borrow();
            (image.width(), image.height()) == (picture.pixels.width(), picture.pixels.height())
        })
    {
        let image = pixels.expect("checked present pin pixels");
        let picture = pin_picture(image, &context.budget)?;
        context.picture.replace(picture);
        let _ = InvalidateRect(Some(hwnd), None, false);
        return Ok(());
    }
    let area = work_area(hwnd)?;
    let (width, height) = {
        let picture = context.picture.borrow();
        let pixels = pixels.as_ref().unwrap_or(&picture.pixels);
        (pixels.width(), pixels.height())
    };
    let (zoom, width, height) = fit_zoom(width, height, area, zoom);
    let left = old.left.clamp(area.left, area.right - width);
    let top = old.top.clamp(area.top, area.bottom - height);
    let next = PhysicalRect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    };
    let picture = pixels
        .map(|p| pin_picture(p, &context.budget))
        .transpose()?;
    if next != old {
        let shadow = pin_shadow(width as u32, height as u32, &context.budget)?;
        position(hwnd, next)?;
        if let Err(error) = apply_shadow(context.shadow.get(), &shadow, next) {
            let _ = position(hwnd, old);
            return Err(error);
        }
        context.shadow_buffer.replace(shadow);
    }
    if let Some(picture) = picture {
        context.picture.replace(picture);
    }
    context.zoom.set(zoom);
    let _ = InvalidateRect(Some(hwnd), None, false);
    Ok(())
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

unsafe fn choose_folder(hwnd: HWND, context: &PinContext) -> Result<Option<PathBuf>, String> {
    use std::os::windows::ffi::OsStringExt;
    CoInitializeEx(None, COINIT_APARTMENTTHREADED)
        .ok()
        .map_err(|_| "PinFailed".to_owned())?;
    let _apt = Apartment;
    let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
        .map_err(|_| "PinFailed".to_owned())?;
    dialog
        .SetTitle(w!("选择贴图的保存文件夹"))
        .map_err(|_| "PinFailed".to_owned())?;
    let options = dialog.GetOptions().map_err(|_| "PinFailed".to_owned())?;
    dialog
        .SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
        .map_err(|_| "PinFailed".to_owned())?;
    if SetTimer(Some(hwnd), MENU_STOP_TIMER, 100, None) == 0 {
        return Err("PinFailed".into());
    }
    context.dialog.replace(Some(dialog.clone()));
    let shown = dialog.Show(Some(hwnd));
    context.dialog.replace(None);
    let _ = KillTimer(Some(hwnd), MENU_STOP_TIMER);
    if let Err(error) = shown {
        return if error.code() == windows::core::HRESULT::from_win32(ERROR_CANCELLED.0) {
            Ok(None)
        } else {
            Err("PinFailed".into())
        };
    }
    let item = dialog.GetResult().map_err(|_| "PinFailed".to_owned())?;
    let value = item
        .GetDisplayName(SIGDN_FILESYSPATH)
        .map_err(|_| "PinFailed".to_owned())?;
    let path = PathBuf::from(std::ffi::OsString::from_wide(value.as_wide()));
    CoTaskMemFree(Some(value.0.cast()));
    Ok(Some(path))
}

unsafe fn output_pin(
    hwnd: HWND,
    context: &PinContext,
    kind: OutputKind,
    folder: Option<PathBuf>,
) -> Result<(), String> {
    let image = {
        let picture = context.picture.borrow();
        let pixels = &picture.pixels;
        let mut image = BudgetedImage::allocate(pixels.width(), pixels.height(), &context.budget)
            .map_err(|e| e.to_string())?;
        image.pixels_mut().copy_from_slice(&pixels.image().pixels);
        image
    };
    if SetTimer(Some(hwnd), OUTPUT_TIMER, 50, None) == 0 {
        return Err("PinFailed".into());
    }
    let (sender, result) = mpsc::sync_channel(1);
    let gate = Arc::new(OutputGate::new());
    let worker_gate = gate.clone();
    let budget = context.budget.clone();
    if std::thread::Builder::new()
        .name("screenshot-pin-output".into())
        .spawn(move || {
            let result = desktop_output::perform(
                kind,
                image,
                &budget,
                folder.ok_or_else(|| "SaveDirectoryUnavailable".into()),
                worker_gate,
            );
            let _ = sender.send(result);
        })
        .is_err()
    {
        let _ = KillTimer(Some(hwnd), OUTPUT_TIMER);
        return Err("PinFailed".into());
    }
    context.output.replace(Some(PinOutput { gate, result }));
    Ok(())
}

unsafe fn apply_pin_action(hwnd: HWND, context: &PinContext, action: usize) -> Result<(), String> {
    if pin_stopping(context) {
        return Ok(());
    }
    match action {
        CLOSE => DestroyWindow(hwnd).map_err(|_| "PinFailed".into()),
        SHADOW => {
            let visible = !context.shadow_enabled.get();
            context.shadow_enabled.set(visible);
            let _ = ShowWindow(
                context.shadow.get(),
                if visible { SW_SHOWNOACTIVATE } else { SW_HIDE },
            );
            Ok(())
        }
        ANNOTATE if context.output.borrow().is_none() => {
            let rect = window_rect(hwnd)?;
            let work = work_area(hwnd)?;
            context.editing.set(true);
            let image = {
                let picture = context.picture.borrow();
                annotate_pin(
                    hwnd,
                    rect,
                    work,
                    &picture.pixels,
                    &context.budget,
                    context.palette.get(),
                    context.stop.as_deref(),
                )
            };
            context.editing.set(false);
            if let Some(image) = image?.filter(|_| !pin_stopping(context)) {
                update_pin(hwnd, context, Some(image), context.zoom.get())?;
            }
            if !pin_stopping(context) {
                let _ = SetForegroundWindow(hwnd);
            }
            Ok(())
        }
        COPY if context.output.borrow().is_none() => {
            output_pin(hwnd, context, OutputKind::Copy, None)
        }
        SAVE if context.output.borrow().is_none() => {
            if let Some(dir) = choose_folder(hwnd, context)?.filter(|_| !pin_stopping(context)) {
                output_pin(hwnd, context, OutputKind::SaveDesktop, Some(dir))?;
            }
            Ok(())
        }
        _ => {
            if let Some(transform) = action
                .checked_sub(ROTATE_FIRST)
                .and_then(|index| Transform::ALL.get(index))
            {
                let image = transform.apply(&context.picture.borrow().pixels, &context.budget)?;
                return update_pin(hwnd, context, Some(image), context.zoom.get());
            }
            if let Some(level) = action
                .checked_sub(ZOOM_FIRST)
                .and_then(|index| ZOOMS.get(index))
            {
                return update_pin(hwnd, context, None, f64::from(*level) / 100.);
            }
            Ok(())
        }
    }
}

unsafe fn pin_picture(pixels: BudgetedImage, budget: &PixelBudget) -> Result<PinPicture, String> {
    let (width, height) = (pixels.width(), pixels.height());
    let mut buffer = BackBuffer::new(HDC::default(), width, height, budget).map_err(pin_error)?;
    let dib = bitmap_bytes(&mut buffer, width, height)?;
    for (target, source) in dib
        .chunks_exact_mut(4)
        .zip(pixels.image().pixels.chunks_exact(4))
    {
        target.copy_from_slice(&[source[2], source[1], source[0], 255]);
    }
    Ok(PinPicture { pixels, buffer })
}

unsafe fn pin_shadow(width: u32, height: u32, budget: &PixelBudget) -> Result<BackBuffer, String> {
    let padding = (SHADOW_PAD * 2) as u32;
    let padded_width = width.checked_add(padding).ok_or("ResourceLimit")?;
    let padded_height = height.checked_add(padding).ok_or("ResourceLimit")?;
    let mut buffer =
        BackBuffer::new(HDC::default(), padded_width, padded_height, budget).map_err(pin_error)?;
    for (index, pixel) in bitmap_bytes(&mut buffer, padded_width, padded_height)?
        .chunks_exact_mut(4)
        .enumerate()
    {
        let x = (index % padded_width as usize) as i32 - SHADOW_PAD;
        let y = (index / padded_width as usize) as i32 - SHADOW_PAD;
        let a = shadow_alpha(x, y, width as i32, height as i32);
        // Premultiplied blue for the layered shadow window.
        pixel.copy_from_slice(&[a, a / 2, 0, a]);
    }
    Ok(buffer)
}

unsafe fn apply_shadow(hwnd: HWND, buffer: &BackBuffer, rect: PhysicalRect) -> Result<(), String> {
    UpdateLayeredWindow(
        hwnd,
        None,
        Some(&POINT {
            x: rect.left - SHADOW_PAD,
            y: rect.top - SHADOW_PAD,
        }),
        Some(&SIZE {
            cx: rect.right - rect.left + SHADOW_PAD * 2,
            cy: rect.bottom - rect.top + SHADOW_PAD * 2,
        }),
        Some(buffer.dc),
        Some(&POINT::default()),
        COLORREF(0),
        Some(&BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        }),
        ULW_ALPHA,
    )
    .map_err(|_| "PinFailed".into())
}

unsafe extern "system" fn pin_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
    }
    let context = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const PinContext;
    if context.is_null() {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let context = &*context;
    match message {
        WM_PAINT => {
            if let Ok(paint) = Paint::begin(hwnd) {
                let picture = context.picture.borrow();
                let mut client = RECT::default();
                if GetClientRect(hwnd, &mut client).is_ok() {
                    SetStretchBltMode(paint.dc, HALFTONE);
                    let _ = StretchBlt(
                        paint.dc,
                        0,
                        0,
                        client.right,
                        client.bottom,
                        Some(picture.buffer.dc),
                        0,
                        0,
                        picture.pixels.width() as i32,
                        picture.pixels.height() as i32,
                        SRCCOPY,
                    );
                }
            }
            LRESULT(0)
        }
        WM_ERASEBKGND | WM_DPICHANGED => LRESULT(1),
        WM_NCHITTEST => {
            let point = client_message_point(lparam);
            let hit = window_rect(hwnd).map_or(HTCAPTION, |rect| {
                pin_hit(rect, point, GetDpiForWindow(hwnd).max(96))
            });
            LRESULT(hit as isize)
        }
        WM_SETCURSOR if edge_for_hit(lparam.0 as u16 as u32).is_some() => {
            let icon = match lparam.0 as u16 as u32 {
                HTTOP | HTBOTTOM => IDC_SIZENS,
                HTLEFT | HTRIGHT => IDC_SIZEWE,
                HTTOPLEFT | HTBOTTOMRIGHT => IDC_SIZENWSE,
                _ => IDC_SIZENESW,
            };
            if let Ok(cursor) = LoadCursorW(None, icon) {
                SetCursor(Some(cursor));
            }
            LRESULT(1)
        }
        WM_NCLBUTTONDOWN if edge_for_hit(wparam.0 as u32).is_some() => {
            if !context.editing.get() {
                if let (Ok(initial), Ok(area)) = (window_rect(hwnd), work_area(hwnd)) {
                    let resize = PinResize {
                        initial,
                        area,
                        pointer: client_message_point(lparam),
                        edge: edge_for_hit(wparam.0 as u32).unwrap(),
                        zoom: context.zoom.get(),
                    };
                    SetCapture(hwnd);
                    if GetCapture() == hwnd {
                        context.resize.set(Some(resize));
                        let _ = ShowWindow(context.shadow.get(), SW_HIDE);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE if context.resize.get().is_some() => {
            if let (Some(resize), Ok(point)) = (context.resize.get(), cursor()) {
                let _ = position(hwnd, resize.at(point).0);
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP if context.resize.get().is_some() => {
            finish_pin_resize(hwnd, context, true);
            LRESULT(0)
        }
        WM_CAPTURECHANGED | WM_CANCELMODE if context.resize.get().is_some() => {
            finish_pin_resize(hwnd, context, false);
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGED => {
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() && !context.shadow.get().0.is_null() {
                let _ = SetWindowPos(
                    context.shadow.get(),
                    Some(hwnd),
                    rect.left.saturating_sub(SHADOW_PAD),
                    rect.top.saturating_sub(SHADOW_PAD),
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
        WM_KEYDOWN if wparam.0 as u16 == VK_ESCAPE.0 && !context.editing.get() => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        // The image hit-tests as a caption so left drag stays native. Its right
        // button events therefore arrive on the nonclient route.
        WM_NCRBUTTONDOWN => LRESULT(0),
        WM_NCRBUTTONUP | WM_CONTEXTMENU => {
            let point = if message == WM_CONTEXTMENU && lparam.0 == -1 {
                let mut rect = RECT::default();
                let _ = GetWindowRect(hwnd, &mut rect);
                POINT {
                    x: rect.left,
                    y: rect.top,
                }
            } else {
                POINT {
                    x: (lparam.0 as u16 as i16) as i32,
                    y: ((lparam.0 >> 16) as u16 as i16) as i32,
                }
            };
            show_pin_menu(hwnd, context, point);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == MENU_STOP_TIMER => {
            if pin_stopping(context) {
                let dialog = context.dialog.borrow().clone();
                if let Some(dialog) = dialog {
                    let _ = dialog.Close(windows::core::HRESULT::from_win32(ERROR_CANCELLED.0));
                } else {
                    let _ = EndMenu();
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == ERROR_TIMER => {
            if pin_stopping(context) {
                let popup = GetLastActivePopup(hwnd);
                if popup != hwnd {
                    let _ = PostMessageW(Some(popup), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == OUTPUT_TIMER => {
            let result = context
                .output
                .borrow()
                .as_ref()
                .map(|job| job.result.try_recv());
            if let Some(result) = result {
                if result != Err(mpsc::TryRecvError::Empty) {
                    context.output.replace(None);
                    let _ = KillTimer(Some(hwnd), OUTPUT_TIMER);
                    match result {
                        Ok(Ok(OutputSuccess::Copied)) => {
                            let _ = DestroyWindow(hwnd);
                        }
                        Ok(Ok(_)) => {}
                        _ => show_pin_error(hwnd, context),
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rect() -> PhysicalRect {
        PhysicalRect {
            left: -30000,
            top: -30000,
            right: -29920,
            bottom: -29940,
        }
    }
    #[test]
    fn repeated_flips_and_turns_keep_the_expected_original_bytes() {
        let budget = PixelBudget::new(1024);
        let mut image = BudgetedImage::allocate(3, 2, &budget).unwrap();
        for (index, rgba) in image.pixels_mut().chunks_exact_mut(4).enumerate() {
            rgba.copy_from_slice(&[index as u8, 0, 0, 255]);
        }
        let original = image.image().pixels.clone();
        let turned = Transform::Right.apply(&image, &budget).unwrap();
        assert_eq!((turned.width(), turned.height()), (2, 3));
        assert_eq!(
            turned
                .image()
                .pixels
                .chunks_exact(4)
                .map(|p| p[0])
                .collect::<Vec<_>>(),
            [3, 0, 4, 1, 5, 2]
        );
        image = Transform::Left.apply(&turned, &budget).unwrap();
        for _ in 0..40 {
            image = Transform::Horizontal.apply(&image, &budget).unwrap();
        }
        assert_eq!(image.image().pixels, original);
    }

    #[test]
    fn corner_resize_preserves_aspect_ratio_and_monitor_anchor() {
        let initial = PhysicalRect {
            left: 50,
            top: 50,
            right: 250,
            bottom: 150,
        };
        let area = PhysicalRect {
            left: 0,
            top: 0,
            right: 450,
            bottom: 350,
        };
        let resize = PinResize {
            initial,
            area,
            pointer: PhysicalPoint { x: 250, y: 150 },
            edge: (1, 1),
            zoom: 1.,
        };
        let (rect, zoom) = resize.at(PhysicalPoint { x: 650, y: 650 });
        assert_eq!((rect.left, rect.top), (50, 50));
        assert_eq!(rect.dimensions().unwrap(), (400, 200));
        assert_eq!(zoom, 2.);
        assert_eq!(
            pin_hit(initial, PhysicalPoint { x: 249, y: 149 }, 96),
            HTBOTTOMRIGHT
        );
        assert_eq!(
            pin_hit(initial, PhysicalPoint { x: 150, y: 100 }, 96),
            HTCAPTION
        );
    }

    #[test]
    fn native_pin_preserves_exact_pixels_position_and_physical_size_on_dpi_change() {
        let _dpi = DpiContext::enter().unwrap();
        let budget = PixelBudget::new(1024 * 1024);
        let mut image = BudgetedImage::allocate(80, 60, &budget).unwrap();
        for pixel in image.pixels_mut().chunks_exact_mut(4) {
            pixel.copy_from_slice(&[12, 34, 56, 255]);
        }
        let pin = unsafe { PreparedPin::new(rect(), image, &budget, None).unwrap() };
        unsafe {
            let mut actual = RECT::default();
            GetWindowRect(pin.image, &mut actual).unwrap();
            assert_eq!(
                (actual.left, actual.top, actual.right, actual.bottom),
                (-30000, -30000, -29920, -29940)
            );
            assert_eq!(
                GetPixel(pin.context.picture.borrow().buffer.dc, 0, 0),
                color(0x0c2238)
            );
            let suggested = RECT {
                left: 100,
                top: 100,
                right: 260,
                bottom: 220,
            };
            SendMessageW(
                pin.image,
                WM_DPICHANGED,
                Some(WPARAM(192 | (192 << 16))),
                Some(LPARAM(&suggested as *const _ as isize)),
            );
            GetWindowRect(pin.image, &mut actual).unwrap();
            assert_eq!(
                (actual.right - actual.left, actual.bottom - actual.top),
                (80, 60)
            );
            assert_ne!(
                GetWindowLongPtrW(pin.shadow, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0,
                0
            );
            assert_ne!(
                GetWindowLongPtrW(pin.shadow, GWL_EXSTYLE) as u32 & WS_EX_LAYERED.0,
                0
            );
        }
        assert!(budget.used() > 80 * 60 * 4);
        drop(pin);
        assert_eq!(budget.used(), 0);
    }
    #[test]
    fn shadow_is_external_with_top_light_bottom_deeper_and_farther() {
        assert_eq!(shadow_alpha(10, 10, 80, 60), 0);
        assert!(shadow_alpha(40, -3, 80, 60) < shadow_alpha(40, 63, 80, 60));
        assert!(shadow_alpha(40, -12, 80, 60) < shadow_alpha(40, 72, 80, 60));
        assert_eq!(shadow_alpha(-5, 30, 80, 60), shadow_alpha(84, 30, 80, 60));
    }
    #[test]
    fn cancellation_or_shutdown_after_hidden_preparation_never_shows_the_pin() {
        for shutdown in [false, true] {
            let manager = PinManager::default();
            let budget = PixelBudget::new(1024 * 1024);
            let gate = Arc::new(OutputGate::new());
            let handles = Cell::new((0isize, 0isize));
            let result = manager.publish_prepared(
                BudgetedImage::allocate(80, 60, &budget).unwrap(),
                rect(),
                &budget,
                gate.clone(),
                crate::screenshot::window::palette("dark"),
                |image, shadow| unsafe {
                    handles.set((image, shadow));
                    assert!(!IsWindowVisible(HWND(image as *mut _)).as_bool());
                    assert!(!IsWindowVisible(HWND(shadow as *mut _)).as_bool());
                    if shutdown {
                        manager.stop();
                    } else {
                        assert!(gate.cancel());
                    }
                },
            );
            assert_eq!(result, Err("Cancelled".into()));
            unsafe {
                assert!(!IsWindow(Some(HWND(handles.get().0 as *mut _))).as_bool());
                assert!(!IsWindow(Some(HWND(handles.get().1 as *mut _))).as_bool());
            }
            assert!(manager.state.lock().unwrap().pins.is_empty());
            assert_eq!(budget.used(), 0);
        }
    }
    #[test]
    fn native_shadow_and_exact_content_render_light_and_dark_evidence() {
        let _dpi = DpiContext::enter().unwrap();
        for (name, background) in [("light", 0xf7f7f8), ("dark", 0x0d0d0d)] {
            let budget = PixelBudget::new(4 * 1024 * 1024);
            let mut image = BudgetedImage::allocate(200, 120, &budget).unwrap();
            for (index, pixel) in image.pixels_mut().chunks_exact_mut(4).enumerate() {
                let (x, y) = (index % 200, index / 200);
                let grid = x % 20 == 0 || y % 20 == 0;
                pixel.copy_from_slice(if grid {
                    &[116, 142, 170, 255]
                } else {
                    &[210, 225, 242, 255]
                });
            }
            let mut pin = unsafe {
                PreparedPin::new(
                    PhysicalRect {
                        left: 80,
                        top: 60,
                        right: 280,
                        bottom: 180,
                    },
                    image,
                    &budget,
                    None,
                )
                .unwrap()
            };
            unsafe {
                let mut canvas = BackBuffer::new(HDC::default(), 360, 260, &budget).unwrap();
                fill(
                    canvas.dc,
                    RECT {
                        left: 0,
                        top: 0,
                        right: 360,
                        bottom: 260,
                    },
                    background,
                )
                .unwrap();
                assert!(AlphaBlend(
                    canvas.dc,
                    80 - SHADOW_PAD,
                    60 - SHADOW_PAD,
                    200 + SHADOW_PAD * 2,
                    120 + SHADOW_PAD * 2,
                    pin.context.shadow_buffer.borrow().dc,
                    0,
                    0,
                    200 + SHADOW_PAD * 2,
                    120 + SHADOW_PAD * 2,
                    BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: 255,
                        AlphaFormat: AC_SRC_ALPHA as u8
                    }
                )
                .as_bool());
                BitBlt(
                    canvas.dc,
                    80,
                    60,
                    200,
                    120,
                    Some(pin.context.picture.borrow().buffer.dc),
                    0,
                    0,
                    SRCCOPY,
                )
                .unwrap();
                assert_eq!(GetPixel(canvas.dc, 80, 60), color(0x748eaa));
                assert_eq!(GetPixel(canvas.dc, 279, 179), color(0xd2e1f2));
                assert_ne!(GetPixel(canvas.dc, 180, 183), color(background));
                let _ = GdiFlush();
                let mut rgba = bitmap_bytes(&mut canvas, 360, 260).unwrap().to_vec();
                for pixel in rgba.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                    pixel[3] = 255;
                }
                let png = crate::screenshot::output::encode_png(360, 260, &rgba).unwrap();
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                    "../.superpowers/sdd/toolbar-pin/native-pin-{name}.png"
                ));
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, png).unwrap();
                // The native window's source is exactly the crop, without its
                // external shadow or any added content inset.
                let bytes =
                    bitmap_bytes(&mut pin.context.picture.get_mut().buffer, 200, 120).unwrap();
                assert_eq!(&bytes[..4], &[170, 142, 116, 255]);
            }
            drop(pin);
            assert_eq!(budget.used(), 0);
        }
    }
    #[test]
    #[ignore = "controlled child fixture used by the shadow pass-through test"]
    fn shadow_underlay_process() {
        if std::env::var_os("UIPILOT_PIN_UNDERLAY_FIXTURE").is_none() {
            return;
        }
        unsafe {
            let _dpi = DpiContext::enter().unwrap();
            let class = PinClass::new().unwrap();
            let window = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(class.name.as_ptr()),
                w!("UiPilot controlled pin underlay"),
                WS_POPUP,
                40,
                40,
                400,
                300,
                None,
                None,
                Some(class.instance),
                None,
            )
            .unwrap();
            SetWindowPos(
                window,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .unwrap();
            println!("UIPILOT_PIN_UNDERLAY={}", window.0 as isize);
            use std::io::Write;
            std::io::stdout().flush().unwrap();
            let mut message = MSG::default();
            while IsWindow(Some(window)).as_bool() && GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            }
        }
    }
    #[test]
    fn layered_shadow_passes_hit_testing_to_an_unrelated_process() {
        use std::io::{BufRead, BufReader};
        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut child = Child(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "screenshot::windows::overlay::pin::tests::shadow_underlay_process",
                    "--ignored",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("UIPILOT_PIN_UNDERLAY_FIXTURE", "1")
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut underlay = None;
        let mut child_output = BufReader::new(child.0.stdout.take().unwrap()).lines();
        for line in child_output.by_ref() {
            let line = line.unwrap();
            if let Some((_, value)) = line.split_once("UIPILOT_PIN_UNDERLAY=") {
                underlay = Some(HWND(value.trim().parse::<isize>().unwrap() as *mut _));
                break;
            }
        }
        let underlay = underlay.expect("controlled child must report its native window");
        let _dpi = DpiContext::enter().unwrap();
        let budget = PixelBudget::new(1024 * 1024);
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(underlay, Some(&mut pid));
            assert_ne!(pid, std::process::id());
            let pin = PreparedPin::new(
                PhysicalRect {
                    left: 100,
                    top: 100,
                    right: 180,
                    bottom: 160,
                },
                BudgetedImage::allocate(80, 60, &budget).unwrap(),
                &budget,
                None,
            )
            .unwrap();
            pin.show().unwrap();
            windows::Win32::Graphics::Dwm::DwmFlush().unwrap();
            assert_eq!(WindowFromPoint(POINT { x: 110, y: 110 }), pin.image);
            for point in [
                POINT { x: 95, y: 125 },
                POINT { x: 130, y: 165 },
                POINT { x: 185, y: 125 },
            ] {
                assert_eq!(
                    WindowFromPoint(point),
                    underlay,
                    "shadow must not intercept an unrelated process at {point:?}"
                );
            }
            SetWindowPos(
                pin.image,
                None,
                220,
                140,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .unwrap();
            let mut image_rect = RECT::default();
            let mut shadow_rect = RECT::default();
            GetWindowRect(pin.image, &mut image_rect).unwrap();
            GetWindowRect(pin.shadow, &mut shadow_rect).unwrap();
            assert_eq!(
                (
                    image_rect.right - image_rect.left,
                    image_rect.bottom - image_rect.top
                ),
                (80, 60)
            );
            assert_eq!(
                (shadow_rect.left, shadow_rect.top),
                (220 - SHADOW_PAD, 140 - SHADOW_PAD)
            );
            SendMessageW(
                pin.image,
                WM_KEYDOWN,
                Some(WPARAM(VK_ESCAPE.0 as usize)),
                Some(LPARAM(0)),
            );
            assert!(
                !IsWindow(Some(pin.image)).as_bool(),
                "Escape closes only this pin"
            );
            assert!(IsWindow(Some(underlay)).as_bool());
            PostMessageW(Some(underlay), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
        }
        assert!(child.0.wait().unwrap().success());
        assert_eq!(budget.used(), 0);
    }
    #[test]
    fn cancelled_or_over_budget_pin_never_publishes_and_releases_every_lease() {
        let manager = PinManager::default();
        let budget = PixelBudget::new(80 * 60 * 4);
        let gate = Arc::new(OutputGate::new());
        let image = BudgetedImage::allocate(80, 60, &budget).unwrap();
        assert_eq!(
            manager.publish(image, rect(), &budget, gate),
            Err("ResourceLimit".into())
        );
        assert_eq!(budget.used(), 0);
        let budget = PixelBudget::new(1024 * 1024);
        let gate = Arc::new(OutputGate::new());
        assert!(gate.cancel());
        assert_eq!(
            manager.publish(
                BudgetedImage::allocate(80, 60, &budget).unwrap(),
                rect(),
                &budget,
                gate
            ),
            Err("Cancelled".into())
        );
        assert!(manager.state.lock().unwrap().pins.is_empty());
        assert_eq!(budget.used(), 0);
    }
    #[test]
    fn published_pins_are_independent_and_host_shutdown_releases_them() {
        let manager = PinManager::default();
        let budget = PixelBudget::new(1024 * 1024);
        for _ in 0..2 {
            let gate = Arc::new(OutputGate::new());
            manager
                .publish(
                    BudgetedImage::allocate(80, 60, &budget).unwrap(),
                    rect(),
                    &budget,
                    gate.clone(),
                )
                .unwrap();
            assert!(!gate.cancel(), "publication wins and reports real success");
        }
        let used = budget.used();
        let first = manager.state.lock().unwrap().pins.remove(0);
        unsafe {
            SetEvent(first.stop.0).unwrap();
        }
        first.thread.join().unwrap();
        assert_eq!(budget.used(), used / 2);
        assert_eq!(manager.state.lock().unwrap().pins.len(), 1);
        manager.shutdown();
        assert_eq!(budget.used(), 0);
        let image = BudgetedImage::allocate(80, 60, &budget).unwrap();
        assert_eq!(
            manager.publish(image, rect(), &budget, Arc::new(OutputGate::new())),
            Err("Cancelled".into())
        );
        assert_eq!(budget.used(), 0);
    }
}
