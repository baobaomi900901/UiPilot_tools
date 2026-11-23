//! One physical Panel action per document. Only the installed package's request
//! binding can service the sandboxed handler; content never submits a graph.
use super::*;
use crate::public_plugins::{
    content_json,
    request_contract::{valid_panel_action, PluginPanelActionInvocation},
    share_macos::Document,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::public_plugins) struct Action {
    request_id: String,
    action: String,
    payload: Value,
    #[serde(default)]
    image_id: Option<String>,
}
pub(in crate::public_plugins) struct Permit {
    control: Arc<Control>,
    binding: std::sync::OnceLock<RuntimeDataBinding>,
}
impl Permit {
    pub(in crate::public_plugins) fn cancel(&self) {
        self.control.cancelled.store(true, Ordering::Release);
        if let Some(binding) = self.binding.get() {
            binding.revoke_admission();
        }
        self.control.changed.notify_all();
    }
    fn drain(&self) {
        self.cancel();
        let mut state = self.control.state.lock().unwrap();
        while state.started && !state.finished {
            state = self.control.changed.wait(state).unwrap();
        }
    }
}
struct Physical(Arc<Control>);
impl Drop for Physical {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().finished = true;
        self.0.changed.notify_all();
    }
}
impl LauncherRuntime {
    pub(in crate::public_plugins) fn panel_action(
        &self,
        doc: &Document,
        input: Action,
    ) -> Result<Value, &'static str> {
        let transport = self
            .transport
            .as_ref()
            .filter(|_| self.available())
            .ok_or("ExpiredPanelSession")?;
        if !valid_panel_action(&input.action)
            || !content_json::valid_json(&input.payload)
            || input
                .image_id
                .as_ref()
                .is_some_and(|id| id.is_empty() || id.len() > 512 || id.contains('\0'))
        {
            return Err("InvalidPanelRequestError");
        }
        let permit = Arc::new(Permit {
            control: Arc::default(),
            binding: Default::default(),
        });
        let ((plugin, generation, revision, theme), images) = {
            let mut panels = self
                .management
                .panels
                .lock()
                .map_err(|_| "ExpiredPanelSession")?;
            (
                panels.begin_action(doc, &input.request_id, &permit)?,
                panels.images(doc),
            )
        };
        if input
            .image_id
            .as_ref()
            .is_some_and(|id| images.as_ref().is_none_or(|current| !current.matches(id)))
        {
            return Err("PanelRequestCancelledError");
        }
        let number = NEXT_REQUEST
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| "ExpiredPanelSession")?
            + 1;
        let request = format!("public-request-{number:016x}");
        let deadline = Instant::now() + Duration::from_secs(30);
        let owner = Arc::new(());
        let receipt = self
            .management
            .open_panel_runtime(
                &plugin,
                generation,
                revision,
                owner.clone(),
                &request,
                deadline,
                || !permit.control.cancelled.load(Ordering::Acquire),
                |installed| {
                    if permit.control.cancelled.load(Ordering::Acquire) {
                        return Err(LifecycleError::Stale);
                    }
                    let binding = installed.binding();
                    permit
                        .binding
                        .set(binding.clone())
                        .map_err(|_| LifecycleError::Runtime)?;
                    let weak = Arc::downgrade(&permit);
                    if !binding.attach_service_retirement(Arc::new(move || {
                        if let Some(p) = weak.upgrade() {
                            p.cancel();
                        }
                    })) {
                        return Err(LifecycleError::Runtime);
                    }
                    let weak = Arc::downgrade(&permit);
                    Ok(Box::new(move || {
                        if let Some(p) = weak.upgrade() {
                            p.drain();
                        }
                        Ok(())
                    }))
                },
            )
            .map_err(|_| "ExpiredPanelSession")?;
        let run = || {
            let binding = receipt.binding();
            let image = if let Some(id) = input.image_id.as_ref() {
                let images = images.as_ref().ok_or("InvalidPanelRequestError")?;
                Some(
                    binding
                        .attach_image(&images.images, &images.owner, id)
                        .map_err(|_| "PanelRequestCancelledError")?,
                )
            } else {
                None
            };
            {
                let mut state = permit.control.state.lock().unwrap();
                if permit.control.cancelled.load(Ordering::Acquire) {
                    return Err("PanelRequestCancelledError");
                }
                state.started = true;
            }
            let _physical = Physical(permit.control.clone());
            let invocation = PluginPanelActionInvocation {
                api_version: 1,
                request_id: request.clone(),
                action: input.action,
                payload: input.payload,
                image,
                context: PluginInvocationEnvironment {
                    platform: PluginInvocationPlatform::Macos,
                    theme,
                    invoked_at: chrono::Utc::now()
                        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                },
            };
            let package = receipt.package().clone();
            let modules = package
                .runtime_modules()
                .map_err(|_| "InvalidPanelResponseError")?;
            let result = transport.panel(
                RuntimeInput {
                    invocation,
                    package,
                    modules,
                    binding: binding.clone(),
                    deadline,
                },
                Cancellation(permit.control.clone()),
            );
            if permit.control.cancelled.load(Ordering::Acquire) {
                return Err("PanelRequestCancelledError");
            }
            if Instant::now() >= deadline {
                return Err("PanelRequestTimeoutError");
            }
            let envelope: Value =
                serde_json::from_slice(&result.map_err(|_| "InvalidPanelResponseError")?.raw)
                    .map_err(|_| "InvalidPanelResponseError")?;
            if !content_json::valid_json(&envelope)
                || envelope.as_object().is_none_or(|o| o.len() != 2)
                || envelope.get("requestId").and_then(Value::as_str) != Some(&request)
            {
                return Err("InvalidPanelResponseError");
            }
            envelope
                .get("data")
                .cloned()
                .ok_or("InvalidPanelResponseError")
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
            .unwrap_or(Err("InvalidPanelResponseError"));
        // Drain the service before releasing the physical slot. A late result cannot
        // be published into another update or after the document is gone.
        let valid = !permit.control.cancelled.load(Ordering::Acquire)
            && self
                .management
                .panels
                .lock()
                .is_ok_and(|p| p.settled(doc, &input.request_id));
        self.management
            .close_runtime(&owner)
            .map_err(|_| "ExpiredPanelSession")?;
        if !valid {
            return Err("PanelRequestCancelledError");
        }
        result
    }
}
