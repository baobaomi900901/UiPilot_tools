use super::*;
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr::NonNull;

extern "C" {
    fn uipilot_speech_voices(
        ctx: *mut c_void,
        visit: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char),
    ) -> bool;
    fn uipilot_speech_start(id: *const c_char, text: *const u8, size: usize) -> *mut c_void;
    fn uipilot_speech_finished(handle: *mut c_void) -> i32;
    fn uipilot_speech_stop(handle: *mut c_void) -> bool;
}
pub(crate) struct NativeSpeech(Option<NonNull<c_void>>);
impl NativeSpeech {
    pub(crate) fn new() -> Self {
        Self(None)
    }
}
impl SpeechDriver for NativeSpeech {
    fn voices(&mut self) -> Result<Vec<SpeechVoice>, EffectError> {
        unsafe extern "C" fn visit(
            ctx: *mut c_void,
            id: *const c_char,
            name: *const c_char,
            locale: *const c_char,
        ) {
            if id.is_null() || name.is_null() || locale.is_null() {
                return;
            }
            let voices = unsafe { &mut *ctx.cast::<Vec<SpeechVoice>>() };
            let value = |s| unsafe { CStr::from_ptr(s) }.to_str().ok();
            if let (Some(id), Some(name), Some(language)) = (
                value(id),
                value(name),
                value(locale).and_then(language_from_locale),
            ) {
                if voices.len() < 1024 && id.len() <= 512 && name.len() <= 512 {
                    voices.push(SpeechVoice {
                        id: id.into(),
                        name: name.into(),
                        language,
                    });
                }
            }
        }
        let mut voices: Vec<SpeechVoice> = Vec::new();
        if !unsafe { uipilot_speech_voices((&mut voices as *mut Vec<SpeechVoice>).cast(), visit) } {
            return Err(EffectError::SpeechUnavailable);
        }
        voices.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(voices)
    }
    fn start(&mut self, text: &str, language: SpeechLanguage) -> Result<u32, EffectError> {
        let voice = self
            .voices()?
            .into_iter()
            .find(|v| v.language == language)
            .ok_or(EffectError::SpeechVoiceUnavailable)?;
        let id = CString::new(voice.id).map_err(|_| EffectError::SpeechUnavailable)?;
        self.stop()?;
        self.0 =
            NonNull::new(unsafe { uipilot_speech_start(id.as_ptr(), text.as_ptr(), text.len()) });
        self.0.map(|_| 1).ok_or(EffectError::SpeechFailed)
    }
    fn stop(&mut self) -> Result<(), EffectError> {
        if let Some(handle) = self.0 {
            if !unsafe { uipilot_speech_stop(handle.as_ptr()) } {
                return Err(EffectError::SpeechFailed);
            }
            self.0 = None;
        }
        Ok(())
    }
    fn finished(&mut self, _: u32) -> Result<bool, EffectError> {
        let handle=self.0.ok_or(EffectError::SpeechFailed)?;
        match unsafe {uipilot_speech_finished(handle.as_ptr())} {
            0=>Ok(false),1=>Ok(true),_=>Err(EffectError::SpeechFailed)
        }
    }
}
impl Drop for NativeSpeech {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
