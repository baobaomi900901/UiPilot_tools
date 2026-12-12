//! Host-reserved launch names shared by inventory validation and dispatch.
pub(super) fn host_command_names() -> impl Iterator<Item = &'static str> {
    [
        #[cfg(target_os = "macos")]
        "ocr",
        #[cfg(target_os = "macos")]
        "translate",
        "find",
        "kill",
        "settings",
        "plugins",
        "screenshot",
        "quicklinks",
        "web-search",
    ]
    .into_iter()
}
