//! A sealed, fixed Windows acceptance sample. No plugin-provided names or filesystem paths.
use rustix::fs::{open, openat, Mode, OFlags};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};

const MAGIC: &[u8] = b"UiPilotTemplates1\n";
const NAME: &str = "UiPilotTemplatesAcceptance.bin";
const DIR: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW);

#[derive(Deserialize)]
struct Entry {
    path: String,
    bytes: usize,
    sha256: String,
}

pub(super) struct TemplatesMaterial {
    entries: Vec<(String, Vec<u8>)>,
}

impl TemplatesMaterial {
    pub(super) fn get(&self, path: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|(name, _)| name == path)
            .map(|(_, bytes)| bytes.as_slice())
    }
}

pub(super) fn load(app: &Path) -> Option<TemplatesMaterial> {
    if !app.is_absolute() {
        return None;
    }
    let mut dir = open("/", DIR, Mode::empty()).ok()?;
    for component in app.join("Contents/Resources").components() {
        match component {
            Component::RootDir => continue,
            Component::Normal(name) => dir = openat(&dir, name, DIR, Mode::empty()).ok()?,
            _ => return None,
        }
    }
    let fd = openat(
        &dir,
        NAME,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .ok()?;
    let mut f = File::from(fd);
    let meta = f.metadata().ok()?;
    let layout: Vec<Entry> = serde_json::from_str(include_str!(
        "../macos-plugin-renderer/templates-material.json"
    ))
    .ok()?;
    let bytes = layout
        .iter()
        .try_fold(MAGIC.len(), |size, entry| size.checked_add(entry.bytes))?;
    if layout.len() != 9
        || !meta.is_file()
        || meta.nlink() != 1
        || bytes > 256 * 1024
        || meta.len() != bytes as u64
    {
        return None;
    }
    let mut header = [0; MAGIC.len()];
    f.read_exact(&mut header).ok()?;
    if header != MAGIC {
        return None;
    }
    let mut entries = Vec::with_capacity(layout.len());
    for entry in layout {
        let mut contents = vec![0; entry.bytes];
        f.read_exact(&mut contents).ok()?;
        if format!("{:x}", Sha256::digest(&contents)) != entry.sha256 {
            return None;
        }
        entries.push((entry.path, contents));
    }
    if f.read(&mut [0]).ok()? != 0 {
        return None;
    }
    Some(TemplatesMaterial { entries })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink, process::Command};

    #[test]
    fn frozen_templates_snapshot_is_exact_immutable_and_link_safe() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let tree = "bccecb134ed06e9692a8322be9d8a9b39e03c4a3:examples/public-plugins/com.uipilot.demo-templates/package/";
        let layout: Vec<Entry> = serde_json::from_str(include_str!(
            "../macos-plugin-renderer/templates-material.json"
        ))
        .unwrap();
        let mut blob = MAGIC.to_vec();
        for item in &layout {
            let result = Command::new("git")
                .current_dir(repo)
                .args([
                    "--no-replace-objects",
                    "show",
                    &format!("{tree}{}", item.path),
                ])
                .output()
                .unwrap();
            assert!(result.status.success());
            blob.extend(result.stdout);
        }
        let temp = tempfile::tempdir_in("/private/tmp").unwrap();
        let app = temp.path().join("test.app");
        let dir = app.join("Contents/Resources");
        fs::create_dir_all(&dir).unwrap();
        let resource = dir.join(NAME);
        fs::write(&resource, &blob).unwrap();
        let original = load(&app).unwrap();
        assert_eq!(original.entries.len(), 9);
        let module = original.get("dist/runtime.js").unwrap();
        assert!(module.windows(15).any(|word| word == b"async function "));
        assert!(original.get("dist/absent.js").is_none());
        let saved = dir.join("original");
        fs::rename(&resource, &saved).unwrap();
        for bytes in [
            blob[..blob.len() - 1].to_vec(),
            [blob.as_slice(), b"extra"].concat(),
        ] {
            fs::write(&resource, bytes).unwrap();
            assert!(load(&app).is_none());
        }
        *blob.last_mut().unwrap() ^= 1;
        fs::write(&resource, &blob).unwrap();
        assert!(load(&app).is_none());
        fs::remove_file(&resource).unwrap();
        symlink(&saved, &resource).unwrap();
        assert!(load(&app).is_none());
        fs::remove_file(&resource).unwrap();
        fs::hard_link(&saved, &resource).unwrap();
        assert!(load(&app).is_none());
        fs::remove_file(&resource).unwrap();
        use std::os::unix::ffi::OsStrExt;
        let fifo = std::ffi::CString::new(resource.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(load(&app).is_none());
        fs::remove_file(&resource).unwrap();
        fs::rename(&saved, &resource).unwrap();
        let moved = temp.path().join("moved");
        fs::rename(&dir, &moved).unwrap();
        symlink(&moved, &dir).unwrap();
        assert!(load(&app).is_none());
        assert_eq!(
            format!("{:x}", Sha256::digest(module)),
            "93bc233c75db3e65cdf6781710e13a041c6abc95f933b1e152a9384f86e76194"
        );
    }
}
