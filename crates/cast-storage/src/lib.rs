#![forbid(unsafe_code)]

//! Serialized SQLite persistence (`store.db`) with:
//! - WAL + `secure_delete = ON` + `foreign_keys = ON` + `wal_checkpoint(TRUNCATE)` (`busy == 0`)
//! - Domain-separated BLAKE3-KDF 4-subkey hierarchy (`Zeroizing<[u8; 32]>`)
//! - Padded XChaCha20-Poly1305 AEAD (256 B buckets up to 4 KiB, 4 KiB buckets above)
//! - Length-prefixed AAD tuples preventing variable-length boundary collisions
//! - Complete `KeyState` startup/lock matrix + `key_meta` canary + `SessionLocked` zeroization
//! - `frecency`, encrypted `clipboard_items`, `ext_grants`, and encrypted `ext_local_storage`.

use cast_platform::{KeychainBackend, KeychainError};
use cast_protocol::StableCommandKey;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

const SCHEMA_VERSION: u32 = 1;
const CANARY_PLAINTEXT: &[u8] = b"aerocast-key-canary-v1";
const PREVIEW_MAX_BYTES: usize = 4096;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("clipboard session invalidated")]
    Cancelled,
    #[error("clipboard quota exceeded")]
    Quota,
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("rng error: {0}")]
    Rng(String),
    #[error("aead encryption/decryption failed")]
    Crypto,
    #[error("storage is locked or unavailable: {0:?}")]
    NotUnlocked(KeyStateKind),
    #[error("keychain error: {0}")]
    Keychain(#[from] KeychainError),
    #[error("wal_checkpoint(TRUNCATE) reported busy={0}")]
    CheckpointBusy(i64),
    #[error("invalid padded payload")]
    InvalidPadding,
    #[error("reserved extension preference key")]
    ReservedPreference,
    #[error("invalid backup bundle: {0}")]
    InvalidBundle(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStateKind {
    Unlocked,
    Locked,
    Ephemeral,
    KeyMissing,
    KeyMismatch,
    AccessDenied,
    IoError,
}

struct DerivedKeys {
    master: Zeroizing<[u8; 32]>,
    canary_key: Zeroizing<[u8; 32]>,
    clip_aead_key: Zeroizing<[u8; 32]>,
    clip_dedup_key: Zeroizing<[u8; 32]>,
    ext_secret_key: Zeroizing<[u8; 32]>,
    connections_key: Zeroizing<[u8; 32]>,
}

impl DerivedKeys {
    fn from_master(master: Zeroizing<[u8; 32]>) -> Self {
        let canary_key = Zeroizing::new(blake3::derive_key("aerocast/v1/key-canary-aead", &*master));
        let clip_aead_key = Zeroizing::new(blake3::derive_key("aerocast/v1/clipboard-aead", &*master));
        let clip_dedup_key = Zeroizing::new(blake3::derive_key("aerocast/v1/clipboard-dedup", &*master));
        let ext_secret_key = Zeroizing::new(blake3::derive_key("aerocast/v1/ext-secret-aead", &*master));
        Self {
            connections_key: Zeroizing::new(blake3::derive_key("aerocast/v1/connections", &*master)),
            master,
            canary_key,
            clip_aead_key,
            clip_dedup_key,
            ext_secret_key,
        }
    }
}

impl Drop for DerivedKeys {
    fn drop(&mut self) {
        self.master.zeroize();
        self.canary_key.zeroize();
        self.clip_aead_key.zeroize();
        self.clip_dedup_key.zeroize();
        self.ext_secret_key.zeroize();
        self.connections_key.zeroize();
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct ClipboardPayloadRecord {
    pub payload: String,
    pub preview_4kb: String,
    pub source_app_id: Option<String>,
    pub exact_byte_len: usize,
}

impl std::fmt::Debug for ClipboardPayloadRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipboardPayloadRecord").finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, ZeroizeOnDrop)]
pub struct StoredClipboardPreview {
    pub characters: usize,
    pub words: usize,
    pub image_bytes: Option<usize>,
    pub item_uid: [u8; 16],
    pub kind: ClipboardItemKind,
    pub preview: Zeroizing<String>,
    pub source_app_id: Option<String>,
    pub created_epoch_secs: i64,
    pub last_used_epoch_secs: i64,
    pub pinned: bool,
}

impl std::fmt::Debug for StoredClipboardPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredClipboardPreview").finish_non_exhaustive()
    }
}

pub mod bundle;
#[cfg(feature = "system-keychain")]
mod keychain;
#[cfg(feature = "system-keychain")]
pub use keychain::SystemKeychain;

/// Host-only namespace. Never expose these entries through guest LocalStorage.
pub fn preference_key(name: &str) -> String {
    format!("__preference__:{name}")
}

fn check_guest_key(key: &str) -> Result<(), StorageError> {
    if key.starts_with("__preference__:") {
        return Err(StorageError::ReservedPreference);
    }
    Ok(())
}
mod clipboard;
pub use clipboard::{classify_clipboard_text, ClipboardItemKind, ClipboardLimits};

pub struct Store {
    conn: Connection,
    path: Option<std::path::PathBuf>,
    key_state: KeyStateKind,
    keys: Option<DerivedKeys>,
}

#[cfg(unix)]
fn secure_database_files(path: &Path) -> std::io::Result<()> {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let metadata = match fs::symlink_metadata(&name) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            result => result?,
        };
        if !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.uid() != rustix::process::getuid().as_raw()
        {
            return Err(std::io::Error::other("unsafe database or SQLite sidecar"));
        }
        fs::set_permissions(name, Permissions::from_mode(0o600))?;
    }
    Ok(())
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                let meta = parent.symlink_metadata()?;
                if !meta.is_dir() || meta.uid() != rustix::process::getuid().as_raw() {
                    return Err(std::io::Error::other("unsafe database directory").into());
                }
                if parent != Path::new(".") {
                    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
                }
            }
        }
        #[cfg(unix)]
        secure_database_files(path)?;
        let conn = Connection::open(path)?;
        #[cfg(unix)]
        secure_database_files(path)?;
        let mut db = Self::initialize(conn)?;
        db.path = Some(path.to_owned());
        #[cfg(unix)]
        secure_database_files(path)?;
        Ok(db)
    }

    pub fn memory() -> Result<Self, StorageError> {
        Self::initialize(Connection::open_in_memory()?)
    }

    /// Disk-backed stores can be reopened off-thread for interactive keychain work.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn initialize(conn: Connection) -> Result<Self, StorageError> {
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA secure_delete = ON;

            CREATE TABLE IF NOT EXISTS connection_vault (
                id INTEGER PRIMARY KEY CHECK(id=1), nonce BLOB NOT NULL, ciphertext BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS key_meta (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                nonce BLOB NOT NULL,
                ciphertext BLOB NOT NULL,
                created_epoch_secs INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS favorites (
                position INTEGER PRIMARY KEY,
                stable_key TEXT UNIQUE NOT NULL
            );

            CREATE TABLE IF NOT EXISTS frecency (
                stable_key TEXT PRIMARY KEY,
                score REAL NOT NULL,
                last_used_epoch_secs INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS clipboard_items (
                item_uid BLOB PRIMARY KEY,
                kind INTEGER NOT NULL,
                keyed_dedup_hash BLOB UNIQUE NOT NULL,
                padded_blob_len INTEGER NOT NULL,
                created_epoch_secs INTEGER NOT NULL,
                last_used_epoch_secs INTEGER NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                nonce BLOB NOT NULL,
                ciphertext BLOB NOT NULL
            );

            CREATE TABLE IF NOT EXISTS ext_grants (
                ext_id TEXT PRIMARY KEY,
                manifest_cap_hash BLOB NOT NULL,
                approved_epoch_secs INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS ext_local_storage (
                ext_id TEXT NOT NULL,
                storage_key TEXT NOT NULL,
                is_secret INTEGER NOT NULL DEFAULT 0,
                nonce BLOB,
                value BLOB NOT NULL,
                updated_epoch_secs INTEGER NOT NULL,
                PRIMARY KEY (ext_id, storage_key)
            );
            ",
        )?;
        Ok(Self {
            conn,
            path: None,
            key_state: KeyStateKind::Locked,
            keys: None,
        })
    }

    /// Daemon-only namespace. Deliberately absent from backup and plugin APIs.
    pub fn connection_vault(&self) -> Result<Option<Zeroizing<Vec<u8>>>, StorageError> {
        let keys = self.require_keys()?;
        let row: Option<(Vec<u8>, Vec<u8>)> = self.conn.query_row(
            "SELECT nonce, ciphertext FROM connection_vault WHERE id=1", [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?;
        row.map(|(nonce, ct)| decrypt_padded(&keys.connections_key, &nonce, &ct, b"connections/v1")).transpose()
    }

    /// Compare and replace under the SQLite writer lock. A second daemon or
    /// key reset must never be overwritten by a late network completion.
    pub fn save_connection_vault(&mut self, expected: Option<&[u8]>, bytes: &[u8]) -> Result<(), StorageError> {
        let keys = self.require_keys()?;
        let nonce = random_nonce()?;
        let ct = encrypt_padded(&keys.connections_key, &nonce, bytes, b"connections/v1")?;
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?;
        let (iv, canary): (Vec<u8>, Vec<u8>) = tx.query_row(
            "SELECT nonce, ciphertext FROM key_meta WHERE id=1", [], |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let aad = len_prefixed_aad(&[b"key_meta", &SCHEMA_VERSION.to_le_bytes()]);
        if decrypt_raw(&keys.canary_key, &iv, &canary, &aad)?.as_slice() != CANARY_PLAINTEXT
            || self.connection_vault()?.as_ref().map(|v| v.as_slice()) != expected
        {
            return Err(StorageError::Crypto);
        }
        tx.execute(
            "INSERT OR REPLACE INTO connection_vault(id,nonce,ciphertext) VALUES (1,?1,?2)",
            params![nonce.as_slice(), ct],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn key_state(&self) -> KeyStateKind {
        self.key_state
    }

    /// Executes the full TDD Rev 6 `KeyState` startup matrix against `KeychainBackend`.
    pub fn unlock_with_keychain(
        &mut self,
        keychain: &dyn KeychainBackend,
        wall_now_secs: i64,
    ) -> KeyStateKind {
        let canary_row: Option<(Vec<u8>, Vec<u8>)> = match self
            .conn
            .query_row(
                "SELECT nonce, ciphertext FROM key_meta WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
        {
            Ok(row) => row,
            Err(_) => {
                self.lock_and_zeroize(KeyStateKind::IoError);
                return self.key_state;
            }
        };

        let clip_count: i64 = match self
            .conn
            .query_row("SELECT COUNT(*) FROM clipboard_items", [], |r| r.get(0))
        {
            Ok(n) => n,
            Err(_) => {
                self.lock_and_zeroize(KeyStateKind::IoError);
                return self.key_state;
            }
        };

        let secret_count: i64 = match self.conn.query_row(
            "SELECT COUNT(*) + (SELECT COUNT(*) FROM connection_vault) FROM ext_local_storage WHERE is_secret = 1",
            [],
            |r| r.get(0),
        ) {
            Ok(n) => n,
            Err(_) => {
                self.lock_and_zeroize(KeyStateKind::IoError);
                return self.key_state;
            }
        };
        let total_encrypted_rows = clip_count + secret_count;

        match (canary_row, keychain.get_master_key()) {
            // First-Time Init: no canary, no encrypted rows (clipboard OR ext secrets), no keychain key
            (None, Ok(None)) if total_encrypted_rows == 0 => {
                // Serialize CLI/daemon provisioning without holding a SQLite
                // writer lock across a potentially interactive keychain prompt.
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                let _provision_lock = if let Some(path) = self.path() {
                    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
                    let lock = open(
                        path.with_extension("key-init"),
                        OFlags::WRONLY | OFlags::CREATE | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
                        Mode::RUSR | Mode::WUSR,
                    ).and_then(|fd| {
                        flock(&fd, FlockOperation::NonBlockingLockExclusive)?;
                        Ok(fd)
                    });
                    let Ok(lock) = lock else {
                        self.lock_and_zeroize(KeyStateKind::Locked);
                        return self.key_state;
                    };
                    Some(lock)
                } else {
                    None
                };
                #[cfg(windows)]
                let _provision_lock = if let Some(path) = self.path() {
                    use std::os::windows::fs::OpenOptionsExt;
                    // Competing CLI and daemon instances must not each install a
                    // different first key. An exclusive handle lasts through the
                    // canary write and is released even if the process exits.
                    let lock = std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(false)
                        .share_mode(0)
                        .open(path.with_extension("key-init"));
                    let Ok(lock) = lock else {
                        self.lock_and_zeroize(KeyStateKind::Locked);
                        return self.key_state;
                    };
                    Some(lock)
                } else {
                    None
                };
                if !matches!(keychain.get_master_key(), Ok(None)) {
                    self.lock_and_zeroize(KeyStateKind::Locked);
                    return self.key_state;
                }
                let Ok(m) = random_bytes_32() else {
                    self.lock_and_zeroize(KeyStateKind::IoError);
                    return self.key_state;
                };
                if keychain.store_master_key(&m).is_err() {
                    self.lock_and_zeroize(KeyStateKind::Ephemeral);
                    return self.key_state;
                }
                let derived = DerivedKeys::from_master(m);
                if self.write_canary(&derived, wall_now_secs).is_ok() {
                    self.keys = Some(derived);
                    self.key_state = KeyStateKind::Unlocked;
                } else {
                    self.lock_and_zeroize(KeyStateKind::IoError);
                }
            }
            // Orphaned encrypted rows without canary or key -> refuse overwrite!
            (None, Ok(None)) => {
                self.lock_and_zeroize(KeyStateKind::KeyMissing);
            }
            // Crash-recovered / recreated DB with existing keychain key
            (None, Ok(Some(m))) => {
                let derived = DerivedKeys::from_master(m);
                if total_encrypted_rows > 0 && !self.verify_sample_encrypted_row(&derived) {
                    self.lock_and_zeroize(KeyStateKind::KeyMismatch);
                    return self.key_state;
                }
                if self.write_canary(&derived, wall_now_secs).is_ok() {
                    self.keys = Some(derived);
                    self.key_state = KeyStateKind::Unlocked;
                } else {
                    self.lock_and_zeroize(KeyStateKind::IoError);
                }
            }
            // Canary present & keychain returned a key -> verify canary
            (Some((nonce, ct)), Ok(Some(m))) => {
                let derived = DerivedKeys::from_master(m);
                let aad = len_prefixed_aad(&[b"key_meta", &SCHEMA_VERSION.to_le_bytes()]);
                if decrypt_raw(&derived.canary_key, &nonce, &ct, &aad)
                    .map(|pt| pt.as_slice() == CANARY_PLAINTEXT)
                    .unwrap_or(false)
                {
                    self.keys = Some(derived);
                    self.key_state = KeyStateKind::Unlocked;
                } else {
                    // Immediately zeroize mismatched M; never overwrite DB!
                    self.lock_and_zeroize(KeyStateKind::KeyMismatch);
                }
            }
            // Canary present but keychain missing key -> KeyMissing
            (Some(_), Ok(None)) => {
                self.lock_and_zeroize(KeyStateKind::KeyMissing);
            }
            (_, Err(KeychainError::Locked | KeychainError::Unavailable)) => {
                self.lock_and_zeroize(KeyStateKind::Ephemeral);
            }
            (_, Err(KeychainError::AccessDenied)) => {
                self.lock_and_zeroize(KeyStateKind::AccessDenied);
            }
            (_, Err(KeychainError::Io(_))) => {
                self.lock_and_zeroize(KeyStateKind::IoError);
            }
        }
        self.key_state
    }

    /// Immediately zeroizes master key & all 4 derived subkeys on `SessionLocked` (`I4`).
    pub fn lock_and_zeroize(&mut self, next_state: KeyStateKind) {
        self.keys = None; // Drop invokes Zeroize on all 5 keys
        self.key_state = next_state;
    }

    /// Atomic `security reset-key` transaction: store new key FIRST, then wipe & rewrite canary.
    pub fn reset_key(
        &mut self,
        keychain: &dyn KeychainBackend,
        wall_now_secs: i64,
    ) -> Result<(), StorageError> {
        let new_master = random_bytes_32()?;
        // Step 1: persist new key FIRST — if keychain fails, store.db is untouched!
        keychain.store_master_key(&new_master)?;

        let derived = DerivedKeys::from_master(new_master);
        let nonce = random_nonce()?;
        let aad = len_prefixed_aad(&[b"key_meta", &SCHEMA_VERSION.to_le_bytes()]);
        let ct = encrypt_raw(&derived.canary_key, &nonce, CANARY_PLAINTEXT, &aad)?;

        let db_res = (|| -> Result<(), StorageError> {
            let tx = self.conn.transaction()?;
            tx.execute("DELETE FROM clipboard_items", [])?;
            tx.execute("DELETE FROM ext_local_storage WHERE is_secret = 1", [])?;
            tx.execute("DELETE FROM connection_vault", [])?;
            tx.execute(
                "INSERT OR REPLACE INTO key_meta (id, nonce, ciphertext, created_epoch_secs)
                 VALUES (1, ?1, ?2, ?3)",
                params![&nonce[..], &ct[..], wall_now_secs],
            )?;
            tx.commit()?;
            self.checkpoint_truncate()?;
            Ok(())
        })();

        if let Err(e) = db_res {
            self.lock_and_zeroize(KeyStateKind::IoError);
            return Err(e);
        }

        self.keys = Some(derived);
        self.key_state = KeyStateKind::Unlocked;
        Ok(())
    }

    fn write_canary(&self, keys: &DerivedKeys, wall_now_secs: i64) -> Result<(), StorageError> {
        let nonce = random_nonce()?;
        let aad = len_prefixed_aad(&[b"key_meta", &SCHEMA_VERSION.to_le_bytes()]);
        let ct = encrypt_raw(&keys.canary_key, &nonce, CANARY_PLAINTEXT, &aad)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO key_meta (id, nonce, ciphertext, created_epoch_secs)
             VALUES (1, ?1, ?2, ?3)",
            params![&nonce[..], &ct[..], wall_now_secs],
        )?;
        Ok(())
    }

    fn verify_sample_encrypted_row(&self, keys: &DerivedKeys) -> bool {
        let clip_sample: rusqlite::Result<Option<(Vec<u8>, i32, Vec<u8>, Vec<u8>)>> = self
            .conn
            .query_row(
                "SELECT item_uid, kind, nonce, ciphertext FROM clipboard_items LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional();
        let Ok(clip_sample) = clip_sample else {
            return false;
        };
        if let Some((uid, kind, nonce, ct)) = clip_sample {
            let aad = len_prefixed_aad(&[
                b"clipboard",
                &uid,
                &kind.to_le_bytes(),
                &SCHEMA_VERSION.to_le_bytes(),
            ]);
            return decrypt_padded(&keys.clip_aead_key, &nonce, &ct, &aad).is_ok();
        }
        let ext_sample: Option<(String, String, Vec<u8>, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT ext_id, storage_key, nonce, value FROM ext_local_storage WHERE is_secret = 1 LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .unwrap_or(None);
        if let Some((ext_id, storage_key, nonce, ct)) = ext_sample {
            let aad = len_prefixed_aad(&[
                b"ext_secret",
                ext_id.as_bytes(),
                storage_key.as_bytes(),
                &SCHEMA_VERSION.to_le_bytes(),
            ]);
            return decrypt_padded(&keys.ext_secret_key, &nonce, &ct, &aad).is_ok();
        }
        if let Ok((nonce, ct)) = self.conn.query_row(
            "SELECT nonce, ciphertext FROM connection_vault WHERE id=1", [],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
        ) {
            return decrypt_padded(&keys.connections_key, &nonce, &ct, b"connections/v1").is_ok();
        }
        // Called only when encrypted rows exist. No readable sample means
        // the key is unverified and a replacement canary must not be written.
        false
    }

    fn require_keys(&self) -> Result<&DerivedKeys, StorageError> {
        self.keys
            .as_ref()
            .ok_or(StorageError::NotUnlocked(self.key_state))
    }

    /// Inserts or deduplicates (via keyed BLAKE3) a padded, AEAD-encrypted clipboard item.
    pub fn upsert_clipboard_text(
        &self,
        text: &str,
        source_app_id: Option<&str>,
        wall_now_secs: i64,
        max_items: usize,
    ) -> Result<[u8; 16], StorageError> {
        self.capture(
            text,
            source_app_id,
            wall_now_secs,
            ClipboardLimits {
                items: max_items,
                bytes: usize::MAX,
                ttl: i64::MAX,
            },
        )
    }

    fn insert_text(
        &self,
        text: &str,
        source_app_id: Option<&str>,
        wall_now_secs: i64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<[u8; 16], StorageError> {
        let keys = self.require_keys()?;
        let dedup_hash = blake3::keyed_hash(&keys.clip_dedup_key, text.as_bytes());
        let dedup_bytes = dedup_hash.as_bytes();

        // Check if identical item already exists; bump recency while preserving pinned status
        let existing: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT item_uid FROM clipboard_items WHERE keyed_dedup_hash = ?1",
                params![&dedup_bytes[..]],
                |r| r.get(0),
            )
            .optional()?;

        if let Some(uid_vec) = existing {
            if uid_vec.len() == 16 {
                if cancelled() {
                    return Err(StorageError::Cancelled);
                }
                self.conn.execute(
                    "UPDATE clipboard_items SET last_used_epoch_secs = ?1,
                     rowid=(SELECT max(rowid)+1 FROM clipboard_items) WHERE item_uid = ?2",
                    params![wall_now_secs, &uid_vec[..]],
                )?;
                let mut uid = [0u8; 16];
                uid.copy_from_slice(&uid_vec);
                return Ok(uid);
            }
        }

        let item_uid = random_bytes_16()?;
        let kind = classify_clipboard_text(text);
        let kind_i32 = kind as i32;
        let preview = truncate_utf8(
            cast_platform::clipboard::preview(text).unwrap_or(text),
            PREVIEW_MAX_BYTES,
        );
        let record = ClipboardPayloadRecord {
            payload: text.to_string(),
            preview_4kb: preview,
            source_app_id: source_app_id.map(String::from),
            exact_byte_len: text.len(),
        };
        let json = Zeroizing::new(serde_json::to_vec(&record)?);
        let nonce = random_nonce()?;
        let aad = len_prefixed_aad(&[
            b"clipboard",
            &item_uid,
            &kind_i32.to_le_bytes(),
            &SCHEMA_VERSION.to_le_bytes(),
        ]);
        let ct = encrypt_padded(&keys.clip_aead_key, &nonce, &json, &aad)?;

        if cancelled() {
            return Err(StorageError::Cancelled);
        }
        self.conn.execute(
            "INSERT INTO clipboard_items
             (item_uid, kind, keyed_dedup_hash, padded_blob_len, created_epoch_secs, last_used_epoch_secs, pinned, nonce, ciphertext)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8)",
            params![
                &item_uid[..],
                kind as i64,
                &dedup_bytes[..],
                ct.len() as i64,
                wall_now_secs,
                wall_now_secs,
                &nonce[..],
                &ct[..]
            ],
        )?;

        Ok(item_uid)
    }

    pub fn list_clipboard_previews(
        &self,
        limit: usize,
    ) -> Result<Vec<StoredClipboardPreview>, StorageError> {
        self.list_previews_until(limit, &|| false)
    }

    pub fn list_previews_until(
        &self,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<StoredClipboardPreview>, StorageError> {
        self.list_previews_by_kind_until(None, limit, cancelled)
    }

    pub fn list_previews_by_kind_until(
        &self,
        kind: Option<ClipboardItemKind>,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<StoredClipboardPreview>, StorageError> {
        let keys = self.require_keys()?;
        let kind_filter = kind.map(|k| k as i64);
        let count: usize = self.conn.query_row(
            "SELECT count(*) FROM clipboard_items WHERE (?1 IS NULL OR kind = ?1)",
            params![kind_filter],
            |r| r.get(0),
        )?;
        let per_item = PREVIEW_MAX_BYTES.min(4 * 1024 * 1024 / count.min(limit).max(1));
        let mut stmt = self.conn.prepare(
            "SELECT item_uid, kind, created_epoch_secs, last_used_epoch_secs, pinned, nonce, ciphertext
             FROM clipboard_items
             WHERE (?1 IS NULL OR kind = ?1)
             ORDER BY pinned DESC, last_used_epoch_secs DESC, rowid DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![kind_filter, limit as i64], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, i32>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i32>(4)? != 0,
                r.get::<_, Vec<u8>>(5)?,
                r.get::<_, Vec<u8>>(6)?,
            ))
        })?;

        let mut out = Vec::new();
        for row in rows {
            if cancelled() {
                return Err(StorageError::Cancelled);
            }
            let (uid_vec, row_kind, created, last_used, pinned, nonce, ct) = row?;
            if uid_vec.len() != 16 {
                continue;
            }
            let aad = len_prefixed_aad(&[
                b"clipboard",
                &uid_vec,
                &row_kind.to_le_bytes(),
                &SCHEMA_VERSION.to_le_bytes(),
            ]);
            let pt = decrypt_padded(&keys.clip_aead_key, &nonce, &ct, &aad)?;
            let mut rec: ClipboardPayloadRecord = serde_json::from_slice(&pt)?;
            let preview = Zeroizing::new(truncate_utf8(&rec.preview_4kb, per_item));
            let mut item_uid = [0u8; 16];
            item_uid.copy_from_slice(&uid_vec);
            out.push(StoredClipboardPreview {
                characters: rec.payload.chars().count(),
                words: rec.payload.split_whitespace().count(),
                image_bytes: cast_platform::clipboard::png_byte_len(&rec.payload),
                item_uid,
                kind: ClipboardItemKind::from_i32(row_kind),
                preview,
                source_app_id: rec.source_app_id.take(),
                created_epoch_secs: created,
                last_used_epoch_secs: last_used,
                pinned,
            });
        }
        Ok(out)
    }

    pub fn decrypt_clipboard_item(&self, item_uid: &[u8; 16]) -> Result<Option<Zeroizing<String>>, StorageError> {
        let keys = self.require_keys()?;
        let row: Option<(i32, Vec<u8>, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT kind, nonce, ciphertext FROM clipboard_items WHERE item_uid = ?1",
                params![&item_uid[..]],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((kind, nonce, ct)) = row else {
            return Ok(None);
        };
        let aad = len_prefixed_aad(&[
            b"clipboard",
            item_uid,
            &kind.to_le_bytes(),
            &SCHEMA_VERSION.to_le_bytes(),
        ]);
        let pt = decrypt_padded(&keys.clip_aead_key, &nonce, &ct, &aad)?;
        let mut rec: ClipboardPayloadRecord = serde_json::from_slice(&pt)?;
        Ok(Some(Zeroizing::new(std::mem::take(&mut rec.payload))))
    }

    pub fn set_clipboard_pinned(&self, item_uid: &[u8; 16], pinned: bool) -> Result<(), StorageError> {
        let _ = self.require_keys()?;
        self.conn.execute(
            "UPDATE clipboard_items SET pinned = ?1 WHERE item_uid = ?2",
            params![if pinned { 1 } else { 0 }, &item_uid[..]],
        )?;
        Ok(())
    }

    pub fn delete_clipboard_item(&self, item_uid: &[u8; 16]) -> Result<(), StorageError> {
        let _ = self.require_keys()?;
        self.conn.execute(
            "DELETE FROM clipboard_items WHERE item_uid = ?1",
            params![&item_uid[..]],
        )?;
        self.checkpoint_truncate()
    }

    pub fn clear_clipboard(&self, include_pinned: bool) -> Result<(), StorageError> {
        let _ = self.require_keys()?;
        if include_pinned {
            self.conn.execute("DELETE FROM clipboard_items", [])?;
        } else {
            self.conn
                .execute("DELETE FROM clipboard_items WHERE pinned = 0", [])?;
        }
        self.checkpoint_truncate()
    }

    /// Stores a plugin secret (e.g. `password` preference or OAuth token) under `ext-secret-aead`.
    pub fn put_ext_secret(
        &self,
        ext_id: &str,
        storage_key: &str,
        plaintext: &[u8],
        wall_now_secs: i64,
    ) -> Result<(), StorageError> {
        let keys = self.require_keys()?;
        let nonce = random_nonce()?;
        let aad = len_prefixed_aad(&[
            b"ext_secret",
            ext_id.as_bytes(),
            storage_key.as_bytes(),
            &SCHEMA_VERSION.to_le_bytes(),
        ]);
        let ct = encrypt_padded(&keys.ext_secret_key, &nonce, plaintext, &aad)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO ext_local_storage
             (ext_id, storage_key, is_secret, nonce, value, updated_epoch_secs)
             VALUES (?1, ?2, 1, ?3, ?4, ?5)",
            params![ext_id, storage_key, &nonce[..], &ct[..], wall_now_secs],
        )?;
        Ok(())
    }

    /// Check presence without prompting for the master key for unset preferences.
    pub fn has_ext_secret(&self, ext_id: &str, key: &str) -> Result<bool, StorageError> {
        Ok(self.ext_entry_secret(ext_id, key)? == Some(true))
    }

    pub fn get_ext_secret(
        &self,
        ext_id: &str,
        storage_key: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, StorageError> {
        let keys = self.require_keys()?;
        let row: Option<(Vec<u8>, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT nonce, value FROM ext_local_storage
                 WHERE ext_id = ?1 AND storage_key = ?2 AND is_secret = 1",
                params![ext_id, storage_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((nonce, ct)) = row else {
            return Ok(None);
        };
        let aad = len_prefixed_aad(&[
            b"ext_secret",
            ext_id.as_bytes(),
            storage_key.as_bytes(),
            &SCHEMA_VERSION.to_le_bytes(),
        ]);
        Ok(Some(decrypt_padded(
            &keys.ext_secret_key,
            &nonce,
            &ct,
            &aad,
        )?))
    }

    pub fn load_favorites(&self) -> Result<Vec<String>, StorageError> {
        let mut query = self
            .conn
            .prepare("SELECT stable_key FROM favorites ORDER BY position")?;
        Ok(query
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    pub fn save_favorites(&mut self, keys: &[String]) -> Result<(), StorageError> {
        let tx = self.conn.transaction()?;
        let deleted = tx.execute("DELETE FROM favorites", [])?;
        for (position, key) in keys.iter().enumerate() {
            tx.execute(
                "INSERT INTO favorites (position, stable_key) VALUES (?1, ?2)",
                params![position, key],
            )?;
        }
        tx.commit()?;
        if deleted > 0 {
            self.checkpoint_truncate()?;
        }
        Ok(())
    }

    pub fn load_frecency(&self) -> Result<HashMap<StableCommandKey, (f64, i64)>, StorageError> {
        let mut stmt = self
            .conn
            .prepare("SELECT stable_key, score, last_used_epoch_secs FROM frecency")?;
        let rows = stmt.query_map([], |row| {
            let key: String = row.get(0)?;
            let score: f64 = row.get(1)?;
            let ts: i64 = row.get(2)?;
            Ok((StableCommandKey(key), (score, ts)))
        })?;
        let mut map = HashMap::new();
        for r in rows {
            let (k, v) = r?;
            map.insert(k, v);
        }
        Ok(map)
    }

    pub fn upsert_frecency(
        &self,
        key: &StableCommandKey,
        score: f64,
        last_used_epoch_secs: i64,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT INTO frecency (stable_key, score, last_used_epoch_secs)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(stable_key) DO UPDATE SET
               score = excluded.score,
               last_used_epoch_secs = excluded.last_used_epoch_secs",
            params![key.as_str(), score, last_used_epoch_secs],
        )?;
        Ok(())
    }

    pub fn load_ext_grants(&self) -> Result<HashMap<String, [u8; 32]>, StorageError> {
        let mut stmt = self
            .conn
            .prepare("SELECT ext_id, manifest_cap_hash FROM ext_grants")?;
        let rows = stmt.query_map([], |row| {
            let id: String = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            Ok((id, blob))
        })?;
        let mut out = HashMap::new();
        for r in rows {
            let (id, blob) = r?;
            if blob.len() == 32 {
                let mut hash = [0u8; 32];
                hash.copy_from_slice(&blob);
                out.insert(id, hash);
            }
        }
        Ok(out)
    }

    pub fn upsert_ext_grant(
        &self,
        ext_id: &str,
        cap_hash: &[u8; 32],
        epoch_secs: i64,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT INTO ext_grants (ext_id, manifest_cap_hash, approved_epoch_secs)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(ext_id) DO UPDATE SET
               manifest_cap_hash = excluded.manifest_cap_hash,
               approved_epoch_secs = excluded.approved_epoch_secs",
            params![ext_id, &cap_hash[..], epoch_secs],
        )?;
        Ok(())
    }

    pub fn revoke_ext_grant(&self, ext_id: &str) -> Result<(), StorageError> {
        self.conn
            .execute("DELETE FROM ext_grants WHERE ext_id = ?1", params![ext_id])?;
        self.checkpoint_truncate()
    }

    /// Administrative uninstall/reinstall: atomically discard approval and all
    /// data, including OAuth credentials. Never expose this as LocalStorage.clear.
    pub fn forget_extension(&self, ext_id: &str) -> Result<(), StorageError> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM ext_grants WHERE ext_id = ?1", [ext_id])?;
        tx.execute("DELETE FROM ext_local_storage WHERE ext_id = ?1", [ext_id])?;
        tx.commit()?;
        self.checkpoint_truncate()
    }

    /// Reads an extension local storage entry. Decrypts with `ext_secret_key` and
    /// length-prefixed AAD `(ext_id, key)` when `is_secret == 1` (requiring unlocked storage).
    pub fn ext_storage_get(&self, ext_id: &str, key: &str) -> Result<Option<String>, StorageError> {
        check_guest_key(key)?;
        let row: Option<(i32, Option<Vec<u8>>, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT is_secret, nonce, value FROM ext_local_storage
                 WHERE ext_id = ?1 AND storage_key = ?2",
                params![ext_id, key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((is_secret, nonce, value)) = row else {
            return Ok(None);
        };
        if is_secret != 0 {
            let keys = self.require_keys()?;
            let nonce = nonce.ok_or(StorageError::Crypto)?;
            let aad = len_prefixed_aad(&[
                b"ext_secret",
                ext_id.as_bytes(),
                key.as_bytes(),
                &SCHEMA_VERSION.to_le_bytes(),
            ]);
            let pt = decrypt_padded(&keys.ext_secret_key, &nonce, &value, &aad)?;
            let text = std::str::from_utf8(&pt)
                .map_err(|_| StorageError::InvalidPadding)?
                .to_owned();
            Ok(Some(text))
        } else {
            let text = String::from_utf8(value).map_err(|_| StorageError::InvalidPadding)?;
            Ok(Some(text))
        }
    }

    /// Writes an extension local storage entry. Encrypts with XChaCha20-Poly1305 + random
    /// 24-byte nonce + length-prefixed AAD when `is_secret == true` (requiring unlocked storage).
    pub fn ext_storage_set(
        &self,
        ext_id: &str,
        key: &str,
        value: &str,
        is_secret: bool,
        epoch_secs: i64,
    ) -> Result<(), StorageError> {
        check_guest_key(key)?;
        let tx = self.conn.unchecked_transaction()?;
        // A caller omitting the secret flag must never downgrade an existing key.
        let previous = self.ext_entry_secret(ext_id, key)?;
        if is_secret || key.starts_with("__oauth__:") || previous == Some(true) {
            self.put_ext_secret(ext_id, key, value.as_bytes(), epoch_secs)?;
        } else {
            self.conn.execute(
                "INSERT OR REPLACE INTO ext_local_storage
                 (ext_id, storage_key, is_secret, nonce, value, updated_epoch_secs)
                 VALUES (?1, ?2, 0, NULL, ?3, ?4)",
                params![ext_id, key, value.as_bytes(), epoch_secs],
            )?;
        }
        tx.commit()?;
        if previous.is_some() {
            self.checkpoint_truncate()?;
        }
        Ok(())
    }

    fn ext_entry_secret(&self, ext_id: &str, key: &str) -> Result<Option<bool>, StorageError> {
        Ok(self
            .conn
            .query_row(
                "SELECT is_secret FROM ext_local_storage WHERE ext_id = ?1 AND storage_key = ?2",
                params![ext_id, key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn ext_storage_remove(&self, ext_id: &str, key: &str) -> Result<(), StorageError> {
        check_guest_key(key)?;
        let tx = self.conn.unchecked_transaction()?;
        if self.ext_entry_secret(ext_id, key)? == Some(true) {
            self.require_keys()?;
        }
        self.conn.execute(
            "DELETE FROM ext_local_storage WHERE ext_id = ?1 AND storage_key = ?2",
            params![ext_id, key],
        )?;
        tx.commit()?;
        self.checkpoint_truncate()
    }

    pub fn ext_storage_clear(&self, ext_id: &str, secrets_only: bool) -> Result<(), StorageError> {
        let tx = self.conn.unchecked_transaction()?;
        // OAuth has a separate removeTokens operation. GLOB treats '_' literally.
        let secrets = tx.execute(
            "DELETE FROM ext_local_storage WHERE ext_id = ?1 AND is_secret != 0
             AND storage_key NOT GLOB '__oauth__:*' AND storage_key NOT GLOB '__preference__:*'",
            [ext_id],
        )?;
        if secrets > 0 {
            self.require_keys()?;
        }
        if !secrets_only {
            tx.execute(
                "DELETE FROM ext_local_storage WHERE ext_id = ?1 AND is_secret = 0
                 AND storage_key NOT GLOB '__oauth__:*' AND storage_key NOT GLOB '__preference__:*'",
                [ext_id],
            )?;
        }
        tx.commit()?;
        self.checkpoint_truncate()
    }

    pub fn ext_storage_all(
        &self,
        ext_id: &str,
        include_secrets: bool,
    ) -> Result<BTreeMap<String, String>, StorageError> {
        let keys = if include_secrets {
            Some(self.require_keys()?)
        } else {
            None
        };
        let sql = if include_secrets {
            "SELECT storage_key, is_secret, nonce, value FROM ext_local_storage
             WHERE ext_id = ?1 AND storage_key NOT GLOB '__preference__:*' ORDER BY storage_key"
        } else {
            "SELECT storage_key, is_secret, nonce, value FROM ext_local_storage
             WHERE ext_id = ?1 AND is_secret = 0 AND storage_key NOT GLOB '__preference__:*' ORDER BY storage_key"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![ext_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i32>(1)?,
                r.get::<_, Option<Vec<u8>>>(2)?,
                r.get::<_, Vec<u8>>(3)?,
            ))
        })?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (key, is_secret, nonce, value) = row?;
            let decoded = if is_secret != 0 {
                let keys = keys.ok_or(StorageError::NotUnlocked(self.key_state))?;
                let nonce = nonce.ok_or(StorageError::Crypto)?;
                let aad = len_prefixed_aad(&[
                    b"ext_secret",
                    ext_id.as_bytes(),
                    key.as_bytes(),
                    &SCHEMA_VERSION.to_le_bytes(),
                ]);
                let pt = decrypt_padded(&keys.ext_secret_key, &nonce, &value, &aad)?;
                std::str::from_utf8(&pt)
                    .map_err(|_| StorageError::InvalidPadding)?
                    .to_owned()
            } else {
                String::from_utf8(value).map_err(|_| StorageError::InvalidPadding)?
            };
            out.insert(key, decoded);
        }
        Ok(out)
    }

    /// Truncates WAL and asserts `busy == 0` so deleted secrets do not linger in WAL frames.
    pub fn checkpoint_truncate(&self) -> Result<(), StorageError> {
        let busy: i64 = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        if busy != 0 {
            return Err(StorageError::CheckpointBusy(busy));
        }
        Ok(())
    }
}

/// Builds a collision-free length-prefixed AAD tuple `[len: u32 LE][bytes]...`.
pub fn len_prefixed_aad(parts: &[&[u8]]) -> Vec<u8> {
    let cap: usize = parts.iter().map(|p| 4 + p.len()).sum();
    let mut out = Vec::with_capacity(cap);
    for p in parts {
        out.extend_from_slice(&(p.len() as u32).to_le_bytes());
        out.extend_from_slice(p);
    }
    out
}

/// Fixed-bucket padding (256 B buckets up to 4 KiB, 4 KiB buckets above) hiding exact secret lengths.
fn pad_plaintext(pt: &[u8]) -> Zeroizing<Vec<u8>> {
    let raw_len = 4 + pt.len();
    let bucket = if raw_len <= 4096 { 256 } else { 4096 };
    let target_len = raw_len.div_ceil(bucket) * bucket;
    let mut buf = Zeroizing::new(vec![0u8; target_len]);
    buf[..4].copy_from_slice(&(pt.len() as u32).to_le_bytes());
    buf[4..4 + pt.len()].copy_from_slice(pt);
    buf
}

fn unpad_plaintext(padded: &[u8]) -> Result<Zeroizing<Vec<u8>>, StorageError> {
    if padded.len() < 4 {
        return Err(StorageError::InvalidPadding);
    }
    let len = u32::from_le_bytes([padded[0], padded[1], padded[2], padded[3]]) as usize;
    if 4 + len > padded.len() {
        return Err(StorageError::InvalidPadding);
    }
    Ok(Zeroizing::new(padded[4..4 + len].to_vec()))
}

fn encrypt_raw(
    key: &[u8; 32],
    nonce: &[u8; 24],
    pt: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, StorageError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .encrypt(XNonce::from_slice(nonce), Payload { msg: pt, aad })
        .map_err(|_| StorageError::Crypto)
}

fn decrypt_raw(
    key: &[u8; 32],
    nonce: &[u8],
    ct: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, StorageError> {
    if nonce.len() != 24 {
        return Err(StorageError::Crypto);
    }
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad })
        .map(Zeroizing::new)
        .map_err(|_| StorageError::Crypto)
}

fn encrypt_padded(
    key: &[u8; 32],
    nonce: &[u8; 24],
    pt: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, StorageError> {
    let padded = pad_plaintext(pt);
    encrypt_raw(key, nonce, &padded, aad)
}

fn decrypt_padded(
    key: &[u8; 32],
    nonce: &[u8],
    ct: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, StorageError> {
    let padded = decrypt_raw(key, nonce, ct, aad)?;
    unpad_plaintext(&padded)
}

fn random_bytes_32() -> Result<Zeroizing<[u8; 32]>, StorageError> {
    let mut buf = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *buf).map_err(|e| StorageError::Rng(e.to_string()))?;
    Ok(buf)
}

fn random_bytes_16() -> Result<[u8; 16], StorageError> {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).map_err(|e| StorageError::Rng(e.to_string()))?;
    Ok(buf)
}

fn random_nonce() -> Result<[u8; 24], StorageError> {
    let mut buf = [0u8; 24];
    getrandom::fill(&mut buf).map_err(|e| StorageError::Rng(e.to_string()))?;
    Ok(buf)
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    include!("clipboard_tests.rs");

    struct MemKeychain {
        key: Mutex<Result<Option<Zeroizing<[u8; 32]>>, KeychainError>>,
        fail_store: bool,
    }

    #[cfg(windows)]
    #[test]
    fn competing_provisioner_cannot_replace_the_first_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let mut db = Store::open(&path).unwrap();
        let key = MemKeychain::empty();
        let other = std::fs::File::create(path.with_extension("key-init")).unwrap();
        assert_eq!(db.unlock_with_keychain(&key, 1), KeyStateKind::Locked);
        assert!(key.get_master_key().unwrap().is_none());
        drop(other);
        assert_eq!(db.unlock_with_keychain(&key, 2), KeyStateKind::Unlocked);
    }

    #[test]
    fn connection_vault_is_isolated_atomic_and_reset_with_key() {
        let mut db = Store::memory().unwrap();
        let key = MemKeychain::empty();
        assert_eq!(db.unlock_with_keychain(&key, 1), KeyStateKind::Unlocked);
        let value = b"synthetic-private-credential";
        db.save_connection_vault(None, value).unwrap();
        let ct: Vec<u8> = db.conn.query_row("SELECT ciphertext FROM connection_vault", [], |r| r.get(0)).unwrap();
        assert!(!ct.windows(value.len()).any(|w| w == value));
        assert_eq!(db.ext_storage_get("builtin.connections", "connection_vault").unwrap(), None);
        assert!(db.save_connection_vault(None, b"stale").is_err());
        assert_eq!(db.connection_vault().unwrap().unwrap().as_slice(), value);
        db.reset_key(&key, 2).unwrap();
        assert!(db.connection_vault().unwrap().is_none());
        assert!(db.save_connection_vault(Some(value), b"late").is_err());
    }

    impl MemKeychain {
        fn empty() -> Self {
            Self {
                key: Mutex::new(Ok(None)),
                fail_store: false,
            }
        }
        fn with_error(err: KeychainError) -> Self {
            Self {
                key: Mutex::new(Err(err)),
                fail_store: false,
            }
        }
    }

    impl KeychainBackend for MemKeychain {
        fn get_master_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, KeychainError> {
            match &*self.key.lock().unwrap() {
                Ok(v) => Ok(v.clone()),
                Err(KeychainError::Locked) => Err(KeychainError::Locked),
                Err(KeychainError::Unavailable) => Err(KeychainError::Unavailable),
                Err(KeychainError::AccessDenied) => Err(KeychainError::AccessDenied),
                Err(KeychainError::Io(s)) => Err(KeychainError::Io(s.clone())),
            }
        }

        fn store_master_key(&self, key: &Zeroizing<[u8; 32]>) -> Result<(), KeychainError> {
            if self.fail_store {
                return Err(KeychainError::AccessDenied);
            }
            *self.key.lock().unwrap() = Ok(Some(key.clone()));
            Ok(())
        }
    }

    #[test]
    fn favorites_preserve_order_and_failed_replacement_is_atomic() {
        let mut db = Store::memory().unwrap();
        let keys = vec!["builtin.apps:z".to_string(), "builtin.files:search".to_string()];
        db.save_favorites(&keys).unwrap();
        assert!(db.save_favorites(&[keys[0].clone(), keys[0].clone()]).is_err());
        assert_eq!(db.load_favorites().unwrap(), keys);
        db.save_favorites(&[]).unwrap();
        assert!(db.load_favorites().unwrap().is_empty());
    }

    #[test]
    fn clipboard_same_second_eviction_never_discards_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("db")).unwrap();
        store.unlock_with_keychain(&MemKeychain::empty(), 0);
        for text in ["first", "second", "third"] {
            store.upsert_clipboard_text(text, None, 1, 2).unwrap();
        }
        let rows = store.list_clipboard_previews(10).unwrap();
        assert_eq!(
            rows.iter().map(|r| r.preview.as_str()).collect::<Vec<_>>(),
            ["third", "second"]
        );
    }

    #[test]
    fn encrypted_clipboard_padding_dedup_and_lock_zeroization() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("store.db");
        let kc = MemKeychain::empty();

        let mut store = Store::open(&db).unwrap();
        assert_eq!(store.unlock_with_keychain(&kc, 1000), KeyStateKind::Unlocked);

        // Short OTP and longer secret pad to the exact same 256-byte bucket!
        let uid1 = store.upsert_clipboard_text("123456", Some("com.apple.Safari"), 1001, 100).unwrap();
        let uid2 = store.upsert_clipboard_text("correct-horse-battery-staple", Some("com.apple.Safari"), 1002, 100).unwrap();
        assert_ne!(uid1, uid2);

        let lens: Vec<i64> = {
            let mut stmt = store.conn.prepare("SELECT padded_blob_len FROM clipboard_items").unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(lens[0], lens[1], "bucket padding must hide exact secret length");

        // Deduplication bumps recency while preserving pinned status
        store.set_clipboard_pinned(&uid1, true).unwrap();
        let uid1_dup = store.upsert_clipboard_text("123456", Some("com.apple.Safari"), 1050, 100).unwrap();
        assert_eq!(uid1_dup, uid1);
        let previews = store.list_clipboard_previews(10).unwrap();
        assert_eq!(previews.len(), 2);
        assert!(previews[0].pinned);
        assert_eq!(&*store.decrypt_clipboard_item(&uid1).unwrap().unwrap(), "123456");

        // SessionLocked immediately zeroizes keys and rejects reads/writes
        store.lock_and_zeroize(KeyStateKind::Locked);
        assert!(store.list_clipboard_previews(10).is_err());

        // Re-unlock with wrong key -> KeyMismatch (never overwrites DB!)
        let wrong_kc = MemKeychain {
            key: Mutex::new(Ok(Some(Zeroizing::new([99u8; 32])))),
            fail_store: false,
        };
        assert_eq!(store.unlock_with_keychain(&wrong_kc, 1100), KeyStateKind::KeyMismatch);

        // Re-unlock with AccessDenied -> AccessDenied
        let denied_kc = MemKeychain::with_error(KeychainError::AccessDenied);
        assert_eq!(store.unlock_with_keychain(&denied_kc, 1101), KeyStateKind::AccessDenied);

        // Re-unlock with original key succeeds & data is intact!
        assert_eq!(store.unlock_with_keychain(&kc, 1102), KeyStateKind::Unlocked);
        assert_eq!(store.list_clipboard_previews(10).unwrap().len(), 2);
    }

    #[test]
    fn ext_secret_aad_prevents_variable_length_boundary_collision() {
        let dir = tempfile::tempdir().unwrap();
        let kc = MemKeychain::empty();
        let mut store = Store::open(&dir.path().join("store.db")).unwrap();
        assert_eq!(store.unlock_with_keychain(&kc, 1000), KeyStateKind::Unlocked);

        store.put_ext_secret("ab", "cd", b"secret1", 1000).unwrap();
        store.put_ext_secret("a", "bcd", b"secret2", 1000).unwrap();
        assert_eq!(store.get_ext_secret("ab", "cd").unwrap().unwrap().as_slice(), b"secret1");
        assert_eq!(store.get_ext_secret("a", "bcd").unwrap().unwrap().as_slice(), b"secret2");

        // Tampering ciphertext is rejected by XChaCha20-Poly1305 AEAD
        store.conn.execute("UPDATE ext_local_storage SET value = zeroblob(64) WHERE ext_id = 'ab'", []).unwrap();
        assert!(store.get_ext_secret("ab", "cd").is_err());
    }

    #[test]
    fn reset_key_aborts_cleanly_if_keychain_store_fails() {
        let dir = tempfile::tempdir().unwrap();
        let kc = MemKeychain::empty();
        let mut store = Store::open(&dir.path().join("store.db")).unwrap();
        assert_eq!(store.unlock_with_keychain(&kc, 1000), KeyStateKind::Unlocked);
        store.upsert_clipboard_text("important", None, 1001, 100).unwrap();

        let failing_kc = MemKeychain {
            key: Mutex::new(Ok(None)),
            fail_store: true,
        };
        assert!(store.reset_key(&failing_kc, 2000).is_err());
        // Original clipboard data MUST still be intact!
        assert_eq!(store.list_clipboard_previews(10).unwrap().len(), 1);
    }

    #[test]
    fn malformed_orphan_secret_does_not_authorize_new_canary() {
        let mut db = Store::memory().unwrap();
        let kc = MemKeychain::empty();
        db.unlock_with_keychain(&kc, 1);
        db.put_ext_secret("a", "k", b"secret", 2).unwrap();
        db.lock_and_zeroize(KeyStateKind::Locked);
        db.conn.execute_batch("DELETE FROM key_meta; UPDATE ext_local_storage SET nonce=NULL;").unwrap();
        assert_eq!(db.unlock_with_keychain(&kc, 3), KeyStateKind::KeyMismatch);
    }

    #[test]
    fn clipboard_debug_redacts_payload_and_preview() {
        let mut db = Store::memory().unwrap();
        db.unlock_with_keychain(&MemKeychain::empty(), 1);
        db.upsert_clipboard_text("private sample", Some("private app"), 2, 5).unwrap();
        let record = ClipboardPayloadRecord {
            payload: "private sample".into(),
            preview_4kb: "private sample".into(),
            source_app_id: Some("private app".into()),
            exact_byte_len: 14,
        };
        let previews = db.list_clipboard_previews(1).unwrap();
        assert!(!format!("{record:?} {previews:?}").contains("private"));
    }

    #[test]
    fn audit_secret_downgrade_and_oauth_clear() {
        let mut db = Store::memory().unwrap();
        db.unlock_with_keychain(&MemKeychain::empty(), 1);
        db.ext_storage_set("a", "__oauth__:x", "token", true, 2)
            .unwrap();
        db.ext_storage_set("a", "k", "private", true, 2).unwrap();
        db.lock_and_zeroize(KeyStateKind::Locked);
        assert!(db.ext_storage_set("a", "k", "new", false, 3).is_err());
        assert!(db.ext_storage_remove("a", "k").is_err());
        assert!(db.ext_storage_clear("a", false).is_err());
    }

    #[test]
    fn password_preferences_are_not_guest_local_storage() {
        let mut db = Store::memory().unwrap();
        db.unlock_with_keychain(&MemKeychain::empty(), 1);
        let key = "__preference__:color";
        db.put_ext_secret("ext.demo", key, b"private", 1).unwrap();
        assert!(db.ext_storage_get("ext.demo", key).is_err());
        assert!(db.ext_storage_set("ext.demo", key, "replace", true, 2).is_err());
        assert!(db.ext_storage_remove("ext.demo", key).is_err());
        assert!(db.ext_storage_all("ext.demo", true).unwrap().is_empty());
        db.ext_storage_clear("ext.demo", false).unwrap();
        assert_eq!(db.get_ext_secret("ext.demo", key).unwrap().unwrap().as_slice(), b"private");
        db.forget_extension("ext.demo").unwrap();
        assert!(db.get_ext_secret("ext.demo", key).unwrap().is_none());
    }

    #[test]
    fn audit_oauth_survives_local_clear() {
        let mut db = Store::memory().unwrap();
        db.unlock_with_keychain(&MemKeychain::empty(), 1);
        db.ext_storage_set("a", "__oauth__:x", "token", true, 2)
            .unwrap();
        db.ext_storage_set("a", "k", "private", true, 2).unwrap();
        db.ext_storage_clear("a", false).unwrap();
        assert_eq!(
            db.ext_storage_get("a", "__oauth__:x").unwrap().as_deref(),
            Some("token")
        );
        assert_eq!(db.ext_storage_get("a", "k").unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    fn audit_sidecar_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let _db = Store::open(&path).unwrap();
        for suffix in ["db-wal", "db-shm"] {
            std::fs::set_permissions(
                dir.path().join(suffix),
                std::fs::Permissions::from_mode(0o644),
            )
            .unwrap();
        }
        let _second = Store::open(&path).unwrap();
        for suffix in ["db-wal", "db-shm"] {
            assert_eq!(
                dir.path()
                    .join(suffix)
                    .metadata()
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn audit_plain_wal_delete() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(&dir.path().join("db")).unwrap();
        db.ext_storage_set("a", "k", "plain", false, 1).unwrap();
        db.ext_storage_remove("a", "k").unwrap();
        assert_eq!(dir.path().join("db-wal").metadata().unwrap().len(), 0);
    }

    #[test]
    fn forget_extension_is_scoped_and_removes_credentials() {
        let mut db = Store::memory().unwrap();
        db.unlock_with_keychain(&MemKeychain::empty(), 1);
        for id in ["ext.demo", "ext.other"] {
            db.upsert_ext_grant(id, &[1; 32], 1).unwrap();
            db.ext_storage_set(id, "__oauth__:x", "token", false, 2)
                .unwrap();
            db.ext_storage_set(id, "theme", "dark", false, 3).unwrap();
            assert!(db.get_ext_secret(id, "__oauth__:x").unwrap().is_some());
        }
        db.forget_extension("ext.demo").unwrap();
        let grants = db.load_ext_grants().unwrap();
        assert!(!grants.contains_key("ext.demo"));
        assert!(grants.contains_key("ext.other"));
        assert!(db.ext_storage_all("ext.demo", true).unwrap().is_empty());
        assert_eq!(db.ext_storage_all("ext.other", true).unwrap().len(), 2);
    }

    #[test]
    fn audit_grant_wal_delete() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(&dir.path().join("db")).unwrap();
        db.upsert_ext_grant("a", &[1; 32], 1).unwrap();
        db.revoke_ext_grant("a").unwrap();
        assert_eq!(dir.path().join("db-wal").metadata().unwrap().len(), 0);
    }

    #[test]
    fn ext_storage_and_grants_enforce_encryption_and_lock_state() {
        let dir = tempfile::tempdir().unwrap();
        let kc = MemKeychain::empty();
        let mut store = Store::open(&dir.path().join("store.db")).unwrap();

        // Grants can be upserted, loaded, and revoked
        let cap_hash = [0xAB; 32];
        store.upsert_ext_grant("ext.github", &cap_hash, 1000).unwrap();
        assert_eq!(store.load_ext_grants().unwrap().get("ext.github"), Some(&cap_hash));
        store.revoke_ext_grant("ext.github").unwrap();
        assert!(!store.load_ext_grants().unwrap().contains_key("ext.github"));

        // Non-secret storage works while locked; secret writes fail closed with NotUnlocked
        store
            .ext_storage_set("ext.github", "theme", "solarized", false, 1001)
            .unwrap();
        assert_eq!(
            store.ext_storage_get("ext.github", "theme").unwrap().as_deref(),
            Some("solarized")
        );
        assert!(matches!(
            store.ext_storage_set("ext.github", "token", "ghp_secret", true, 1002),
            Err(StorageError::NotUnlocked(KeyStateKind::Locked))
        ));
        assert!(matches!(
            store.ext_storage_all("ext.github", true),
            Err(StorageError::NotUnlocked(KeyStateKind::Locked))
        ));

        // Unlock and write secret entry
        assert_eq!(store.unlock_with_keychain(&kc, 1003), KeyStateKind::Unlocked);
        store
            .ext_storage_set("ext.github", "token", "ghp_secret", true, 1004)
            .unwrap();
        assert_eq!(
            store.ext_storage_get("ext.github", "token").unwrap().as_deref(),
            Some("ghp_secret")
        );

        let all_with_secrets = store.ext_storage_all("ext.github", true).unwrap();
        assert_eq!(all_with_secrets.len(), 2);
        assert_eq!(all_with_secrets.get("theme").map(String::as_str), Some("solarized"));
        assert_eq!(all_with_secrets.get("token").map(String::as_str), Some("ghp_secret"));

        let public_only = store.ext_storage_all("ext.github", false).unwrap();
        assert_eq!(public_only.len(), 1);
        assert_eq!(public_only.get("theme").map(String::as_str), Some("solarized"));

        // Lock again: secret reads rejected, non-secret reads still work
        store.lock_and_zeroize(KeyStateKind::Locked);
        assert!(matches!(
            store.ext_storage_get("ext.github", "token"),
            Err(StorageError::NotUnlocked(KeyStateKind::Locked))
        ));
        assert_eq!(
            store.ext_storage_get("ext.github", "theme").unwrap().as_deref(),
            Some("solarized")
        );
        assert_eq!(store.ext_storage_all("ext.github", false).unwrap().len(), 1);

        // Unlock, clear secrets only, then remove and clear all
        assert_eq!(store.unlock_with_keychain(&kc, 1005), KeyStateKind::Unlocked);
        store.ext_storage_clear("ext.github", true).unwrap();
        assert_eq!(store.ext_storage_get("ext.github", "token").unwrap(), None);
        assert_eq!(
            store.ext_storage_get("ext.github", "theme").unwrap().as_deref(),
            Some("solarized")
        );

        store
            .ext_storage_set("ext.github", "extra", "val", false, 1006)
            .unwrap();
        store.ext_storage_remove("ext.github", "theme").unwrap();
        assert_eq!(store.ext_storage_get("ext.github", "theme").unwrap(), None);
        store.ext_storage_clear("ext.github", false).unwrap();
        assert!(store.ext_storage_all("ext.github", true).unwrap().is_empty());
    }

    #[test]
    fn clipboard_classification_and_kind_filtering() {
        assert_eq!(classify_clipboard_text("\0PNG 100x200"), ClipboardItemKind::Image);
        assert_eq!(classify_clipboard_text("#f0a"), ClipboardItemKind::Color);
        assert_eq!(classify_clipboard_text("#112233"), ClipboardItemKind::Color);
        assert_eq!(classify_clipboard_text("#112233cc"), ClipboardItemKind::Color);
        assert_eq!(classify_clipboard_text("rgb(255, 128, 0)"), ClipboardItemKind::Color);
        assert_eq!(classify_clipboard_text("rgba(255, 0, 128, 0.5)"), ClipboardItemKind::Color);
        assert_eq!(classify_clipboard_text("hsl(120, 100%, 50%)"), ClipboardItemKind::Color);
        assert_eq!(classify_clipboard_text("hsl(120deg 100% 50% / 50%)"), ClipboardItemKind::Color);
        assert_eq!(classify_clipboard_text("rgb(not a color)"), ClipboardItemKind::Text);
        assert_eq!(classify_clipboard_text("https://aerocast.dev/docs"), ClipboardItemKind::Link);
        assert_eq!(classify_clipboard_text("http://localhost:8080"), ClipboardItemKind::Link);
        assert_eq!(classify_clipboard_text("https://a.com\nhttps://b.com"), ClipboardItemKind::Text);
        assert_eq!(classify_clipboard_text("/usr/local/bin/aerocast"), ClipboardItemKind::File);
        assert_eq!(classify_clipboard_text("~/Documents/notes.md"), ClipboardItemKind::File);
        assert_eq!(classify_clipboard_text(r"C:\Users\alice\report.pdf"), ClipboardItemKind::File);
        assert_eq!(classify_clipboard_text("// rust comment"), ClipboardItemKind::Text);
        assert_eq!(classify_clipboard_text("just plain text"), ClipboardItemKind::Text);

        let mut store = Store::memory().unwrap();
        store.unlock_with_keychain(&MemKeychain::empty(), 0);
        store.upsert_clipboard_text("plain hello", None, 1, 50).unwrap();
        store.upsert_clipboard_text("https://example.org", None, 2, 50).unwrap();
        store.upsert_clipboard_text("#ff00aa", None, 3, 50).unwrap();
        store.upsert_clipboard_text("/etc/hosts", None, 4, 50).unwrap();
        store.upsert_clipboard_text("\0PNG 64x64", None, 5, 50).unwrap();

        let all = store.list_previews_by_kind_until(None, 50, &|| false).unwrap();
        assert_eq!(all.len(), 5);
        assert_eq!(all[0].kind, ClipboardItemKind::Image);

        let links = store
            .list_previews_by_kind_until(Some(ClipboardItemKind::Link), 50, &|| false)
            .unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, ClipboardItemKind::Link);
        assert_eq!(links[0].preview.as_str(), "https://example.org");

        let colors = store
            .list_previews_by_kind_until(Some(ClipboardItemKind::Color), 50, &|| false)
            .unwrap();
        assert_eq!(colors.len(), 1);
        assert_eq!(colors[0].kind, ClipboardItemKind::Color);

        let files = store
            .list_previews_by_kind_until(Some(ClipboardItemKind::File), 50, &|| false)
            .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].kind, ClipboardItemKind::File);
    }
}
