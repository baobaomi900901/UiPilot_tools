//! The host-only backend for verified ad-hoc builds.
use super::{Address, Error, Result, HOST_SERVICE};
use core_foundation::{
    base::{CFType, TCFType},
    dictionary::{CFDictionary, CFDictionaryRef},
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use security_framework_sys::{
    base::SecKeychainRef,
    code_signing::{kSecCSNoNetworkAccess, SecCodeCheckValidity, SecCodeCopySelf, SecCodeRef},
    keychain::SecKeychainOpen,
};
use std::{
    ffi::CString,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr,
};

unsafe extern "C" {
    static kSecCodeInfoFlags: CFStringRef;
    static kSecCodeInfoTeamIdentifier: CFStringRef;
    fn SecCodeCopySigningInformation(
        code: SecCodeRef,
        flags: u32,
        information: *mut CFDictionaryRef,
    ) -> i32;
    fn SecKeychainGetStatus(keychain: SecKeychainRef, status: *mut u32) -> i32;
}

pub(super) struct LoginKeychain {
    path: PathBuf,
    service: String,
}

impl LoginKeychain {
    pub(super) fn for_host(home: &Path, identifier: &str) -> Option<Self> {
        verified_adhoc().then(|| Self {
            path: home.join("Library/Keychains/login.keychain-db"),
            service: format!("{identifier}.host-credentials.login.v1"),
        })
    }

    pub(super) fn open(&self, address: &Address) -> Result<(CFString, CFType)> {
        if address.service != HOST_SERVICE {
            return Err(Error::PermissionDenied);
        }
        let path =
            CString::new(self.path.as_os_str().as_bytes()).map_err(|_| Error::Unavailable)?;
        let mut raw = ptr::null_mut();
        let status = unsafe { SecKeychainOpen(path.as_ptr(), &mut raw) };
        if status != 0 || raw.is_null() {
            return Err(Error::Unavailable);
        }
        let keychain = unsafe { CFType::wrap_under_create_rule(raw.cast()) };
        let mut flags = 0;
        if unsafe { SecKeychainGetStatus(raw, &mut flags) } != 0 {
            return Err(Error::Unavailable);
        }
        const UNLOCKED: u32 = 1; // kSecUnlockStateStatus
        if flags & UNLOCKED == 0 {
            return Err(Error::InteractionRequired);
        }
        Ok((CFString::new(&self.service), keychain))
    }
}

fn verified_adhoc() -> bool {
    const SIGNING_INFORMATION: u32 = 1 << 1; // kSecCSSigningInformation
    const ADHOC_SIGNATURE: i64 = 0x0002; // kSecCodeSignatureAdhoc
    unsafe {
        let mut code = ptr::null_mut();
        if SecCodeCopySelf(0, &mut code) != 0 || code.is_null() {
            return false;
        }
        let _code = CFType::wrap_under_create_rule(code.cast());
        if SecCodeCheckValidity(code, kSecCSNoNetworkAccess, ptr::null_mut()) != 0 {
            return false;
        }
        let mut raw = ptr::null();
        if SecCodeCopySigningInformation(code, SIGNING_INFORMATION, &mut raw) != 0 || raw.is_null()
        {
            return false;
        }
        let info = CFDictionary::<CFString, CFType>::wrap_under_create_rule(raw);
        let team = CFString::wrap_under_get_rule(kSecCodeInfoTeamIdentifier);
        let flags = CFString::wrap_under_get_rule(kSecCodeInfoFlags);
        info.find(team).is_none()
            && info
                .find(flags)
                .and_then(|value| value.downcast::<CFNumber>())
                .and_then(|number| number.to_i64())
                .is_some_and(|flags| flags & ADHOC_SIGNATURE != 0)
    }
}
