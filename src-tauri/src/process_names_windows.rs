use std::{
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::{Component, Path, Prefix},
};

use windows::{
    core::{w, PCWSTR},
    Win32::Storage::FileSystem::{
        GetDriveTypeW, GetFileVersionInfoExW, GetFileVersionInfoSizeExW, VerQueryValueW,
        FILE_VER_GET_LOCALISED, FILE_VER_GET_NEUTRAL, GET_FILE_VERSION_INFO_FLAGS,
    },
};

const DRIVE_FIXED: u32 = 3;
const MAX_VERSION_BYTES: u32 = 1024 * 1024;
const MAX_TRANSLATIONS: usize = 64;
const MAX_NAME_UNITS: usize = 512;

pub(super) fn process_chinese_name(path: &Path) -> Option<String> {
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return None;
    };
    let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
    if !path.is_absolute() || unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
        return None;
    }
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return None;
    }
    wide.push(0);
    let path = PCWSTR(wide.as_ptr());
    // Some applications keep localized resources in a separate MUI file.
    [FILE_VER_GET_LOCALISED, FILE_VER_GET_NEUTRAL]
        .into_iter()
        .filter_map(|flags| VersionInfo::read(path, flags)?.chinese_name())
        .min_by_key(|(locale_rank, _)| *locale_rank)
        .map(|(_, name)| name)
}

struct VersionInfo(Vec<u32>);

impl VersionInfo {
    fn read(path: PCWSTR, flags: GET_FILE_VERSION_INFO_FLAGS) -> Option<Self> {
        let mut handle = 0;
        let size = unsafe { GetFileVersionInfoSizeExW(flags, path, &mut handle) };
        if size == 0 || size > MAX_VERSION_BYTES {
            return None;
        }
        let mut buffer = vec![0_u32; (size as usize).div_ceil(4)];
        unsafe { GetFileVersionInfoExW(flags, path, None, size, buffer.as_mut_ptr().cast()) }
            .ok()?;
        Some(Self(buffer))
    }

    // Translation lengths are in bytes. String lengths are in UTF-16 units.
    fn query(&self, key: PCWSTR, translation: bool) -> Option<&[u16]> {
        let mut value: *mut c_void = std::ptr::null_mut();
        let mut size = 0_u32;
        let base = self.0.as_ptr();
        if !unsafe { VerQueryValueW(base.cast(), key, &mut value, &mut size) }.as_bool() {
            return None;
        }
        let length = if translation {
            if !size.is_multiple_of(4) {
                return None;
            }
            (size / 2) as usize
        } else {
            size as usize
        };
        let offset = (value as usize).checked_sub(base as usize)?;
        if length == 0
            || !offset.is_multiple_of(2)
            || offset.checked_add(length.checked_mul(2)?)? > self.0.len() * 4
        {
            return None;
        }
        // The pointer and UTF-16 length are aligned and contained in the owned buffer.
        Some(unsafe { std::slice::from_raw_parts(base.cast::<u16>().add(offset / 2), length) })
    }

    fn chinese_name(&self) -> Option<(u8, String)> {
        self.query(w!("\\VarFileInfo\\Translation"), true)?
            .chunks_exact(2)
            .take(MAX_TRANSLATIONS)
            .filter_map(|translation| {
                let [language, codepage] = [translation[0], translation[1]];
                let key: Vec<_> =
                    format!("\\StringFileInfo\\{language:04x}{codepage:04x}\\FileDescription")
                        .encode_utf16()
                        .chain([0])
                        .collect();
                let text = self.query(PCWSTR(key.as_ptr()), false)?;
                if text.len() > MAX_NAME_UNITS {
                    return None;
                }
                let name = String::from_utf16(text.strip_suffix(&[0]).unwrap_or(text)).ok()?;
                let name = name.trim();
                if name.chars().any(char::is_control) || !crate::apps::contains_han(name) {
                    return None;
                }
                let rank = match language {
                    0x0804 | 0x1004 => 0,          // Simplified Chinese
                    0x0404 | 0x0c04 | 0x1404 => 1, // Traditional Chinese
                    _ => 2,
                };
                Some((rank, name.to_owned()))
            })
            .min_by_key(|(rank, _)| *rank)
    }
}
