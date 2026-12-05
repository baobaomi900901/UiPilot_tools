//! Isolated comparison eligibility and response validation. Never publishes geometry.
use super::dto::{App, Directory};
use serde::Deserialize;

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Response {
    mode: String, experiment_revision: String, comparison_only: bool,
    publish_allowed: bool, cg_identity_proven: bool, session: String, sequence: u64,
    #[serde(default)] elapsed_ms: Option<f64>, hit_attempted: Option<bool>, stage: String,
    reason: String, hit_class: String, parent_chain: String, ax_window_relation: String,
    clipping: String, window_geometry: String,
}

pub fn eligible(enabled: bool, finder: bool, current: bool, overlay: bool, cg_verified: bool,
    app: &App, directory: &Directory) -> bool {
    enabled && finder && current && overlay && cg_verified && directory.app == *app
        && directory.status == "available" && directory.directory_complete
        && directory.raw_catalog_complete && directory.eligible_domain_complete
        && directory.directory_revision.is_some() && directory.excluded_count.is_some_and(|n| n > 0)
}

pub fn validate_response(bytes: &[u8], session: &str, sequence: u64) -> Result<serde_json::Value, &'static str> {
    if bytes.len() > 4097 || !bytes.ends_with(b"\n") || bytes[..bytes.len()-1].contains(&b'\n') { return Err("framing"); }
    // Reuse the strict parser: it rejects duplicate keys and invalid lexical forms.
    let value = super::contract::parse(&bytes[..bytes.len()-1]).map_err(|_| "json")?;
    if !value.as_object().is_some_and(|m| m.contains_key("hit_attempted")
        && m.get("elapsed_ms").is_none_or(|v| v.is_number())) { return Err("fields"); }
    let r: Response = serde_json::from_value(value.clone()).map_err(|_| "fields")?;
    let one = |s: &str, values: &[&str]| values.contains(&s);
    if r.mode != "sample" || r.experiment_revision != "app-hit-comparison-1" || !r.comparison_only
        || r.publish_allowed || r.cg_identity_proven || r.session != session || r.sequence != sequence
        || r.elapsed_ms.is_some_and(|n| !n.is_finite() || n < 0.)
        || !one(&r.stage, &["not_started","precondition","hit","hit_pid","ax_window","parent_chain","geometry","completed","worker_deadline"])
        || !one(&r.reason, &["none","invalid_params","timeout","cancelled","permission_denied","stale_session","foreign_pid","no_value","unsupported","cannot_complete","invalid_property_type","ancestor_limit","ancestor_cycle","no_window_ancestor","invalid_element"])
        || !one(&r.hit_class, &["not_run","unknown","no_hit","window_root","non_window_object"])
        || !one(&r.parent_chain, &["not_run","unknown","complete","incomplete"])
        || !one(&r.ax_window_relation, &["not_read","unknown","pending_chain","unreadable","same_ax_window","different_ax_window"])
        || !one(&r.clipping, &["not_run","unknown","complete_point_inside","complete_point_outside"])
        || !one(&r.window_geometry, &["not_read","unknown","matches_input","differs_input"]) { return Err("contract"); }
    if r.stage == "completed" && (r.reason != "none" || r.hit_attempted != Some(true)
        || !one(&r.hit_class, &["window_root", "non_window_object"]) || r.parent_chain != "complete"
        || !one(&r.clipping, &["complete_point_inside", "complete_point_outside"])
        || !one(&r.window_geometry, &["matches_input", "differs_input"])
        || !one(&r.ax_window_relation, &["unreadable", "same_ax_window", "different_ax_window"])) { return Err("contract"); }
    if r.stage == "worker_deadline" && (r.reason != "timeout" || r.hit_attempted.is_some()
        || r.hit_class != "unknown" || r.parent_chain != "unknown" || r.clipping != "unknown"
        || r.window_geometry != "unknown" || r.ax_window_relation != "unknown") { return Err("contract"); }
    if r.reason == "invalid_params" && (r.stage != "not_started" || r.hit_attempted != Some(false)
        || r.hit_class != "not_run") { return Err("contract"); }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_token_derives_uuid_for_helper() {
        let token=super::super::native::token().unwrap();
        assert_eq!(token.len(),48);
        let session=session_uuid(&token).unwrap();
        assert_eq!(session.len(),36);
        assert!(session_uuid(&token[..32]).is_none());
        let app=App{pid:81,launch_id:"p81-1-2".into()};
        let args=sample_args(&session,1,&app,super::super::dto::Point{x:10.,y:10.},super::super::dto::Rect{x:0.,y:0.,width:100.,height:100.}).unwrap();
        assert_eq!(args[2],session);
    }
    #[test]
    fn eligibility_requires_every_explicit_gate() {
        let app = App { pid: 81, launch_id: "p81-1-2".into() };
        let directory: Directory = serde_json::from_value(serde_json::json!({
            "app":app,"session_id":"s","generation":1,"coordinate_space":"ax_screen_points",
            "elapsed_ms":0,"effective_budget_ms":2000,"status":"available","directory_complete":true,
            "contract_revision":"g0-candidate-2","domain_id":"axwindow_rooted_v1",
            "association_policy":"reject_if_exclusions_v1","raw_catalog_complete":true,
            "eligible_domain_complete":true,"raw_count":1,"excluded_count":1,"directory_revision":1,"windows":[]
        })).unwrap();
        assert!(eligible(true,true,true,true,true,&app,&directory));
        for (enabled,finder,current,overlay,cg) in [(false,true,true,true,true),(true,false,true,true,true),
            (true,true,false,true,true),(true,true,true,false,true),(true,true,true,true,false)] {
            assert!(!eligible(enabled,finder,current,overlay,cg,&app,&directory));
        }
        let mut invalid=directory.clone(); invalid.excluded_count=Some(0);
        assert!(!eligible(true,true,true,true,true,&app,&invalid));
        invalid=directory.clone(); invalid.raw_catalog_complete=false;
        assert!(!eligible(true,true,true,true,true,&app,&invalid));
        invalid=directory.clone(); invalid.app.launch_id="p81-2-2".into();
        assert!(!eligible(true,true,true,true,true,&app,&invalid));
    }
    #[test]
    fn argv_never_uses_shell_and_rejects_outside_point() {
        let app=App {pid:81,launch_id:"p81-1-2".into()};
        let point=super::super::dto::Point{x:10.,y:10.};
        let rect=super::super::dto::Rect{x:0.,y:0.,width:100.,height:100.};
        let id="11111111-1111-4111-8111-111111111111";
        let args=sample_args(id,1,&app,point,rect).unwrap();
        assert_eq!(args.len(),22); assert_eq!(args[0],"--sample");
        assert_eq!(args[21],"--host-cg-complete-and-instance-verified");
        assert!(sample_args(id,0,&app,point,rect).is_err());
        assert!(sample_args(id,1,&app,super::super::dto::Point{x:10.1,y:10.},rect).is_err());
        assert!(sample_args(id,1,&app,super::super::dto::Point{x:100.,y:10.},rect).is_err());
    }
    #[test]
    fn comparison_response_never_accepts_geometry_or_wrong_owner() {
        let s = r#"{"mode":"sample","experiment_revision":"app-hit-comparison-1","comparison_only":true,"publish_allowed":false,"cg_identity_proven":false,"session":"11111111-1111-4111-8111-111111111111","sequence":1,"stage":"worker_deadline","reason":"timeout","hit_attempted":null,"hit_class":"unknown","parent_chain":"unknown","ax_window_relation":"unknown","clipping":"unknown","window_geometry":"unknown"}"#;
        let bytes = format!("{s}\n"); let id="11111111-1111-4111-8111-111111111111";
        assert!(validate_response(bytes.as_bytes(),id,1).is_ok());
        assert!(validate_response(bytes.replace(r#""sequence":1"#, r#""sequence":1,"elapsed_ms":null"#).as_bytes(),id,1).is_err());
        assert!(validate_response(bytes.as_bytes(),id,2).is_err());
        assert!(validate_response(bytes.replace("\"hit_attempted\":null", "\"hit_attempted\":false").as_bytes(),id,1).is_err());
        assert!(validate_response(bytes.replace("\"sequence\":1", "\"sequence\":1,\"rect\":{}").as_bytes(),id,1).is_err());
        assert!(validate_response(bytes.replace("\"publish_allowed\":false", "\"publish_allowed\":true").as_bytes(),id,1).is_err());
        assert!(validate_response(s.as_bytes(),id,1).is_err());
    }
}

/// Each experiment owns one child. Cancelling or timing out always kills and reaps
/// that child; inherited stdout writers cannot keep the caller waiting forever.
pub async fn run_child(path: &std::path::Path, args: &[String], cancel: tokio_util::sync::CancellationToken)
    -> Result<Vec<u8>, (&'static str, Option<u64>)> {
    use tokio::io::AsyncReadExt;
    use std::process::Stdio;
    static LEASE: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    let lease = LEASE.get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(1))).clone()
        .try_acquire_owned().map_err(|_| ("comparison_busy", None))?;
    if super::process::reaps().iter().any(|r| !r.child_reaped) { return Err(("reap_pending", None)); }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(1500);
    let mut child = tokio::process::Command::new(path).args(args)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .kill_on_drop(true).spawn().map_err(|_| ("spawn", None))?;
    let pid = child.id().ok_or(("spawn", None))?;
    let stdout = child.stdout.take().ok_or(("stdout", None))?;
    let stderr = child.stderr.take().ok_or(("stderr", None))?;
    let mut reader = tokio::spawn(async move {
        let mut bytes = Vec::new();
        let mut errors = Vec::new();
        let mut out = stdout.take(8192);
        let mut err = stderr.take(4096);
        tokio::try_join!(out.read_to_end(&mut bytes), err.read_to_end(&mut errors))?;
        Ok::<_, std::io::Error>((bytes, errors.is_empty()))
    });
    let status = tokio::select! {
        result = child.wait() => result.map_err(|_| "wait"),
        _ = cancel.cancelled() => Err("cancelled"),
        _ = tokio::time::sleep_until(deadline) => Err("timeout"),
    };
    if let Err(reason) = status {
        if matches!(child.try_wait(), Ok(None)) {
            unsafe { libc::kill(pid as i32, libc::SIGTERM); }
        }
        let mut reaped = matches!(tokio::time::timeout(std::time::Duration::from_secs(1), child.wait()).await, Ok(Ok(_)));
        if !reaped && matches!(child.try_wait(), Ok(None)) {
            let _ = child.start_kill();
            reaped = matches!(tokio::time::timeout(std::time::Duration::from_millis(100), child.wait()).await, Ok(Ok(_)));
        }
        reader.abort();
        let id = if reaped { None } else { Some(super::process::track_comparison_reap(child, pid, Some(lease))) };
        return Err((reason, id));
    }
    if !status.unwrap().success() { reader.abort(); return Err(("exit", None)); }
    match tokio::time::timeout_at(deadline.min(tokio::time::Instant::now() + std::time::Duration::from_millis(100)), &mut reader).await {
        Ok(Ok(Ok((bytes, true)))) if bytes.len() <= 4097 => Ok(bytes),
        Ok(Ok(Ok((_, false)))) => Err(("stderr", None)),
        _ => { reader.abort(); Err(("stdout", None)) },
    }
}

#[cfg(test)]
mod process_tests {
    use super::*;
    static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    #[tokio::test]
    async fn real_session_token_reaches_fake_helper_and_returns_matching_response() {
        let _guard=TEST_LOCK.lock().await;
        let token=super::super::native::token().unwrap();
        let app=App{pid:81,launch_id:"p81-1-2".into()};
        let directory: Directory = serde_json::from_value(serde_json::json!({"app":app,"session_id":"s","generation":1,
            "coordinate_space":"ax_screen_points","elapsed_ms":0,"effective_budget_ms":2000,"status":"available",
            "directory_complete":true,"contract_revision":"g0-candidate-2","domain_id":"axwindow_rooted_v1",
            "association_policy":"reject_if_exclusions_v1","raw_catalog_complete":true,"eligible_domain_complete":true,
            "raw_count":1,"excluded_count":1,"directory_revision":1,"windows":[]})).unwrap();
        let point=super::super::dto::Point{x:10.,y:10.};
        let bounds=super::super::dto::Rect{x:0.,y:0.,width:100.,height:100.};
        assert!(prepare(false,true,true,&app,&directory,&token,42,point,bounds).unwrap().is_none());
        let (session,args)=prepare(true,true,true,&app,&directory,&token,42,point,bounds).unwrap().unwrap();
        let script=r#"printf '{"mode":"sample","experiment_revision":"app-hit-comparison-1","comparison_only":true,"publish_allowed":false,"cg_identity_proven":false,"session":"%s","sequence":%s,"stage":"hit","reason":"no_value","hit_attempted":true,"hit_class":"no_hit","parent_chain":"not_run","ax_window_relation":"not_read","clipping":"not_run","window_geometry":"not_read"}\n' "$3" "$5""#;
        let mut command=vec!["-c".to_owned(),script.to_owned(),"fake-helper".to_owned()];
        command.extend(args);
        let output=run_child(std::path::Path::new("/bin/sh"),&command,tokio_util::sync::CancellationToken::new()).await.unwrap();
        let response=validate_response(&output,&session,42).unwrap();
        assert_eq!(response["reason"],"no_value");
        assert_eq!(response["publish_allowed"],false);
    }
    #[tokio::test]
    async fn term_resistant_child_is_killed_and_reaped() {
        let _guard=TEST_LOCK.lock().await;
        let args=vec!["-c".to_owned(), "trap '' TERM; exec sleep 10".to_owned()];
        let started=std::time::Instant::now();
        let failure=run_child(std::path::Path::new("/bin/sh"), &args, tokio_util::sync::CancellationToken::new()).await.unwrap_err();
        assert_eq!(failure.0,"timeout");
        assert!(started.elapsed() < std::time::Duration::from_secs(4));
    }
    #[tokio::test]
    async fn pending_reap_has_unique_visible_report() {
        let _guard=TEST_LOCK.lock().await;
        let mut command=tokio::process::Command::new("/bin/sh");
        command.args(["-c", "exec sleep 0.2"]);
        let child=command.spawn().unwrap(); let pid=child.id().unwrap();
        let id=super::super::process::track_comparison_reap(child,pid,None);
        assert!(super::super::process::reaps().iter().any(|r| r.report_id==id && !r.finished));
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert!(super::super::process::reaps().iter().any(|r| r.report_id==id && r.finished && r.child_reaped));
    }
    #[tokio::test]
    async fn fake_child_is_bounded_and_cancelled() {
        let _guard=TEST_LOCK.lock().await;
        let executable=std::path::Path::new("/bin/sh");
        let args=vec!["-c".to_owned(), "printf 'ok\\n'".to_owned()];
        assert_eq!(run_child(executable,&args,tokio_util::sync::CancellationToken::new()).await.unwrap(),b"ok\n");
        let payload = r#"{"mode":"sample","experiment_revision":"app-hit-comparison-1","comparison_only":true,"publish_allowed":false,"cg_identity_proven":false,"session":"11111111-1111-4111-8111-111111111111","sequence":1,"stage":"hit","reason":"no_value","hit_attempted":true,"hit_class":"no_hit","parent_chain":"not_run","ax_window_relation":"not_read","clipping":"not_run","window_geometry":"not_read"}"#;
        let script = format!("printf '%s\\n' '{payload}'");
        let args=vec!["-c".to_owned(), script];
        let bytes=run_child(executable,&args,tokio_util::sync::CancellationToken::new()).await.unwrap();
        assert!(validate_response(&bytes,"11111111-1111-4111-8111-111111111111",1).is_ok());
        let token=tokio_util::sync::CancellationToken::new(); token.cancel();
        let args=vec!["-c".to_owned(), "exec sleep 10".to_owned()];
        assert_eq!(run_child(executable,&args,token).await.unwrap_err().0,"cancelled");
        let args=vec!["-c".to_owned(), "exec sleep 10".to_owned()];
        assert_eq!(run_child(executable,&args,tokio_util::sync::CancellationToken::new()).await.unwrap_err().0,"timeout");
        let args=vec!["-c".to_owned(), "yes x | head -c 9000".to_owned()];
        assert_eq!(run_child(executable,&args,tokio_util::sync::CancellationToken::new()).await.unwrap_err().0,"stdout");
    }
}

/// Derive a UUID from the random 24-byte session token, without exposing it.
pub fn session_uuid(token: &str) -> Option<String> {
    if token.len() != 48 || !token.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) { return None; }
    Some(format!("{}-{}-4{}-8{}-{}", &token[0..8], &token[8..12], &token[13..16], &token[17..20], &token[20..32]))
}

pub fn prepare(enabled: bool, finder: bool, current: bool, app: &App, directory: &Directory,
    token: &str, sequence: u64, point: super::dto::Point, bounds: super::dto::Rect)
    -> Result<Option<(String, Vec<String>)>, &'static str> {
    if !eligible(enabled, finder, current, current, current, app, directory) { return Ok(None); }
    let session = session_uuid(token).ok_or("session")?;
    let args = sample_args(&session, sequence, app, point, bounds)?;
    Ok(Some((session, args)))
}

/// Build argv directly (never through a shell); coordinates are input only.
pub fn sample_args(session: &str, sequence: u64, app: &App, point: super::dto::Point,
    bounds: super::dto::Rect) -> Result<Vec<String>, &'static str> {
    if sequence == 0 || sequence > 9_007_199_254_740_991 || app.pid == 0 || app.pid > i32::MAX as u32
        || !bounds.valid() || !bounds.contains(point) || !point.x.is_finite() || !point.y.is_finite()
        || (point.x as f32) as f64 != point.x || (point.y as f32) as f64 != point.y
        || session.len() != 36 { return Err("input"); }
    let pairs = [("--session",session.to_owned()),("--sequence",sequence.to_string()),
        ("--pid",app.pid.to_string()),("--launch-id",app.launch_id.clone()),
        ("--point-x",point.x.to_string()),("--point-y",point.y.to_string()),
        ("--window-x",bounds.x.to_string()),("--window-y",bounds.y.to_string()),
        ("--window-width",bounds.width.to_string()),("--window-height",bounds.height.to_string())];
    let mut args=vec!["--sample".to_owned()];
    for (key,value) in pairs { args.push(key.to_owned()); args.push(value); }
    args.push("--host-cg-complete-and-instance-verified".to_owned());
    Ok(args)
}
