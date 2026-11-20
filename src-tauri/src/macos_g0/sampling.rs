//! Freeze orchestration shared by the native entry point and injected tests.
use super::model::{self, Display, Snapshot};
use serde::Serialize;
use std::{collections::BTreeMap, future::Future, time::Duration};
use tokio::time::{Instant, timeout_at};

const BEFORE_LIMIT: usize = 3;
const BEFORE_BUDGET: Duration = Duration::from_millis(300);
const RETRY_DELAY: Duration = Duration::from_millis(15);

#[derive(Clone, Debug, Serialize)]
pub struct Attempt {
    pub phase: &'static str,
    pub attempt: usize,
    pub elapsed_ms: u128,
    pub outcome: &'static str,
    pub diagnostics: BTreeMap<String, usize>,
}
pub struct Frozen<T> {
    pub before: Snapshot,
    pub after: Snapshot,
    pub frames: T,
    pub geometry_block: Option<&'static str>,
}
fn retryable(snapshot: &Snapshot) -> bool {
    !snapshot.complete
        && snapshot.cg_diagnostics.contains_key("screen_order_catalog_mismatch")
        && snapshot.cg_diagnostics.keys().all(|key| matches!(key.as_str(),
            "screen_order_catalog_mismatch" | "screen_order_missing_from_all" | "screen_order_flag_conflict"
            | "screen_order_attributes_differ" | "screen_order_missing_from_onscreen" | "empty_bounds_retained"))
}

pub async fn freeze<T, S, SF, C, CF, L, O>(mut sample: S, mut capture: C, mut live: L, mut observe: O) -> Result<Frozen<T>, String>
where S: FnMut() -> SF, SF: Future<Output = Result<Snapshot, String>>,
      C: FnMut(Vec<Display>) -> CF, CF: Future<Output = Result<T, String>>,
      L: FnMut() -> Result<(), String>, O: FnMut(Attempt) {
    let start = Instant::now();
    let deadline = start + BEFORE_BUDGET;
    let mut previous = None;
    for index in 1..=BEFORE_LIMIT {
        live()?;
        let result = timeout_at(deadline, sample()).await;
        live()?;
        let snapshot = match result {
            Ok(Ok(snapshot)) => snapshot,
            Ok(Err(error)) => {
                observe(Attempt { phase: "before", attempt: index, elapsed_ms: start.elapsed().as_millis(), outcome: "read_error", diagnostics: BTreeMap::new() });
                return Err(error);
            }
            Err(_) => {
                observe(Attempt { phase: "before", attempt: index, elapsed_ms: start.elapsed().as_millis(), outcome: "budget_exhausted", diagnostics: BTreeMap::new() });
                break;
            }
        };
        let retry = retryable(&snapshot);
        observe(Attempt { phase: "before", attempt: index, elapsed_ms: start.elapsed().as_millis(),
            outcome: if snapshot.complete { "complete" } else if retry { "retryable_mismatch" } else { "nonretryable_incomplete" },
            diagnostics: snapshot.cg_diagnostics.clone() });
        let complete = snapshot.complete;
        previous = Some(snapshot);
        if complete || !retry || index == BEFORE_LIMIT { break; }
        if timeout_at(deadline, tokio::time::sleep(RETRY_DELAY)).await.is_err() { break; }
    }
    let before = previous.ok_or("CG before capture budget exhausted")?;
    live()?;
    let frames = capture(before.displays.clone()).await?;
    live()?;
    // A is sampled exactly once: a later complete directory cannot prove this frame.
    let after_result = sample().await;
    live()?;
    let after = match after_result {
        Ok(snapshot) => snapshot,
        Err(error) => {
            observe(Attempt { phase: "after", attempt: 1, elapsed_ms: start.elapsed().as_millis(), outcome: "read_error", diagnostics: BTreeMap::new() });
            return Err(error);
        }
    };
    observe(Attempt { phase: "after", attempt: 1, elapsed_ms: start.elapsed().as_millis(),
        outcome: if after.complete { "complete" } else { "incomplete" }, diagnostics: after.cg_diagnostics.clone() });
    let geometry_block = model::freeze_geometry_block(&before, &after)?;
    Ok(Frozen { before, after, frames, geometry_block })
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::dto::Rect;
    use std::{cell::{Cell, RefCell}, rc::Rc};
    fn snapshot(complete: bool, key: Option<&str>) -> Snapshot {
        let mut diagnostics = BTreeMap::new();
        if let Some(key) = key { diagnostics.insert(key.into(), 1); }
        Snapshot { complete, displays: vec![Display { id: 1, bounds: Rect { x:0., y:0., width:100., height:100. }, pixel_width:100, pixel_height:100, rotation:0. }], windows: vec![], cg_diagnostics: diagnostics }
    }
    async fn run(values: Vec<Snapshot>, cancel_at: Option<usize>) -> (Result<Frozen<usize>, String>, Vec<String>, Vec<Attempt>) {
        let entries = Rc::new(RefCell::new(values.into_iter()));
        let calls = Rc::new(Cell::new(0));
        let events = Rc::new(RefCell::new(Vec::new()));
        let attempts = Rc::new(RefCell::new(Vec::new()));
        let result = freeze(
            { let entries=entries.clone(); let calls=calls.clone(); let events=events.clone(); move || {
                calls.set(calls.get()+1); events.borrow_mut().push("snapshot".into());
                let value=entries.borrow_mut().next().expect("unexpected sample"); async move { Ok(value) }
            }},
            { let events=events.clone(); move |_| { events.borrow_mut().push("capture".into()); async { Ok(1) } } },
            { let calls=calls.clone(); move || if cancel_at.is_some_and(|n| calls.get() >= n) { Err("capture retired".into()) } else { Ok(()) } },
            { let attempts=attempts.clone(); move |attempt| attempts.borrow_mut().push(attempt) }
        ).await;
        let event_values = events.borrow().clone(); let attempt_values = attempts.borrow().clone();
        (result, event_values, attempt_values)
    }
    #[tokio::test]
    async fn transient_before_is_retried_before_capture_only() {
        let (result, events, attempts) = run(vec![snapshot(false,Some("screen_order_catalog_mismatch")), snapshot(true,None), snapshot(true,None)],None).await;
        assert_eq!(events, ["snapshot","snapshot","capture","snapshot"]);
        assert_eq!(attempts.iter().map(|a| (a.phase,a.attempt,a.outcome)).collect::<Vec<_>>(), [("before",1,"retryable_mismatch"),("before",2,"complete"),("after",1,"complete")]);
        assert_eq!(result.unwrap().geometry_block, None);
    }
    #[tokio::test]
    async fn persistent_and_structural_before_remain_manual() {
        let mismatch = || snapshot(false,Some("screen_order_catalog_mismatch"));
        let (result,events,_) = run(vec![mismatch(),mismatch(),mismatch(),snapshot(true,None)],None).await;
        assert_eq!(events,["snapshot","snapshot","snapshot","capture","snapshot"]);
        assert_eq!(result.unwrap().geometry_block,Some("cg_directory_incomplete"));
        let (result,events,_) = run(vec![snapshot(false,Some("invalid_bounds")), snapshot(true,None)],None).await;
        assert_eq!(events,["snapshot","capture","snapshot"]);
        assert_eq!(result.unwrap().geometry_block,Some("cg_directory_incomplete"));
    }
    #[tokio::test]
    async fn retry_ignores_informational_empty_bounds_but_never_structure_errors() {
        let mut transient = snapshot(false, Some("screen_order_catalog_mismatch"));
        transient.cg_diagnostics.insert("screen_order_missing_from_all".into(), 1);
        transient.cg_diagnostics.insert("empty_bounds_retained".into(), 2);
        assert!(retryable(&transient));
        transient.cg_diagnostics.insert("invalid_bounds".into(), 1);
        assert!(!retryable(&transient));
        let (result,events,_) = run(vec![transient,snapshot(true,None)],None).await;
        assert_eq!(events,["snapshot","capture","snapshot"]);
        assert_eq!(result.unwrap().geometry_block,Some("cg_directory_incomplete"));
    }
    #[tokio::test]
    async fn budget_expires_before_capture_and_keeps_last_incomplete_frame_manual() {
        let calls = Rc::new(Cell::new(0)); let events = Rc::new(RefCell::new(Vec::new()));
        let attempts = Rc::new(RefCell::new(Vec::new()));
        let result = freeze(
            { let calls=calls.clone(); let events=events.clone(); move || {
                let n=calls.get()+1; calls.set(n); events.borrow_mut().push("snapshot");
                async move { if n==2 { tokio::time::sleep(Duration::from_millis(500)).await; }
                    Ok(if n==1 { snapshot(false,Some("screen_order_catalog_mismatch")) } else { snapshot(true,None) }) }
            }},
            { let events=events.clone(); move |_| { events.borrow_mut().push("capture"); async { Ok(()) } } },
            || Ok(()),
            { let attempts=attempts.clone(); move |a| attempts.borrow_mut().push(a) }
        ).await.unwrap();
        assert_eq!(*events.borrow(),["snapshot","snapshot","capture","snapshot"]);
        assert_eq!(attempts.borrow()[1].outcome,"budget_exhausted");
        assert_eq!(result.geometry_block,Some("cg_directory_incomplete"));
    }
    #[tokio::test]
    async fn after_layout_change_and_post_capture_retirement_discard_frame() {
        let mut moved=snapshot(true,None); moved.displays[0].bounds.x=1.;
        let (result,events,_) = run(vec![snapshot(true,None),moved],None).await;
        assert_eq!(events,["snapshot","capture","snapshot"]); assert!(result.is_err());
        let (result,events,_) = run(vec![snapshot(true,None),snapshot(true,None)],Some(2)).await;
        assert_eq!(events,["snapshot","capture","snapshot"]); assert!(result.is_err());
        let permission = freeze(|| async { Ok(snapshot(true,None)) }, |_| async { Ok(()) },
            || Err("screen recording unavailable".into()), |_| {}).await;
        assert!(permission.is_err());
    }
    #[tokio::test]
    async fn incomplete_after_is_not_retried_and_cancellation_never_captures() {
        let (result,events,_) = run(vec![snapshot(true,None),snapshot(false,Some("screen_order_catalog_mismatch"))],None).await;
        assert_eq!(events,["snapshot","capture","snapshot"]);
        assert_eq!(result.unwrap().geometry_block,Some("cg_directory_incomplete"));
        let (result,events,_) = run(vec![snapshot(false,Some("screen_order_catalog_mismatch"))],Some(1)).await;
        assert_eq!(events,["snapshot"]); assert!(result.is_err());
    }
}
