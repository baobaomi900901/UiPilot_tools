use super::catalog::{digest, Result, MAX_MANIFEST};
use crate::atomic_file;
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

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
        || header.platform != "windows-x86_64"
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
        let file = std::fs::File::open(self.file(key)).map_err(|_| IO)?;
        let mut frame = Vec::new();
        let max = 4 + HEADER_LIMIT as u64 + limit;
        if file.metadata().map_err(|_| IO)?.len() > max {
            return Err(DAMAGED);
        }
        file.take(max + 1).read_to_end(&mut frame).map_err(|_| IO)?;
        let (record, bytes) = decode(&frame, limit)?;
        let offset = frame.len() - bytes.len();
        frame.drain(..offset);
        Ok((record, frame))
    }
    pub fn remove(&self, key: &str) {
        let _ = std::fs::remove_file(self.file(key));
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
    fn truncated_or_modified_package_never_becomes_ready() {
        let bytes = b"signed package";
        let meta = Record {
            schema: 1,
            platform: "windows-x86_64".into(),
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
        let path = std::env::temp_dir().join(format!("uipilot-cache-test-{}", std::process::id()));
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
