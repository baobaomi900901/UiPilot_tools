use super::*;
use crate::public_plugins::{manifest::PublicPermission, network::macos::offline_broker};

#[test]
fn installed_surface_actions_use_only_their_current_https_and_bearer_scope() {
    for (role, window) in [("panel", false), ("window", true)] {
        let temp = Temp::new();
        let source = temp.0.join("package");
        fs::create_dir(source.join("dist")).unwrap();
        fs::write(
            source.join("dist/view.html"),
            "<!doctype html><title>Fixture</title>",
        )
        .unwrap();
        temp.edit(|m| {
            m["minimumHostVersion"] = json!("0.22.0");
            m["command"]["outputMode"] = json!(role);
            m[role] = json!({"entry":"dist/view.html","runtimeActions":true});
            m["permissions"] = json!([format!("ui.{role}"), "network.https"]);
            m["settings"] = json!([{"type":"secret","key":"api-token","label":"Fixture"}]);
            m["network"] = json!({"httpsHosts":["api.example.com"],"credentials":[
                {"id":"fixture-token","host":"api.example.com","settingKey":"api-token","type":"bearer"}]});
        });
        fs::write(source.join("runtime.js"), r#"
            async function request(i, api, handler) {
                try {
                    const response = await api.network.request({method:'GET',
                        url:'https://' + (i.payload || 'api.example.com') + '/sample', credential:'fixture-token'});
                    return {requestId:i.requestId, data:{handler, status:response.status}};
                } catch (e) { return {requestId:i.requestId, data:{handler, error:e.name}}; }
            }
            export function onCommand(i,a) { return request(i,a,'command'); }
            export function onPanelAction(i,a) { return request(i,a,'panel'); }
            export function onWindowAction(i,a) { return request(i,a,'window'); }
        "#).unwrap();
        let state = Arc::new(ManagementState::default());
        let runtime = LauncherRuntime::local_service_with_roles(
            state.clone(),
            registry(),
            Duration::from_secs(5),
            Some(Arc::new(std::sync::atomic::AtomicU8::new(if window {
                2
            } else {
                1
            }))),
        );
        temp.install(&state);
        let (broker, sent) = offline_broker(vec![(207, vec![]), (208, vec![])]);
        state
            .with(&temp.0, |m| {
                m.use_test_bearer(Arc::new(|plugin, key| {
                    assert_eq!((plugin, key), (ID, "api-token"));
                    Ok(Some(crate::macos_keychain::SecretBytes::new(
                        b"offline-fixture".to_vec(),
                    )))
                }));
                m.use_test_network(broker);
                Ok(())
            })
            .unwrap();
        let env = json!({"platform":"macos","theme":"dark","invokedAt":"2026-12-02T00:00:00Z"});
        let owner = Arc::new(());
        let cancel = || Cancellation(Arc::new(Control::default()));
        for n in 0..5 {
            let request = format!("public-request-{n:016x}");
            let deadline = Instant::now() + Duration::from_secs(5);
            let current_revision = state
                .with(&temp.0, |m| {
                    Ok(m.list()?.authority_revision.parse::<u64>().unwrap())
                })
                .unwrap();
            let installed = state
                .open_content_runtime(
                    window,
                    ID,
                    current_revision,
                    current_revision,
                    owner.clone(),
                    &request,
                    deadline,
                    || true,
                    |_| Ok(Box::new(|| Ok(()))),
                )
                .unwrap();
            let package = installed.package();
            let invocation = if n == 0 {
                json!({"apiVersion":1,"requestId":request,"context":env,"input":""})
            } else {
                json!({"apiVersion":1,"requestId":request,"context":env,"action":"fetch",
                    "payload":if n==2 {"unapproved.example"} else {"api.example.com"}})
            };
            let input = RuntimeInput {
                invocation,
                modules: package.runtime_modules().unwrap(),
                package: package.clone(),
                binding: installed.binding().clone(),
                deadline,
            };
            if n == 3 {
                state
                    .with(&temp.0, |m| {
                        let rev = m.list()?.revision;
                        m.permission(ID, PublicPermission::NetworkHttps, false, &rev)?;
                        Ok(())
                    })
                    .unwrap();
            }
            let raw = xpc::test_engine_marked(input, cancel(), window && n != 0);
            if n == 3 {
                if let Ok((reply, _)) = raw {
                    let reply: Value = serde_json::from_slice(&reply.raw).unwrap();
                    assert!(reply["data"]["error"].is_string());
                }
            } else {
                let (reply, _) = raw.unwrap();
                let response: Value = serde_json::from_slice(&reply.raw).unwrap();
                let data = &response["data"];
                assert_eq!(data["handler"], if n == 0 { "command" } else { role });
                match n {
                    0 | 1 => assert_eq!(data["status"], 207 + n),
                    2 => assert_eq!(data["error"], "NetworkTargetDeniedError"),
                    4 => assert_eq!(data["error"], "PermissionDeniedError"),
                    _ => unreachable!(),
                }
            }
            state.close_runtime(&owner).unwrap();
        }
        assert_eq!(sent().len(), 2);
        drain(&runtime, &state);
    }
}

#[test]
fn published_runtime_action_can_fetch_once_and_revoked_metadata_cannot_fetch() {
    use crate::public_plugins::result_action::{ExecuteResultActionRequest, ResultActionOutcome};

    let temp = Temp::new();
    temp.edit(|m| {
        m["minimumHostVersion"] = json!("0.22.0");
        m["permissions"] = json!(["network.https"]);
        m["network"] = json!({"httpsHosts":["api.example.com"]});
        m["runtime"]["resultActions"] = json!(true);
    });
    fs::write(temp.0.join("package/runtime.js"),r#"
        export async function onCommand(i) {
          return {requestId:i.requestId,results:[{id:'row',title:'Fetch',actions:[
            {id:'fetch',type:'runtime',title:'Fetch',payload:null}]}]};
        }
        export async function onAction(i,api) {
          let title;
          try { title=String((await api.network.request({url:'https://api.example.com/sample',method:'GET'})).status); }
          catch(e) {title=e.name;}
          return {requestId:i.requestId,results:[{id:'status',title,actions:[]}]};
        }
    "#).unwrap();
    let state = Arc::new(ManagementState::default());
    let registry = registry();
    let runtime = LauncherRuntime::local_service_with_roles(
        state.clone(),
        registry.clone(),
        Duration::from_secs(5),
        Some(Arc::new(std::sync::atomic::AtomicU8::new(0))),
    );
    temp.install(&state);
    let (broker, sent) = offline_broker(vec![(209, vec![])]);
    state
        .with(&temp.0, |m| {
            m.use_test_network(broker);
            Ok(())
        })
        .unwrap();
    start(&runtime, &registry);
    let select = |n| {
        let Route::Published(page) = launch(&runtime, &temp.0, n, "/settings-demo", true).unwrap()
        else {
            panic!("missing published action")
        };
        let row = &page.items[0];
        ExecuteResultActionRequest {
            request_id: page.request_id,
            result_id: row.result_id.clone(),
            action_id: row.result_actions.as_ref().unwrap().actions[0]
                .action_id
                .clone(),
        }
    };
    let execute = |request| {
        runtime.execute_action(
            &temp.0,
            request,
            |_, _| panic!("clipboard"),
            |_, _| panic!("open URL"),
        )
    };
    let first = select(1);
    assert!(sent().is_empty());
    let ResultActionOutcome::ResultsUpdated { response } = execute(&first) else {
        panic!("action withheld")
    };
    assert_eq!(response.items[0].title, "209");
    assert_eq!(sent().len(), 1);
    assert!(matches!(
        execute(&first),
        ResultActionOutcome::Failed { .. }
    ));
    let stale = select(2);
    state
        .with(&temp.0, |m| {
            let rev = m.list()?.revision;
            m.permission(ID, PublicPermission::NetworkHttps, false, &rev)?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        execute(&stale),
        ResultActionOutcome::Failed { .. }
    ));
    let ResultActionOutcome::ResultsUpdated { response } = execute(&select(3)) else {
        panic!("missing offline result")
    };
    assert_eq!(response.items[0].title, "PermissionDeniedError");
    assert!(sent().is_empty());
    drain(&runtime, &state);
}
