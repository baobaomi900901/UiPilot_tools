//! Typed values are constructed only after the pinned candidate schema accepts bytes.
use super::contract;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub pid: u32,
    pub launch_id: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub session_id: String,
    pub generation: u64,
    pub element_ref: String,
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
    pub fn contains(self, p: Point) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.x + self.width && p.y < self.y + self.height
    }
    pub fn inside(self, outer: Self) -> bool {
        self.valid()
            && outer.valid()
            && self.x >= outer.x
            && self.y >= outer.y
            && self.x + self.width <= outer.x + outer.width
            && self.y + self.height <= outer.y + outer.height
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Window {
    #[serde(rename = "ref")]
    pub reference: Reference,
    pub bounds: Rect,
    pub minimized: bool,
    pub geometry_state: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Directory {
    pub app: App,
    pub session_id: String,
    pub generation: u64,
    pub coordinate_space: String,
    pub elapsed_ms: f64,
    pub effective_budget_ms: u64,
    pub status: String,
    pub directory_complete: bool,
    pub contract_revision: String,
    pub domain_id: String,
    pub association_policy: String,
    pub raw_catalog_complete: bool,
    pub eligible_domain_complete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excluded_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclusion_rule_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory_revision: Option<u64>,
    pub windows: Vec<Window>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Association {
    pub scope: String,
    pub verified: bool,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Completeness {
    pub scope: String,
    pub tree_complete: bool,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    pub request_tag: String,
    pub app: App,
    pub window_ref: Reference,
    pub coordinate_space: String,
    pub strategy: String,
    pub elapsed_ms: f64,
    pub effective_budget_ms: u64,
    pub status: String,
    pub contract_revision: String,
    pub domain_id: String,
    pub association_policy: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excluded_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_bounds: Option<Rect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Rect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clipped_bounds: Option<Rect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub association: Association,
    pub completeness: Completeness,
}
pub fn directory(raw: &[u8], app: &App, root: &Reference) -> Result<Directory, String> {
    let value = contract::validate("windows_response", raw)?;
    let result: Directory =
        serde_json::from_value(value["result"].clone()).map_err(|_| "directory DTO")?;
    if &result.app != app
        || result.session_id != root.session_id
        || result.generation != root.generation
    {
        return Err("directory identity mismatch".into());
    }
    if result.status == "available"
        && (!result.directory_complete || !result.raw_catalog_complete || !result.eligible_domain_complete
            || result.excluded_count.and_then(|n| n.checked_add(result.windows.len() as u64)) != result.raw_count)
    {
        return Err("directory completeness/count mismatch".into());
    }
    if result.effective_budget_ms != 2000 || result.elapsed_ms > 2000. {
        return Err("directory budget mismatch".into());
    }
    if result.windows.iter().any(|w| {
        w.reference.session_id != root.session_id || w.reference.generation != root.generation
    }) {
        return Err("window ref identity mismatch".into());
    }
    let mut refs = std::collections::HashSet::new();
    if result
        .windows
        .iter()
        .any(|w| !refs.insert(w.reference.element_ref.clone()))
    {
        return Err("duplicate AX window reference".into());
    }
    Ok(result)
}
pub fn probe(raw: &[u8], request: &Value) -> Result<Probe, String> {
    let value = contract::validate("probe_response", raw)?;
    let result: Probe = serde_json::from_value(value["result"].clone()).map_err(|_| "probe DTO")?;
    let p = &request["params"];
    let target = &p["target"];
    if result.request_tag != p["request_tag"]
        || serde_json::to_value(&result.app).unwrap() != target["app"]
        || serde_json::to_value(&result.window_ref).unwrap() != target["window_ref"]
    {
        return Err("probe identity/tag mismatch".into());
    }
    if result.elapsed_ms > result.effective_budget_ms as f64 { return Err("probe budget exceeded".into()); }
    if result.contract_revision != p["expected_contract_revision"]
        || result.domain_id != p["expected_domain_id"]
        || result.association_policy != p["expected_association_policy"] {
        return Err("probe contract/domain/policy mismatch".into());
    }
    if result.effective_budget_ms
        != p.get("budget_ms")
            .and_then(Value::as_u64)
            .unwrap_or(250)
            .clamp(1, 300)
    {
        return Err("budget mismatch".into());
    }
    if result.status == "candidate" {
        let window: Rect = serde_json::from_value(target["expected_window_bounds"].clone())
            .map_err(|_| "window DTO")?;
        let point = Point {
            x: p["point"]["x"].as_f64().ok_or("point")?,
            y: p["point"]["y"].as_f64().ok_or("point")?,
        };
        let bounds = result.bounds.ok_or("missing bounds")?;
        let clipped = result.clipped_bounds.ok_or("missing clip")?;
        if result.directory_revision != target["expected_directory_revision"].as_u64()
            || result.window_bounds != Some(window)
            || !clipped.inside(bounds)
            || !clipped.inside(window)
            || !bounds.contains(point)
            || !clipped.contains(point)
            || !window.contains(point)
        {
            return Err("candidate relation mismatch".into());
        }
    }
    Ok(result)
}
pub fn request(
    tag: &str,
    app: &App,
    w: &Window,
    revision: u64,
    point: Point,
    pids: Vec<u32>,
) -> Value {
    json!({"jsonrpc":"2.0","id":tag,"method":"screenshot.probe","params":{"request_tag":tag,"target":{"app":app,"window_ref":w.reference,"expected_directory_revision":revision,"expected_window_bounds":w.bounds},"point":{"x":point.x,"y":point.y,"coordinate_space":"ax_screen_points"},"excluded_pids":pids,"budget_ms":250,"expected_contract_revision":"g0-candidate-2","expected_domain_id":"axwindow_rooted_v1","expected_association_policy":"reject_if_exclusions_v1"}})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_typed_results_round_trip_without_inventing_failure_geometry() {
        let examples: Value =
            serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/examples.json")))
                .unwrap();
        for sample in examples["examples"].as_array().unwrap() {
            match sample["definition"].as_str().unwrap() {
                "windows_response" => {
                    let d: Directory =
                        serde_json::from_value(sample["value"]["result"].clone()).unwrap();
                    contract::validate("windows_result", &serde_json::to_vec(&d).unwrap()).unwrap();
                }
                "probe_response" => {
                    let p: Probe =
                        serde_json::from_value(sample["value"]["result"].clone()).unwrap();
                    let v = serde_json::to_value(&p).unwrap();
                    contract::validate("probe_result", &serde_json::to_vec(&v).unwrap()).unwrap();
                    if p.status != "candidate" {
                        for k in ["bounds", "clipped_bounds", "window_bounds"] {
                            assert!(v.get(k).is_none())
                        }
                    }
                }
                _ => {}
            }
        }
    }
    #[test]
    fn semantics_reject_mismatched_identity_revision_point_and_clip() {
        let examples: Value =
            serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/examples.json")))
                .unwrap();
        let samples = examples["examples"].as_array().unwrap();
        let response = samples
            .iter()
            .find(|s| {
                s["definition"] == "probe_response" && s["value"]["result"]["status"] == "candidate"
            })
            .unwrap()["value"]
            .clone();
        let r = &response["result"];
        let clip: Rect = serde_json::from_value(r["clipped_bounds"].clone()).unwrap();
        let req = json!({"params":{"request_tag":r["request_tag"],"target":{"app":r["app"],"window_ref":r["window_ref"],"expected_directory_revision":r["directory_revision"],"expected_window_bounds":r["window_bounds"]},"point":{"x":clip.x+clip.width/2.,"y":clip.y+clip.height/2.},"budget_ms":r["effective_budget_ms"],"expected_contract_revision":"g0-candidate-2","expected_domain_id":"axwindow_rooted_v1","expected_association_policy":"reject_if_exclusions_v1"}});
        assert!(probe(&serde_json::to_vec(&response).unwrap(), &req).is_ok());
        for path in [
            "/params/request_tag",
            "/params/target/app/launch_id",
            "/params/target/expected_directory_revision",
        ] {
            let mut bad = req.clone();
            *bad.pointer_mut(path).unwrap() = json!("other");
            assert!(probe(&serde_json::to_vec(&response).unwrap(), &bad).is_err())
        }
        // Same request and raw object, with a scroll ancestor clipping the right half.
        // Moving just the clip edge across the point changes acceptance.
        let mut partial = response.clone();
        let x = req["params"]["point"]["x"].as_f64().unwrap();
        partial["result"]["clipped_bounds"]["width"] = json!(x - clip.x + 1.);
        assert!(probe(&serde_json::to_vec(&partial).unwrap(), &req).is_ok());
        for width in [x - clip.x, x - clip.x - 1.] {
            partial["result"]["clipped_bounds"]["width"] = json!(width);
            assert_eq!(probe(&serde_json::to_vec(&partial).unwrap(), &req).unwrap_err(),
                       "candidate relation mismatch");
        }

        let mut bad = response.clone();
        bad["result"]["clipped_bounds"]["width"] = json!(999999.);
        assert!(probe(&serde_json::to_vec(&bad).unwrap(), &req).is_err());
    }
}
