//! One installed SDK value can occupy the entire JSON storage quota. The
//! additional space covers the fixed context, operation, key and reply fields.
pub(crate) const STORAGE_BYTES: usize = 5 * 1024 * 1024;
pub(crate) const CONTROL_FRAME: usize = 4096;
pub(crate) const VALUE_FRAME: usize = STORAGE_BYTES + CONTROL_FRAME;
