use super::catalog::{digest, Result, MAX_MANIFEST};
use crate::atomic_file;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const DAMAGED: &str = "更新缓存无效";
const IO: &str = "无法保存或读取更新缓存";
const HEADER_LIMIT: usize = MAX_MANIFEST * 5;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub schema: u32,
    pub platform: String,
    pub version: String,
    pub completed_at: u64,
    pub size: u64,
    pub manifest: Vec<u8>,
    pub instance: Option<String>,
    pub digest: String,
    pub attempted: bool,
}

fn encode_header(meta: &Record) -> Result<Vec<u8>> {
    let header = serde_json::to_vec(meta).map_err(|_| IO)?;
    if header.len() > HEADER_LIMIT {
        return Err(IO);
    }
    let mut frame = Vec::new();
    frame.try_reserve_exact(4 + header.len()).map_err(|_| IO)?;
    frame.extend_from_slice(&(header.len() as u32).to_le_bytes());
    frame.extend(header);
    Ok(frame)
}

fn decode(frame: &[u8], limit: u64) -> Result<(Record, &[u8])> {
    let len = u32::from_le_bytes(frame.first_chunk().copied().ok_or(DAMAGED)?) as usize;
    if len > HEADER_LIMIT {
        return Err(DAMAGED);
    }
    let header: Record =
        serde_json::from_slice(frame.get(4..4 + len).ok_or(DAMAGED)?).map_err(|_| DAMAGED)?;
    let bytes = &frame[4 + len..];
    if bytes.is_empty()
        || header.schema != 1
        || header.platform != super::PLATFORM
        || header.size != bytes.len() as u64
        || header.completed_at == 0
        || bytes.len() as u64 > limit
        || header.digest != digest(bytes)
        || header.manifest.len() > MAX_MANIFEST
    {
        return Err(DAMAGED);
    }
    Ok((header, bytes))
}

// One atomic replacement publishes the manifest and package together.
pub(super) struct Cache(pub PathBuf);
impl Cache {
    // Atomic writes name their sibling files <target>.temp-<pid>-<sequence>.
    // Other installed copies may share the cache. Leave live or unknown owners alone.
    pub(super) fn clean_abandoned(&self, exited: impl Fn(u32) -> bool) {
        #[cfg(windows)]
        use std::os::windows::fs::MetadataExt;
        #[cfg(windows)]
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        #[cfg(target_os = "macos")]
        if !self.0.symlink_metadata().is_ok_and(|dir| dir.is_dir()) {
            return;
        }
        #[cfg(windows)]
        if !self.0.symlink_metadata().is_ok_and(|dir| {
            dir.is_dir() && dir.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
        }) {
            return;
        }
        let Ok(entries) = std::fs::read_dir(&self.0) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some((base, suffix)) = name.to_str().and_then(|s| s.split_once(".temp-")) else {
                continue;
            };
            if !matches!(base, "automatic" | "catalog.json")
                && !base.strip_suffix(".ready").is_some_and(|hash| {
                    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
                })
            {
                continue;
            }
            let Some((pid, sequence)) = suffix.split_once('-') else {
                continue;
            };
            let (Ok(pid), Ok(_)) = (pid.parse::<u32>(), sequence.parse::<u64>()) else {
                continue;
            };
            if pid > 0 && entry.file_type().is_ok_and(|ty| ty.is_file()) && exited(pid) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    fn file(&self, key: &str) -> PathBuf {
        self.0.join(format!("{}.ready", digest(key.as_bytes())))
    }
    pub fn save(&self, key: &str, meta: &Record, bytes: &[u8]) -> Result<()> {
        self.save_if(key, meta, bytes, || true)
    }
    pub fn save_if(
        &self,
        key: &str,
        meta: &Record,
        bytes: &[u8],
        publish: impl FnOnce() -> bool,
    ) -> Result<()> {
        std::fs::create_dir_all(&self.0).map_err(|_| IO)?;
        atomic_file::replace_parts_if(&self.file(key), &[&encode_header(meta)?, bytes], publish)
            .map_err(|_| IO)
    }
    pub fn read(&self, key: &str, limit: u64) -> Result<(Record, Vec<u8>)> {
        let max = 4 + HEADER_LIMIT as u64 + limit;
        #[cfg(target_os = "macos")]
        let mut frame = atomic_file::read_optional_bounded(&self.file(key), max as usize)
            .map_err(|_| IO)?
            .ok_or(IO)?;
        #[cfg(windows)]
        let mut frame = {
            use std::io::Read;
            let file = std::fs::File::open(self.file(key)).map_err(|_| IO)?;
            let mut frame = Vec::new();
            if file.metadata().map_err(|_| IO)?.len() > max {
                return Err(DAMAGED);
            }
            file.take(max + 1).read_to_end(&mut frame).map_err(|_| IO)?;
            frame
        };
        let (record, bytes) = decode(&frame, limit)?;
        let offset = frame.len() - bytes.len();
        frame.drain(..offset);
        Ok((record, frame))
    }
    pub fn remove(&self, key: &str) {
        let _ = std::fs::remove_file(self.file(key));
    }
}
#[cfg(target_os = "macos")]
pub(super) fn owner_exited(pid: u32) -> bool {
    // Signal 0 only checks existence. EPERM and unknown failures retain the file.
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    pid > 0
        && unsafe { libc::kill(pid, 0) } == -1
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[cfg(windows)]
pub(super) fn owner_exited(pid: u32) -> bool {
    use windows::Win32::{
        Foundation::{CloseHandle, ERROR_INVALID_PARAMETER},
        System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(process) => {
            let _ = unsafe { CloseHandle(process) };
            false
        }
        Err(err) => err.code() == ERROR_INVALID_PARAMETER.to_hresult(),
    }
}

pub(super) fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    std::fs::create_dir_all(path.parent().ok_or(IO)?).map_err(|_| IO)?;
    atomic_file::replace_current(path, bytes).map_err(|_| IO)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clean_only_abandoned_atomic_update_files() {
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("uipilot-orphans-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let cache = Cache(path.clone());
        let interrupted = cache.file("app").with_extension("ready.temp-8102-1");
        let keep = [
            cache.file("app"),
            path.join("catalog.json.temp-8103-2"),
            path.join("automatic.temp-8102-3.old"),
            path.join("unrelated.temp-8102-1"),
        ];
        for file in keep.iter().chain([&interrupted]) {
            std::fs::write(file, b"test").unwrap();
        }
        cache.clean_abandoned(|pid| pid == 8102);
        assert!(!interrupted.exists());
        for file in keep {
            assert!(file.is_file());
            std::fs::remove_file(file).unwrap();
        }
        std::fs::remove_dir(path).unwrap();
    }

    #[test]
    fn truncated_or_modified_package_never_becomes_ready() {
        let bytes = b"signed package";
        let meta = Record {
            schema: 1,
            platform: super::super::PLATFORM.into(),
            version: "1.2.3".into(),
            completed_at: 1,
            size: bytes.len() as u64,
            manifest: vec![1, 2],
            instance: None,
            digest: digest(bytes),
            attempted: false,
        };
        let mut frame = encode_header(&meta).unwrap();
        frame.extend_from_slice(bytes);
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("uipilot-cache-test-{}", std::process::id()));
        let cache = Cache(path.clone());
        cache.save("item", &meta, bytes).unwrap();
        assert!(cache
            .save_if("item", &meta, b"cancelled", || false)
            .is_err());
        assert_eq!(Cache(path.clone()).read("item", 1024).unwrap().1, bytes);
        cache.remove("item");
        std::fs::remove_dir(path).unwrap();
        assert_eq!(decode(&frame, 1024).unwrap().1, bytes);
        assert!(decode(&frame, 1).is_err());
        frame.pop();
        assert!(decode(&frame, 1024).is_err());
        frame.push(0);
        assert!(decode(&frame, 1024).is_err());
    }
}
