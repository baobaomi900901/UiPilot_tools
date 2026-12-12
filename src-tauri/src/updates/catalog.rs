use base64::{engine::general_purpose::STANDARD, Engine};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

pub(super) const MAX_MANIFEST: usize = 1024 * 1024;
pub(super) const MAX_PLUGIN: u64 = 16 * 1024 * 1024;
pub(super) const MAX_SETUP: u64 = 1024 * 1024 * 1024;
pub(super) type Result<T> = std::result::Result<T, &'static str>;
pub(super) const INVALID: &str = "更新清单无效";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    key_id: String,
    payload: String,
    signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Entry {
    pub plugin_id: String,
    pub version: String,
    pub minimum_host_version: String,
    pub supported_platforms: Vec<String>,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub notes: String,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Catalog {
    schema_version: u32,
    #[cfg(target_os = "macos")]
    platform: String,
    pub sequence: u64,
    batch_id: String,
    generated_at: String,
    pub plugins: Vec<Entry>,
    #[serde(skip)]
    pub digest: String,
}

pub(super) fn version(s: &str) -> Result<[u32; 3]> {
    let mut parts = s.split('.');
    let mut numbers = [0; 3];
    for value in &mut numbers {
        let p = parts.next().ok_or(INVALID)?;
        if (p.len() > 1 && p.starts_with('0')) || !p.bytes().all(|c| c.is_ascii_digit()) {
            return Err(INVALID);
        }
        *value = p.parse().map_err(|_| INVALID)?;
    }
    if parts.next().is_some() {
        return Err(INVALID);
    }
    Ok(numbers)
}

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    };
    matches!((parts.next(),parts.next(),parts.next()),(Some(a),Some(b),None) if valid(a)&&valid(b))
}

pub(super) fn asset(url: &str, repo: &str, suffix: &str) -> Result<()> {
    let prefix = format!("https://github.com/{repo}/releases/download/");
    let (tag, name) = url
        .strip_prefix(&prefix)
        .and_then(|s| s.split_once('/'))
        .ok_or(INVALID)?;
    if !valid_repo(repo) || !valid_repo(&format!("{tag}/{name}")) || !name.ends_with(suffix) {
        return Err(INVALID);
    }
    Ok(())
}

fn batch_tag(tag: &str) -> bool {
    let Some((date, number)) = tag.strip_prefix("plugins-").and_then(|s| s.split_once('-')) else {
        return false;
    };
    date.len() == 8
        && number.len() >= 2
        && date
            .bytes()
            .chain(number.bytes())
            .all(|c| c.is_ascii_digit())
}

impl Catalog {
    pub(super) fn accepts(&self, next: &Self) -> bool {
        next.sequence > self.sequence
            || (next.sequence == self.sequence && next.digest == self.digest)
    }
}

pub(super) fn verify(bytes: &[u8], key: &str, repo: &str) -> Result<Catalog> {
    if bytes.len() > MAX_MANIFEST {
        return Err(INVALID);
    }
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if envelope.key_id != "official-v1" {
        return Err(INVALID);
    }
    let decode = |s: &str| STANDARD.decode(s).map_err(|_| INVALID);
    let raw = decode(&envelope.payload)?;
    UnparsedPublicKey::new(&ED25519, decode(key)?)
        .verify(&raw, &decode(&envelope.signature)?)
        .map_err(|_| "插件目录签名无效")?;
    let mut catalog: Catalog = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
    #[cfg(windows)]
    let (schema, platform) = (1, "windows");
    #[cfg(target_os = "macos")]
    let (schema, platform) = {
        if catalog.platform != super::PLATFORM {
            return Err(INVALID);
        }
        (2, "macos")
    };
    if catalog.schema_version != schema
        || !(1..=9_007_199_254_740_991).contains(&catalog.sequence)
        || !batch_tag(&catalog.batch_id)
        || !catalog.generated_at.ends_with('Z')
        || chrono::DateTime::parse_from_rfc3339(&catalog.generated_at).is_err()
        || catalog.plugins.is_empty()
    {
        return Err(INVALID);
    }
    let mut ids = HashSet::new();
    for entry in &catalog.plugins {
        version(&entry.version)?;
        version(&entry.minimum_host_version)?;
        if !matches!(
            entry.plugin_id.as_str(),
            "com.uipilot.notes" | "com.uipilot.clipboard-history" | "com.uipilot.pomodoro"
        ) || !ids.insert(&entry.plugin_id)
            || !(1..=MAX_PLUGIN).contains(&entry.size)
            || entry.sha256.len() != 64
            || !entry
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || !entry.supported_platforms.iter().any(|p| p == platform)
            || entry
                .supported_platforms
                .iter()
                .collect::<HashSet<_>>()
                .len()
                != entry.supported_platforms.len()
            || entry.notes.trim().is_empty()
            || entry
                .supported_platforms
                .iter()
                .any(|p| !matches!(p.as_str(), "windows" | "macos"))
        {
            return Err(INVALID);
        }
        asset(&entry.url, repo, ".uipilot-plugin")?;
        let mut parts = entry.url.rsplit('/');
        let expected = format!("{}-{}.uipilot-plugin", entry.plugin_id, entry.version);
        if parts.next() != Some(expected.as_str()) || !parts.next().is_some_and(batch_tag) {
            return Err(INVALID);
        }
    }
    catalog.digest = digest(&raw);
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_publisher_bytes_and_rejects_substitution() {
        let win = include_str!("../../../tests/fixtures/updates/catalog-v1.json");
        let mac = include_str!("../../../tests/fixtures/updates/catalog-macos-v2.json");
        let (own, foreign) = if cfg!(windows) {
            (win, mac)
        } else {
            (mac, win)
        };
        let other: serde_json::Value = serde_json::from_str(foreign).unwrap();
        assert!(verify(
            &serde_json::to_vec(&other["envelope"]).unwrap(),
            other["publicKey"].as_str().unwrap(),
            other["repo"].as_str().unwrap()
        )
        .is_err());
        let fixture: serde_json::Value = serde_json::from_str(own).unwrap();
        let repo = fixture["repo"].as_str().unwrap();
        let key = fixture["publicKey"].as_str().unwrap();
        let mut envelope = fixture["envelope"].clone();
        let catalog = verify(&serde_json::to_vec(&envelope).unwrap(), key, repo).unwrap();
        assert_eq!(catalog.sequence, 1);
        let mut next = verify(&serde_json::to_vec(&envelope).unwrap(), key, repo).unwrap();
        assert!(catalog.accepts(&next));
        next.digest.push('x');
        assert!(!catalog.accepts(&next));
        next.sequence += 1;
        assert!(catalog.accepts(&next));
        assert!(!next.accepts(&catalog));
        assert!(catalog
            .plugins
            .iter()
            .any(|e| e.plugin_id == "com.uipilot.notes"));
        assert!(verify(
            &serde_json::to_vec(&envelope).unwrap(),
            key,
            "another/repository"
        )
        .is_err());
        envelope["payload"] = serde_json::json!("e30=");
        assert!(verify(&serde_json::to_vec(&envelope).unwrap(), key, repo).is_err());
    }
}
