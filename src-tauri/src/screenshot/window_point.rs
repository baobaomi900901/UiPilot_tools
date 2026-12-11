//! Window-scoped MSAA hit testing while the screenshot overlay owns the pointer.
use super::{target_is_current, PhysicalPoint, PhysicalRect, ProbeScope, ProbeTarget};
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};
use windows::{
    core::{IUnknown, Interface},
    Win32::{
        Foundation::HWND,
        System::{
            Com::{CoInitializeEx, CoUninitialize, IDispatch, COINIT_MULTITHREADED},
            Variant::VARIANT,
        },
        UI::{
            Accessibility::*,
            Controls::{STATE_SYSTEM_INVISIBLE, STATE_SYSTEM_OFFSCREEN},
            HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            WindowsAndMessaging::{GetAncestor, GA_ROOT, OBJID_CLIENT},
        },
    },
};

struct Job {
    roots: Vec<ProbeTarget>,
    scope: ProbeScope,
    point: PhysicalPoint,
    deadline: Instant,
    reply: mpsc::SyncSender<Option<PhysicalRect>>,
}

// MSAA can block inside another process. Keep at most one executing and one queued
// job across capture sessions. The screenshot thread never waits on this COM apartment.
pub(super) fn hit(
    scope: ProbeScope,
    point: PhysicalPoint,
    roots: &[ProbeTarget],
) -> Option<PhysicalRect> {
    const BUDGET: Duration = Duration::from_millis(450);
    static WORKER: OnceLock<Option<mpsc::SyncSender<Job>>> = OnceLock::new();
    let worker = WORKER
        .get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<Job>(1);
            std::thread::Builder::new()
                .name("screenshot-msaa".into())
                .spawn(move || unsafe {
                    if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                        return;
                    }
                    SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                    for job in rx {
                        let rect =
                            if job.deadline > Instant::now() && target_is_current(job.scope.seed) {
                                confirmed_hit(&job)
                            } else {
                                None
                            };
                        let _ = job.reply.try_send(rect);
                    }
                    CoUninitialize();
                })
                .ok()?;
            Some(tx)
        })
        .as_ref()?;
    let (reply, result) = mpsc::sync_channel(1);
    worker
        .try_send(Job {
            scope,
            roots: roots.to_vec(),
            point,
            deadline: Instant::now() + BUDGET,
            reply,
        })
        .ok()?;
    result.recv_timeout(BUDGET).ok().flatten()
}

fn role(object: &IAccessible, child: &VARIANT) -> Option<u32> {
    let role = unsafe { object.get_accRole(child) }.ok()?;
    i32::try_from(&role).ok().and_then(|n| n.try_into().ok())
}

// A renderer can hit a layout wrapper inside a semantic row. Walk only that
// hit's ancestors, preserving independently hit buttons and links.
fn enclosing_item(object: &IAccessible, child_id: i32, deadline: Instant) -> Option<IAccessible> {
    let self_id = VARIANT::from(0);
    let mut current = object.clone();
    for depth in 0..16 {
        if Instant::now() >= deadline {
            return None;
        }
        if child_id == 0 || depth > 0 {
            current = unsafe { current.accParent() }.ok()?.cast().ok()?;
        }
        match role(&current, &self_id)? {
            ROLE_SYSTEM_LISTITEM | ROLE_SYSTEM_ROW | ROLE_SYSTEM_OUTLINEITEM => {
                return Some(current)
            }
            ROLE_SYSTEM_WINDOW
            | ROLE_SYSTEM_DOCUMENT
            | ROLE_SYSTEM_APPLICATION
            | ROLE_SYSTEM_LIST
            | ROLE_SYSTEM_TABLE
            | ROLE_SYSTEM_OUTLINE => return None,
            _ => {}
        }
    }
    None
}

fn confirmed_hit(job: &Job) -> Option<PhysicalRect> {
    // Chromium first answers from cached geometry, then asks the renderer which
    // element was painted here. An overlapping background button can win that
    // first lookup. Recheck the same point before publishing a rectangle.
    for &root in &job.roots {
        if Instant::now() >= job.deadline {
            break;
        }
        if !target_is_current(root) {
            return None;
        }
        let _ = hit_window(job, root);
        // Even a client-only first hit may warm up a lazy accessibility tree.
        if Instant::now() + Duration::from_millis(40) >= job.deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(40));
        if !target_is_current(root) {
            return None;
        }
        if let Some(rect) = hit_window(job, root) {
            return Some(rect);
        }
    }
    for &root in &job.roots {
        if Instant::now() >= job.deadline || !target_is_current(root) {
            return None;
        }
        if let Some(rect) = row_at_point(job, root) {
            return Some(rect);
        }
    }
    None
}

fn client_object(root: ProbeTarget) -> Option<IAccessible> {
    let mut raw = std::ptr::null_mut();
    unsafe {
        AccessibleObjectFromWindow(
            HWND(root.hwnd as *mut _),
            OBJID_CLIENT.0 as u32,
            &IAccessible::IID,
            &mut raw,
        )
    }
    .ok()?;
    if raw.is_null() {
        return None;
    }
    Some(unsafe { IAccessible::from_raw(raw) })
}

fn location(object: &IAccessible, child: &VARIANT) -> Option<PhysicalRect> {
    let (mut left, mut top, mut width, mut height) = (0, 0, 0, 0);
    unsafe { object.accLocation(&mut left, &mut top, &mut width, &mut height, child) }.ok()?;
    Some(PhysicalRect {
        left,
        top,
        right: left.checked_add(width)?,
        bottom: top.checked_add(height)?,
    })
}

fn owned_by(object: &IAccessible, top: ProbeTarget) -> bool {
    let mut owner = HWND::default();
    unsafe { WindowFromAccessibleObject(object, Some(&mut owner)) }.is_ok()
        && !owner.is_invalid()
        && unsafe { GetAncestor(owner, GA_ROOT) }.0 as isize == top.hwnd
}

// Some renderers hit a transparent, childless wrapper in row padding. When
// direct hits fail, inspect only visible branches containing the original point.
fn row_at_point(job: &Job, root: ProbeTarget) -> Option<PhysicalRect> {
    const NODE_LIMIT: usize = 256;
    let bounds = job.scope.seed.rect.intersection(job.scope.top.rect)?;
    let mut pending = vec![client_object(root)?];
    let mut visited = 0;
    let mut best: Option<(PhysicalRect, IAccessible, VARIANT)> = None;
    while let Some(parent) = pending.pop() {
        if Instant::now() >= job.deadline {
            return None;
        }
        let count = usize::try_from(unsafe { parent.accChildCount() }.ok()?).ok()?;
        if count == 0 {
            continue;
        }
        if count > NODE_LIMIT - visited {
            return None;
        }
        let mut children = vec![VARIANT::default(); count];
        let mut fetched = 0;
        unsafe { AccessibleChildren(&parent, 0, &mut children, &mut fetched) }.ok()?;
        if fetched as usize != count {
            return None;
        }
        visited += count;
        for entry in children {
            if Instant::now() >= job.deadline {
                return None;
            }
            let (object, child, descend) = if let Ok(dispatch) = IDispatch::try_from(&entry) {
                (dispatch.cast::<IAccessible>().ok()?, VARIANT::from(0), true)
            } else {
                (parent.clone(), entry, false)
            };
            let Some(rect) = location(&object, &child).filter(|r| r.contains(job.point)) else {
                continue;
            };
            let state = unsafe { object.get_accState(&child) }.ok()?;
            if i32::try_from(&state).ok()? as u32
                & (STATE_SYSTEM_INVISIBLE.0 | STATE_SYSTEM_OFFSCREEN.0)
                != 0
            {
                continue;
            }
            match role(&object, &child) {
                Some(ROLE_SYSTEM_DIALOG | ROLE_SYSTEM_MENUPOPUP) => return None,
                Some(ROLE_SYSTEM_LISTITEM | ROLE_SYSTEM_ROW | ROLE_SYSTEM_OUTLINEITEM)
                    if rect != job.scope.top.rect && bounds.intersection(rect) == Some(rect) =>
                {
                    let replace = if let Some((previous, _, _)) = &best {
                        let overlap = previous.intersection(rect);
                        if overlap != Some(*previous) && overlap != Some(rect) {
                            return None;
                        }
                        overlap == Some(rect)
                    } else {
                        true
                    };
                    if replace {
                        best = Some((rect, object.clone(), child.clone()));
                    }
                }
                _ => {}
            }
            if descend {
                pending.push(object);
            }
        }
    }
    let (rect, object, child) = best?;
    (Instant::now() < job.deadline
        && owned_by(&object, job.scope.top)
        && location(&object, &child) == Some(rect))
    .then_some(rect)
}

fn hit_window(job: &Job, root: ProbeTarget) -> Option<PhysicalRect> {
    let mut object = client_object(root)?;
    for _ in 0..24 {
        if Instant::now() >= job.deadline {
            return None;
        }
        let hit = unsafe { object.accHitTest(job.point.x, job.point.y) }.ok()?;
        let id = if let Ok(dispatch) = IDispatch::try_from(&hit) {
            let next: IAccessible = dispatch.cast().ok()?;
            if next.cast::<IUnknown>().ok()? != object.cast::<IUnknown>().ok()? {
                object = next;
                continue;
            }
            0
        } else {
            i32::try_from(&hit).ok().filter(|id| *id >= 0)?
        };
        let mut child = VARIANT::from(id);
        if role(&object, &child) == Some(ROLE_SYSTEM_GROUPING) {
            object = enclosing_item(&object, id, job.deadline)?;
            child = VARIANT::from(0);
        }
        // Chrome may hit the text/icon painted inside a button or link.
        if matches!(
            role(&object, &child),
            Some(ROLE_SYSTEM_STATICTEXT | ROLE_SYSTEM_GRAPHIC)
        ) {
            let parent = if id == 0 {
                unsafe { object.accParent() }
                    .ok()
                    .and_then(|p| p.cast::<IAccessible>().ok())
            } else {
                Some(object.clone())
            };
            if let Some(parent) = parent {
                let self_id = VARIANT::from(0);
                if matches!(
                    role(&parent, &self_id),
                    Some(
                        ROLE_SYSTEM_PUSHBUTTON
                            | ROLE_SYSTEM_LINK
                            | ROLE_SYSTEM_PAGETAB
                            | ROLE_SYSTEM_CHECKBUTTON
                            | ROLE_SYSTEM_RADIOBUTTON
                    )
                ) {
                    object = parent;
                    child = self_id;
                }
            }
        }
        if !owned_by(&object, job.scope.top) {
            return None;
        }
        let rect = location(&object, &child)?;
        let bounds = job.scope.seed.rect.intersection(job.scope.top.rect)?;
        // Client, document and pane proxies frequently cover the whole render surface.
        if matches!(
            role(&object, &child),
            Some(
                ROLE_SYSTEM_CLIENT
                    | ROLE_SYSTEM_GROUPING
                    | ROLE_SYSTEM_WINDOW
                    | ROLE_SYSTEM_DOCUMENT
                    | ROLE_SYSTEM_PANE
                    | ROLE_SYSTEM_APPLICATION
            )
        ) {
            return None;
        }
        return (Instant::now() < job.deadline
            && rect != job.scope.top.rect
            && rect.contains(job.point)
            && bounds.intersection(rect) == Some(rect))
        .then_some(rect);
    }
    None
}
