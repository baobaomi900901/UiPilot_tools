//! Decoder for the reviewed Finder hover helper. Its geometry has no selection authority.
use super::{comparison, contract, dto::{Directory, Point, Rect}};
use serde_json::Value;

fn frame(bytes: &[u8], mode: &str, revision: &str) -> Result<Value, &'static str> {
    let line = bytes.strip_suffix(b"\n").ok_or("framing")?;
    if line.len() > 4096 || line.contains(&b'\n') { return Err("framing"); }
    let v = contract::parse(line).map_err(|_| "json")?;
    if v["mode"] != mode || v["preview_revision"] != revision || v["preview_only"] != true
        || v["lock_allowed"] != false || v["cg_identity_proven"] != false { return Err("contract"); }
    Ok(v)
}

pub fn trusted(bytes: &[u8]) -> bool {
    trusted_for(bytes, "hover-preview-1")
}
pub(super) fn trusted_for(bytes: &[u8], revision: &str) -> bool {
    frame(bytes, "permission_status", revision).is_ok_and(|v| v.as_object().is_some_and(|m| m.len() == 6) && v["trusted"] == true)
}

pub fn decode(bytes: &[u8], session: &str, seq: u64, point: Point, window: Rect) -> Result<Rect, &'static str> {
    decode_for(bytes, session, seq, point, window, "hover-preview-1", &["permission_denied","stale_session","not_finder","timeout","no_hit","root_hit",
        "foreign_pid","ancestry_unverified","window_mismatch","invalid_geometry","point_outside","cannot_complete"])
}

pub(super) fn decode_for(bytes: &[u8], session: &str, seq: u64, point: Point, window: Rect,
    revision: &str, reasons: &[&'static str]) -> Result<Rect, &'static str> {
    let v = frame(bytes, "sample", revision)?;
    if v["session"] != session || v["sequence"].as_u64() != Some(seq) { return Err("owner"); }
    let n = v.as_object().ok_or("fields")?.len();
    if v["status"] == "unavailable" && n == 9 {
        for &reason in reasons {
            if v["reason"] == reason { return Err(reason); }
        }
    }
    if n != 10 || v["status"] != "preview" || v["reason"] != "none" { return Err("contract"); }
    let rect: Rect = serde_json::from_value(v["clipped_rect"].clone()).map_err(|_| "invalid_geometry")?;
    if !rect.inside(window) || !rect.contains(point) { return Err("invalid_geometry"); }
    Ok(rect)
}

pub fn same_excluded_catalog(directory: &Directory, refreshed: &Directory) -> bool {
    refreshed.session_id == directory.session_id && refreshed.generation == directory.generation
        && refreshed.app == directory.app && refreshed.windows == directory.windows
        && refreshed.excluded_count == directory.excluded_count && refreshed.raw_count == directory.raw_count
        && comparison::eligible(true, true, true, true, true, &directory.app, refreshed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn response_is_bound_to_hover_contract_owner_and_half_open_point() {
        let id = "11111111-1111-4111-8111-111111111111";
        let window = Rect { x: 0., y: 0., width: 100., height: 100. };
        let point = Point { x: 12., y: 12. };
        let base = json!({"preview_revision":"hover-preview-1","preview_only":true,"lock_allowed":false,
            "cg_identity_proven":false,"mode":"sample","session":id,"sequence":1,"status":"preview","reason":"none",
            "clipped_rect":{"x":2,"y":4,"width":72,"height":18}});
        let parse = |v: &Value| decode(format!("{v}\n").as_bytes(), id, 1, point, window);
        assert!(parse(&base).is_ok());
        for (key, value) in [("sequence",json!(2)),("session",json!("other")),("lock_allowed",json!(true)),
            ("preview_only",json!(false)),("cg_identity_proven",json!(true)),("extra",Value::Null),
            ("preview_revision",json!("app-hit-comparison-1")),("clipped_rect",Value::Null),
            ("clipped_rect",json!({"x":2,"y":4,"width":10,"height":18})),
            ("clipped_rect",json!({"x":2,"y":4,"width":110,"height":18}))] {
            let mut bad = base.clone(); bad[key] = value;
            assert!(parse(&bad).is_err(), "{key}");
        }
        let mut fail = base.clone();
        fail["reason"] = json!("point_outside"); fail["status"] = json!("unavailable");
        assert_eq!(parse(&fail), Err("contract"));
        fail.as_object_mut().unwrap().remove("clipped_rect");
        assert_eq!(parse(&fail), Err("point_outside"));
        let wire = format!("{base}\n");
        assert!(!trusted(wire.as_bytes()));
        assert!(comparison::validate_response(wire.as_bytes(), id, 1).is_err());
    }
}
