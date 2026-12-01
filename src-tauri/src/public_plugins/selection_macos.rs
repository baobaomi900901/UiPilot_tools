//! One explicit capture, tied to the external focused AX target and installed
//! translation Panel. Only a trusted native action may construct this request.
use super::*;
use crate::public_plugins::webview_audio_guard::{WebViewGuardAuthority, WebViewGuardHandle};
use std::ffi::c_void;
use std::ptr::NonNull;

pub(in crate::public_plugins) trait Target {
    fn current(&self) -> bool;
    fn text(&self) -> Result<String, &'static str>;
}
pub(in crate::public_plugins) struct AxTarget(NonNull<c_void>);
// The retained object holds NSRunningApplication and immutable AX references.
// It moves once to the worker and is never accessed concurrently.
unsafe impl Send for AxTarget {}
extern "C" {
    fn uipilot_selection_bind() -> *mut c_void;
    fn uipilot_selection_release(target: *mut c_void);
    fn uipilot_selection_current(target: *mut c_void) -> bool;
    fn uipilot_selection_read(target: *mut c_void, bytes: *mut u8, len: usize) -> i32;
}
impl AxTarget {
    pub(in crate::public_plugins) fn bind() -> Option<Self> {
        NonNull::new(unsafe { uipilot_selection_bind() }).map(Self)
    }
}
impl Target for AxTarget {
    fn current(&self) -> bool {
        unsafe { uipilot_selection_current(self.0.as_ptr()) }
    }
    fn text(&self) -> Result<String, &'static str> {
        let mut bytes = [0; 8192];
        let len =
            unsafe { uipilot_selection_read(self.0.as_ptr(), bytes.as_mut_ptr(), bytes.len()) };
        match len {
            -5 => Err("selection_timeout"),
            -4 => Err("selection_invalid"),
            -3 => Err("selection_too_long"),
            -2 => Err("selection_target_changed"),
            0 => Err("selection_empty"),
            1..=8192 => std::str::from_utf8(&bytes[..len as usize])
                .map(str::to_owned)
                .map_err(|_| "selection_invalid"),
            _ => Err("selection_unsupported"),
        }
    }
}
impl Drop for AxTarget {
    fn drop(&mut self) {
        unsafe { uipilot_selection_release(self.0.as_ptr()) };
    }
}

pub(in crate::public_plugins) struct Initialization {
    root: std::path::PathBuf,
    epoch: ManagementEpoch,
    intent: Arc<()>,
    revision: u64,
    context: super::super::PluginRequestContext,
    theme: InvocationTheme,
    invoked_at: String,
    input: String,
    data: serde_json::Value,
}
pub(in crate::public_plugins) struct Capture<T> {
    root: std::path::PathBuf,
    epoch: ManagementEpoch,
    intent: Arc<()>,
    revision: u64,
    target: T,
}
#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
impl LauncherRuntime {
    pub(crate) fn selection_permission(&self, root: &Path) -> Option<(u64, String, ManagementEpoch)> {
        if !self.available() { return None; }
        #[cfg(all(feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")))]
        if !self.signed_surfaces().is_some_and(|roles| roles & 1 != 0) { return None; }
        let epoch = self.management.epoch().ok()?;
        let revision = self.management.selection_revision(root, &epoch).ok()?;
        let command = self.management.launcher_panel_command(root, &epoch, "com.uipilot.translate", "default").ok()??;
        (revision == command.revision).then_some((revision, command.name, epoch))
    }
}

#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
pub(crate) fn ax_trusted() -> bool {
    extern "C" { fn AXIsProcessTrusted() -> bool; }
    unsafe { AXIsProcessTrusted() }
}

#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
pub(crate) struct ForegroundSelection(AxTarget);
#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
impl ForegroundSelection {
    pub(crate) fn current(&self)->bool { self.0.current() }
    pub(crate) fn read(&self)->Option<String> {
        let text=self.0.text().ok()?;
        (self.current() && !text.trim().is_empty() && !text.contains('\0')).then_some(text)
    }
}
#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
pub(crate) fn bind_foreground() -> Option<ForegroundSelection> {
    AxTarget::bind().map(ForegroundSelection)
}

impl LauncherRuntime {
    pub(super) fn expire_selection(&self) {
        *self.selection.lock().unwrap() = Arc::new(());
    }
    pub(super) fn selection_current(&self, owner: &Arc<()>) -> bool {
        self.selection
            .lock()
            .is_ok_and(|current| Arc::ptr_eq(&current, owner))
    }
    pub(in crate::public_plugins) fn begin_selection<T: Target>(
        &self,
        root: &Path,
        bind: impl FnOnce() -> Option<T>,
    ) -> Result<Capture<T>, &'static str> {
        if !self.available() {
            return Err("selection_unsupported");
        }
        let epoch = self.management.epoch().map_err(|_| "selection_cancelled")?;
        let intent = Arc::new(());
        *self.selection.lock().map_err(|_| "selection_cancelled")? = intent.clone();
        let revision = self
            .management
            .selection_revision(root, &epoch)
            .map_err(|_| "selection_unauthorized")?;
        let current =
            || self.selection_current(&intent) && self.management.runtime_epoch_current(&epoch);
        if !current() {
            return Err("selection_cancelled");
        }
        let target = bind().ok_or("selection_unsupported")?;
        Ok(Capture {
            root: root.into(),
            epoch,
            intent,
            revision,
            target,
        })
    }
    pub(in crate::public_plugins) fn finish_selection<T: Target>(
        &self,
        capture: Capture<T>,
        theme: InvocationTheme,
    ) -> Result<Initialization, &'static str> {
        let Capture {
            root,
            epoch,
            intent,
            revision,
            target,
        } = capture;
        let root = root.as_path();
        let current =
            || self.selection_current(&intent) && self.management.runtime_epoch_current(&epoch);
        if !target.current() || !current() {
            return Err("selection_target_changed");
        }
        if self.management.selection_revision(root, &epoch).ok() != Some(revision) {
            return Err("selection_unauthorized");
        }
        let text = target.text()?;
        if text.contains('\0') {
            return Err("selection_invalid");
        }
        if text.len() > 8192 {
            return Err("selection_too_long");
        }
        if text.trim().is_empty() {
            return Err("selection_empty");
        }
        if !target.current() || !current() {
            return Err("selection_target_changed");
        }
        let (context, revision, invoked_at, data) = self
            .run_content_command(
                root,
                &epoch,
                panel::CommandDocument::Selection(&intent, revision),
                &text,
                theme,
            )
            .ok_or("selection_cancelled")?;
        if !current() || !target.current() {
            return Err("selection_target_changed");
        }
        Ok(Initialization {
            root: root.into(),
            epoch,
            intent,
            revision,
            context,
            theme,
            invoked_at,
            input: text,
            data,
        })
    }
    pub(in crate::public_plugins) fn attach_selected_translation(
        &self,
        init: Initialization,
        session: u64,
        authority: Arc<WebViewGuardAuthority>,
        guard: WebViewGuardHandle,
    ) -> Option<super::super::share_macos::Document> {
        if session == 0 {
            return None;
        }
        self.management
            .with_selected_panel(
                &init.root,
                &init.epoch,
                &init.context,
                init.revision,
                session,
                |panels, content| {
                    let intent = self.selection.lock().ok()?;
                    if !Arc::ptr_eq(&intent, &init.intent) {
                        return None;
                    }
                    let doc = panels.attach(
                        content,
                        session,
                        init.context.plugin_generation,
                        init.revision,
                        authority,
                        guard,
                    )?;
                    if !panels.queue_update(
                        &doc,
                        &init.context,
                        init.input,
                        init.theme,
                        init.invoked_at,
                        init.data,
                    ) {
                        panels.close_document(&doc);
                        return None;
                    }
                    Some(doc)
                },
            )
            .ok()
    }
}

#[cfg(all(test, feature = "macos-plugin-runtime-acceptance"))]
mod tests {
    use super::super::super::{
        manifest::{PublicPlatform, PublicPluginHost},
        package_macos::PanelContent,
        webview_audio_guard::{
            complete_bootstrap, NativeNavigation, WebViewGuardError, WebViewGuardOwner,
        },
        PluginTestDirectory,
    };
    use super::*;
    use std::cell::Cell;

    struct Selected<'a> {
        text: &'a str,
        changed: bool,
        current: Cell<bool>,
        read: Cell<bool>,
    }
    impl Target for Selected<'_> {
        fn current(&self) -> bool {
            self.current.get()
        }
        fn text(&self) -> Result<String, &'static str> {
            assert!(!self.read.replace(true));
            if self.changed {
                self.current.set(false);
            }
            Ok(self.text.to_owned())
        }
    }
    fn target(text: &str, changed: bool) -> Selected<'_> {
        Selected {
            text,
            changed,
            current: Cell::new(true),
            read: Cell::new(false),
        }
    }

    #[test]
    fn explicit_capture_delivers_the_original_text_to_translation_and_drops_stale_targets() {
        struct Navigation;
        impl NativeNavigation for Navigation {
            fn navigate(&mut self) -> Result<(), WebViewGuardError> {
                Ok(())
            }
        }
        let temp = PluginTestDirectory::new();
        let host = Arc::new(ManagementState::default());
        let runtime = LauncherRuntime::local_service(host.clone());
        assert!(runtime
            .begin_selection::<Selected>(temp.root(), || panic!("unauthorized capture"))
            .is_err());
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/public-plugins/com.uipilot.translate/package")
            .canonicalize()
            .unwrap();
        let pkg = PanelContent::released_fixture(
            &dir,
            false,
            &PublicPluginHost::current(PublicPlatform::Windows),
        )
        .unwrap();
        host.with(temp.root(), |m| {
            m.seed_candidate_panel(pkg);
            Ok(())
        })
        .unwrap();
        let capture = |text, changed| {
            runtime
                .begin_selection(temp.root(), || Some(target(text, changed)))
                .unwrap()
        };
        let theme = InvocationTheme::Dark;
        assert_eq!(
            runtime
                .finish_selection(capture("new owner", true), theme)
                .err(),
            Some("selection_target_changed")
        );
        assert_eq!(
            runtime.finish_selection(capture(" \n", false), theme).err(),
            Some("selection_empty")
        );
        assert_eq!(
            runtime
                .finish_selection(capture("a\0b", false), theme)
                .err(),
            Some("selection_invalid")
        );
        let oversized = "界".repeat(2731);
        assert_eq!(
            runtime
                .finish_selection(capture(&oversized, false), theme)
                .err(),
            Some("selection_too_long")
        );
        let stale = capture("old", false);
        let explicit = capture("  一\n🙂  ", false);
        assert!(runtime.finish_selection(stale, theme).is_err());
        let init = runtime.finish_selection(explicit, theme).unwrap();
        let authority = Arc::new(WebViewGuardAuthority::default());
        let guard = authority
            .issue(WebViewGuardOwner::Content {
                label: "selection".into(),
                plugin_id: "com.uipilot.translate".into(),
                session_generation: 3,
            })
            .unwrap();
        complete_bootstrap(&authority, &guard, &mut Navigation).unwrap();
        let doc = runtime
            .attach_selected_translation(init, 3, authority, guard)
            .unwrap();
        let mut panels = host.panels.lock().unwrap();
        assert!(panels.ready(&doc));
        let update = panels.take_update(&doc).unwrap();
        assert_eq!(update.input, "  一\n🙂  ");
        assert_eq!(update.data["text"], update.input);
    }
}
