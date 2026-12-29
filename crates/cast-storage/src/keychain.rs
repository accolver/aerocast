use cast_platform::{KeychainBackend, KeychainError};
use zeroize::Zeroizing;

/// The daemon and CLI must use the same OS credential and service name.
pub struct SystemKeychain;

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn entry() -> Result<keyring::Entry, KeychainError> {
    keyring::Entry::new("io.aerocast.master.v1", "store").map_err(|_| KeychainError::Unavailable)
}

impl KeychainBackend for SystemKeychain {
    fn get_master_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, KeychainError> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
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
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        Err(KeychainError::Unavailable)
    }

    fn store_master_key(&self, key: &Zeroizing<[u8; 32]>) -> Result<(), KeychainError> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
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
