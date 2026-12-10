//! A process result carries a request-bound proof of the exact native identity.
//! The registry retains the verified action and the launcher receives only its display data.
use super::{native, Process};
use crate::public_plugins::PluginRequestContext;
use ring::{hmac, rand::SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Descriptor {
    pub(crate) pid: u32,
    pub(crate) name: String,
    token: String,
}

fn signing_key() -> Result<&'static hmac::Key, &'static str> {
    static KEY: OnceLock<hmac::Key> = OnceLock::new();
    if let Some(key) = KEY.get() {
        return Ok(key);
    }
    let key =
        hmac::Key::generate(hmac::HMAC_SHA256, &SystemRandom::new()).map_err(|_| "unavailable")?;
    Ok(KEY.get_or_init(|| key))
}

fn instance((pid, name, path, target): &Process) -> String {
    let mut hash = Sha256::new();
    hash.update(pid.to_le_bytes());
    for part in native::birth(target) {
        hash.update(part.to_le_bytes());
    }
    hash.update(name.as_bytes());
    hash.update([0]);
    hash.update(path.as_deref().unwrap_or("").as_bytes());
    format!("{:x}", hash.finalize())
}

fn message(
    context: &PluginRequestContext,
    pid: u32,
    name: &str,
    instance: &str,
) -> Result<Vec<u8>, &'static str> {
    serde_json::to_vec(&(context, pid, name, instance)).map_err(|_| "unavailable")
}

impl Descriptor {
    pub(crate) fn verified(&self, context: &PluginRequestContext) -> bool {
        if self.token.len() != 128 || !self.token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        let (instance, encoded) = self.token.split_at(64);
        let mut tag = [0_u8; 32];
        for (i, byte) in tag.iter_mut().enumerate() {
            let Ok(value) = u8::from_str_radix(&encoded[i * 2..i * 2 + 2], 16) else {
                return false;
            };
            *byte = value;
        }
        let Ok(key) = signing_key() else { return false };
        let Ok(message) = message(context, self.pid, &self.name, instance) else {
            return false;
        };
        hmac::verify(key, &message, &tag).is_ok()
    }
}

pub(crate) fn list(context: &PluginRequestContext) -> Result<serde_json::Value, &'static str> {
    use std::fmt::Write;
    let key = signing_key()?;
    let mut rows = Vec::new();
    for process in native::list()? {
        let identity = instance(&process);
        let (pid, name, _, _) = process;
        let tag = hmac::sign(key, &message(context, pid, &name, &identity)?);
        let mut token = identity;
        for byte in tag.as_ref() {
            write!(&mut token, "{byte:02x}").map_err(|_| "unavailable")?;
        }
        rows.push(Descriptor { pid, name, token });
    }
    rows.sort_by_cached_key(|r| (r.name.to_lowercase(), r.pid));
    serde_json::to_value(rows).map_err(|_| "unavailable")
}

// Called only for an action already verified by the result parser and selected in the main launcher.
pub(crate) fn stop(
    target: &Descriptor,
    force: bool,
    admit: impl FnOnce() -> bool,
) -> Result<(), &'static str> {
    let process = native::list()?
        .into_iter()
        .find(|p| p.0 == target.pid)
        .ok_or("exited")?;
    if target.token.get(..64) != Some(&instance(&process)) {
        return Err("exited");
    }
    native::stop(process.3, force, admit)
}

pub(crate) fn outcome(
    stopped: Result<(), &'static str>,
    consumed: bool,
) -> crate::public_plugins::result_action::ResultActionOutcome {
    use crate::public_plugins::result_action::{
        ResultActionErrorCode as E, ResultActionOutcome as O,
    };
    match stopped {
        Ok(()) => O::ProcessTerminated,
        Err(error) => O::failed(
            match error {
                "exited" => E::ProcessExited,
                "denied" => E::ProcessDenied,
                "pending" => E::ProcessPending,
                "gracefulUnavailable" => E::GracefulUnavailable,
                _ => E::ActionUnavailable,
            },
            consumed,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_targets_are_bound_to_the_plugin_generation_request_and_display_fields() {
        let context = PluginRequestContext {
            plugin_id: "com.example.processes".into(),
            plugin_generation: 1,
            request_id: "public-request-0000000000000001".into(),
        };
        let rows: Vec<Descriptor> = serde_json::from_value(list(&context).unwrap()).unwrap();
        let first = rows.first().expect("a visible process");
        assert!(first.verified(&context));
        for other in [
            PluginRequestContext {
                plugin_id: "com.example.another".into(),
                ..context.clone()
            },
            PluginRequestContext {
                plugin_generation: 2,
                ..context.clone()
            },
            PluginRequestContext {
                request_id: "public-request-0000000000000002".into(),
                ..context.clone()
            },
        ] {
            assert!(!first.verified(&other));
        }
        let mut forged = first.clone();
        forged.name.push('!');
        assert!(!forged.verified(&context));
        forged = first.clone();
        forged.pid = 0;
        assert!(!forged.verified(&context));
        forged = first.clone();
        forged.token.replace_range(
            ..2,
            if first.token.starts_with("00") {
                "01"
            } else {
                "00"
            },
        );
        assert!(!forged.verified(&context));
    }
}
