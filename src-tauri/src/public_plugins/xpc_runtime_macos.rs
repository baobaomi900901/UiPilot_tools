//! Explicit signed acceptance transport; never selected by the default build.
use super::*;
use serde_json::json;
use std::ffi::c_void;

pub(super) struct SignedAcceptance;

extern "C" fn cancelled(owner: *const c_void) -> bool {
    // Native calls this only while run() owns the borrowed Cancellation.
    unsafe { &*owner.cast::<Cancellation>() }.is_cancelled()
}

unsafe extern "C" {
    fn uipilot_runtime_submit(
        bytes: *const u8,
        count: usize,
        budget_ms: u32,
        cancelled: extern "C" fn(*const c_void) -> bool,
        owner: *const c_void,
        output: *mut u8,
        capacity: usize,
    ) -> usize;
}

impl RuntimeTransport for SignedAcceptance {
    fn run(&self, input: RuntimeInput, cancel: Cancellation) -> Result<TerminalResult, Error> {
        let remaining = || {
            input
                .deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(30_000) as u32
        };
        if cancel.is_cancelled() || remaining() == 0 {
            return Err(Error::Unavailable);
        }
        let owner = input.binding.context();
        let frame = serde_json::to_vec(&json!({
            "version":1, "owner":owner, "invocation":input.invocation, "graph":input.modules,
            "remainingMs":remaining(),
        }))
        .map_err(|_| Error::Unavailable)?;
        if frame.len() > super::super::runtime_modules::MAX_MODULE_INIT_BYTES {
            return Err(Error::Unavailable);
        }
        let mut output = vec![0; 65536];
        let count = unsafe {
            uipilot_runtime_submit(
                frame.as_ptr(),
                frame.len(),
                remaining(),
                cancelled,
                (&cancel as *const Cancellation).cast(),
                output.as_mut_ptr(),
                output.len(),
            )
        };
        if count == 0 || count > output.len() || cancel.is_cancelled() || remaining() == 0 {
            return Err(Error::Unavailable);
        }
        output.truncate(count);
        Ok(TerminalResult { raw: output })
    }
}
