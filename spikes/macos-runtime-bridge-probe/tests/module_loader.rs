use rquickjs::{
    loader::{Loader, Resolver},
    Context, Runtime,
};
use uipilot_plugin_runtime_engine::SnapshotLoader;
use uipilot_runtime_bridge_probe::runtime_modules::RuntimeModuleGraph;

#[test]
fn resolver_and_loader_independently_reject_unknown_members() {
    let runtime = Runtime::new().unwrap();
    runtime.set_memory_limit(2 * 1024 * 1024);
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        let mut graph = SnapshotLoader(
            RuntimeModuleGraph::new(
                "入口.js",
                [
                    ("入口.js", b"".as_slice()),
                    ("共享/状态.js", b"export const value=1;".as_slice()),
                ],
            )
            .unwrap(),
        );
        assert_eq!(
            graph
                .resolve(&ctx, "入口.js", "./共享/状态.js", None)
                .unwrap(),
            "共享/状态.js"
        );
        assert!(graph
            .resolve(&ctx, "unknown.js", "./共享/状态.js", None)
            .is_err());
        assert!(graph.load(&ctx, "unknown.js", None).is_err());
        assert!(graph.load(&ctx, "共享/状态.js", None).is_ok());
    });
}

#[test]
fn engine_rejects_expired_oversized_or_mismatched_completions_and_recovers() {
    use std::time::{Duration, Instant};
    use uipilot_plugin_runtime_engine::evaluate;

    let invocation = serde_json::json!({"context": {}, "requestId": "test-request"});
    let run = |source: &str, deadline| {
        let graph = RuntimeModuleGraph::new("entry.js", [("entry.js", source.as_bytes())]).unwrap();
        evaluate(graph, &invocation, deadline, |_| {
            panic!("unexpected host call")
        })
    };
    let fresh = || Instant::now() + Duration::from_secs(2);
    let valid =
        "export async function onCommand(inv) { return {requestId: inv.requestId, results: []}; }";
    assert!(run(valid, Instant::now()).is_err());
    assert!(run(
        "export async function onCommand() { return {requestId:'wrong'}; }",
        fresh()
    )
    .is_err());
    assert!(run("export async function onCommand(inv) { return {requestId:inv.requestId, text:'a'.repeat(65536)}; }", fresh()).is_err());
    let response = run(valid, fresh()).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&response).unwrap()["requestId"],
        "test-request"
    );
}
