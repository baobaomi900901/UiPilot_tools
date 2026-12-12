//! Startup and explicit settings retry are the only interactive entry points.
use super::*;
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use sha2::{Digest, Sha256};

const NONCE: usize = 12;
fn cipher(master: &SecretBytes) -> Result<aead::LessSafeKey, VaultError> {
    aead::UnboundKey::new(&aead::AES_256_GCM, master.as_bytes())
        .map(aead::LessSafeKey::new)
        .map_err(|_| VaultError::Corrupt)
}

fn binding(service: Service) -> aead::Aad<String> {
    aead::Aad::from(format!(
        "UiPilot/host-credentials/v1/{}",
        host_service(service).name()
    ))
}

fn seal(
    master: &SecretBytes,
    service: Service,
    value: &SecretBytes,
) -> Result<SecretBytes, VaultError> {
    let mut nonce = [0u8; NONCE];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| VaultError::Unavailable)?;
    let mut bytes = nonce.to_vec();
    bytes.extend_from_slice(value.as_bytes());
    let tag = cipher(master)?
        .seal_in_place_separate_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            binding(service),
            &mut bytes[NONCE..],
        )
        .map_err(|_| VaultError::Unavailable)?;
    bytes.extend_from_slice(tag.as_ref());
    Ok(SecretBytes::new(bytes))
}

fn open(
    master: &SecretBytes,
    service: Service,
    data: &SecretBytes,
) -> Result<SecretBytes, VaultError> {
    let (nonce, ciphertext) = data
        .as_bytes()
        .split_at_checked(NONCE)
        .ok_or(VaultError::Corrupt)?;
    let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| VaultError::Corrupt)?;
    let mut bytes = SecretBytes::new(ciphertext.to_vec());
    let len = cipher(master)?
        .open_in_place(nonce, binding(service), bytes.as_mut_bytes())
        .map_err(|_| VaultError::Corrupt)?
        .len();
    bytes.truncate(len);
    Ok(bytes)
}

impl<B: Backend> Store<B> {
    fn key(&self) -> Result<&SecretBytes, VaultError> {
        self.master
            .as_ref()
            .and_then(|cell| cell.get())
            .ok_or(VaultError::InteractionRequired)
    }

    pub(super) fn read_sealed(&self, service: Service) -> Result<Option<SecretBytes>, VaultError> {
        let key = self.key()?;
        self.with_local(service, |file, name| {
            file.read_local(&format!("sealed-{name}"))
        })?
        .map(|bytes| open(key, service, &bytes))
        .transpose()
    }

    pub(super) fn write_sealed(
        &self,
        service: Service,
        value: Option<&SecretBytes>,
    ) -> Result<(), VaultError> {
        let key = self.key()?;
        let Some(value) = value else {
            return self.with_local(service, |file, name| {
                file.delete_local(&format!("sealed-{name}"))
            });
        };
        let data = seal(key, service, value)?;
        self.with_local(service, |file, name| {
            file.write_local(&format!("sealed-{name}"), &data)
        })?;
        // Verify the durable ciphertext before switching the inventory or removing an original.
        let saved = self
            .read_sealed(service)?
            .ok_or(VaultError::MutationUnconfirmed)?;
        if saved.as_bytes() != value.as_bytes() {
            return Err(VaultError::MutationUnconfirmed);
        }
        Ok(())
    }

    pub(crate) fn startup_unlock(&self) -> Result<(), Error> {
        // A profile that explicitly uses only local files must not acquire a Keychain dependency.
        let local_only = self.access(|doc, _| {
            Ok((
                !doc.rows.is_empty()
                    && doc
                        .rows
                        .values()
                        .all(|r| r.storage == CredentialStorage::LocalFile),
                false,
            ))
        })?;
        if !local_only {
            self.unlock()?;
        }
        Ok(())
    }

    // Reserve the writer, but never hold the inventory mutex across a system prompt.
    pub(crate) fn unlock(&self) -> Result<Inventory, Error> {
        let snapshot = self.access(|doc, writing| {
            if *writing {
                return Err(Error::stale());
            }
            *writing = true;
            Ok((doc.clone(), false))
        })?;
        let result = self.unlock_and_migrate(snapshot);
        self.state.lock().map_err(|_| Error::storage())?.writing = false;
        result
    }

    fn unlock_and_migrate(&self, snapshot: Document) -> Result<Inventory, Error> {
        let master = self.master.as_ref().ok_or_else(Error::storage)?;
        if master.get().is_none() {
            let existing = snapshot.rows.values().any(|row| row.sealed);
            let key = self.vault.unlock_master(!existing).map_err(vault_error)?;
            if existing {
                let id: [u8; 32] = Sha256::digest(key.as_bytes()).into();
                if snapshot.master_id != Some(id) {
                    return Err(vault_error(VaultError::Corrupt));
                }
            }
            master.set(key).map_err(|_| Error::stale())?;
        }
        let mut problem = None;
        for (service, row) in snapshot.rows {
            if row.storage != CredentialStorage::Keychain || row.pending || row.sealed {
                continue;
            }
            let Some(version) = row.saved else {
                continue;
            };
            if let Err(error) = self.migrate_one(service, version) {
                // Stop immediately on cancellation. A damaged record must not strand other services.
                if error.code == "keychainLocked" {
                    return Err(error);
                }
                problem = Some(error);
            }
        }
        if let Some(error) = problem {
            return Err(error);
        }
        self.list()
    }

    fn migrate_one(&self, service: Service, version: u64) -> Result<(), Error> {
        let old = self
            .vault
            .read_legacy_for_unlock(host_service(service))
            .map_err(vault_error)?
            .ok_or_else(Error::missing)?;
        let record: SecretRecord =
            serde_json::from_slice(old.as_bytes()).map_err(|_| Error::storage())?;
        if record.version != version
            || record.record.service != service
            || !record.record.configured()
            || !valid_values(service, &record.record.values)
        {
            return Err(Error::storage());
        }
        self.write_sealed(service, Some(&old))
            .map_err(vault_error)?;
        self.access(|doc, writing| {
            let current = doc.rows.get_mut(&service).ok_or_else(Error::missing)?;
            if !*writing || current.saved != Some(version) || current.pending || current.sealed {
                return Err(Error::stale());
            }
            current.sealed = true;
            doc.master_id = self.master_id();
            doc.revision = doc.revision.checked_add(1).ok_or_else(Error::storage)?;
            Ok(((), true))
        })?;
        // Cleanup only after successful authenticated readback and inventory commit.
        let token = self.vault.authorize(owner(service)).map_err(vault_error)?;
        self.vault.delete(&token, "record").map_err(vault_error)?;
        Ok(())
    }
    pub(super) fn master_id(&self) -> Option<[u8; 32]> {
        self.key()
            .ok()
            .map(|key| Sha256::digest(key.as_bytes()).into())
    }
}
