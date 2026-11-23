//! One installed SDK value can occupy the entire JSON storage quota. The
//! additional space covers the fixed context, operation, key and reply fields.
pub(crate) const STORAGE_BYTES: usize = 5 * 1024 * 1024;
pub(crate) const CONTROL_FRAME: usize = 4096;
pub(crate) const VALUE_FRAME: usize = STORAGE_BYTES + CONTROL_FRAME;
// JSON encoding can expand one UTF-8 control byte into six ASCII bytes.
pub(crate) const NETWORK_REQUEST_FRAME: usize = 6 * (64 + 16 + 2) * 1024 + CONTROL_FRAME;
pub(crate) const NETWORK_REPLY_FRAME: usize = 6 * (1024 + 32) * 1024 + CONTROL_FRAME;
