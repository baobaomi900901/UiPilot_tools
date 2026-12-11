//! Bounded, point-directed UIA fallback over the bundled Provider's observation protocol.
use super::{
    decode_root_geometry, smallest_at, target_is_current, tree_rpc, Duration, Instant,
    NamedPipeClient, PhysicalPoint, PhysicalRect, ProbeScope, ProbeTarget, Request, Shared,
    MAX_DEPTH,
};
use serde_json::{json, Value};
use std::{cmp::Reverse, collections::BinaryHeap};

const BATCH: usize = 64;
const MAX_VISITED: usize = 512;

fn geometry(value: &Value) -> Option<PhysicalRect> {
    let number = |key: &str| i32::try_from(value[key].as_i64()?).ok();
    let (left, top, w, h) = (number("x")?, number("y")?, number("w")?, number("h")?);
    if w <= 0 || h <= 0 {
        return None;
    }
    Some(PhysicalRect {
        left,
        top,
        right: left.checked_add(w)?,
        bottom: top.checked_add(h)?,
    })
}

struct Search {
    pending: BinaryHeap<(Reverse<u64>, Vec<usize>)>,
    candidates: Vec<(PhysicalRect, Vec<usize>)>,
    visited: usize,
    point: PhysicalPoint,
    bounds: PhysicalRect,
    window: PhysicalRect,
}

impl Search {
    fn add_batch(&mut self, tree: &Value, snapshot: i64, path: &[usize]) -> Result<(), ()> {
        let parents = tree["parents"].as_array().ok_or(())?;
        if tree["error"] != 0
            || tree["snapshot_id"] != snapshot
            || parents.len() != 1
            || tree["parent_count"] != 1
            || tree["root_path_from_root"] != json!(path)
            || parents[0]["path_from_root"] != json!(path)
        {
            return Err(());
        }
        let children = parents[0]["children"].as_array().ok_or(())?;
        if children.len() > BATCH
            || tree["count"] != children.len()
            || parents[0]["count"] != children.len()
        {
            return Err(());
        }
        self.visited += children.len();
        for (index, node) in children.iter().enumerate() {
            let reference = &node["ref"];
            if reference["platform"] != "win32"
                || reference["automation_type"] != "UIA"
                || reference["snapshot_id"] != snapshot
            {
                return Err(());
            }
            let display = &node["display"];
            let visible = !display["is_offscreen"].as_bool().ok_or(())?;
            let has_children = node["has_children"].as_bool().ok_or(())?;
            let rect = geometry(&display["position_and_shape"]);
            let hit = rect.filter(|r| visible && r.contains(self.point));
            let mut next = path.to_vec();
            next.push(index);
            if let Some(r) =
                hit.filter(|&r| r != self.window && self.bounds.intersection(r) == Some(r))
            {
                // Item padding belongs to the row even when its label or action
                // button is a child. Keep searching for smaller hits and verify
                // the winning path before returning it.
                let item = matches!(
                    display["control_type"].as_str(),
                    Some("ListItemControl" | "TreeItemControl" | "DataItemControl")
                );
                if !has_children || item {
                    self.candidates.push((r, next.clone()));
                }
            }
            if has_children && next.len() < MAX_DEPTH {
                // Logical containers can have empty or disjoint bounds. Visit them
                // after branches under the pointer, subject to the same budget.
                let area = hit.map_or(u64::MAX, |r| {
                    (i64::from(r.right) - i64::from(r.left)) as u64
                        * (i64::from(r.bottom) - i64::from(r.top)) as u64
                });
                self.pending.push((Reverse(area), next));
            }
        }
        Ok(())
    }
    async fn find(
        &mut self,
        pipe: &mut NamedPipeClient,
        id: &mut u64,
        root: ProbeTarget,
        session: &str,
        snapshot: i64,
        deadline: Instant,
        sequence: u64,
        shared: &Shared,
    ) -> Result<Option<PhysicalRect>, ()> {
        while let Some((_, path)) = self.pending.pop() {
            let ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u64;
            if ms == 0 || self.visited >= MAX_VISITED || !shared.current(sequence) {
                break;
            }
            let batch = tree_rpc(
                pipe,
                id,
                json!({"operation":"get_subtree","session_id":session,
                "snapshot_id":snapshot,"path_from_root":path,"public_observation":true,
                "max_nodes":BATCH,"max_depth":1,"collection_budget_ms":ms.min(450)}),
            )
            .await?;
            if batch["error"] != 0 {
                continue;
            }
            if self.add_batch(&batch, snapshot, &path).is_err() {
                return Ok(None);
            }
        }
        if let Some(rect) =
            smallest_at(self.candidates.iter().map(|c| c.0), self.point, self.bounds)
        {
            let path = &self.candidates.iter().find(|c| c.0 == rect).unwrap().1;
            if shared.current(sequence) {
                let live = tree_rpc(
                    pipe,
                    id,
                    json!({"operation":"resolve_path","geometry_only":true,
                    "public_observation":true,"session_id":session,"snapshot_id":snapshot,
                    "path_from_root":path,"collection_budget_ms":350}),
                )
                .await?;
                if live["error"] == 0
                    && live["resolved"]["path_from_root"] == json!(path)
                    && live["resolved"]["native_handle"] == root.hwnd as i64
                    && live["properties"]["is_offscreen"] == false
                    && geometry(&live["geometry"]) == Some(rect)
                {
                    return Ok(Some(rect));
                }
            }
        }
        Ok(None)
    }
}

pub(super) async fn hit(
    pipe: &mut NamedPipeClient,
    id: &mut u64,
    scope: ProbeScope,
    roots: &[ProbeTarget],
    request: Request,
    shared: &Shared,
) -> Result<Option<PhysicalRect>, ()> {
    let Some(bounds) = scope.seed.rect.intersection(scope.top.rect) else {
        return Ok(None);
    };
    let end = Instant::now() + Duration::from_millis(1200);
    for &root in roots {
        if !shared.current(request.sequence) || Instant::now() >= end {
            break;
        }
        let opened = tree_rpc(
            pipe,
            id,
            json!({"operation":"open_session","backend":"uia",
            "interactive":false,"public_observation":true,"native_handle":root.hwnd,
            "collection_budget_ms":150}),
        )
        .await?;
        let Some(session) = opened["session_id"].as_str().filter(|s| !s.is_empty()) else {
            if opened["error"] == 0 {
                return Err(());
            }
            continue;
        };
        let mut found = None;
        if let Ok(root_rect) = decode_root_geometry(&opened, root) {
            if opened["has_children"] == false {
                found = root_rect.filter(|&r| {
                    r != scope.top.rect
                        && r.contains(request.point)
                        && bounds.intersection(r) == Some(r)
                });
            } else {
                let snapshot = opened["snapshot_id"].as_i64().ok_or(())?;
                let deadline = end.min(Instant::now() + Duration::from_millis(600));
                let mut search = Search {
                    pending: BinaryHeap::from([(Reverse(0), vec![])]),
                    candidates: Vec::new(),
                    visited: 0,
                    point: request.point,
                    bounds,
                    window: scope.top.rect,
                };
                found = search
                    .find(
                        pipe,
                        id,
                        root,
                        session,
                        snapshot,
                        deadline,
                        request.sequence,
                        shared,
                    )
                    .await?;
            }
        }
        let closed = tree_rpc(
            pipe,
            id,
            json!({"operation":"close_session","session_id":session}),
        )
        .await?;
        if closed["error"] != 0 || closed["closed"] != true {
            return Err(());
        }
        if found.is_some() && target_is_current(root) {
            return Ok(found);
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Search {
        let bounds = PhysicalRect {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        Search {
            pending: BinaryHeap::new(),
            candidates: Vec::new(),
            visited: 0,
            point: PhysicalPoint { x: 55, y: 55 },
            bounds,
            window: bounds,
        }
    }

    fn node(left: i32, has_children: bool) -> Value {
        json!({"ref":{"snapshot_id":3,"platform":"win32","automation_type":"UIA"},
            "has_children":has_children,"display":{"is_offscreen":false,
            "position_and_shape":{"x":left,"y":50,"w":20,"h":20}}})
    }

    fn batch(path: &[usize], children: Vec<Value>) -> Value {
        json!({"error":0,"snapshot_id":3,"count":children.len(),"parent_count":1,
            "root_path_from_root":path,"truncated":true,"budget_exhausted":true,
            "parents":[{"count":children.len(),"path_from_root":path,"truncated":true,
            "children":children}]})
    }

    #[test]
    fn visible_list_item_is_selectable_in_its_padding_even_with_children() {
        let mut search = fixture();
        let mut item = node(50, true);
        item["display"]["control_type"] = json!("ListItemControl");
        search.add_batch(&batch(&[], vec![item]), 3, &[]).unwrap();
        search
            .add_batch(&batch(&[0], vec![node(0, false)]), 3, &[0])
            .unwrap();
        assert_eq!(search.candidates.len(), 1);
        assert_eq!(search.candidates[0].1, [0]);
    }

    #[test]
    fn partial_batch_preserves_leaf_path_and_prioritizes_the_point() {
        let mut search = fixture();
        search
            .add_batch(
                &batch(&[], vec![node(50, true), node(0, true), node(50, false)]),
                3,
                &[],
            )
            .unwrap();
        assert_eq!(search.pending.pop().unwrap().1, [0]);
        assert_eq!(
            search.pending.pop().unwrap().1,
            [1],
            "descendants may extend outside their parent"
        );
        assert_eq!(search.candidates.len(), 1);
        assert_eq!(search.candidates[0].1, [2]);
    }

    #[test]
    fn rejects_wrong_snapshot_and_path_and_skips_offscreen_or_overflowing_rects() {
        let mut search = fixture();
        let mut hidden = node(50, false);
        hidden["display"]["is_offscreen"] = json!(true);
        let tree = batch(&[0], vec![hidden, node(i32::MAX, false)]);
        assert!(search.add_batch(&tree, 4, &[0]).is_err());
        assert!(search.add_batch(&tree, 3, &[1]).is_err());
        search.add_batch(&tree, 3, &[0]).unwrap();
        assert!(search.candidates.is_empty());
    }
}
