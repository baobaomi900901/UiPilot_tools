//! Explicit host QA session. Its source can only be constructed for a new, private pasteboard.
//! No history writer, plugin dispatch, persistent grant, or general pasteboard entry point.
pub(super) use super::macos_history_image::{candidate, HistoryImage};
use super::{
    macos_observer::{
        AuthorizationRevision, CapturedEvent, ChangeCount, Content, MacClipboardObserver,
        ObservationLease, ReadBinding, Source, StartError,
    },
    preview::{encode_rgba_png_to, image_fingerprint},
};
use crate::macos_launcher_image::{CappedOutput, ImportError, INPUT};
use objc2::rc::Retained;
use objc2_app_kit::NSPasteboard;
use objc2_foundation::NSString;
use std::time::Duration;

struct NamedSource(Retained<NSPasteboard>);
impl Source for NamedSource {
    fn change_count(&self) -> Result<ChangeCount, ()> {
        Ok(ChangeCount(self.0.changeCount()))
    }
    fn read_content(&mut self) -> Content {
        let Some(items) = self.0.pasteboardItems() else {
            return Content::Unavailable;
        };
        if items.len() != 1 {
            return Content::Unsupported;
        }
        let item = items.objectAtIndex(0);
        let types = item.types();
        let png = NSString::from_str("public.png");
        if types.len() != 1 || types.objectAtIndex(0) != png {
            return Content::Unsupported;
        }
        let Some(data) = item.dataForType(&png) else {
            return Content::Unavailable;
        };
        if data.len() > INPUT {
            return Content::TooLarge;
        }
        candidate(&data.to_vec())
    }
}

// The dedicated board is still an AppKit object shared between threads.
// Its lifetime lease is also the single native access lock.
struct ObservedPngBoard {
    source: NamedSource,
    lifetime: crate::panel_effects::EffectLease,
}
impl Source for ObservedPngBoard {
    fn change_count(&self) -> Result<ChangeCount, ()> {
        self.lifetime.with_current(|| self.source.change_count()).unwrap_or(Err(()))
    }
    fn read_content(&mut self) -> Content {
        self.lifetime.with_current(|| self.source.read_content()).unwrap_or(Content::Unavailable)
    }
}

pub(crate) struct PrivatePngBoard {
    board: Retained<NSPasteboard>,
    pub(crate) before_copy_commit:
        std::sync::Arc<std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>>,
    pub(crate) baseline: std::sync::Arc<(std::sync::Mutex<u64>,std::sync::Condvar)>,
    pub(super) publication: std::sync::Arc<std::sync::Mutex<()>>,
    lease: Option<ObservationLease>,
    lifetime: crate::panel_effects::EffectLease,
}
impl PrivatePngBoard {
    pub(crate) fn new() -> Self {
        Self {
            board: NSPasteboard::pasteboardWithUniqueName(),
            baseline:Default::default(),
            publication: Default::default(),
            before_copy_commit: Default::default(),
            lease: None,
            lifetime: crate::panel_effects::EffectLease::new(),
        }
    }

    fn native_access(&self) -> impl Drop + '_ {
        self.lifetime.enter_for_fixture().expect("private board owner is alive")
    }
    pub(crate) fn destination(&self) -> super::macos_png_copy::Destination {
        super::macos_png_copy::Destination::from_owner(self)
    }
    pub(super) fn destination_parts(&self) -> (String, crate::panel_effects::EffectLease) {
        let _access = self.native_access();
        (self.board.name().to_string(), self.lifetime.clone())
    }
    pub(crate) fn has_single_copy_item(&self) -> bool {
        let _access = self.native_access();
        let Some(items) = self.board.pasteboardItems() else {
            return false;
        };
        if items.len() != 1 {
            return false;
        }
        let item = items.objectAtIndex(0);
        let mut types: Vec<_> = item.types().iter().map(|kind| kind.to_string()).collect();
        types.sort();
        types == ["com.uipilot.history-copy", "public.png", "public.tiff"]
    }
    pub(crate) fn suppressed_as_feedback(&self) -> bool {
        let _access = self.native_access();
        let mut source = NamedSource(NSPasteboard::pasteboardWithName(&self.board.name()));
        matches!(source.read_content(), Content::Unsupported)
    }
    pub(crate) fn copied_text(&self) -> Option<String> {
        let _access = self.native_access();
        self.board
            .stringForType(&NSString::from_str("public.utf8-plain-text"))
            .map(|v| v.to_string())
    }
    pub(crate) fn copied_png(&self) -> Option<Vec<u8>> {
        let _access = self.native_access();
        self.board
            .dataForType(&NSString::from_str("public.png"))
            .map(|data| data.to_vec())
    }
    pub(crate) fn appkit_reads_image(&self) -> bool {
        let _access = self.native_access();
        use objc2::AnyThread;
        objc2_app_kit::NSImage::initWithPasteboard(objc2_app_kit::NSImage::alloc(), &self.board)
            .is_some()
    }
    pub(crate) fn copied_files_match(&self,expected:&[(&std::path::Path,bool)])->bool {self.files_match(expected,false)}
    pub(crate) fn pasted_files_match(&self,expected:&[(&std::path::Path,bool)])->bool {self.files_match(expected,true)}
    fn files_match(&self, expected: &[(&std::path::Path, bool)], paste:bool) -> bool {
        let _access = self.native_access();
        use objc2::{runtime::AnyObject, ClassType};
        use objc2_app_kit::NSPasteboardURLReadingFileURLsOnlyKey;
        use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSURL};
        let Some(items) = self.board.pasteboardItems() else {
            return false;
        };
        if items.len() != expected.len()
            || !items.iter().all(|i| {
                let mut types: Vec<_> = i.types().iter().map(|t| t.to_string()).collect();
                types.sort();
                (if paste {types == ["com.uipilot.history-copy","org.uipilot.explicit-paste-receipt","public.file-url"]}else{types == ["com.uipilot.history-copy", "public.file-url"]})
                    && i.dataForType(&NSString::from_str("com.uipilot.history-copy"))
                        .is_some_and(|d| d.to_vec() == b"1")
            })
        {
            return false;
        }
        let yes = NSNumber::numberWithBool(true);
        // SAFETY: request only NSURL instances with the documented NSNumber file-only option.
        let urls = unsafe {
            let options = NSDictionary::<NSString, AnyObject>::from_slices(
                &[NSPasteboardURLReadingFileURLsOnlyKey],
                &[&yes],
            );
            self.board.readObjectsForClasses_options(
                &NSArray::from_slice(&[NSURL::class()]),
                Some(&options),
            )
        };
        urls.is_some_and(|urls| {
            urls.len() == expected.len()
                && urls.iter().zip(expected).all(|(obj, (path, dir))| {
                    obj.downcast_ref::<NSURL>().is_some_and(|u| {
                        u.isFileURL()
                            && u.hasDirectoryPath() == *dir
                            && u.path()
                                .is_some_and(|p| std::path::Path::new(&p.to_string()) == *path)
                    })
                })
        })
    }
    pub(super) fn read_files(
        &self,
        expected: isize,
    ) -> Result<Vec<String>, super::macos_store::StoreError> {
        let _access = self.native_access();
        super::macos_file_list::read_offer(&self.board, expected)
    }
    pub(crate) fn replace_fixture_files(&self, paths: &[&std::path::Path]) -> bool {
        let _access = self.native_access();
        use objc2::runtime::ProtocolObject;
        use objc2_app_kit::NSPasteboardWriting;
        use objc2_foundation::{NSArray, NSURL};
        let urls: Vec<_> = paths
            .iter()
            .map(|path| NSURL::fileURLWithPath(&NSString::from_str(path.to_str().unwrap())))
            .collect();
        let objects: Vec<&ProtocolObject<dyn NSPasteboardWriting>> = urls
            .iter()
            .map(|u| ProtocolObject::from_ref(&**u))
            .collect();
        let _publication = self.publication.lock().unwrap();
        self.board.clearContents();
        self.board.writeObjects(&NSArray::from_slice(&objects))
    }
    pub(crate) fn count(&self) -> isize {
        let _access = self.native_access();
        self.board.changeCount()
    }

    pub(crate) fn replace_fixture_text(&self, text: &str) -> bool {
        let _access = self.native_access();
        let _publication = self.publication.lock().unwrap();
        self.board.clearContents();
        self.board.setString_forType(
            &NSString::from_str(text),
            &NSString::from_str("public.utf8-plain-text"),
        )
    }

    pub(crate) fn replace_fixture_image_formats(
        &self,
        png: Option<&[u8]>,
        tiff: bool,
        marker: bool,
    ) -> bool {
        self.replace_image_offer(png, tiff.then_some(b"opaque alternate".as_slice()), marker)
    }
    pub(crate) fn replace_fixture_tiff(&self, tiff: &[u8], png: Option<&[u8]>) -> bool {
        self.replace_image_offer(png, Some(tiff), false)
    }
    fn replace_image_offer(&self, png: Option<&[u8]>, tiff: Option<&[u8]>, marker: bool) -> bool {
        let _access = self.native_access();
        use objc2::runtime::ProtocolObject;
        use objc2_app_kit::{NSPasteboardItem, NSPasteboardWriting};
        use objc2_foundation::{NSArray, NSData};
        let item = NSPasteboardItem::new();
        let put = |kind: &str, bytes: &[u8]| {
            item.setData_forType(&NSData::with_bytes(bytes), &NSString::from_str(kind))
        };
        if png.is_some_and(|data| !put("public.png", data))
            || tiff.is_some_and(|data| !put("public.tiff", data))
            || (marker && !put("com.uipilot.history-copy", b"1"))
        {
            return false;
        }
        let writer: &ProtocolObject<dyn NSPasteboardWriting> = ProtocolObject::from_ref(&*item);
        let _publication = self.publication.lock().unwrap();
        self.board.clearContents();
        self.board.writeObjects(&NSArray::from_slice(&[writer]))
    }
    pub(crate) fn replace_fixture_png(&self, bytes: &[u8]) -> bool {
        let _access = self.native_access();
        if bytes.len() > INPUT {
            return false;
        }
        self.board.clearContents();
        self.board.setData_forType(
            Some(&objc2_foundation::NSData::with_bytes(bytes)),
            &NSString::from_str("public.png"),
        )
    }

    /// Explicit grant for this synthetic board only. Stop the returned observer to revoke it.
    pub(super) fn observe(
        &mut self,
        deliver: impl FnMut(CapturedEvent<()>) + Send + 'static,
    ) -> Result<MacClipboardObserver, StartError> {
        self.observe_bound((), deliver)
    }
    pub(super) fn observe_bound<C: Clone + Send + 'static>(
        &mut self,
        binding: C,
        mut deliver: impl FnMut(CapturedEvent<C>) + Send + 'static,
    ) -> Result<MacClipboardObserver, StartError> {
        if self.lease.as_ref().is_some_and(ObservationLease::is_active) {
            return Err(StartError::Unavailable);
        }
        let (name, lifetime) = self.destination_parts();
        let revision = AuthorizationRevision::new();
        let observer = MacClipboardObserver::start_with_binding(
            move || {
                let source = lifetime.with_current(|| {
                    NamedSource(NSPasteboard::pasteboardWithName(&NSString::from_str(&name)))
                }).ok_or(StartError::Unavailable)?;
                Ok(ObservedPngBoard { source, lifetime })
            },
            Duration::from_millis(250),
            move || {
                Ok(ReadBinding::new(
                    revision.clone(),
                    Some((binding.clone(), ())),
                ))
            },
            || {
                time::OffsetDateTime::now_utc()
                    .format(&time::format_description::well_known::Rfc3339)
                    .map_err(|_| ())
            },
            move |result| {
                if let Ok(event) = result {
                    deliver(event)
                }
            },
        )?;
        self.lease = Some(observer.lease());
        Ok(observer)
    }
}
impl Drop for PrivatePngBoard {
    fn drop(&mut self) {
        self.lifetime.revoke();
        if let Some(lease) = self.lease.take() {
            lease.request_stop()
        }
        // SAFETY: this wrapper owns only a newly created unique pasteboard.
        unsafe {
            let _: () = objc2::msg_send![&*self.board, releaseGlobally];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::macos_observer::{ReadOutcome, StopOutcome};
    use super::*;
    use objc2_foundation::NSData;
    use std::{io::Cursor, sync::mpsc};

    #[cfg(not(feature = "macos-plugin-runtime-acceptance"))]
    #[test]
    #[ignore = "default native reader on a unique AppKit pasteboard"]
    fn tiff_default_native_history_reader_keeps_text_only_contract() {
        let board = PrivatePngBoard::new();
        assert!(board.replace_fixture_tiff(
            include_bytes!("../../../tests/fixtures/macos-history-tiff/appkit-sample.tiff"),
            None
        ));
        let mut source =
            crate::clipboard_history::macos_observer::NativeSource(board.board.clone());
        assert!(matches!(source.read_content(), Content::Unsupported));
    }

    fn png() -> Vec<u8> {
        let rgba = image::RgbaImage::from_fn(512, 2, |x, _| {
            image::Rgba([x as u8, 4, 3, (x % 3 * 127) as u8])
        });
        let mut bytes = Cursor::new(Vec::new());
        rgba.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn windows_history_pixels_fingerprint_and_thumbnail_keep_alpha() {
        let Content::Png(image) = candidate(&png()) else {
            panic!("missing candidate")
        };
        let expected = image::RgbaImage::from_fn(512, 2, |x, _| {
            image::Rgba([x as u8, 4, 3, (x % 3 * 127) as u8])
        });
        assert_eq!(image.fingerprint, image_fingerprint(512, 2, &expected));
        assert_eq!(
            image::load_from_memory(&image.prepared.png)
                .unwrap()
                .into_rgba8(),
            expected
        );
        let preview =
            super::super::preview::decode_data_url_for_test(&image.prepared.thumbnail_data_url);
        let pixels = image::load_from_memory(&preview).unwrap().into_rgba8();
        assert_eq!(pixels.dimensions(), (256, 1));
        for x in 0..256 {
            assert_eq!(pixels.get_pixel(x, 0), expected.get_pixel(x * 2, 0));
        }
        assert!(matches!(
            candidate(&[0xff, 0xd8, 0xff]),
            Content::Unavailable
        ));
        assert!(matches!(candidate(&vec![0; INPUT + 1]), Content::TooLarge));
    }

    #[test]
    fn normalized_png_limit_includes_final_chunk() {
        let rgba = [1, 2, 3, 0];
        let mut reference = Vec::new();
        encode_rgba_png_to(&mut reference, 1, 1, &rgba).unwrap();
        let mut at_limit = CappedOutput::new(reference.len());
        encode_rgba_png_to(&mut at_limit, 1, 1, &rgba).unwrap();
        assert_eq!(at_limit.finish().unwrap(), reference);
        let mut below = CappedOutput::new(reference.len() - 1);
        assert!(encode_rgba_png_to(&mut below, 1, 1, &rgba).is_err());
        assert_eq!(below.finish(), Err(ImportError::TooLarge));
    }

    #[test]
    fn changed_count_discards_decoded_candidate() {
        struct Changing(std::cell::Cell<isize>);
        impl Source for Changing {
            fn change_count(&self) -> Result<ChangeCount, ()> {
                Ok(ChangeCount(self.0.get()))
            }
            fn read_content(&mut self) -> Content {
                let value = candidate(&png());
                self.0.set(1);
                value
            }
        }
        assert!(matches!(
            super::super::macos_observer::sample(&mut Changing(0.into()), ChangeCount(0)),
            ReadOutcome::ChangedDuringRead
        ));
    }

    #[test]
    #[ignore = "requires pasteboard service; creates only a private unique named board"]
    fn private_board_session_rejects_mixed_and_retires_queued_png() {
        objc2::rc::autoreleasepool(|_| {
            let mut board = PrivatePngBoard::new();
            let kind = NSString::from_str("public.utf8-plain-text");
            assert!(board.replace_fixture_png(&png()));
            assert!(board
                .board
                .setData_forType(Some(&NSData::with_bytes(b"x")), &kind));
            let mut source = NamedSource(NSPasteboard::pasteboardWithName(&board.board.name()));
            assert!(matches!(source.read_content(), Content::Unsupported));

            let (tx, rx) = mpsc::channel();
            let observer = board.observe(move |event| tx.send(event).unwrap()).unwrap();
            assert!(board.replace_fixture_png(&png()));
            let event = rx.recv_timeout(Duration::from_secs(4)).unwrap();
            assert_eq!(
                event.with_current(|o, _, _| matches!(o, ReadOutcome::Png(_))),
                Some(true)
            );
            assert!(board.replace_fixture_png(&png()));
            let queued = rx.recv_timeout(Duration::from_secs(4)).unwrap();
            assert_eq!(observer.stop(), StopOutcome::Stopped);
            assert_eq!(queued.with_current(|_, _, _| true), None);
        });
    }
}
