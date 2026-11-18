use super::dto::{Directory, Point, Rect, Window};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Display {
    pub id: u32,
    pub bounds: Rect,
    pub pixel_width: usize,
    pub pixel_height: usize,
    pub rotation: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CgWindow {
    pub id: u32,
    pub pid: u32,
    pub launch_id: Option<String>,
    pub bounds: Rect,
    pub layer: i32,
    pub onscreen: bool,
    pub alpha: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub complete: bool,
    pub displays: Vec<Display>,
    pub windows: Vec<CgWindow>,
}

/// A change in displays invalidates the frame mapping. CG directory changes
/// only invalidate geometry against the frozen frame.
pub fn freeze_geometry_block(
    before: &Snapshot,
    after: &Snapshot,
) -> Result<Option<&'static str>, &'static str> {
    if before.displays != after.displays {
        return Err("display layout changed during freeze; retry explicitly");
    }
    if !before.complete || !after.complete {
        return Ok(Some("cg_directory_incomplete"));
    }
    if before.windows != after.windows {
        return Ok(Some("cg_directory_changed"));
    }
    Ok(None)
}

pub fn front(snapshot: &Snapshot, p: Point) -> Option<&CgWindow> {
    snapshot
        .windows
        .iter()
        .find(|w| w.onscreen && w.alpha > 0. && w.bounds.contains(p))
}
pub fn associate<'a>(
    directory: &'a Directory,
    snapshot: &Snapshot,
    p: Point,
) -> Result<&'a Window, String> {
    if !snapshot.complete
        || !directory.directory_complete
        || directory.status != "available"
        || directory.directory_revision.is_none()
    {
        return Err("incomplete directory".into());
    }
    let cg = front(snapshot, p).ok_or("no window at point")?;
    if cg.layer != 0
        || cg.pid != directory.app.pid
        || cg.launch_id.as_deref() != Some(directory.app.launch_id.as_str())
    {
        return Err("occluded or changed process identity".into());
    }
    let candidates: Vec<_> = directory
        .windows
        .iter()
        .filter(|w| w.bounds == cg.bounds)
        .collect();
    if candidates.len() != 1
        || snapshot
            .windows
            .iter()
            .filter(|w| w.pid == cg.pid && w.layer == 0 && w.bounds == cg.bounds)
            .count()
            != 1
    {
        return Err("geometry ambiguous/unmatched".into());
    }
    let ax = candidates[0];
    if ax.minimized || !ax.bounds.valid() || ax.geometry_state != "available" {
        return Err("window unavailable".into());
    }
    Ok(ax)
}
#[derive(Default)]
pub struct Sequence {
    pub current: u64,
    pub dragging: bool,
    pub closed: bool,
    pub selected: bool,
    pub ax: Option<Rect>,
}
impl Sequence {
    pub fn invalidate(&mut self) {
        if let Some(next) = self.current.checked_add(1) {
            self.current = next
        } else {
            self.closed = true
        }
        self.ax = None
    }
    pub fn publish(&mut self, id: u64, rect: Rect) -> bool {
        if id != self.current || self.dragging || self.closed || self.selected {
            return false;
        }
        self.ax = Some(rect);
        true
    }
}
#[cfg(test)]
mod tests {
    use super::super::dto::{App, Reference};
    use super::*;
    fn setup() -> (Directory, Snapshot, Point) {
        let r = Rect {
            x: -500.,
            y: 0.,
            width: 400.,
            height: 300.,
        };
        let app = App {
            pid: 17,
            launch_id: "p17-1-1".into(),
        };
        let d = Directory {
            app: app.clone(),
            session_id: "s".into(),
            generation: 1,
            coordinate_space: "ax_screen_points".into(),
            elapsed_ms: 1.,
            effective_budget_ms: 2000,
            status: "available".into(),
            directory_complete: true,
            directory_revision: Some(1),
            windows: vec![Window {
                reference: Reference {
                    session_id: "s".into(),
                    generation: 1,
                    element_ref: "w".into(),
                },
                bounds: r,
                minimized: false,
                geometry_state: "available".into(),
            }],
            reason: None,
        };
        let s = Snapshot {
            complete: true,
            displays: vec![Display {
                id: 1,
                bounds: r,
                pixel_width: 800,
                pixel_height: 600,
                rotation: 0.,
            }],
            windows: vec![CgWindow {
                id: 1,
                pid: 17,
                launch_id: Some(app.launch_id),
                bounds: r,
                layer: 0,
                onscreen: true,
                alpha: 1.,
            }],
        };
        (d, s, Point { x: -300., y: 30. })
    }
    #[test]
    fn exact_bidirectional_geometry_is_required() {
        let (d, s, p) = setup();
        assert!(associate(&d, &s, p).is_ok());
        let mut a = d.clone();
        a.windows.push(a.windows[0].clone());
        assert!(associate(&a, &s, p).is_err());
        let mut b = s.clone();
        b.windows.push(b.windows[0].clone());
        assert!(associate(&d, &b, p).is_err());
        let mut b = s.clone();
        b.windows[0].bounds.x += 0.00001;
        assert!(associate(&d, &b, p).is_err());
        let mut b = s.clone();
        b.windows[0].launch_id = Some("reused PID".into());
        assert!(associate(&d, &b, p).is_err());
    }
    #[test]
    fn incomplete_minimized_and_occluded_are_not_ax_candidates() {
        let (d, s, p) = setup();
        let mut d0 = d.clone();
        d0.directory_complete = false;
        assert!(associate(&d0, &s, p).is_err());
        let mut s0 = s.clone();
        s0.complete = false;
        assert!(associate(&d, &s0, p).is_err());
        let mut d0 = d.clone();
        d0.windows[0].minimized = true;
        assert!(associate(&d0, &s, p).is_err());
        let mut s0 = s.clone();
        let mut obstruction = s0.windows[0].clone();
        obstruction.pid = 42;
        obstruction.id = 9;
        s0.windows.insert(0, obstruction);
        assert!(associate(&d, &s0, p).is_err());
    }
    #[test]
    fn down_drag_new_request_close_and_selection_retire_inflight_evidence() {
        let mut s = Sequence::default();
        let r = setup().0.windows[0].bounds;
        s.invalidate();
        let old = s.current;
        s.invalidate();
        assert!(!s.publish(old, r));
        s.dragging = true;
        assert!(!s.publish(s.current, r));
        s.dragging = false;
        s.selected = true;
        assert!(!s.publish(s.current, r));
        s.selected = false;
        s.closed = true;
        assert!(!s.publish(s.current, r));
        s.closed = false;
        assert!(s.publish(s.current, r));
        s.invalidate();
        assert!(s.ax.is_none());
    }
    #[test]
    fn changed_layout_and_candidate_domain_are_observable() {
        let (_, s, _) = setup();
        let mut s0 = s.clone();
        s0.displays[0].pixel_width += 1;
        assert_ne!(s, s0);
        s0 = s.clone();
        s0.windows[0].id += 1;
        assert_ne!(s, s0);
        s0 = s.clone();
        s0.windows.push(s0.windows[0].clone());
        assert_ne!(s, s0);
    }

    #[test]
    fn freeze_keeps_frame_for_directory_changes_but_rejects_changed_display_mapping() {
        let (_, before, _) = setup();
        assert_eq!(freeze_geometry_block(&before, &before), Ok(None));

        let mut after = before.clone();
        after.windows[0].bounds.x += 1.;
        assert_eq!(
            freeze_geometry_block(&before, &after),
            Ok(Some("cg_directory_changed"))
        );

        after.complete = false;
        assert_eq!(
            freeze_geometry_block(&before, &after),
            Ok(Some("cg_directory_incomplete"))
        );
        assert_eq!(
            freeze_geometry_block(&after, &before),
            Ok(Some("cg_directory_incomplete"))
        );

        after.displays[0].pixel_width += 1;
        assert!(freeze_geometry_block(&before, &after).is_err());
    }
}
