//! Per-document storage framing. Only an entire reassembled operation reaches
//! the existing Panel/Window storage scope. No chunk mutates plugin storage.
use crate::public_plugins::storage_document::limits::VALUE_FRAME;
use base64::{engine::general_purpose::STANDARD, Engine};

const CHUNK: usize = 24 * 1024;
const INLINE_REPLY: usize = 8192;

#[derive(Default)]
pub(super) struct Transfers {
    sequence: u32,
    active: Option<Transfer>,
}

enum Transfer {
    Upload { total: usize, value: Vec<u8> },
    Download { next: usize, value: String },
}

impl Transfers {
    fn start(&mut self, transfer: Transfer) -> Option<u32> {
        if self.active.is_some() {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        self.active = Some(transfer);
        Some(self.sequence)
    }

    fn ticket(&self, input: &str) -> Option<()> {
        (self.active.is_some() && self.sequence.to_string() == input).then_some(())
    }

    fn reply(&mut self, reply: String) -> Option<String> {
        if reply.len() > VALUE_FRAME {
            return None;
        }
        if reply.len() <= INLINE_REPLY {
            return Some(reply);
        }
        let bytes = reply.len();
        let ticket = self.start(Transfer::Download {
            next: 0,
            value: reply,
        })?;
        Some(serde_json::json!({"storageTransfer":ticket,"bytes":bytes}).to_string())
    }

    pub(super) fn handle(
        &mut self,
        body: &str,
        storage: impl FnOnce(&[u8]) -> Option<String>,
    ) -> Option<String> {
        let (method, input) = body.split_once('\n')?;
        match method {
            "storage" if self.active.is_none() && input.len() <= 4000 => {
                self.reply(storage(input.as_bytes())?)
            }
            "storage.begin" => {
                let total = input.parse::<usize>().ok()?;
                if !(4001..=VALUE_FRAME).contains(&total) {
                    return None;
                }
                self.start(Transfer::Upload {
                    total,
                    value: Vec::new(),
                })
                .map(|id| id.to_string())
            }
            "storage.chunk" => {
                let (ticket, chunk) = input.split_once('\n')?;
                self.ticket(ticket)?;
                let (at, bytes) = chunk.split_once('\n')?;
                let Transfer::Upload { total, value } = self.active.as_mut()? else {
                    return None;
                };
                let wanted = CHUNK.min(*total - value.len());
                if wanted == 0
                    || at != value.len().to_string()
                    || bytes.len() != wanted.div_ceil(3) * 4
                {
                    return None;
                }
                let chunk = STANDARD.decode(bytes).ok()?;
                if chunk.len() != wanted {
                    return None;
                }
                value.extend_from_slice(&chunk);
                Some("null".into())
            }
            "storage.commit" => {
                self.ticket(input)?;
                let Transfer::Upload { total, value } = self.active.take()? else {
                    return None;
                };
                if value.len() != total {
                    return None;
                }
                // Both endpoints deserialize and authorize their original operation here.
                // The Window envelope also carries its host-issued request ID.
                self.reply(storage(&value)?)
            }
            "storage.read" => {
                let (ticket, offset) = input.split_once('\n')?;
                self.ticket(ticket)?;
                let Transfer::Download { next, value } = self.active.as_mut()? else {
                    return None;
                };
                if offset != next.to_string() {
                    return None;
                }
                let end = (*next + CHUNK).min(value.len());
                let reply = STANDARD.encode(&value.as_bytes()[*next..end]);
                *next = end;
                if end == value.len() {
                    self.active = None;
                }
                Some(reply)
            }
            "storage.abort" => {
                self.ticket(input)?;
                self.active = None;
                Some("null".into())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_storage(_: &[u8]) -> Option<String> {
        panic!("a partial, expired, or unrelated request must never reach storage")
    }

    #[test]
    fn scoped_packets_cannot_dispatch_another_sdk_operation_or_commit_a_partial_value() {
        let mut port = Transfers::default();
        let size = CHUNK + 17;
        assert!(port.handle("action\n{}", no_storage).is_none());
        assert!(port
            .handle(&format!("storage.begin\n{}", VALUE_FRAME + 1), no_storage)
            .is_none());
        let id = port
            .handle(&format!("storage.begin\n{size}"), no_storage)
            .unwrap();
        assert!(port.handle("storage.begin\n5000", no_storage).is_none());
        let chunk = STANDARD.encode(vec![b'x'; CHUNK]);
        assert!(port
            .handle(&format!("storage.chunk\n0\n0\n{chunk}"), no_storage)
            .is_none());
        assert!(port
            .handle(&format!("storage.chunk\n{id}\n1\n{chunk}"), no_storage)
            .is_none());
        assert_eq!(
            port.handle(&format!("storage.chunk\n{id}\n0\n{chunk}"), no_storage)
                .as_deref(),
            Some("null")
        );
        assert!(port
            .handle(&format!("storage.commit\n{id}"), no_storage)
            .is_none());
        let retry = port.handle("storage.begin\n5000", no_storage).unwrap();
        assert_ne!(retry, id);
        assert!(port
            .handle(&format!("storage.abort\n{id}"), no_storage)
            .is_none());
        assert!(port
            .handle(&format!("storage.abort\n{retry}"), no_storage)
            .is_some());
    }

    #[test]
    fn downloads_are_bounded_sequential_and_owned_by_the_current_document() {
        let mut original = Transfers::default();
        let mut reopened = Transfers::default();
        let value = "🙂".repeat(CHUNK);
        let header: serde_json::Value = serde_json::from_str(
            &original
                .handle("storage\n{}", |_| Some(value.clone()))
                .unwrap(),
        )
        .unwrap();
        let id = header["storageTransfer"].as_u64().unwrap();
        assert_eq!(header["bytes"].as_u64(), Some(value.len() as u64));
        let read = |at| format!("storage.read\n{id}\n{at}");
        assert!(reopened.handle(&read(0), no_storage).is_none());
        assert!(original.handle(&read(1), no_storage).is_none());
        let mut collected = Vec::new();
        while collected.len() < value.len() {
            let start = collected.len();
            let bytes = original.handle(&read(start), no_storage).unwrap();
            assert!(bytes.len() <= CHUNK.div_ceil(3) * 4);
            collected.extend_from_slice(&STANDARD.decode(bytes).unwrap());
            assert!(original.handle(&read(start), no_storage).is_none());
        }
        assert_eq!(collected, value.as_bytes());
        assert!(original
            .handle("storage\n{}", |_| Some("x".repeat(VALUE_FRAME + 1)))
            .is_none());
    }
}
