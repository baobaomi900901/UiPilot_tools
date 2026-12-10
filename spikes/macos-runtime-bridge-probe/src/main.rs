use uipilot_plugin_runtime_engine::{evaluate, DataOperation, EngineError};

use rquickjs::{Context, Function, Module, Promise, Runtime};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    collections::BTreeMap,
    io::{Read, Write},
    time::{Duration, Instant},
};
fn read_frame() -> Result<Value, ()> {
    read_frame_with_limit(4096)
}
fn read_frame_with_limit(limit: usize) -> Result<Value, ()> {
    let mut header = [0u8; 4];
    std::io::stdin().read_exact(&mut header).map_err(|_| ())?;
    let len = u32::from_be_bytes(header) as usize;
    if len > limit {
        return Err(());
    }
    let mut bytes = vec![0; len];
    std::io::stdin().read_exact(&mut bytes).map_err(|_| ())?;
    if limit > 4096 {
        uipilot_runtime_bridge_probe::validate_module_init_json(&bytes)?;
    } else {
        uipilot_runtime_bridge_probe::validate_wire_json(&bytes)?;
    }
    serde_json::from_slice(&bytes).map_err(|_| ())
}
fn send(value: Value) -> Result<(), ()> {
    let bytes = serde_json::to_vec(&value).map_err(|_| ())?;
    if bytes.len() > 4096 {
        return Err(());
    }
    let mut out = std::io::stdout().lock();
    out.write_all(&(bytes.len() as u32).to_be_bytes())
        .map_err(|_| ())?;
    out.write_all(&bytes).map_err(|_| ())?;
    out.flush().map_err(|_| ())
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Init {
    context: Value,
    mode: String,
    source: Option<String>,
    invocation: Option<Value>,
    graph: Option<ModuleSnapshot>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ModuleSnapshot {
    entry: String,
    modules: BTreeMap<String, String>,
}

impl ModuleSnapshot {
    fn into_graph(
        self,
    ) -> Result<uipilot_runtime_bridge_probe::runtime_modules::RuntimeModuleGraph, ()> {
        uipilot_runtime_bridge_probe::runtime_modules::RuntimeModuleGraph::new(
            &self.entry,
            self.modules.iter().map(|(p, s)| (p.as_str(), s.as_bytes())),
        )
    }
}

fn launcher_data_call(
    owner: &Value,
    call_id: u64,
    operation: DataOperation,
) -> Result<Value, EngineError> {
    let request = match operation {
        DataOperation::ProcessList | DataOperation::NotificationPublish(_) | DataOperation::NotificationSchedule(_) | DataOperation::BaiduOcr(_) | DataOperation::NetworkRequest(_) | DataOperation::YoudaoTranslate(_) => return Err(EngineError::Unavailable),
        DataOperation::SecretConfigured(key) => json!({"operation": "secretConfigured", "key": key}),
        DataOperation::SettingGet(key) => json!({"operation": "settingGet", "key": key}),
        DataOperation::StorageGet(key) => json!({"operation": "storageGet", "key": key}),
        DataOperation::StorageSet(key, value) => {
            json!({"operation": "storageSet", "key": key, "value": value})
        }
        DataOperation::StorageRemove(key) => json!({"operation": "storageRemove", "key": key}),
    };
    send(json!({"kind": "dataCall", "request": {"context": owner, "callId": call_id, "request": request}}))
        .map_err(|_| EngineError::Unavailable)?;
    let reply = read_frame().map_err(|_| EngineError::Unavailable)?;
    if reply["context"] != *owner || reply["callId"] != call_id || reply["kind"] != "reply" {
        return Err(EngineError::Unavailable);
    }
    Ok(reply["value"].clone())
}

fn run() -> Result<(), ()> {
    let init: Init = serde_json::from_value(read_frame_with_limit(
        uipilot_runtime_bridge_probe::runtime_modules::MAX_MODULE_INIT_BYTES,
    )?)
    .map_err(|_| ())?;
    let launcher = init.mode == "launcherDemo";
    if (init.mode == "installedDemo") != init.source.is_some()
        || launcher != init.invocation.is_some()
        || launcher != init.graph.is_some()
    {
        return Err(());
    }
    if init.source.as_ref().is_some_and(|s| s.len() > 2048) {
        return Err(());
    }
    let context = init.context;
    let request = context["requestId"].as_str().ok_or(())?.to_owned();
    if let Some(invocation) = &init.invocation {
        uipilot_runtime_bridge_probe::validate_launcher_invocation(invocation, &request)?;
    }
    let mode = init.mode;
    if mode == "exit" {
        return Err(());
    }
    if mode == "readRpcFrames" {
        for _ in 0..2 {
            read_frame()?;
        }
        std::thread::sleep(Duration::from_secs(5));
        return Err(());
    }
    if mode == "dataWrongEnvelope" {
        send(
            json!({"kind":"complete","context":context,"response":{"requestId":request,
            "data":json!({"requestId":"public-request-ffffffffffffffff","results":[]}).to_string()}}),
        )?;
        return Ok(());
    }
    if matches!(mode.as_str(), "dataForged" | "dataSetter" | "dataDuplicate") {
        let mut wrong = context.clone();
        if mode == "dataForged" {
            wrong["pluginId"] = json!("com.uipilot.other");
        }
        let operation = if mode == "dataSetter" {
            "settingSet"
        } else {
            "storageSet"
        };
        let frame = json!({"kind":"dataCall","request":{"context":wrong,"callId":1,
            "request":{"operation":operation,"key":"sample","value":"must-not-overwrite"}}});
        send(frame.clone())?;
        if mode == "dataDuplicate" {
            let _ = read_frame()?;
            send(frame)?;
        }
        std::thread::sleep(Duration::from_secs(5));
        return Err(());
    }
    if mode == "forged" || mode == "duplicate" {
        let mut wrong = context.clone();
        if mode == "forged" {
            wrong["requestId"] = json!("public-request-ffffffffffffffff");
        }
        let frame = json!({"kind":"call","context":wrong,"callId":1,"operation":"testMemory.write","key":"sample","value":"fixed"});
        send(frame.clone())?;
        if mode == "duplicate" {
            let _ = read_frame()?;
            send(frame)?;
        }
        std::thread::sleep(Duration::from_secs(5));
        return Err(());
    }
    if matches!(
        mode.as_str(),
        "partialHeader" | "partialBody" | "oversizedFrame"
    ) {
        let mut out = std::io::stdout().lock();
        if mode == "partialHeader" {
            out.write_all(&[0, 0]).map_err(|_| ())?;
        } else if mode == "partialBody" {
            out.write_all(&100u32.to_be_bytes()).map_err(|_| ())?;
            out.write_all(b"{}").map_err(|_| ())?;
        } else {
            out.write_all(&4097u32.to_be_bytes()).map_err(|_| ())?;
        }
        out.flush().map_err(|_| ())?;
        std::thread::sleep(Duration::from_secs(5));
        return Err(());
    }
    if mode == "doubleComplete" || mode == "tailBytes" {
        let frame = json!({"kind":"complete","context":context,"response":{"requestId":request,"data":"must-reject"}});
        send(frame.clone())?;
        if mode == "doubleComplete" {
            send(frame)?;
        } else {
            std::io::stdout().write_all(b"x").map_err(|_| ())?;
        }
        return Ok(());
    }
    if mode == "stderrTail" {
        send(
            json!({"kind":"complete","context":context,"response":{"requestId":request,"data":"must-reject"}}),
        )?;
        // Fixed transport fault: stdout EOF deliberately precedes late stderr.
        unsafe extern "C" {
            fn close(fd: i32) -> i32;
        }
        unsafe {
            close(1);
        }
        std::thread::sleep(Duration::from_millis(30));
        std::io::stderr()
            .write_all(&vec![b'x'; 9000])
            .map_err(|_| ())?;
        return Ok(());
    }
    if mode == "late" {
        send(
            json!({"kind":"complete","context":context,"response":{"requestId":request,"data":"late"}}),
        )?;
        std::thread::sleep(Duration::from_secs(5));
        return Ok(());
    }
    if launcher {
        let graph = init.graph.ok_or(())?.into_graph()?;
        let invocation = init.invocation.ok_or(())?;
        let owner = context.clone();
        let next = Cell::new(1u64);
        let response = evaluate(
            graph,
            &invocation,
            Instant::now() + Duration::from_secs(1),
            move |operation| {
                let call = next.get();
                next.set(call.checked_add(1).ok_or(EngineError::Unavailable)?);
                launcher_data_call(&owner, call, operation)
            },
        )
        .map_err(|_| ())?;
        return send(
            json!({"kind":"complete","context":context,"response":{"requestId":request,"data":response}}),
        );
    }
    let runtime = Runtime::new().map_err(|_| ())?;
    runtime.set_memory_limit(8 * 1024 * 1024);
    runtime.set_max_stack_size(1024 * 1024);
    let deadline = Instant::now() + Duration::from_secs(1);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let engine = Context::full(&runtime).map_err(|_| ())?;
    let data_mode = mode.starts_with("data") || mode == "installedDemo";
    let response=engine.with(|ctx|->rquickjs::Result<String>{
        let next=Cell::new(1u64);let owner=context.clone();
        let bridge=Function::new(ctx.clone(),move |operation:String,key:String,value:String|->rquickjs::Result<String>{
            let call=next.get();next.set(call+1);
            let frame = if data_mode {
                let mut request = json!({"operation":operation,"key":key});
                if operation == "storageSet" {
                    request["value"] = serde_json::from_str(&value).map_err(|_|rquickjs::Error::Exception)?;
                }
                json!({"kind":"dataCall","request":{"context":owner,"callId":call,"request":request}})
            } else { json!({"kind":"call","context":owner,"callId":call,"operation":operation,"key":key,"value":value}) };
            send(frame).map_err(|_|rquickjs::Error::Exception)?;
            let reply=read_frame().map_err(|_|rquickjs::Error::Exception)?;
            if reply["context"]!=owner || reply["callId"]!=call || reply["kind"]!="reply" {return Err(rquickjs::Error::Exception);}
            Ok(reply["value"].to_string())
        })?;
        // Memory fixture stays explicitly separate. Data mode implements ONLY
        // ordinary settings.get and private storage against actual host services.
        let factory_source = if data_mode { r#"(function(call){
            const parse=JSON.parse,stringify=JSON.stringify,freeze=Object.freeze;
            const invoke=async(op,k,v)=>{const reply=parse(call(op,k,v));
                if(!reply.ok)throw new Error(reply.error);return reply.value;};
            return freeze({settings:freeze({get:k=>invoke('settingGet',k,'')}),
                storage:freeze({get:k=>invoke('storageGet',k,''),
                    set:(k,v)=>invoke('storageSet',k,stringify(v)).then(()=>undefined),
                    remove:k=>invoke('storageRemove',k,'').then(()=>undefined)})});})"#
        } else { r#"(function(call){const parse=JSON.parse;return Object.freeze({
            write:async(k,v)=>parse(call('testMemory.write',k,v)),
            read:async(k)=>parse(call('testMemory.read',k,''))});})"# };
        let factory:Function=ctx.eval(factory_source)?;
        let port:rquickjs::Value=factory.call((bridge,))?;
        let source = match mode.as_str() {
            "installedDemo" => init.source.as_deref().ok_or(rquickjs::Error::Exception)?,
            "dataDemo" => include_str!("../../../examples/public-plugins/com.uipilot.demo-settings/package/runtime.js"),
            "dataMainUnknown" => r#"export async function onCommand(inv){return {requestId:inv.requestId,results:[{id:'a',title:'a',unknown:true}]};}"#,
            "dataMainDuplicate" => r#"export async function onCommand(inv){return {requestId:inv.requestId,results:[{id:'a',title:'a'},{id:'a',title:'b'}]};}"#,
            "dataMainTooMany" => r#"export async function onCommand(inv){return {requestId:inv.requestId,results:Array.from({length:21},(_,i)=>({id:String(i),title:'a'}))};}"#,
            "dataMainCopy" => r#"export async function onCommand(inv){return {requestId:inv.requestId,results:[{id:'a',title:'a',defaultAction:{type:'copyText',text:'must-not-copy'}}]};}"#,
            "dataMainEmpty" => r#"export async function onCommand(inv){return {requestId:inv.requestId,results:[]};}"#,
            "dataStorageWrite" | "dataRevoke" => r#"export async function onCommand(inv,api){
                await api.storage.set('sample',{text:'中文 😀',values:[false,0,null]});
                return {requestId:inv.requestId,data:await api.storage.get('sample')};}"#,
            "dataStorageRead" => r#"export async function onCommand(inv,api){
                return {requestId:inv.requestId,data:await api.storage.get('sample')};}"#,
            "dataDenied" => r#"export async function onCommand(inv,api){
                try{await api.settings.get('unknown');}catch(e){return {requestId:inv.requestId,data:e.message};}
                throw new Error('must reject');}"#,
            "dataWrongResult" => r#"export async function onCommand(){return {requestId:'wrong',results:[]};}"#,
            "dataMissingResult" => r#"export async function onCommand(){return {results:[]};}"#,
            _ => r#"export async function onCommand(inv,testMemory){
            await testMemory.write('sample','fixed');const data=await testMemory.read('sample');
            return {requestId:inv.requestId,data};}"#,
        };
        let invocation = ctx.json_parse(json!({"requestId":request}).to_string())?;
        let module = Module::declare(ctx.clone(), "fixed-fixture.js", source)?;
        let(module,evaluated)=module.eval()?;evaluated.finish::<()>()?;
        let handler:Function=module.get("onCommand")?;
        let promise:Promise=handler.call((invocation,port))?;
        let result:rquickjs::Value=promise.finish()?;
        Ok(ctx.json_stringify(result)?.ok_or(rquickjs::Error::Exception)?.to_string()?)
    }).map_err(|_|())?;
    let result: Value = serde_json::from_str(&response).map_err(|_| ())?;
    let result = if data_mode {
        if result.get("requestId").and_then(Value::as_str) != Some(request.as_str()) {
            return Err(());
        }
        json!({"requestId":request,"data":result.to_string()})
    } else {
        result
    };
    send(json!({"kind":"complete","context":context,"response":result}))
}
fn main() {
    if run().is_err() {
        std::process::exit(2);
    }
}
