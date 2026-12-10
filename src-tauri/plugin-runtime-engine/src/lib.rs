//! QuickJS evaluator for the service process. Callers provide a validated,
//! immutable package graph and the request's admitted settings/storage port.
mod url;
use rquickjs::{
    loader::{ImportAttributes, Loader, Resolver},
    Context, Ctx, Error, Function, Module, Promise, Runtime,
};
use serde_json::Value;
use std::time::Instant;

pub trait PackageModules: Clone + 'static {
    fn entry(&self) -> &str;
    fn source(&self, name: &str) -> Option<&str>;
    fn resolve(&self, base: &str, name: &str) -> Option<String>;
}

#[derive(Clone)]
pub struct SnapshotLoader<G>(pub G);
impl<G: PackageModules> Resolver for SnapshotLoader<G> {
    fn resolve<'js>(
        &mut self,
        _: &Ctx<'js>,
        base: &str,
        name: &str,
        attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        if attributes.is_none() {
            if let Some(path) = self.0.resolve(base, name) {
                if self.0.source(&path).is_some() {
                    return Ok(path);
                }
            }
        }
        Err(Error::new_resolving("module", "denied"))
    }
}
impl<G: PackageModules> Loader for SnapshotLoader<G> {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js>> {
        if attributes.is_none() {
            if let Some(source) = self.0.source(name) {
                return Module::declare(ctx.clone(), name, source);
            }
        }
        Err(Error::new_loading("denied"))
    }
}

pub enum DataOperation {
    ProcessList,
    NotificationPublish(Value),
    NotificationSchedule(Value),
    NetworkRequest(Value),
    YoudaoTranslate(Value),
    BaiduOcr(Value),
    SettingGet(String),
    SecretConfigured(String),
    StorageGet(String),
    StorageSet(String, Value),
    StorageRemove(String),
}

#[derive(Debug)]
pub enum EngineError { Unavailable, PluginExecution, PluginTimeout }

const API_FACTORY: &str = r#"(call, extensions, notificationsEnabled) => {
    const parse = JSON.parse, stringify = JSON.stringify, freeze = Object.freeze;
    const failure = code => ({code, message: 'public plugin runtime operation failed'});
    const invoke = async (op, key, value) => {
        let reply;
        try { reply = parse(call(op, key, value)); }
        catch (_) { throw failure('runtimeUnavailable'); }
        if (!reply.ok) throw failure(reply.error);
        return reply.value;
    };
    return freeze({
        ...extensions,
        processes: freeze({ list: () => invoke('processList', '', '') }),
        ...(notificationsEnabled ? {notifications: freeze({
            publish: async input => {await invoke('notificationPublish','',stringify(input) ?? 'null')},
            schedule: async input => {await invoke('notificationSchedule','',stringify(input) ?? 'null')},
        })} : {}),
        settings: freeze({
            get: key => invoke('settingGet', key, ''),
            isSecretConfigured: key => invoke('secretConfigured', key, ''),
        }),
        storage: freeze({
            get: key => invoke('storageGet', key, ''),
            set: (key, value) => invoke('storageSet', key, stringify(value)).then(() => undefined),
            remove: key => invoke('storageRemove', key, '').then(() => undefined),
        }),
    });
}"#;

/// Run one request. The transport must bound/cancel its own blocking data calls.
/// Only the caller may accept a result and publish it to the current session.
pub fn evaluate<G: PackageModules>(
    graph: G,
    invocation: &Value,
    deadline: Instant,
    call: impl Fn(DataOperation) -> Result<Value, EngineError> + 'static,
) -> Result<String, EngineError> {
    evaluate_cancellable(
        graph,
        invocation,
        deadline,
        call,
        || false,
        false,
        8 * 1024 * 1024,
        false,
        EntryPoint::Command,
    )
}

#[derive(Clone, Copy)]
pub enum EntryPoint { Command, PanelAction, WindowAction, ResultAction }

/// Link and evaluate only the staged module graph in an isolated VM. No SDK,
/// host data port or command invocation is installed for this operation.
pub fn ready<G: PackageModules>(graph: G, panel_actions: bool, window_actions: bool, result_actions: bool, deadline: Instant, cancelled: impl Fn() -> bool + 'static) -> Result<(), EngineError> {
    if cancelled() || Instant::now() >= deadline { return Err(EngineError::Unavailable); }
    let runtime = Runtime::new().map_err(|_| EngineError::Unavailable)?;
    runtime.set_memory_limit(16 * 1024 * 1024);
    runtime.set_max_stack_size(1024 * 1024);
    runtime.set_interrupt_handler(Some(Box::new(move || cancelled() || Instant::now() >= deadline)));
    runtime.set_loader(SnapshotLoader(graph.clone()), SnapshotLoader(graph.clone()));
    let engine = Context::full(&runtime).map_err(|_| EngineError::Unavailable)?;
    engine.with(|ctx| -> rquickjs::Result<()> {
        url::install(&ctx)?;
        ctx.eval::<(),_>(include_str!("text_encoder.js"))?;
        let entry = graph.entry();
        let (module, evaluated) = Module::declare(ctx, entry, graph.source(entry).ok_or_else(bridge_error)?)?.eval()?;
        evaluated.finish::<()>()?;
        module.get::<_, Function>("onCommand")?;
        if result_actions { module.get::<_, Function>("onAction")?; }
        if panel_actions { module.get::<_, Function>("onPanelAction")?; }
        if window_actions { module.get::<_, Function>("onWindowAction")?; }
        Ok(())
    }).map_err(|_| EngineError::Unavailable)?;
    if Instant::now() < deadline { Ok(()) } else { Err(EngineError::Unavailable) }
}

pub fn evaluate_cancellable<G: PackageModules>(
    graph: G,
    invocation: &Value,
    deadline: Instant,
    call: impl Fn(DataOperation) -> Result<Value, EngineError> + 'static,
    cancelled: impl Fn() -> bool + 'static,
    network_enabled: bool,
    heap_bytes: usize,
    notifications_enabled: bool,
    entry_point: EntryPoint,
) -> Result<String, EngineError> {
    if cancelled() || Instant::now() >= deadline {
        return Err(EngineError::Unavailable);
    }
    let request_id = invocation
        .get("requestId")
        .and_then(Value::as_str)
        .ok_or(EngineError::Unavailable)?;
    let cancelled = std::rc::Rc::new(cancelled);
    let interrupt = cancelled.clone();
    let host_failed = std::rc::Rc::new(std::cell::Cell::new(false));
    let host_failure = host_failed.clone();
    let executing = std::rc::Rc::new(std::cell::Cell::new(false));
    let in_plugin = executing.clone();
    let interrupted = std::rc::Rc::new(std::cell::Cell::new(false));
    let timeout = interrupted.clone();
    let runtime = Runtime::new().map_err(|_| EngineError::Unavailable)?;
    runtime.set_memory_limit(heap_bytes);
    runtime.set_max_stack_size(1024 * 1024);
    runtime.set_interrupt_handler(Some(Box::new(move || {
        if interrupt() { return true; }
        if Instant::now() < deadline { return false; }
        timeout.set(in_plugin.get());
        true
    })));
    runtime.set_loader(SnapshotLoader(graph.clone()), SnapshotLoader(graph.clone()));
    let engine = Context::full(&runtime).map_err(|_| EngineError::Unavailable)?;
    let response = engine
        .with(|ctx| -> rquickjs::Result<String> {
            let bridge = Function::new(
                ctx.clone(),
                move |op: String, key: String, value: String| {
                    let operation = match op.as_str() {
                        "processList" => DataOperation::ProcessList,
                        "notificationPublish" if notifications_enabled => DataOperation::NotificationPublish(serde_json::from_str(&value).map_err(|_|bridge_error())?),
                        "notificationSchedule" if notifications_enabled => DataOperation::NotificationSchedule(serde_json::from_str(&value).map_err(|_|bridge_error())?),
                        "baiduOcr" if network_enabled => DataOperation::BaiduOcr(serde_json::from_str(&value).map_err(|_| bridge_error())?),
                        "youdaoTranslate" if network_enabled => DataOperation::YoudaoTranslate(serde_json::from_str(&value).map_err(|_| bridge_error())?),
                        "networkRequest" if network_enabled => DataOperation::NetworkRequest(
                            serde_json::from_str(&value).map_err(|_| bridge_error())?,
                        ),
                        "secretConfigured" => DataOperation::SecretConfigured(key),
                        "settingGet" => DataOperation::SettingGet(key),
                        "storageGet" => DataOperation::StorageGet(key),
                        "storageRemove" => DataOperation::StorageRemove(key),
                        "storageSet" => DataOperation::StorageSet(
                            key,
                            serde_json::from_str(&value).map_err(|_| bridge_error())?,
                        ),
                        _ => return Err(bridge_error()),
                    };
                    if Instant::now() >= deadline {
                        return Err(bridge_error());
                    }
                    let core = matches!(&operation, DataOperation::ProcessList | DataOperation::SettingGet(_) | DataOperation::SecretConfigured(_)
                        | DataOperation::StorageGet(_) | DataOperation::StorageSet(..) | DataOperation::StorageRemove(_)
                        | DataOperation::NotificationPublish(_) | DataOperation::NotificationSchedule(_));
                    let reply = call(operation).map(|value| if core { core_reply(&op, value) } else { value });
                    if Instant::now() >= deadline || reply.as_ref().map_or(true, |v| v.get("ok") != Some(&Value::Bool(true))) {
                        host_failure.set(true);
                    }
                    reply
                        .map(|reply| reply.to_string())
                        .map_err(|_| bridge_error())
                },
            )?;
            let factory: Function = ctx.eval(API_FACTORY)?;
            let network: Option<rquickjs::Value> = if network_enabled {
                let build: Function = ctx.eval(include_str!("network.js"))?;
                Some(build.call((bridge.clone(),))?)
            } else {
                None
            };
            let api: rquickjs::Value = factory.call((bridge, network, notifications_enabled))?;
            url::install(&ctx)?;
            ctx.eval::<(),_>(include_str!("text_encoder.js"))?;
            let input = ctx.json_parse(invocation.to_string())?;
            let freeze: Function = ctx.eval(
                "(input) => { const freeze = value => { if (value && typeof value === 'object') { for (const child of Object.values(value)) freeze(child); Object.freeze(value); } }; freeze(input); return input; }",
            )?;
            let input: rquickjs::Value = freeze.call((input,))?;
            if Instant::now() >= deadline { return Err(bridge_error()); }
            executing.set(true);
            let entry = graph.entry();
            let module = Module::declare(
                ctx.clone(),
                entry,
                graph.source(entry).ok_or_else(bridge_error)?,
            )?;
            let (module, evaluated) = module.eval()?;
            evaluated.finish::<()>()?;
            let handler: Function = module.get(match entry_point {EntryPoint::Command => "onCommand", EntryPoint::PanelAction => "onPanelAction", EntryPoint::WindowAction => "onWindowAction", EntryPoint::ResultAction => "onAction"})?;
            let promise: Promise = handler.call((input, api))?;
            let result: rquickjs::Value = promise.finish()?;
            ctx.json_stringify(result)?
                .ok_or_else(bridge_error)?
                .to_string()
        })
        .map_err(|_| {
            if cancelled() || host_failed.get() { return EngineError::Unavailable; }
            if interrupted.get() { return EngineError::PluginTimeout; }
            if executing.get() && Instant::now() < deadline {
                EngineError::PluginExecution
            } else {
                EngineError::Unavailable
            }
        })?;
    if cancelled() || Instant::now() >= deadline { return Err(EngineError::Unavailable); }
    let invalid = || if host_failed.get() { EngineError::Unavailable } else { EngineError::PluginExecution };
    if response.len() > 64 * 1024 { return Err(invalid()); }
    let envelope: Value = serde_json::from_str(&response).map_err(|_| invalid())?;
    if envelope.get("requestId").and_then(Value::as_str) != Some(request_id) {
        return Err(invalid());
    }
    Ok(response)
}

// Only the fixed CommandError codes from the Windows plugin_api_call cross the SDK.
fn core_reply(operation: &str, reply: Value) -> Value {
    let unavailable = || serde_json::json!({"ok": false, "error": "runtimeUnavailable"});
    let Some(frame) = reply.as_object().filter(|o| o.len() == 2) else {
        return unavailable();
    };
    match frame.get("ok").and_then(Value::as_bool) {
        Some(true)
            if frame.get("value").is_some_and(|value| match operation {
                "secretConfigured" => value.is_boolean(),
                "storageSet" | "storageRemove" | "notificationPublish" | "notificationSchedule" => {
                    value.is_null()
                }
                _ => true,
            }) =>
        {
            reply
        }
        Some(false) => {
            let code = match frame.get("error").and_then(Value::as_str) {
                Some("storage") => "storageFailed",
                Some(
                    code @ ("invalidContext"
                    | "expiredRequest"
                    | "invalidCaller"
                    | "invalidOperation"
                    | "permissionDenied"
                    | "invalidNotification"
                    | "invalidDelay"
                    | "scheduleLimitExceeded"
                    | "alreadyPublished"
                    | "messageStoreUnavailable"
                    | "storageFailed"
                    | "runtimeUnavailable"),
                ) => code,
                _ => "runtimeUnavailable",
            };
            serde_json::json!({"ok":false,"error":code})
        }
        _ => unavailable(),
    }
}

fn bridge_error() -> Error {
    Error::new_from_js_message("plugin request", "host bridge", "operation unavailable")
}

#[cfg(test)]
mod core_error_tests {
    use super::*;
    use serde_json::json;

    #[derive(Clone)]
    struct ErrorProbe;

    impl PackageModules for ErrorProbe {
        fn entry(&self) -> &str {
            "runtime.js"
        }
        fn resolve(&self, _: &str, _: &str) -> Option<String> {
            None
        }
        fn source(&self, name: &str) -> Option<&str> {
            (name == self.entry()).then_some(
                r#"
                export async function onCommand(input, api) {
                    const errors = [];
                    for (const run of [
                        () => api.settings.get('absent'),
                        () => api.settings.isSecretConfigured('malformed'),
                        () => api.storage.set('key', 1),
                        () => api.storage.remove('key'),
                        () => api.storage.get('key'),
                        () => api.notifications.publish({}),
                        () => api.notifications.schedule({}),
                    ]) {
                        try { await run(); } catch (e) { errors.push(e); }
                    }
                    return {requestId: input.requestId, errors};
                }"#,
            )
        }
    }

    #[test]
    fn core_command_errors_are_fixed_objects_in_the_real_engine() {
        let result = evaluate_cancellable(
            ErrorProbe,
            &json!({"requestId":"probe"}),
            Instant::now() + std::time::Duration::from_secs(2),
            |op| {
                Ok(match op {
                    DataOperation::SettingGet(_) => json!({"ok":false,"error":"invalidOperation"}),
                    DataOperation::SecretConfigured(_) => {
                        json!({"ok":true,"value":"private fixture"})
                    }
                    DataOperation::StorageSet(..) => json!({"ok":false,"error":"storage"}),
                    DataOperation::StorageRemove(_) => {
                        json!({"ok":false,"error":"private fixture"})
                    }
                    DataOperation::StorageGet(_) => return Err(EngineError::Unavailable),
                    DataOperation::NotificationPublish(_) => {
                        json!({"ok":false,"error":"alreadyPublished"})
                    }
                    DataOperation::NotificationSchedule(_) => {
                        json!({"ok":false,"error":"invalidDelay"})
                    }
                    _ => panic!("unexpected operation"),
                })
            },
            || false,
            false,
            16 * 1024 * 1024,
            true,
            EntryPoint::Command,
        )
        .unwrap();
        let errors: Value = serde_json::from_str(&result).unwrap();
        let expected: Vec<_> = [
            "invalidOperation",
            "runtimeUnavailable",
            "storageFailed",
            "runtimeUnavailable",
            "runtimeUnavailable",
            "alreadyPublished",
            "invalidDelay",
        ]
        .into_iter()
        .map(|code| json!({"code":code,"message":"public plugin runtime operation failed"}))
        .collect();
        assert_eq!(errors["errors"], json!(expected));
        assert!(!result.contains("private fixture"));
    }
}
