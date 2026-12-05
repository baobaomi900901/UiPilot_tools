use super::dto::{Directory, Point, Rect, Window};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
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
impl CgWindow {
    fn can_cover_point(&self) -> bool {
        self.alpha > 0. && self.bounds.width > 0. && self.bounds.height > 0.
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub complete: bool,
    pub displays: Vec<Display>,
    pub windows: Vec<CgWindow>,
    pub cg_diagnostics: BTreeMap<String, usize>,
}

/// Identity and pixel mapping for one isolated foreground surface.
#[derive(Clone)]
pub struct SurfaceCandidate {
    pub window: CgWindow,
    pub display: Display,
}

pub const MAX_SURFACE_PIXELS: usize = 16_777_216;

impl SurfaceCandidate {
    pub fn matches(&self, snapshot: &Snapshot) -> bool {
        snapshot.complete && snapshot.displays.iter().any(|d| d == &self.display)
            && snapshot.windows.iter().filter(|w| w.id == self.window.id).eq([&self.window])
    }
}

/// One bit per source pixel. Contains no color data.
pub struct AlphaCoverage {
    width: usize,
    height: usize,
    words: Vec<u64>,
}

impl AlphaCoverage {
    pub fn from_alpha(width: usize, height: usize, stride: usize, offset: usize, bytes: &[u8])
        -> Option<Self> {
        let pixels = width.checked_mul(height)?;
        let row_bytes = width.checked_mul(4)?;
        if !(1..=MAX_SURFACE_PIXELS).contains(&pixels) || offset >= 4 || stride < row_bytes
            || stride.checked_mul(height)? != bytes.len() { return None; }
        let mut words = vec![0u64; pixels.div_ceil(64)];
        for (y, row) in bytes.chunks_exact(stride).enumerate() {
            for (x, pixel) in row[..row_bytes].chunks_exact(4).enumerate() {
                if pixel[offset] != 0 {
                    let index = y * width + x;
                    words[index / 64] |= 1u64 << (index % 64);
                }
            }
        }
        Some(Self { width, height, words })
    }

    pub fn occupied(&self) -> u64 {
        self.words.iter().map(|word| u64::from(word.count_ones())).sum()
    }

    pub fn dimensions(&self) -> (usize, usize) { (self.width, self.height) }
    pub fn fully_covered(&self) -> bool { self.occupied() == (self.width * self.height) as u64 }

    fn union(mut self, other: Self) -> Option<Self> {
        if (self.width, self.height) != (other.width, other.height) { return None; }
        for (first, second) in self.words.iter_mut().zip(other.words) { *first |= second; }
        Some(self)
    }

    fn row_clear(&self, y: usize, start: usize, end: usize) -> bool {
        let start = y * self.width + start;
        let end = y * self.width + end - 1;
        let (first, last) = (start / 64, end / 64);
        let from_start = u64::MAX << (start % 64);
        let through_end = u64::MAX >> (63 - end % 64);
        if first == last {
            return self.words[first] & from_start & through_end == 0;
        }
        self.words[first] & from_start == 0 && self.words[last] & through_end == 0
            && self.words[first+1..last].iter().all(|&word| word == 0)
    }

    fn clear_pixels(&self, left: usize, top: usize, right: usize, bottom: usize) -> bool {
        left < right && right <= self.width && top < bottom && bottom <= self.height
            && (top..bottom).all(|row| self.row_clear(row,left,right)
                && self.row_clear(self.height - 1 - row,left,right))
    }
}

pub struct AlphaFrame {
    pub coverage: AlphaCoverage,
    pub layout: &'static str,
}

/// The union of two coverage maps bracketing the frozen desktop frame. Only
/// this Finder preview route can use it. CG snapshots keep their original rows.
pub struct SurfaceEvidence {
    pub surface: SurfaceCandidate,
    coverage: AlphaCoverage,
}

impl SurfaceEvidence {
    pub fn new(surface: SurfaceCandidate, first: AlphaCoverage, second: AlphaCoverage) -> Option<Self> {
        if !surface.display.bounds.valid() || surface.display.bounds != surface.window.bounds
            || surface.display.rotation != 0. || surface.window.layer != 23 { return None; }
        let coverage = first.union(second)?;
        if coverage.dimensions() != (surface.display.pixel_width,surface.display.pixel_height) { return None; }
        Some(Self { surface, coverage })
    }

    fn pixels(&self, point: Point) -> (f64, f64) {
        let bounds = self.surface.display.bounds;
        ((point.x - bounds.x) * (self.coverage.width as f64 / bounds.width),
         (point.y - bounds.y) * (self.coverage.height as f64 / bounds.height))
    }

    pub fn point_clear(&self, point: Point) -> bool {
        if !self.surface.display.bounds.contains(point) { return false; }
        let (x,y) = self.pixels(point);
        if !(0.0..self.coverage.width as f64).contains(&x)
            || !(0.0..self.coverage.height as f64).contains(&y) { return false; }
        let (x,y) = (x.floor() as usize,y.floor() as usize);
        self.coverage.clear_pixels(x,y,x+1,y+1)
    }

    pub fn rect_clear(&self, rect: Rect) -> bool {
        if !rect.valid() || !rect.inside(self.surface.display.bounds) { return false; }
        let (left,top) = self.pixels(Point {x:rect.x,y:rect.y});
        let (right,bottom) = self.pixels(Point {x:rect.x+rect.width,y:rect.y+rect.height});
        if ![left,top,right,bottom].into_iter().all(f64::is_finite)
            || left < 0. || top < 0. || right > self.coverage.width as f64
            || bottom > self.coverage.height as f64 { return false; }
        self.coverage.clear_pixels(left.floor() as usize,top.floor() as usize,
            right.ceil() as usize,bottom.ceil() as usize)
    }

    pub fn matches(&self, snapshot: &Snapshot) -> bool { self.surface.matches(snapshot) }

    pub fn fully_covered(&self) -> bool { self.coverage.fully_covered() }

    pub fn target<'a>(&self, before: &'a Snapshot, after: &Snapshot, current: &Snapshot, point: Point)
        -> Result<&'a CgWindow, &'static str> {
        if ![before,after,current].into_iter().all(|snapshot| self.matches(snapshot)
            && snapshot.displays == before.displays && front(snapshot,point) == Some(&self.surface.window)) {
            return Err("surface_or_stack_changed");
        }
        if !self.point_clear(point) { return Err("point_alpha_covered"); }
        let omit = Some(&self.surface.window);
        let target = stable_window_with_exclusion(before,after,point,omit)?;
        if stable_window_with_exclusion(before,current,point,omit)? != target { return Err("front_window_changed"); }
        Ok(target)
    }

    pub fn rect_visible(&self, before: &Snapshot, after: &Snapshot, current: &Snapshot,
        point: Point, target: &CgWindow, rect: Rect) -> Result<(), &'static str> {
        if self.target(before,after,current,point)? != target { return Err("front_window_changed"); }
        if !rect.contains(point) || !rect.inside(target.bounds) || !rect.inside(self.surface.display.bounds) {
            return Err("rect_outside_surface");
        }
        if !self.rect_clear(rect) { return Err("rect_alpha_covered"); }
        let omit = Some(&self.surface.window);
        if !stable_visible_with_exclusion(before,after,point,rect,omit)
            || !stable_visible_with_exclusion(before,current,point,rect,omit) { return Err("rect_cg_occluded"); }
        Ok(())
    }
}

/// Zero-sized CG backing windows are valid entries, but have no selectable
/// geometry. AX rectangles still use the stricter positive DTO contract.
pub fn valid_cg_bounds(bounds: Rect) -> bool {
    [
        bounds.x,
        bounds.y,
        bounds.width,
        bounds.height,
        bounds.x + bounds.width,
        bounds.y + bounds.height,
    ]
    .into_iter()
    .all(f64::is_finite)
        && bounds.width >= 0.
        && bounds.height >= 0.
}

/// optionAll inventories candidates, including offscreen duplicates.
/// Only optionOnScreenOnly supplies a documented front-to-back order.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct OrderMismatch {
    pub onscreen_missing_from_all: usize,
    pub all_onscreen_flag_false: usize,
    pub differing_attributes: usize,
    pub all_missing_from_onscreen: usize,
}
impl OrderMismatch {
    pub fn total(&self) -> usize { self.onscreen_missing_from_all + self.all_onscreen_flag_false
        + self.differing_attributes + self.all_missing_from_onscreen }
    pub fn add_diagnostics(&self, diagnostics: &mut BTreeMap<String, usize>) {
        if self.total() == 0 { return; }
        diagnostics.insert("screen_order_catalog_mismatch".into(), self.total());
        for (key, value) in [
            ("screen_order_missing_from_all", self.onscreen_missing_from_all),
            ("screen_order_flag_conflict", self.all_onscreen_flag_false),
            ("screen_order_attributes_differ", self.differing_attributes),
            ("screen_order_missing_from_onscreen", self.all_missing_from_onscreen),
        ] { if value > 0 { diagnostics.insert(key.into(), value); } }
    }
}
pub fn order_cg_windows(
    mut all: BTreeMap<u32, CgWindow>,
    onscreen: Vec<CgWindow>,
) -> (Vec<CgWindow>, OrderMismatch) {
    let mut windows = Vec::with_capacity(all.len());
    let mut mismatches = OrderMismatch::default();
    for visible in onscreen {
        match all.remove(&visible.id) {
            Some(window) => {
                if window.can_cover_point() || visible.can_cover_point() {
                    if !window.onscreen { mismatches.all_onscreen_flag_false += 1; }
                    else if window != visible { mismatches.differing_attributes += 1; }
                }
                windows.push(window);
            }
            None => {
                if visible.can_cover_point() { mismatches.onscreen_missing_from_all += 1; }
            }
        }
    }
    mismatches.all_missing_from_onscreen = all.values().filter(|w| w.onscreen && w.can_cover_point()).count();
    windows.extend(all.into_values());
    (windows, mismatches)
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
    Ok(None)
}

pub fn front(snapshot: &Snapshot, p: Point) -> Option<&CgWindow> {
    front_with_exclusion(snapshot,p,None)
}

fn front_with_exclusion<'a>(snapshot: &'a Snapshot, p: Point, omit: Option<&CgWindow>) -> Option<&'a CgWindow> {
    snapshot
        .windows
        .iter()
        .find(|w| Some(*w) != omit && w.onscreen && w.can_cover_point() && w.bounds.contains(p))
}

/// Keep the entire candidate domain for the target process and the ordered
/// front window at the queried point exact across observations. Changes in
/// unrelated windows outside the point cannot establish or invalidate a hit.
pub fn stable_window_at<'a>(
    baseline: &'a Snapshot,
    observed: &Snapshot,
    point: Point,
) -> Option<&'a CgWindow> {
    stable_window_at_reason(baseline, observed, point).ok()
}

/// Closed-set causes, evaluated in the same order as the selection gate.
pub fn stable_window_at_reason<'a>(baseline: &'a Snapshot, observed: &Snapshot, point: Point) -> Result<&'a CgWindow, &'static str> {
    stable_window_with_exclusion(baseline,observed,point,None)
}

fn stable_window_with_exclusion<'a>(baseline: &'a Snapshot, observed: &Snapshot, point: Point,
    omit: Option<&CgWindow>) -> Result<&'a CgWindow, &'static str> {
    if !baseline.complete { return Err("baseline_incomplete"); }
    if !observed.complete { return Err("observed_incomplete"); }
    if baseline.displays != observed.displays { return Err("display_layout_changed"); }
    let window = front_with_exclusion(baseline, point, omit).ok_or("no_front_window")?;
    if window.layer != 0 { return Err("front_layer_nonzero"); }
    if window.pid == 0 || window.launch_id.as_deref().is_none_or(str::is_empty) { return Err("front_identity_unavailable"); }
    if !window.bounds.valid() { return Err("front_bounds_invalid"); }
    if front_with_exclusion(observed, point, omit) != Some(window) { return Err("front_window_changed"); }
    let same_process_candidate = |w: &&CgWindow| {
        w.pid == window.pid && w.layer == 0 && w.bounds.width > 0. && w.bounds.height > 0.
    };
    let previous: HashMap<_, _> = baseline
        .windows
        .iter()
        .filter(same_process_candidate)
        .map(|w| (w.id, w))
        .collect();
    let candidates = observed.windows.iter().filter(same_process_candidate);
    if candidates.clone().count() != previous.len()
        || !candidates
            .into_iter()
            .all(|w| previous.get(&w.id) == Some(&w))
    {
        return Err("process_candidates_changed");
    }
    Ok(window)
}
/// Strip only the exact native identities already verified for this session.
/// An incomplete CG directory stays incomplete and cannot authorize a hit.
pub fn strip_verified_masks(mut snapshot: Snapshot, masks: &HashMap<u32, u32>, owner: u32) -> Result<Snapshot, String> {
    if !snapshot.complete { return Ok(snapshot); }
    if masks.len() != snapshot.displays.len() { return Err("overlay set incomplete".into()); }
    let mut seen = std::collections::HashSet::new();
    for d in &snapshot.displays {
        let id = *masks.get(&d.id).ok_or("overlay missing")?;
        if !seen.insert(id) { return Err("overlay identity duplicated".into()); }
        let matching: Vec<_> = snapshot.windows.iter().filter(|w| w.id == id).collect();
        if matching.len() != 1 || matching[0].pid != owner || !matching[0].onscreen
            || matching[0].alpha != 1. || matching[0].bounds != d.bounds {
            return Err("overlay CG identity mismatch".into());
        }
    }
    snapshot.windows.retain(|w| !seen.contains(&w.id));
    Ok(snapshot)
}

/// An AX control outline is safe only when its complete rectangle was captured and no
/// potentially covering front window intersects it. CG bounds are an upper bound.
fn visible_rect(snapshot: &Snapshot, target: &CgWindow, rect: Rect, omit: Option<&CgWindow>) -> bool {
    if !snapshot.complete || !rect.valid() { return false; }
    let Some(index) = snapshot.windows.iter().position(|w| w == target) else { return false; };
    let overlaps = |a: Rect, b: Rect| a.x < b.x + b.width && b.x < a.x + a.width
        && a.y < b.y + b.height && b.y < a.y + a.height;
    if snapshot.windows[..index].iter().any(|w| Some(w) != omit && w.onscreen && w.can_cover_point() && overlaps(w.bounds, rect)) {
        return false;
    }
    captured_rect(snapshot, rect)
}

pub fn captured_rect(snapshot: &Snapshot, rect: Rect) -> bool {
    if !rect.valid() { return false; }
    // Split by display edges and check every nonempty cell, not the union's bounding box.
    let mut xs = vec![rect.x, rect.x + rect.width];
    let mut ys = vec![rect.y, rect.y + rect.height];
    for d in &snapshot.displays {
        for x in [d.bounds.x, d.bounds.x + d.bounds.width] {
            if x > rect.x && x < rect.x + rect.width { xs.push(x); }
        }
        for y in [d.bounds.y, d.bounds.y + d.bounds.height] {
            if y > rect.y && y < rect.y + rect.height { ys.push(y); }
        }
    }
    xs.sort_by(f64::total_cmp); xs.dedup();
    ys.sort_by(f64::total_cmp); ys.dedup();
    xs.windows(2).all(|x| ys.windows(2).all(|y| {
        let p = Point { x: x[0] + (x[1]-x[0])/2., y: y[0] + (y[1]-y[0])/2. };
        snapshot.displays.iter().any(|d| d.bounds.contains(p))
    }))
}

/// Compare potentially relevant foreground objects across observations, including
/// portions of the outline outside the pointer. The mask is excluded beforehand.
pub fn stable_visible_rect(before: &Snapshot, after: &Snapshot, point: Point, rect: Rect) -> bool {
    stable_visible_with_exclusion(before,after,point,rect,None)
}

fn stable_visible_with_exclusion(before: &Snapshot, after: &Snapshot, point: Point, rect: Rect,
    omit: Option<&CgWindow>) -> bool {
    let Ok(target) = stable_window_with_exclusion(before,after,point,omit) else { return false; };
    if !visible_rect(before,target,rect,omit) || !visible_rect(after,target,rect,omit) { return false; }
    let relevant = |s: &Snapshot| -> Vec<CgWindow> {
        let Some(index) = s.windows.iter().position(|w| w == target) else { return vec![]; };
        s.windows[..index].iter().filter(|w| Some(*w) != omit && w.onscreen && w.can_cover_point()
            && w.bounds.x < rect.x+rect.width && rect.x < w.bounds.x+w.bounds.width
            && w.bounds.y < rect.y+rect.height && rect.y < w.bounds.y+w.bounds.height).cloned().collect()
    };
    relevant(before) == relevant(after)
}
/// Keep automatic evidence only while the current target's complete competition
/// domain and its point/outline occlusion remain stable. Unrelated windows are
/// deliberately ignored; incomplete directories are never treated as evidence.
pub fn relevant_geometry_stable(before: &Snapshot, after: &Snapshot, current: &Snapshot,
    point: Option<Point>, rect: Option<Rect>) -> bool {
    if !before.complete || !after.complete || !current.complete
        || before.displays != after.displays || before.displays != current.displays { return false; }
    let Some(point) = point else { return true; };
    if let Some(rect) = rect {
        return stable_visible_rect(before, after, point, rect)
            && stable_visible_rect(before, current, point, rect);
    }
    if stable_window_at(before, before, point).is_none() { return true; }
    stable_window_at(before, after, point).is_some()
        && stable_window_at(before, current, point).is_some()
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
        || directory.excluded_count != Some(0)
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
    if candidates.is_empty() {
        return Err("no exact AX window bounds match".into());
    }
    if candidates.len() > 1
        || snapshot
            .windows
            .iter()
            .filter(|w| w.pid == cg.pid && w.layer == 0 && w.bounds == cg.bounds)
            .count()
            != 1
    {
        return Err("multiple exact AX/CG window bounds matches".into());
    }
    let ax = candidates[0];
    if ax.minimized || !ax.bounds.valid() || ax.geometry_state != "available" {
        return Err("window unavailable".into());
    }
    Ok(ax)
}
/// Finder hover may retain same-instance CG competitors of the same rectangle.
/// The caller separately proves the front target and visible rectangle.
pub(super) fn finder_preview_competitors(directory: &Directory, snapshot: &Snapshot, target: &CgWindow) -> Option<bool> {
    if !snapshot.complete || target.layer != 0 || target.pid != directory.app.pid
        || target.launch_id.as_deref() != Some(directory.app.launch_id.as_str()) {
        return None;
    }
    let mut matching_ax = directory.windows.iter().filter(|window| window.bounds == target.bounds);
    let ax = matching_ax.next()?;
    if matching_ax.next().is_some() || ax.minimized || !ax.bounds.valid() || ax.geometry_state != "available" {
        return None;
    }
    let matching_cg = snapshot.windows.iter().filter(|window|
        window.pid == target.pid && window.layer == 0 && window.bounds == target.bounds);
    if matching_cg.clone().filter(|window| *window == target).count() != 1
        || matching_cg.clone().any(|window| window.launch_id != target.launch_id) {
        return None;
    }
    Some(matching_cg.count() > 1)
}

/// Publication gate shared by native and injected snapshot tests.
pub fn publication_is_valid(directory: &Directory, before: &Snapshot, after: &Snapshot,
    current: &Snapshot, point: Point, rect: Rect) -> bool {
    stable_visible_rect(before, after, point, rect)
        && stable_visible_rect(before, current, point, rect)
        && associate(directory, before, point).is_ok()
        && associate(directory, after, point).is_ok()
        && associate(directory, current, point).is_ok()
}

#[derive(Default)]
pub struct Sequence {
    pub current: u64,
    pub dragging: bool,
    pub closed: bool,
    pub selected: bool,
    pub ax: Option<Rect>,
    visible_ax: Option<Rect>,
    show_window: bool,
}
impl Sequence {
    pub fn invalidate(&mut self) {
        if let Some(next) = self.current.checked_add(1) {
            self.current = next
        } else {
            self.closed = true
        }
        self.ax = None;
        self.visible_ax = None;
        self.show_window = false;
    }
    pub fn start_hover(&mut self) -> Option<u64> {
        if self.dragging || self.closed || self.selected {
            return None;
        }
        self.invalidate();
        (!self.closed).then_some(self.current)
    }
    pub fn move_hover(&mut self, point: Point, same_window: bool) -> Option<u64> {
        let retained = self
            .visible_ax
            .filter(|rect| same_window && rect.contains(point));
        let sequence = self.start_hover()?;
        // This is a visual preview only. Clicking and publishing both require fresh evidence.
        self.visible_ax = retained;
        Some(sequence)
    }
    pub fn has_ax_outline(&self) -> bool {
        self.visible_ax.is_some()
    }
    pub fn is_current_hover(&self, id: u64) -> bool {
        id == self.current && !self.dragging && !self.closed && !self.selected
    }
    pub fn publish(&mut self, id: u64, rect: Rect) -> bool {
        if !self.is_current_hover(id) {
            return false;
        }
        self.ax = Some(rect);
        self.visible_ax = Some(rect);
        self.show_window = false;
        true
    }
    pub fn settle_window(&mut self, id: u64) -> bool {
        if !self.is_current_hover(id) {
            return false;
        }
        self.ax = None;
        self.visible_ax = None;
        self.show_window = true;
        true
    }
    pub fn hover_outline(&self, window: Option<Rect>) -> (Option<Rect>, &'static str) {
        if let Some(ax) = self.visible_ax {
            (Some(ax), "ax_candidate")
        } else if self.show_window {
            (window, "window")
        } else {
            (None, "none")
        }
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
            contract_revision: "g0-candidate-2".into(),
            domain_id: "axwindow_rooted_v1".into(),
            association_policy: "reject_if_exclusions_v1".into(),
            raw_catalog_complete: true,
            eligible_domain_complete: true,
            raw_count: Some(1),
            excluded_count: Some(0),
            exclusion_rule_id: Some("app_rooted_scroll_container_v1".into()),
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
            cg_diagnostics: BTreeMap::new(),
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
    fn finder_hover_competitors_do_not_become_strict_window_matches() {
        let (mut directory, mut snapshot, point) = setup();
        let target = snapshot.windows[0].clone();
        let mut equal = target.clone();
        equal.id = 2;
        equal.onscreen = false;
        snapshot.windows.push(equal);
        assert_eq!(finder_preview_competitors(&directory, &snapshot, &target), Some(true));
        assert!(associate(&directory, &snapshot, point).is_err());

        directory.windows.push(directory.windows[0].clone());
        assert_eq!(finder_preview_competitors(&directory, &snapshot, &target), None);
        directory.windows.pop();
        snapshot.windows[1].launch_id = Some("different process instance".into());
        assert_eq!(finder_preview_competitors(&directory, &snapshot, &target), None);
    }

    #[test]
    fn double_alpha_witness_is_local_and_never_changes_the_strict_cg_path() {
        let (directory, mut snapshot, point) = setup();
        let target = snapshot.windows[0].clone();
        let rect = Rect { x: -320., y: 20., width: 40., height: 30. };
        let surface = CgWindow { id: 2, pid: 44, launch_id: Some("p44-1-1".into()), layer: 23, ..target.clone() };
        snapshot.windows.insert(0, surface.clone());
        let display = snapshot.displays[0].clone();
        let (width, height) = (display.pixel_width, display.pixel_height);
        let mut first = vec![0u8; width * height * 4];
        let mut second = first.clone();
        first[3] = 255; // Visible notification outside the rectangle.
        let x = ((rect.x - display.bounds.x) * 2.) as usize;
        let y = ((rect.y - display.bounds.y) * 2.) as usize;
        let edge = (y * width + x) * 4 + 3;
        let build = |second: &[u8]| SurfaceEvidence::new(SurfaceCandidate { window: surface.clone(), display: display.clone() },
            AlphaCoverage::from_alpha(width, height, width * 4, 3, &first).unwrap(),
            AlphaCoverage::from_alpha(width, height, width * 4, 3, second).unwrap()).unwrap();
        let clean = build(&second);
        assert_eq!(clean.target(&snapshot, &snapshot, &snapshot, point), Ok(&target));
        assert!(clean.rect_visible(&snapshot, &snapshot, &snapshot, point, &target, rect).is_ok());
        assert!(!publication_is_valid(&directory, &snapshot, &snapshot, &snapshot, point, rect));
        second[edge] = 1;
        assert_eq!(build(&second).rect_visible(&snapshot, &snapshot, &snapshot, point, &target, rect), Err("rect_alpha_covered"));

        let mut changed = snapshot.clone();
        changed.windows[0].id = 3;
        assert!(clean.target(&snapshot, &snapshot, &changed, point).is_err());
        changed = snapshot.clone();
        let cover = CgWindow { id: 3, pid: 45, bounds: Rect { width: 10., ..rect }, layer: 1, ..target.clone() };
        changed.windows.insert(1, cover);
        assert!(clean.rect_visible(&snapshot, &snapshot, &changed, point, &target, rect).is_err());
    }

    #[test]
    fn full_outline_requires_captured_union_and_no_foreground_intersection() {
        let (_, baseline, point) = setup();
        let target = baseline.windows[0].clone();
        let candidate = Rect { x: -320., y: 20., width: 40., height: 30. };
        assert!(stable_visible_rect(&baseline, &baseline, point, candidate));
        let mut obstructed = baseline.clone();
        let mut cover = target.clone();
        cover.id = 9; cover.pid = 42; cover.layer = 1;
        cover.bounds = Rect { x: -290., y: 20., width: 10., height: 30. };
        obstructed.windows.insert(0, cover);
        assert!(!visible_rect(&obstructed, &target, candidate, None));
        assert!(!stable_visible_rect(&baseline, &obstructed, point, candidate));
        let mut gap = baseline.clone();
        gap.displays[0].bounds.width = 200.;
        let mut other = gap.displays[0].clone();
        other.id = 2; other.bounds.x = -200.; other.bounds.width = 100.;
        gap.displays.push(other);
        let spanning = Rect { x: -320., y: 20., width: 140., height: 30. };
        assert!(!visible_rect(&gap, &target, spanning, None));
    }
    #[test]
    fn only_verified_current_session_masks_are_removed_from_injected_cg() {
        let (_, baseline, _) = setup();
        let owner = 77;
        let mut mask = baseline.windows[0].clone(); mask.id = 10; mask.pid = owner;
        mask.bounds = baseline.displays[0].bounds;
        let mut own_find = baseline.windows[0].clone(); own_find.id = 11; own_find.pid = owner;
        let mut now = baseline.clone(); now.windows.insert(0, own_find.clone()); now.windows.insert(0, mask.clone());
        let masks = HashMap::from([(baseline.displays[0].id, mask.id)]);
        let stripped = strip_verified_masks(now.clone(), &masks, owner).unwrap();
        assert!(stripped.windows.contains(&own_find)); assert!(!stripped.windows.contains(&mask));
        now.windows[0].id = 12;
        assert!(strip_verified_masks(now.clone(), &masks, owner).is_err());
        now.complete = false;
        assert!(!strip_verified_masks(now, &masks, owner).unwrap().complete);
    }
    #[test]
    fn guard_ignores_unrelated_window_changes_but_rejects_competition_and_occlusion() {
        let (_, baseline, point) = setup();
        let rect = Rect { x: -320., y: 20., width: 40., height: 30. };
        let mut other = baseline.windows[0].clone();
        other.id = 90; other.pid = 999; other.bounds = Rect { x: 10., y: 10., width: 20., height: 20. };
        let mut appeared = baseline.clone(); appeared.windows.insert(0, other);
        assert!(relevant_geometry_stable(&baseline, &appeared, &appeared, Some(point), Some(rect)));
        assert!(relevant_geometry_stable(&baseline, &appeared, &baseline, Some(point), Some(rect)));
        assert!(relevant_geometry_stable(&baseline, &appeared, &appeared, Some(point), None));
        let mut duplicate = baseline.clone(); let mut hidden = baseline.windows[0].clone();
        hidden.id = 91; hidden.onscreen = false; duplicate.windows.push(hidden);
        assert!(!relevant_geometry_stable(&baseline, &baseline, &duplicate, Some(point), Some(rect)));
        let mut obstruction = baseline.clone(); let mut cover = baseline.windows[0].clone();
        cover.id = 92; cover.pid = 999; cover.layer = 1;
        cover.bounds = Rect { x: -290., y: 20., width: 10., height: 30. };
        obstruction.windows.insert(0, cover);
        assert!(!relevant_geometry_stable(&baseline, &baseline, &obstruction, Some(point), Some(rect)));
        let mut unknown = baseline.clone(); unknown.complete = false;
        assert!(!relevant_geometry_stable(&baseline, &baseline, &unknown, Some(point), Some(rect)));
    }
    #[test]
    fn excluded_ax_domain_never_associates() {
        let (mut d, snapshot, point) = setup();
        d.excluded_count = Some(1); d.raw_count = Some(2);
        assert!(associate(&d, &snapshot, point).is_err());

        // Synthetic 3/2/1 directory. R may represent either the matching
        // AXWindow or the excluded entry. The host sees identical evidence.
        let mut other = d.windows[0].clone();
        other.reference.element_ref = "other".into();
        other.bounds.x += other.bounds.width;
        d.windows.push(other);
        d.raw_count = Some(3);
        let control = Rect { x: point.x, y: point.y, width: 20., height: 12. };
        assert!(stable_visible_rect(&snapshot, &snapshot, point, control));
        assert!(!publication_is_valid(&d, &snapshot, &snapshot, &snapshot, point, control));
        // Control: removing the exclusion, with a consistent count, restores
        // the existing candidate-2 decision for exactly the same geometry.
        d.excluded_count = Some(0);
        d.raw_count = Some(2);
        assert!(publication_is_valid(&d, &snapshot, &snapshot, &snapshot, point, control));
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
        let old = s.start_hover().unwrap();
        let new = s.start_hover().unwrap();
        assert!(new > old);
        assert!(!s.publish(old, r));
        s.dragging = true;
        assert!(s.start_hover().is_none());
        assert!(!s.publish(s.current, r));
        s.dragging = false;
        s.selected = true;
        assert!(s.start_hover().is_none());
        assert!(!s.publish(s.current, r));
        s.selected = false;
        s.closed = true;
        assert!(s.start_hover().is_none());
        assert!(!s.publish(s.current, r));
        s.closed = false;
        assert!(s.publish(s.current, r));
        s.invalidate();
        assert!(s.ax.is_none());
    }
    #[test]
    fn pending_hover_does_not_flash_window_and_stale_results_cannot_restore_it() {
        let mut sequence = Sequence::default();
        let window = setup().0.windows[0].bounds;
        let element = Rect {
            width: 20.,
            height: 20.,
            ..window
        };
        let first = sequence.start_hover().unwrap();
        assert_eq!(sequence.hover_outline(Some(window)), (None, "none"));
        assert!(sequence.publish(first, element));
        assert_eq!(
            sequence.hover_outline(Some(window)),
            (Some(element), "ax_candidate")
        );

        let second = sequence.start_hover().unwrap();
        assert!(!sequence.settle_window(first));
        assert_eq!(sequence.hover_outline(Some(window)), (None, "none"));
        assert!(sequence.settle_window(second));
        assert_eq!(
            sequence.hover_outline(Some(window)),
            (Some(window), "window")
        );
        sequence.invalidate();
        sequence.dragging = true;
        assert!(!sequence.settle_window(second));
        assert_eq!(sequence.hover_outline(Some(window)), (None, "none"));
    }
    #[test]
    fn moving_inside_parent_keeps_preview_until_a_child_or_fallback_is_confirmed() {
        let (_, snapshot, first_point) = setup();
        let parent = snapshot.windows[0].bounds;
        let child = Rect {
            x: first_point.x,
            y: first_point.y,
            width: 20.,
            height: 20.,
        };
        let moved_point = Point {
            x: first_point.x + 5.,
            y: first_point.y + 5.,
        };
        let mut sequence = Sequence::default();
        let first = sequence.move_hover(first_point, false).unwrap();
        assert!(sequence.publish(first, parent));
        let inside = sequence.move_hover(moved_point, true).unwrap();
        assert_eq!(
            sequence.hover_outline(Some(parent)),
            (Some(parent), "ax_candidate")
        );
        assert_eq!(sequence.ax, None);
        assert!(!sequence.publish(first, parent));
        assert!(sequence.publish(inside, child));
        assert_eq!(
            sequence.hover_outline(Some(parent)),
            (Some(child), "ax_candidate")
        );

        let next = sequence.move_hover(moved_point, true).unwrap();
        assert!(sequence.settle_window(next));
        assert_eq!(
            sequence.hover_outline(Some(parent)),
            (Some(parent), "window")
        );

        assert!(sequence.publish(next, child));
        sequence
            .move_hover(
                Point {
                    x: child.x - 1.,
                    y: child.y,
                },
                true,
            )
            .unwrap();
        assert_eq!(sequence.hover_outline(Some(parent)), (None, "none"));
        assert!(sequence.publish(sequence.current, parent));
        sequence.move_hover(moved_point, false).unwrap();
        assert_eq!(sequence.hover_outline(Some(parent)), (None, "none"));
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
        let (_, before, point) = setup();
        assert_eq!(freeze_geometry_block(&before, &before), Ok(None));

        let mut after = before.clone();
        after.windows[0].bounds.x += 1.;
        assert_eq!(freeze_geometry_block(&before, &after), Ok(None));
        assert!(stable_window_at(&before, &after, point).is_none());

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

    #[test]
    fn stable_window_reasons_preserve_front_and_competition_gates() {
        let (_, base, point) = setup();
        assert!(stable_window_at_reason(&base, &base, point).is_ok());
        let mut other = base.clone(); other.complete = false;
        assert_eq!(stable_window_at_reason(&base, &other, point), Err("observed_incomplete"));
        other = base.clone(); other.displays[0].pixel_width += 1;
        assert_eq!(stable_window_at_reason(&base, &other, point), Err("display_layout_changed"));
        other = base.clone(); let mut cover = base.windows[0].clone();
        cover.id += 10; cover.pid += 1; cover.layer = 1; other.windows.insert(0, cover);
        assert_eq!(stable_window_at_reason(&base, &other, point), Err("front_window_changed"));
        other = base.clone(); let mut duplicate = base.windows[0].clone();
        duplicate.id += 10; duplicate.onscreen = false; other.windows.push(duplicate);
        assert_eq!(stable_window_at_reason(&base, &other, point), Err("process_candidates_changed"));
        let mut empty = base.clone(); empty.windows.clear();
        assert_eq!(stable_window_at_reason(&empty, &empty, point), Err("no_front_window"));
        let mut layer = base.clone(); layer.windows[0].layer = 1;
        assert_eq!(stable_window_at_reason(&layer, &layer, point), Err("front_layer_nonzero"));
    }

    #[test]
    fn stable_point_rejects_new_occluders_and_offscreen_target_duplicates() {
        let (_, before, point) = setup();
        let mut after = before.clone();
        let mut auxiliary = before.windows[0].clone();
        auxiliary.id = 2;
        auxiliary.pid = 42;
        auxiliary.bounds.width = 0.;
        assert!(valid_cg_bounds(auxiliary.bounds));
        assert!(!auxiliary.bounds.valid());
        after.windows.insert(0, auxiliary.clone());
        assert_eq!(
            stable_window_at(&before, &after, point),
            before.windows.first()
        );

        after.windows[0].bounds.width = 400.;
        assert!(stable_window_at(&before, &after, point).is_none());

        after.windows[0].pid = before.windows[0].pid;
        after.windows[0].onscreen = false;
        assert!(stable_window_at(&before, &after, point).is_none());
    }

    #[test]
    fn order_mismatch_reports_closed_cause_counts_without_dropping_failures() {
        let (_, snapshot, _) = setup(); let target = snapshot.windows[0].clone();
        let mut other = target.clone(); other.id += 1;
        let (_, missing_all) = order_cg_windows(BTreeMap::from([(target.id,target.clone())]), vec![target.clone(),other.clone()]);
        assert_eq!(missing_all.onscreen_missing_from_all,1);
        let (_, missing_screen) = order_cg_windows(BTreeMap::from([(target.id,target.clone())]), vec![]);
        assert_eq!(missing_screen.all_missing_from_onscreen,1);
        let mut flag = target.clone(); flag.onscreen = false;
        let (_, flags) = order_cg_windows(BTreeMap::from([(flag.id,flag)]),vec![target.clone()]);
        assert_eq!(flags.all_onscreen_flag_false,1);
        let mut altered = target.clone(); altered.bounds.x += 1.;
        let (_, changed) = order_cg_windows(BTreeMap::from([(target.id,target.clone())]),vec![altered]);
        assert_eq!(changed.differing_attributes,1);
        let mut counts = BTreeMap::new(); changed.add_diagnostics(&mut counts);
        assert_eq!(counts["screen_order_catalog_mismatch"],1);
        assert_eq!(counts["screen_order_attributes_differ"],1);
    }

    #[test]
    fn on_screen_list_controls_order_and_must_cover_visible_catalog() {
        let (_, before, point) = setup();
        let target = before.windows[0].clone();
        let mut occluder = target.clone();
        occluder.id += 1;
        occluder.pid = 0;
        let all = BTreeMap::from([(target.id, target.clone()), (occluder.id, occluder.clone())]);
        let (windows, mismatches) =
            order_cg_windows(all.clone(), vec![occluder.clone(), target.clone()]);
        assert_eq!(mismatches.total(), 0);
        let snapshot = Snapshot { windows, ..before };
        assert_eq!(front(&snapshot, point), Some(&occluder));
        assert_eq!(order_cg_windows(all, vec![target]).1.total(), 1);
    }
}
