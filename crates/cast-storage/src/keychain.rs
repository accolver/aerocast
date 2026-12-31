use cast_platform::{KeychainBackend, KeychainError};
#[cfg(windows)]
use keyring_core as keyring;
use zeroize::Zeroizing;

/// The daemon and CLI must use the same OS credential and service name.
pub struct SystemKeychain;

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn entry() -> Result<keyring::Entry, KeychainError> {
    keyring::Entry::new("io.aerocast.master.v1", "store").map_err(|_| KeychainError::Unavailable)
}

#[cfg(windows)]
fn entry() -> Result<keyring::Entry, KeychainError> {
    // Use a per-entry store so no process-global keyring settings are changed.
    // Enterprise (the default) can roam the master key to other machines.
    let store: std::sync::Arc<keyring::CredentialStore> =
        windows_native_keyring_store::Store::new().map_err(|_| KeychainError::Unavailable)?;
    keyring::Entry::new_in_store_with_modifiers(
        &store,
        "io.aerocast.master.v1",
        "store",
        &std::collections::HashMap::from([
            ("target", "io.aerocast.clipboard-key"),
            ("persistence", "Local"),
        ]),
    )
    .map_err(|_| KeychainError::Unavailable)
}

impl KeychainBackend for SystemKeychain {
    fn get_master_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, KeychainError> {
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        {
            match entry()?.get_secret() {
                Ok(key) => {
                    let key = Zeroizing::new(key);
                    let mut out = Zeroizing::new([0; 32]);
                    if key.len() != 32 {
                        return Err(KeychainError::AccessDenied);
                    }
                    out.copy_from_slice(&key);
                    Ok(Some(out))
                }
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(keyring::Error::NoStorageAccess(_)) => Err(KeychainError::AccessDenied),
                Err(_) => Err(KeychainError::Unavailable),
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        Err(KeychainError::Unavailable)
    }

    fn store_master_key(&self, key: &Zeroizing<[u8; 32]>) -> Result<(), KeychainError> {
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        {
            entry()?
                .set_secret(&key[..])
                .map_err(|_| KeychainError::AccessDenied)?;
            if self.get_master_key()?.as_ref() == Some(key) {
                return Ok(());
            }
        }
        Err(KeychainError::AccessDenied)
    }
}
