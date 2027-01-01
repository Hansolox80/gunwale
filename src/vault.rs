//! Lazy local AES-256-GCM encrypted vault (zero RAM when unused).
//!
//! Security model:
//! - 100% local SQLite storage (`vault.sqlite3`) with every sensitive field
//!   encrypted under a random 256-bit master key using AES-256-GCM and a fresh
//!   96-bit random nonce per encrypted blob (`base64(nonce || ciphertext || tag)`).
//! - Master key (`vault.key`) is sealed with Windows DPAPI (`CryptProtectData`
//!   with `CRYPTPROTECT_UI_FORBIDDEN`) on Windows. On Linux it is kept in the
//!   system keyring and `vault.key` only says which entry it is; without a
//!   keyring, and on macOS, the key stays in that file with `0o600` permissions,
//!   and the page of the passwords says so. (The macOS keychain ties an entry to the
//!   signature of the program. Without a paid Apple account every version has another
//!   one, so each update would ask for the password of the keychain, or lose the vault.)
//! - Private Browsing (`ephemeral = true`) performs **zero** disk reads or
//!   writes: reads return empty collections and writes return an explicit error.
//! - Payment methods **never** store CVV codes.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, Generate};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::autofill;
use crate::platform;

/// SQLite vault database filename inside the profile data directory.
pub const VAULT_DB_FILE: &str = "vault.sqlite3";
/// Master key filename inside the profile data directory.
pub const VAULT_KEY_FILE: &str = "vault.key";

const PRIVATE_BROWSING_ERR: &str = "vault is disabled in Private Browsing";
const KIND_PASSWORD: &str = "password";
const KIND_PAYMENT: &str = "payment";
const KIND_CONTACT: &str = "contact";
const KIND_DOCUMENT: &str = "document";

const NONCE_LEN: usize = 12;
const GCM_TAG_LEN: usize = 16;
const MASTER_KEY_LEN: usize = 32;
const CSV_HEADER: &str = "name,url,username,password,note\n";
/// A column of our own, there only when a password got an apostrophe (see `as_text`). It says in which
/// rows: a password can have one of its own, and other browsers don't mark theirs.
const MARKED_PASSWORD: &str = "password_apostrophe";

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Saved website login credential.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PasswordEntry {
    pub id: i64,
    pub origin: String,
    pub username: String,
    pub password: String,
    pub note: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Saved payment card (intentionally omits CVV — CVV is never stored).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PaymentMethod {
    pub id: i64,
    pub nickname: String,
    pub cardholder: String,
    pub brand: String,
    pub last4: String,
    pub number: String,
    pub exp_month: u8,
    pub exp_year: u16,
    pub created_at: i64,
}

/// Saved personal/address contact profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContactProfile {
    pub id: i64,
    pub label: String,
    pub full_name: String,
    pub email: String,
    pub phone: String,
    pub street: String,
    pub city: String,
    pub postal_code: String,
    pub country: String,
    pub created_at: i64,
}

/// Saved identity or personal document record.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DocumentEntry {
    pub id: i64,
    pub label: String,
    pub doc_type: String,
    pub number: String,
    pub country: String,
    pub issued_at: String,
    pub expires_at: String,
    pub notes: String,
    pub created_at: i64,
}

/// Which entries have something that the lists leave out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretKind {
    Password,
    Payment,
    Document,
}

/// Item counts across all four vault categories.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VaultCounts {
    pub passwords: usize,
    pub payments: usize,
    pub contacts: usize,
    pub documents: usize,
}

#[derive(Serialize, Deserialize)]
struct PasswordPayload {
    origin: String,
    username: String,
    password: String,
    note: String,
}

#[derive(Serialize, Deserialize)]
struct PaymentPayload {
    nickname: String,
    cardholder: String,
    brand: String,
    last4: String,
    number: String,
    exp_month: u8,
    exp_year: u16,
}

#[derive(Serialize, Deserialize)]
struct ContactPayload {
    label: String,
    full_name: String,
    email: String,
    phone: String,
    street: String,
    city: String,
    postal_code: String,
    country: String,
}

#[derive(Serialize, Deserialize)]
struct DocumentPayload {
    label: String,
    doc_type: String,
    number: String,
    country: String,
    issued_at: String,
    expires_at: String,
    notes: String,
}

/// What `vault.key` holds, followed by the entry's id, once the key itself is
/// in the system keyring.
const IN_KEYRING: &str = "keyring:";

/// The system keyring, where there is one that can hold the vault key.
pub trait Keyring: Sync {
    /// The value saved under `id`. Never asks the person anything.
    fn load(&self, id: &str) -> Result<Vec<u8>, KeyringError>;
    /// Have the system ask for the keyring's password. Waits for the answer:
    /// never call it on the UI thread.
    fn unlock(&self, id: &str) -> Result<(), KeyringError>;
    /// Save `value` under `id`. With `ask`, a locked keyring is unlocked first,
    /// as in [`Keyring::unlock`].
    fn store(&self, id: &str, value: &[u8], ask: bool) -> Result<(), KeyringError>;
    /// Delete what is saved under `id`. Never asks the person anything.
    fn remove(&self, id: &str) -> Result<(), KeyringError>;
}

/// Take everything out of a vault that is open somewhere, without its key.
fn empty(database: &Path) -> rusqlite::Result<()> {
    let conn = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(std::time::Duration::from_secs(1))?;
    conn.execute_batch("PRAGMA secure_delete = ON; DELETE FROM vault_items; PRAGMA wal_checkpoint(TRUNCATE);")
}

/// Held while the key moves to the keyring and while the vault is erased, or a move that ends late
/// would bring the key file back.
static KEY_FILE: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyringError {
    Locked,
    /// The keyring is open and has no such entry.
    Missing,
    Failed(String),
}

/// Why the vault could not be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// The system keyring that holds the key is locked, or not answering.
    KeyringLocked,
    /// The key is gone, or this computer can't open it: what was saved cannot be read.
    KeyMissing,
    /// The file is no database any more.
    Damaged,
    Other(String),
}

impl From<String> for OpenError {
    fn from(e: String) -> Self {
        Self::Other(e)
    }
}

struct VaultInner {
    conn: Connection,
    key: [u8; MASTER_KEY_LEN],
}

impl Drop for VaultInner {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.key);
    }
}

/// Local encrypted vault handle.
///
/// Callers should hold `Option<Vault>` and call [`Vault::open`] lazily on first
/// access so the vault uses 0 bytes of RAM and zero SQLite handles when unused.
pub struct Vault {
    inner: Option<VaultInner>,
}

impl Vault {
    /// Open (or initialize) the local vault inside `data_dir`.
    ///
    /// When `ephemeral == true` (Private Browsing), performs zero disk reads or
    /// writes: every read returns empty and every write returns an error.
    pub fn open(data_dir: &Path, ephemeral: bool) -> Result<Self, OpenError> {
        Self::open_in(data_dir, ephemeral, platform::keyring())
    }

    fn open_in(
        data_dir: &Path,
        ephemeral: bool,
        keyring: Option<&'static dyn Keyring>,
    ) -> Result<Self, OpenError> {
        if ephemeral {
            return Ok(Self { inner: None });
        }
        crate::owner_only::create_dir(data_dir)
            .map_err(|e| format!("failed to create vault directory: {e}"))?;
        let key_path = data_dir.join(VAULT_KEY_FILE);
        let db_path = data_dir.join(VAULT_DB_FILE);
        let is_new = !key_path.exists();
        if is_new && has_items(&db_path) {
            // A new key would hide for good that the old one is missing.
            return Err(OpenError::KeyMissing);
        }
        let key = load_or_create_master_key(&key_path, keyring)?;
        let vault = Self::open_database(&db_path, key)?;
        if let Some(keyring) = keyring
            && keyring_entry(&key_path).is_none()
        {
            // Off the UI thread: the system may ask for the keyring's password,
            // which only a new vault is worth interrupting the person for.
            let _ = std::thread::Builder::new().name("vault-key".into()).spawn(move || {
                if let Err(e) = move_key_to_keyring(&key_path, keyring, is_new) {
                    tracing::info!("the vault key stays in its file: {e}");
                }
            });
        }
        Ok(vault)
    }

    /// Delete the vault in `data_dir` with its key, open or not. A window that has it open closes it next.
    pub fn erase(data_dir: &Path) -> Result<(), String> {
        let (id, erased) = Self::erase_files(data_dir);
        if let Some((keyring, id)) = platform::keyring().zip(id) {
            // Off the UI thread: a keyring can take seconds to answer.
            let _ = std::thread::Builder::new().name("vault-key".into()).spawn(move || {
                if let Err(e) = keyring.remove(&id) {
                    tracing::warn!("the key of the erased vault stays in the system keyring: {e:?}");
                }
            });
        }
        erased
    }

    /// The entry of the keyring that is left over, and whether every file is gone. The key goes first:
    /// without it nothing can read what a failure leaves behind.
    fn erase_files(data_dir: &Path) -> (Option<String>, Result<(), String>) {
        let _no_move = KEY_FILE.lock().unwrap_or_else(PoisonError::into_inner);
        let key_path = data_dir.join(VAULT_KEY_FILE);
        let id = keyring_entry(&key_path);
        let database = data_dir.join(VAULT_DB_FILE);
        let beside = |suffix: &str| -> PathBuf {
            let mut name = database.clone().into_os_string();
            name.push(suffix);
            name.into()
        };
        let mut erased = Ok(());
        for path in [key_path, database.clone(), beside("-wal"), beside("-shm"), beside("-journal")] {
            match fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    if path == database && empty(&database).is_ok() {
                        // Another window still has it open, and Windows keeps it for that. Nothing is
                        // in it any more, so the next start puts a new vault in its place.
                        break;
                    }
                    erased = Err(format!("failed to delete {}: {e}", path.display()));
                }
                _ => {}
            }
        }
        (id, erased)
    }

    /// Open a vault directly at `db_path` with an explicit 32-byte AES-256 key.
    ///
    /// Useful for isolated tests without touching OS key protection (DPAPI).
    pub fn open_with_key(db_path: &Path, key: [u8; MASTER_KEY_LEN]) -> Result<Self, String> {
        Self::open_database(db_path, key).map_err(|e| format!("{e:?}"))
    }

    fn open_database(db_path: &Path, key: [u8; MASTER_KEY_LEN]) -> Result<Self, OpenError> {
        if let Some(parent) = db_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            crate::owner_only::create_dir(parent)
                .map_err(|e| format!("failed to create vault db parent directory: {e}"))?;
        }
        crate::owner_only::prepare_file(db_path).map_err(|e| format!("failed to create vault database: {e}"))?;
        let conn = Connection::open(db_path)
            .map_err(|e| format!("failed to open vault database: {e}"))?;
        configure_sqlite(&conn).map_err(|e| match e.sqlite_error_code() {
            Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => {
                tracing::warn!("the vault is damaged: {e}");
                OpenError::Damaged
            }
            _ => OpenError::Other(format!("failed to initialize vault schema: {e}")),
        })?;
        Ok(Self { inner: Some(VaultInner { conn, key }) })
    }

    /// Returns `true` when this vault is disabled for Private Browsing.
    pub fn is_ephemeral(&self) -> bool {
        self.inner.is_none()
    }

    fn require_writable(&self) -> Result<&VaultInner, String> {
        self.inner.as_ref().ok_or_else(|| PRIVATE_BROWSING_ERR.to_string())
    }

    // -----------------------------------------------------------------------
    // Passwords
    // -----------------------------------------------------------------------

    /// List all saved passwords ordered by most recently updated first.
    pub fn list_passwords(&self) -> Result<Vec<PasswordEntry>, String> {
        self.passwords(None)
    }

    /// Return passwords whose stored origin strictly matches `page_url`
    /// (enforcing [`autofill::origin_matches`], including HTTPS→HTTP downgrade refusal).
    /// The others stay encrypted.
    pub fn passwords_for_origin(&self, page_url: &str) -> Result<Vec<PasswordEntry>, String> {
        let Some(origin) = autofill::normalize_origin(page_url) else { return Ok(Vec::new()) };
        let mut found = self.passwords(Some(&origin))?;
        // Someone who can write to the file can change the column, but not what is encrypted.
        found.retain(|p| autofill::origin_matches(&p.origin, page_url));
        Ok(found)
    }

    /// What is secret in one entry. `None` when it is gone or has none.
    pub fn secret(&self, kind: SecretKind, id: i64) -> Result<Option<String>, String> {
        let found = match kind {
            SecretKind::Password => self.list_passwords()?.into_iter().find(|e| e.id == id).map(|e| e.password),
            SecretKind::Payment => self.list_payments()?.into_iter().find(|e| e.id == id).map(|e| e.number),
            SecretKind::Document => self.list_documents()?.into_iter().find(|e| e.id == id).map(|e| e.number),
        };
        Ok(found.filter(|secret| !secret.is_empty()))
    }

    fn passwords(&self, origin: Option<&str>) -> Result<Vec<PasswordEntry>, String> {
        self.items(KIND_PASSWORD, origin, |id, saved: PasswordPayload, created_at, updated_at| PasswordEntry {
            id,
            origin: saved.origin,
            username: saved.username,
            password: saved.password,
            note: saved.note,
            created_at,
            updated_at,
        })
    }

    /// Insert a new password (`id <= 0`) or update an existing one (`id > 0`).
    pub fn save_password(&self, entry: &PasswordEntry) -> Result<PasswordEntry, String> {
        let inner = self.require_writable()?;
        let origin = canonicalize_origin_for_storage(&entry.origin);
        let payload = PasswordPayload {
            origin: origin.clone(),
            username: entry.username.clone(),
            password: entry.password.clone(),
            note: entry.note.clone(),
        };
        let payload_enc = encrypt_json(&inner.key, &payload)?;
        let now = unix_now();

        if entry.id > 0 {
            let existing_created = fetch_created_at(&inner.conn, entry.id, KIND_PASSWORD)?
                .ok_or_else(|| format!("password entry {} not found", entry.id))?;
            inner
                .conn
                .execute(
                    "UPDATE vault_items
                     SET label = '', origin = ?1, payload_enc = ?2, updated_at = ?3
                     WHERE id = ?4 AND kind = ?5",
                    params![origin, payload_enc, now, entry.id, KIND_PASSWORD],
                )
                .map_err(|e| format!("update password failed: {e}"))?;
            Ok(PasswordEntry {
                id: entry.id,
                origin,
                username: payload.username,
                password: payload.password,
                note: payload.note,
                created_at: existing_created,
                updated_at: now,
            })
        } else {
            let created_at = if entry.created_at > 0 { entry.created_at } else { now };
            inner
                .conn
                .execute(
                    "INSERT INTO vault_items (kind, label, origin, payload_enc, created_at, updated_at)
                     VALUES (?1, '', ?2, ?3, ?4, ?5)",
                    params![KIND_PASSWORD, origin, payload_enc, created_at, now],
                )
                .map_err(|e| format!("insert password failed: {e}"))?;
            let id = inner.conn.last_insert_rowid();
            Ok(PasswordEntry {
                id,
                origin,
                username: payload.username,
                password: payload.password,
                note: payload.note,
                created_at,
                updated_at: now,
            })
        }
    }

    /// Delete a saved password by `id`. Returns `Ok(true)` if a row was deleted.
    pub fn delete_password(&self, id: i64) -> Result<bool, String> {
        self.delete_by_kind(id, KIND_PASSWORD)
    }

    /// Delete all saved passwords. Returns the number of rows removed.
    pub fn clear_passwords(&self) -> Result<usize, String> {
        let inner = self.require_writable()?;
        inner
            .conn
            .execute("DELETE FROM vault_items WHERE kind = ?1", [KIND_PASSWORD])
            .map_err(|e| format!("clear_passwords failed: {e}"))
    }

    // -----------------------------------------------------------------------
    // Payments
    // -----------------------------------------------------------------------

    /// List all saved payment methods ordered by most recently updated first.
    pub fn list_payments(&self) -> Result<Vec<PaymentMethod>, String> {
        self.items(KIND_PAYMENT, None, |id, saved: PaymentPayload, created_at, _| PaymentMethod {
            id,
            nickname: saved.nickname,
            cardholder: saved.cardholder,
            brand: saved.brand,
            last4: saved.last4,
            number: saved.number,
            exp_month: saved.exp_month,
            exp_year: saved.exp_year,
            created_at,
        })
    }

    /// Insert (`id <= 0`) or update (`id > 0`) a payment method.
    ///
    /// Auto-derives `brand` and `last4` from the card digits. Never stores CVV.
    pub fn save_payment(&self, entry: &PaymentMethod) -> Result<PaymentMethod, String> {
        let inner = self.require_writable()?;
        let digits: String = entry.number.chars().filter(char::is_ascii_digit).collect();
        let (brand, last4) = if !digits.is_empty() {
            (detect_card_brand(&digits).to_string(), derive_last4(&digits))
        } else {
            let brand = if entry.brand.trim().is_empty() {
                "Card".to_string()
            } else {
                entry.brand.trim().to_string()
            };
            let last4: String =
                entry.last4.chars().filter(char::is_ascii_digit).take(4).collect();
            (brand, last4)
        };

        let payload = PaymentPayload {
            nickname: entry.nickname.trim().to_string(),
            cardholder: entry.cardholder.trim().to_string(),
            brand,
            last4,
            number: digits,
            exp_month: entry.exp_month,
            exp_year: entry.exp_year,
        };
        let payload_enc = encrypt_json(&inner.key, &payload)?;
        let now = unix_now();

        if entry.id > 0 {
            let existing_created = fetch_created_at(&inner.conn, entry.id, KIND_PAYMENT)?
                .ok_or_else(|| format!("payment entry {} not found", entry.id))?;
            inner
                .conn
                .execute(
                    "UPDATE vault_items
                     SET label = '', origin = '', payload_enc = ?1, updated_at = ?2
                     WHERE id = ?3 AND kind = ?4",
                    params![payload_enc, now, entry.id, KIND_PAYMENT],
                )
                .map_err(|e| format!("update payment failed: {e}"))?;
            Ok(PaymentMethod {
                id: entry.id,
                nickname: payload.nickname,
                cardholder: payload.cardholder,
                brand: payload.brand,
                last4: payload.last4,
                number: payload.number,
                exp_month: payload.exp_month,
                exp_year: payload.exp_year,
                created_at: existing_created,
            })
        } else {
            let created_at = if entry.created_at > 0 { entry.created_at } else { now };
            inner
                .conn
                .execute(
                    "INSERT INTO vault_items (kind, label, origin, payload_enc, created_at, updated_at)
                     VALUES (?1, '', '', ?2, ?3, ?4)",
                    params![KIND_PAYMENT, payload_enc, created_at, now],
                )
                .map_err(|e| format!("insert payment failed: {e}"))?;
            let id = inner.conn.last_insert_rowid();
            Ok(PaymentMethod {
                id,
                nickname: payload.nickname,
                cardholder: payload.cardholder,
                brand: payload.brand,
                last4: payload.last4,
                number: payload.number,
                exp_month: payload.exp_month,
                exp_year: payload.exp_year,
                created_at,
            })
        }
    }

    /// Delete a payment method by `id`. Returns `Ok(true)` if a row was deleted.
    pub fn delete_payment(&self, id: i64) -> Result<bool, String> {
        self.delete_by_kind(id, KIND_PAYMENT)
    }

    // -----------------------------------------------------------------------
    // Contacts
    // -----------------------------------------------------------------------

    /// List all saved contact profiles ordered by most recently updated first.
    pub fn list_contacts(&self) -> Result<Vec<ContactProfile>, String> {
        self.items(KIND_CONTACT, None, |id, saved: ContactPayload, created_at, _| ContactProfile {
            id,
            label: saved.label,
            full_name: saved.full_name,
            email: saved.email,
            phone: saved.phone,
            street: saved.street,
            city: saved.city,
            postal_code: saved.postal_code,
            country: saved.country,
            created_at,
        })
    }

    /// Insert (`id <= 0`) or update (`id > 0`) a contact profile.
    pub fn save_contact(&self, entry: &ContactProfile) -> Result<ContactProfile, String> {
        let inner = self.require_writable()?;
        let payload = ContactPayload {
            label: entry.label.trim().to_string(),
            full_name: entry.full_name.trim().to_string(),
            email: entry.email.trim().to_string(),
            phone: entry.phone.trim().to_string(),
            street: entry.street.trim().to_string(),
            city: entry.city.trim().to_string(),
            postal_code: entry.postal_code.trim().to_string(),
            country: entry.country.trim().to_string(),
        };
        let payload_enc = encrypt_json(&inner.key, &payload)?;
        let now = unix_now();

        if entry.id > 0 {
            let existing_created = fetch_created_at(&inner.conn, entry.id, KIND_CONTACT)?
                .ok_or_else(|| format!("contact entry {} not found", entry.id))?;
            inner
                .conn
                .execute(
                    "UPDATE vault_items
                     SET label = '', origin = '', payload_enc = ?1, updated_at = ?2
                     WHERE id = ?3 AND kind = ?4",
                    params![payload_enc, now, entry.id, KIND_CONTACT],
                )
                .map_err(|e| format!("update contact failed: {e}"))?;
            Ok(ContactProfile {
                id: entry.id,
                label: payload.label,
                full_name: payload.full_name,
                email: payload.email,
                phone: payload.phone,
                street: payload.street,
                city: payload.city,
                postal_code: payload.postal_code,
                country: payload.country,
                created_at: existing_created,
            })
        } else {
            let created_at = if entry.created_at > 0 { entry.created_at } else { now };
            inner
                .conn
                .execute(
                    "INSERT INTO vault_items (kind, label, origin, payload_enc, created_at, updated_at)
                     VALUES (?1, '', '', ?2, ?3, ?4)",
                    params![KIND_CONTACT, payload_enc, created_at, now],
                )
                .map_err(|e| format!("insert contact failed: {e}"))?;
            let id = inner.conn.last_insert_rowid();
            Ok(ContactProfile {
                id,
                label: payload.label,
                full_name: payload.full_name,
                email: payload.email,
                phone: payload.phone,
                street: payload.street,
                city: payload.city,
                postal_code: payload.postal_code,
                country: payload.country,
                created_at,
            })
        }
    }

    /// Delete a contact profile by `id`. Returns `Ok(true)` if a row was deleted.
    pub fn delete_contact(&self, id: i64) -> Result<bool, String> {
        self.delete_by_kind(id, KIND_CONTACT)
    }

    // -----------------------------------------------------------------------
    // Documents
    // -----------------------------------------------------------------------

    /// List all saved documents ordered by most recently updated first.
    pub fn list_documents(&self) -> Result<Vec<DocumentEntry>, String> {
        self.items(KIND_DOCUMENT, None, |id, saved: DocumentPayload, created_at, _| DocumentEntry {
            id,
            label: saved.label,
            doc_type: saved.doc_type,
            number: saved.number,
            country: saved.country,
            issued_at: saved.issued_at,
            expires_at: saved.expires_at,
            notes: saved.notes,
            created_at,
        })
    }

    /// Insert (`id <= 0`) or update (`id > 0`) a document entry.
    pub fn save_document(&self, entry: &DocumentEntry) -> Result<DocumentEntry, String> {
        let inner = self.require_writable()?;
        let payload = DocumentPayload {
            label: entry.label.trim().to_string(),
            doc_type: entry.doc_type.trim().to_string(),
            number: entry.number.trim().to_string(),
            country: entry.country.trim().to_string(),
            issued_at: entry.issued_at.trim().to_string(),
            expires_at: entry.expires_at.trim().to_string(),
            notes: entry.notes.clone(),
        };
        let payload_enc = encrypt_json(&inner.key, &payload)?;
        let now = unix_now();

        if entry.id > 0 {
            let existing_created = fetch_created_at(&inner.conn, entry.id, KIND_DOCUMENT)?
                .ok_or_else(|| format!("document entry {} not found", entry.id))?;
            inner
                .conn
                .execute(
                    "UPDATE vault_items
                     SET label = '', origin = '', payload_enc = ?1, updated_at = ?2
                     WHERE id = ?3 AND kind = ?4",
                    params![payload_enc, now, entry.id, KIND_DOCUMENT],
                )
                .map_err(|e| format!("update document failed: {e}"))?;
            Ok(DocumentEntry {
                id: entry.id,
                label: payload.label,
                doc_type: payload.doc_type,
                number: payload.number,
                country: payload.country,
                issued_at: payload.issued_at,
                expires_at: payload.expires_at,
                notes: payload.notes,
                created_at: existing_created,
            })
        } else {
            let created_at = if entry.created_at > 0 { entry.created_at } else { now };
            inner
                .conn
                .execute(
                    "INSERT INTO vault_items (kind, label, origin, payload_enc, created_at, updated_at)
                     VALUES (?1, '', '', ?2, ?3, ?4)",
                    params![KIND_DOCUMENT, payload_enc, created_at, now],
                )
                .map_err(|e| format!("insert document failed: {e}"))?;
            let id = inner.conn.last_insert_rowid();
            Ok(DocumentEntry {
                id,
                label: payload.label,
                doc_type: payload.doc_type,
                number: payload.number,
                country: payload.country,
                issued_at: payload.issued_at,
                expires_at: payload.expires_at,
                notes: payload.notes,
                created_at,
            })
        }
    }

    /// Delete a document entry by `id`. Returns `Ok(true)` if a row was deleted.
    pub fn delete_document(&self, id: i64) -> Result<bool, String> {
        self.delete_by_kind(id, KIND_DOCUMENT)
    }

    // -----------------------------------------------------------------------
    // Global operations & counts
    // -----------------------------------------------------------------------

    /// Delete every item across all vault categories.
    pub fn wipe_all(&self) -> Result<usize, String> {
        let inner = self.require_writable()?;
        inner
            .conn
            .execute("DELETE FROM vault_items", [])
            .map_err(|e| format!("wipe_all failed: {e}"))
    }

    /// Return item counts across all four vault categories without decrypting
    /// any payloads.
    pub fn counts(&self) -> VaultCounts {
        let Some(inner) = self.inner.as_ref() else {
            return VaultCounts::default();
        };
        let mut counts = VaultCounts::default();
        let Ok(mut stmt) =
            inner.conn.prepare("SELECT kind, COUNT(*) FROM vault_items GROUP BY kind")
        else {
            return counts;
        };
        let Ok(rows) = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        }) else {
            return counts;
        };
        for row in rows.flatten() {
            let n = row.1.max(0) as usize;
            match row.0.as_str() {
                KIND_PASSWORD => counts.passwords = n,
                KIND_PAYMENT => counts.payments = n,
                KIND_CONTACT => counts.contacts = n,
                KIND_DOCUMENT => counts.documents = n,
                _ => {}
            }
        }
        counts
    }

    // -----------------------------------------------------------------------
    // Standard CSV import / export (Chrome, Edge, Brave, Firefox, Bitwarden)
    // -----------------------------------------------------------------------

    /// Export saved passwords in RFC 4180 CSV format compatible with Chrome,
    /// Edge, Brave, Firefox, and Bitwarden (`name,url,username,password,note`), and how many passwords
    /// got an apostrophe in front because a spreadsheet would run them. Our import takes it away again.
    pub fn export_passwords_csv(&self) -> Result<(String, usize), String> {
        let entries = self.list_passwords()?;
        let marked = entries.iter().filter(|entry| is_formula(&entry.password)).count();
        let mut out = String::from(CSV_HEADER);
        if marked > 0 {
            out.insert_str(CSV_HEADER.len() - 1, &format!(",{MARKED_PASSWORD}"));
        }
        for entry in entries {
            let name = display_name_for_origin(&entry.origin);
            out.push_str(&csv_escape(&as_text(&name)));
            out.push(',');
            out.push_str(&csv_escape(&as_text(&entry.origin)));
            out.push(',');
            out.push_str(&csv_escape(&as_text(&entry.username)));
            out.push(',');
            let mark = is_formula(&entry.password);
            if mark {
                out.push_str(&csv_escape(&format!("'{}", entry.password)));
            } else {
                out.push_str(&csv_escape(&entry.password));
            }
            out.push(',');
            out.push_str(&csv_escape(&as_text(&entry.note)));
            if marked > 0 {
                out.push_str(if mark { ",yes" } else { "," });
            }
            out.push('\n');
        }
        Ok((out, marked))
    }

    /// Parse passwords from a Chrome/Edge/Brave/Firefox/Bitwarden CSV string.
    pub fn parse_passwords_csv(csv: &str) -> Option<Vec<PasswordEntry>> {
        parse_passwords_csv(csv)
    }

    /// Import passwords from a standard CSV string, skipping exact duplicates.
    ///
    /// Returns `Ok((imported, skipped_duplicates))`, or `None` for a file whose first line does not
    /// name the columns.
    pub fn import_passwords_csv(&self, csv: &str) -> Result<Option<(usize, usize)>, String> {
        let inner = self.require_writable()?;
        let Some(parsed) = parse_passwords_csv(csv) else { return Ok(None) };
        let existing = self.list_passwords()?;
        let mut seen: HashSet<(String, String, String)> = existing
            .into_iter()
            .map(|e| (canonicalize_origin_for_storage(&e.origin), e.username, e.password))
            .collect();

        let mut imported = 0usize;
        let mut skipped = 0usize;
        // All of them or none: a file imported by halves can't be told from a whole one.
        let whole = inner.conn.unchecked_transaction().map_err(|e| format!("begin the import failed: {e}"))?;
        for entry in parsed {
            let key = (
                canonicalize_origin_for_storage(&entry.origin),
                entry.username.clone(),
                entry.password.clone(),
            );
            if !seen.insert(key) {
                skipped += 1;
                continue;
            }
            self.save_password(&entry)?;
            imported += 1;
        }
        whole.commit().map_err(|e| format!("end the import failed: {e}"))?;
        Ok(Some((imported, skipped)))
    }

    /// The saved items of one kind, the last changed first. A damaged one is left out, so that it
    /// doesn't take the others with it. When none can be read, the key is not the one of this file.
    fn items<P: for<'de> Deserialize<'de>, T>(
        &self,
        kind: &str,
        origin: Option<&str>,
        make: impl Fn(i64, P, i64, i64) -> T,
    ) -> Result<Vec<T>, String> {
        let Some(inner) = self.inner.as_ref() else { return Ok(Vec::new()) };
        let failed = |e: rusqlite::Error| format!("read {kind} items failed: {e}");
        let mut stmt = inner
            .conn
            .prepare(
                "SELECT id, payload_enc, created_at, updated_at
                 FROM vault_items
                 WHERE kind = ?1 AND (?2 IS NULL OR origin = ?2)
                 ORDER BY updated_at DESC, id DESC",
            )
            .map_err(failed)?;
        let rows = stmt
            .query_map(params![kind, origin], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?, row.get::<_, i64>(3)?))
            })
            .map_err(failed)?;

        let mut items = Vec::new();
        let mut damaged = None;
        for row in rows {
            let item = row.map_err(failed).and_then(|(id, saved, created_at, updated_at)| {
                Ok(make(id, decrypt_json(&inner.key, &saved)?, created_at, updated_at))
            });
            match item {
                Ok(item) => items.push(item),
                Err(e) => {
                    tracing::warn!("a saved {kind} can't be read: {e}");
                    damaged = Some(e);
                }
            }
        }
        match damaged {
            Some(e) if items.is_empty() => Err(e),
            _ => Ok(items),
        }
    }

    fn delete_by_kind(&self, id: i64, kind: &str) -> Result<bool, String> {
        let inner = self.require_writable()?;
        let affected = inner
            .conn
            .execute("DELETE FROM vault_items WHERE id = ?1 AND kind = ?2", params![id, kind])
            .map_err(|e| format!("delete {kind} failed: {e}"))?;
        Ok(affected > 0)
    }
}

// ---------------------------------------------------------------------------
// Card brand & last4 derivation
// ---------------------------------------------------------------------------

/// Derive the last up to 4 ASCII digits from a card number string.
pub fn derive_last4(number: &str) -> String {
    let digits: String = number.chars().filter(char::is_ascii_digit).collect();
    if digits.len() <= 4 {
        digits
    } else {
        digits[digits.len() - 4..].to_string()
    }
}

/// Detect major payment card network from card digits (never stores or inspects CVV).
pub fn detect_card_brand(number: &str) -> &'static str {
    let digits: String = number.chars().filter(char::is_ascii_digit).collect();
    if digits.starts_with('4') {
        return "Visa";
    }
    if digits.len() >= 2 {
        let p2: u32 = digits[..2].parse().unwrap_or(0);
        if p2 == 34 || p2 == 37 {
            return "Amex";
        }
        if (51..=55).contains(&p2) {
            return "Mastercard";
        }
        if p2 == 65 {
            return "Discover";
        }
        if p2 == 36 || p2 == 38 {
            return "Diners Club";
        }
    }
    if digits.len() >= 3 {
        let p3: u32 = digits[..3].parse().unwrap_or(0);
        if (644..=649).contains(&p3) {
            return "Discover";
        }
        if (300..=305).contains(&p3) {
            return "Diners Club";
        }
    }
    if digits.len() >= 4 {
        let p4: u32 = digits[..4].parse().unwrap_or(0);
        if (2221..=2720).contains(&p4) {
            return "Mastercard";
        }
        if p4 == 6011 {
            return "Discover";
        }
        if (3528..=3589).contains(&p4) {
            return "JCB";
        }
    }
    "Card"
}

// ---------------------------------------------------------------------------
// Standard CSV parsing & escaping (RFC 4180)
// ---------------------------------------------------------------------------

/// Parse passwords from Chrome, Edge, Brave, Firefox, or Bitwarden CSV exports.
///
/// Maps headers case-insensitively (`url`/`origin`/`login_uri`,
/// `username`/`login_username`, `password`/`login_password`, `name`/`title`,
/// `note`/`notes`) and supports RFC 4180 quoted multiline fields and escaped
/// `""` quotes. `None` when the first line has no column for the address or the password.
pub fn parse_passwords_csv(csv: &str) -> Option<Vec<PasswordEntry>> {
    let input = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    let records = parse_rfc4180_records(input);
    let mut iter = records.into_iter().filter(|r| !r.iter().all(|c| c.trim().is_empty()));
    let header = iter.next()?;

    let mut url_col: Option<usize> = None;
    let mut user_col: Option<usize> = None;
    let mut pass_col: Option<usize> = None;
    let mut name_col: Option<usize> = None;
    let mut note_col: Option<usize> = None;
    let mut type_col: Option<usize> = None;
    let mut mark_col: Option<usize> = None;

    for (idx, col) in header.iter().enumerate() {
        match col.trim().to_ascii_lowercase().as_str() {
            "url" | "origin" | "login_uri" | "uri" | "website" | "hostname" => {
                url_col.get_or_insert(idx);
            }
            "username" | "login_username" | "user" | "email" => {
                user_col.get_or_insert(idx);
            }
            "password" | "login_password" | "pass" => {
                pass_col.get_or_insert(idx);
            }
            "name" | "title" => {
                name_col.get_or_insert(idx);
            }
            "note" | "notes" | "extra" => {
                note_col.get_or_insert(idx);
            }
            "type" => {
                type_col.get_or_insert(idx);
            }
            MARKED_PASSWORD => {
                mark_col.get_or_insert(idx);
            }
            _ => {}
        }
    }

    let (url_idx, pass_idx) = (url_col?, pass_col?);
    let text = |row: &[String], col: Option<usize>| {
        col.and_then(|i| row.get(i)).map(|cell| from_text(cell).to_string()).unwrap_or_default()
    };

    let mut out = Vec::new();
    for row in iter {
        if let Some(t_idx) = type_col {
            let kind = row.get(t_idx).map(|s| s.trim()).unwrap_or("");
            if !kind.is_empty() && !kind.eq_ignore_ascii_case("login") {
                continue;
            }
        }

        let raw_url = row.get(url_idx).map(|s| s.trim()).unwrap_or("");
        let username = text(&row, user_col);
        let marked = mark_col.and_then(|i| row.get(i)).is_some_and(|mark| mark.trim().eq_ignore_ascii_case("yes"));
        let password = row.get(pass_idx).map(String::as_str).unwrap_or_default();
        // A spreadsheet that saved the file again can have taken the apostrophe for its own.
        let password = password.strip_prefix('\'').filter(|_| marked).unwrap_or(password).to_string();
        let note = text(&row, note_col);
        let _name = name_col.and_then(|i| row.get(i));

        if raw_url.is_empty() {
            continue;
        }
        let Some(origin) = normalize_csv_origin(raw_url) else {
            continue;
        };
        if username.is_empty() && password.is_empty() {
            continue;
        }

        out.push(PasswordEntry {
            id: 0,
            origin,
            username,
            password,
            note,
            created_at: 0,
            updated_at: 0,
        });
    }
    Some(out)
}

fn normalize_csv_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if let Some(norm) = autofill::normalize_origin(trimmed) {
        return Some(norm);
    }
    if !trimmed.contains("://") && !trimmed.is_empty() {
        return autofill::normalize_origin(&format!("https://{trimmed}"));
    }
    None
}

fn parse_rfc4180_records(input: &str) -> Vec<Vec<String>> {
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' if field.is_empty() => {
                    in_quotes = true;
                }
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                }
                other => {
                    field.push(other);
                }
            }
        }
    }

    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        records.push(row);
    }
    records
}

/// Whether a spreadsheet would run the cell as a formula instead of showing it. A phone number
/// (`+55 11 98765-4321`) or a name (`@someone`) does nothing there and must stay as it is. `+A1` and
/// `+1-1` stay too: they only show another cell or a number. Some programs skip the spaces in front.
fn is_formula(cell: &str) -> bool {
    if cell.starts_with(['\t', '\r', '\n']) {
        return true;
    }
    let mut letters = cell.trim_start().chars();
    match letters.next() {
        Some('=') => true,
        Some('+' | '-' | '@') => {
            !letters.all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        }
        _ => false,
    }
}

/// The cell with an apostrophe in front when it is a formula, or looks like one marked this way
/// already: [`from_text`] always gives back what was there.
fn as_text(cell: &str) -> Cow<'_, str> {
    if is_formula(cell.trim_start_matches('\'')) { Cow::Owned(format!("'{cell}")) } else { Cow::Borrowed(cell) }
}

fn from_text(cell: &str) -> &str {
    cell.strip_prefix('\'').filter(|rest| is_formula(rest.trim_start_matches('\''))).unwrap_or(cell)
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        let mut escaped = String::with_capacity(field.len() + 2);
        escaped.push('"');
        for ch in field.chars() {
            if ch == '"' {
                escaped.push('"');
            }
            escaped.push(ch);
        }
        escaped.push('"');
        escaped
    } else {
        field.to_string()
    }
}

fn display_name_for_origin(origin: &str) -> String {
    Url::parse(origin)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| origin.to_string())
}

fn canonicalize_origin_for_storage(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(norm) = autofill::normalize_origin(trimmed) {
        return norm;
    }
    if !trimmed.is_empty()
        && !trimmed.contains("://")
        && let Some(norm) = autofill::normalize_origin(&format!("https://{trimmed}"))
    {
        return norm;
    }
    trimmed.to_string()
}

// ---------------------------------------------------------------------------
// SQLite setup
// ---------------------------------------------------------------------------

/// Whether a file of an earlier session holds something that a key encrypted.
fn has_items(db_path: &Path) -> bool {
    db_path.is_file()
        && Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .and_then(|conn| conn.query_row("SELECT EXISTS(SELECT 1 FROM vault_items)", [], |row| row.get(0)))
            .unwrap_or(false)
}

fn configure_sqlite(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA cache_size = -256;
         PRAGMA temp_store = FILE;
         PRAGMA synchronous = NORMAL;
         PRAGMA secure_delete = ON;
         CREATE TABLE IF NOT EXISTS vault_items (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             kind TEXT NOT NULL,
             label TEXT NOT NULL,
             origin TEXT NOT NULL DEFAULT '',
             payload_enc TEXT NOT NULL,
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_vault_items_kind ON vault_items(kind);
         CREATE INDEX IF NOT EXISTS idx_vault_items_kind_origin ON vault_items(kind, origin);",
    )
}

fn fetch_created_at(conn: &Connection, id: i64, kind: &str) -> Result<Option<i64>, String> {
    conn.query_row(
        "SELECT created_at FROM vault_items WHERE id = ?1 AND kind = ?2",
        params![id, kind],
        |row| row.get::<_, i64>(0),
    )
    .optional()
    .map_err(|e| format!("failed to query vault item {id}: {e}"))
}

// ---------------------------------------------------------------------------
// AES-256-GCM encryption helpers
// ---------------------------------------------------------------------------

/// Encrypt `plaintext` with AES-256-GCM and a fresh random 96-bit nonce.
///
/// Output format: `base64(nonce_12_bytes || ciphertext_with_tag)`.
pub fn encrypt_blob(key: &[u8; MASTER_KEY_LEN], plaintext: &[u8]) -> Result<String, String> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| format!("invalid AES-256-GCM key: {e}"))?;
    let nonce_bytes = <[u8; NONCE_LEN]>::generate();
    let ciphertext = cipher
        .encrypt(&Nonce::from(nonce_bytes), plaintext)
        .map_err(|e| format!("AES-256-GCM encryption failed: {e}"))?;

    let mut combined = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&ciphertext);
    Ok(BASE64.encode(combined))
}

/// Decrypt a blob produced by [`encrypt_blob`].
pub fn decrypt_blob(key: &[u8; MASTER_KEY_LEN], encoded: &str) -> Result<Vec<u8>, String> {
    let raw = BASE64
        .decode(encoded.trim())
        .map_err(|e| format!("invalid base64 vault payload: {e}"))?;
    let parts = raw.split_first_chunk::<NONCE_LEN>().filter(|(_, rest)| rest.len() >= GCM_TAG_LEN);
    let Some((nonce, ciphertext)) = parts else { return Err("corrupted vault payload: too short".to_string()) };
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| format!("invalid AES-256-GCM key: {e}"))?;
    cipher
        .decrypt(&Nonce::from(*nonce), ciphertext)
        .map_err(|_| "AES-256-GCM decryption failed (wrong key or tampered data)".to_string())
}

fn encrypt_json<T: Serialize>(key: &[u8; MASTER_KEY_LEN], value: &T) -> Result<String, String> {
    let mut json =
        serde_json::to_vec(value).map_err(|e| format!("failed to serialize vault payload: {e}"))?;
    let encrypted = encrypt_blob(key, &json);
    zeroize_bytes(&mut json);
    encrypted
}

fn decrypt_json<T: for<'de> Deserialize<'de>>(
    key: &[u8; MASTER_KEY_LEN],
    encoded: &str,
) -> Result<T, String> {
    let mut plaintext = decrypt_blob(key, encoded)?;
    let parsed = serde_json::from_slice(&plaintext)
        .map_err(|e| format!("failed to deserialize vault payload: {e}"));
    zeroize_bytes(&mut plaintext);
    parsed
}

fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf {
        // SAFETY: `b` is a valid, exclusively borrowed mutable reference.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

// ---------------------------------------------------------------------------
// OS-protected master key persistence
// ---------------------------------------------------------------------------

/// The entry of the system keyring that holds the key, when it is there.
fn keyring_entry(key_path: &Path) -> Option<String> {
    let id = fs::read_to_string(key_path).ok()?.trim().strip_prefix(IN_KEYRING)?.to_string();
    (!id.is_empty()).then_some(id)
}

/// Have the system ask for the password of the keyring that holds the key of
/// the vault in `data_dir`, and wait for the answer. Not for the UI thread.
pub fn unlock_keyring(data_dir: &Path) -> bool {
    let Some((keyring, id)) = platform::keyring().zip(keyring_entry(&data_dir.join(VAULT_KEY_FILE))) else {
        return false;
    };
    match keyring.unlock(&id) {
        Ok(()) => true,
        Err(e) => {
            tracing::info!("the system keyring was not unlocked: {e:?}");
            false
        }
    }
}

/// The id of its entry, once the keyring gave the same key back.
fn store_in_keyring(key: &[u8; MASTER_KEY_LEN], keyring: &dyn Keyring, ask: bool) -> Result<String, String> {
    let id = format!("{:032x}", u128::from(u64::generate()) << 64 | u128::from(u64::generate()));
    let mut stored = keyring.store(&id, key, ask).and_then(|()| keyring.load(&id)).map_err(|e| format!("{e:?}"))?;
    let same = stored[..] == key[..];
    zeroize_bytes(&mut stored);
    if same { Ok(id) } else { Err("the keyring changed it".into()) }
}

/// Whether the key lies in a file that whoever reads the profile can use: macOS, and Linux without a
/// keyring. On Windows the account of the person protects that file.
pub fn key_is_readable(data_dir: &Path) -> bool {
    let key_path = data_dir.join(VAULT_KEY_FILE);
    cfg!(not(windows)) && key_path.exists() && keyring_entry(&key_path).is_none()
}

/// The key in a key file. Outside Windows the file holds it as it is, so what was read is wiped.
fn read_key_file(key_path: &Path) -> Result<[u8; MASTER_KEY_LEN], String> {
    let mut protected = fs::read(key_path).map_err(|e| format!("failed to read vault key file: {e}"))?;
    let key = unprotect_key_bytes(&protected);
    zeroize_bytes(&mut protected);
    key
}

/// Move a key that is still in its file to the system keyring. The file is
/// replaced only after the keyring gave the same key back.
fn move_key_to_keyring(key_path: &Path, keyring: &dyn Keyring, ask: bool) -> Result<(), String> {
    let mut key = read_key_file(key_path)?;
    let stored = store_in_keyring(&key, keyring, ask);
    zeroize_bytes(&mut key);
    let id = stored?;
    let _no_erase = KEY_FILE.lock().unwrap_or_else(PoisonError::into_inner);
    if !key_path.exists() {
        return keyring.remove(&id).map_err(|e| format!("{e:?}"));
    }
    write_key_file(key_path, format!("{IN_KEYRING}{id}").as_bytes())
}

fn load_or_create_master_key(
    key_path: &Path,
    keyring: Option<&dyn Keyring>,
) -> Result<[u8; MASTER_KEY_LEN], OpenError> {
    if let Some(id) = keyring_entry(key_path) {
        let mut saved = match keyring.map(|k| k.load(&id)) {
            Some(Ok(saved)) => saved,
            Some(Err(KeyringError::Missing)) => return Err(OpenError::KeyMissing),
            other => {
                tracing::info!("the system keyring cannot be read: {other:?}");
                return Err(OpenError::KeyringLocked);
            }
        };
        let key = <[u8; MASTER_KEY_LEN]>::try_from(saved.as_slice())
            .map_err(|_| OpenError::Other(format!("invalid vault key in the keyring: {} bytes", saved.len())));
        zeroize_bytes(&mut saved);
        return key;
    }
    if key_path.exists() {
        return read_key_file(key_path).map_err(|e| {
            tracing::warn!("the key of the vault can't be opened: {e}");
            OpenError::KeyMissing
        });
    }

    let key = <[u8; MASTER_KEY_LEN]>::generate();
    // An open keyring takes it at once, and then it never touches the disk. A locked one is asked in
    // the background: what the person saves meanwhile must not be lost.
    match keyring.map(|k| store_in_keyring(&key, k, false)) {
        Some(Ok(id)) => write_key_file(key_path, format!("{IN_KEYRING}{id}").as_bytes())?,
        _ => {
            let mut protected = protect_key_bytes(&key)?;
            let written = write_key_file(key_path, &protected);
            zeroize_bytes(&mut protected);
            written?;
        }
    }
    Ok(key)
}

#[cfg(target_os = "windows")]
fn protect_key_bytes(key: &[u8; MASTER_KEY_LEN]) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };
    use windows::core::PCWSTR;

    let mut input_copy = *key;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input_copy.len() as u32,
        pbData: input_copy.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    // SAFETY: `in_blob` points to `input_copy` for the duration of the call;
    // `out_blob` is allocated by DPAPI and freed via `LocalFree` below.
    let res = unsafe {
        CryptProtectData(
            &in_blob,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    zeroize_bytes(&mut input_copy);
    res.map_err(|e| format!("DPAPI CryptProtectData failed: {e}"))?;

    if out_blob.pbData.is_null() || out_blob.cbData == 0 {
        return Err("DPAPI CryptProtectData returned empty buffer".to_string());
    }

    // SAFETY: `out_blob.pbData` is valid for `out_blob.cbData` bytes until `LocalFree`.
    let protected = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let vec = slice.to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
        vec
    };
    Ok(protected)
}

#[cfg(target_os = "windows")]
fn unprotect_key_bytes(protected: &[u8]) -> Result<[u8; MASTER_KEY_LEN], String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };

    if protected.is_empty() {
        return Err("vault key file is empty".to_string());
    }
    let mut input_copy = protected.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input_copy.len() as u32,
        pbData: input_copy.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    // SAFETY: `in_blob` points to `input_copy` for the duration of the call;
    // `out_blob` is allocated by DPAPI, wiped, and freed via `LocalFree`.
    unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    }
    .map_err(|e| format!("DPAPI CryptUnprotectData failed: {e}"))?;

    if out_blob.pbData.is_null() {
        return Err("DPAPI CryptUnprotectData returned null buffer".to_string());
    }

    // SAFETY: `out_blob.pbData` is valid for `out_blob.cbData` bytes until `LocalFree`.
    unsafe {
        let slice = std::slice::from_raw_parts_mut(out_blob.pbData, out_blob.cbData as usize);
        let res = if slice.len() == MASTER_KEY_LEN {
            let mut key = [0u8; MASTER_KEY_LEN];
            key.copy_from_slice(slice);
            Ok(key)
        } else {
            Err(format!(
                "invalid vault master key length: expected {MASTER_KEY_LEN}, got {}",
                slice.len()
            ))
        };
        zeroize_bytes(slice);
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
        res
    }
}

#[cfg(not(target_os = "windows"))]
fn protect_key_bytes(key: &[u8; MASTER_KEY_LEN]) -> Result<Vec<u8>, String> {
    Ok(key.to_vec())
}

#[cfg(not(target_os = "windows"))]
fn unprotect_key_bytes(raw: &[u8]) -> Result<[u8; MASTER_KEY_LEN], String> {
    if raw.len() != MASTER_KEY_LEN {
        return Err(format!(
            "invalid vault master key length: expected {MASTER_KEY_LEN}, got {}",
            raw.len()
        ));
    }
    let mut key = [0u8; MASTER_KEY_LEN];
    key.copy_from_slice(raw);
    Ok(key)
}

/// Puts `bytes` in the place of the key file. What was in it is written over: a file that is only
/// replaced leaves its content on the disk. (A disk that copies on writing keeps the old blocks anyway.)
fn write_key_file(key_path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;

    // On Windows it was never in the clear.
    let before = cfg!(unix).then(|| fs::OpenOptions::new().write(true).open(key_path).ok()).flatten();
    // A name that nobody can know or prepare, and that two windows never share.
    let tmp_path = key_path.with_extension(format!("{:016x}.tmp", u64::generate()));
    let written = crate::owner_only::create_new_file(&tmp_path)
        .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()))
        .and_then(|()| fs::rename(&tmp_path, key_path));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("failed to write the vault key file: {e}"));
    }
    if let Some(mut old) = before {
        let len = old.metadata().map_or(0, |m| m.len()).min(4096);
        if let Err(e) = old.write_all(&vec![0; len as usize]).and_then(|()| old.sync_all()) {
            tracing::warn!("the old key file was not written over: {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tempfile::tempdir;

    fn test_key(seed: u8) -> [u8; MASTER_KEY_LEN] {
        [seed; MASTER_KEY_LEN]
    }

    #[test]
    fn aes_gcm_roundtrip_and_wrong_key_failure() {
        let key = test_key(0x42);
        let wrong_key = test_key(0x99);
        let secret = b"correct-horse-battery-staple!";

        let enc1 = encrypt_blob(&key, secret).expect("encrypt 1");
        let enc2 = encrypt_blob(&key, secret).expect("encrypt 2");
        assert_ne!(enc1, enc2, "fresh random nonce must produce distinct ciphertexts");

        let dec = decrypt_blob(&key, &enc1).expect("decrypt with right key");
        assert_eq!(dec, secret);

        let err = decrypt_blob(&wrong_key, &enc1).expect_err("wrong key must fail");
        assert!(err.contains("decryption failed"), "unexpected error: {err}");

        // Tampered ciphertext must fail authentication tag verification.
        let mut raw = BASE64.decode(&enc1).expect("decode");
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        let tampered = BASE64.encode(raw);
        assert!(decrypt_blob(&key, &tampered).is_err());
    }

    /// `tests/vault-1.0-b8.sqlite3` was written by 1.0-b8 with `aes-gcm` 0.10.
    #[test]
    fn a_vault_of_an_earlier_version_opens() {
        let dir = tempdir().expect("tempdir");
        let file = dir.path().join(VAULT_DB_FILE);
        fs::write(&file, include_bytes!("../tests/vault-1.0-b8.sqlite3")).expect("the old vault");
        let vault = Vault::open_with_key(&file, test_key(0x5a)).expect("open");
        assert_eq!(vault.counts(), VaultCounts { passwords: 1, payments: 1, contacts: 1, documents: 1 });
        let login = vault.list_passwords().expect("passwords").remove(0);
        let shown = [&login.origin, &login.username, &login.password, &login.note].map(String::as_str);
        assert_eq!(shown, ["https://example.com", "ana@example.com", "sénha-пароль-1", "work"]);
        assert_eq!(vault.list_payments().expect("cards").remove(0).number, "4111111111111111");
        assert_eq!(vault.list_contacts().expect("contacts").remove(0).full_name, "Ana Example");
        assert_eq!(vault.list_documents().expect("documents").remove(0).number, "X1234567");
        // And it goes on with what this version writes.
        vault.save_password(&PasswordEntry { password: "new".into(), ..login }).expect("save");
        assert_eq!(vault.list_passwords().expect("passwords").remove(0).password, "new");
    }

    #[test]
    fn sqlite_file_contains_no_plaintext_secrets() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join(VAULT_DB_FILE);
        let secret_pass = "SuperSecretPassword_XYZ_987654321!";
        let secret_user = "alice.secret.user@example.test";
        let secret_card = "4111222233334444";
        let secret_doc = "PASSPORT-99887766";

        {
            let vault = Vault::open_with_key(&db_path, test_key(0x11)).expect("open");
            vault
                .save_password(&PasswordEntry {
                    origin: "https://example.com/login".into(),
                    username: secret_user.into(),
                    password: secret_pass.into(),
                    note: "ultra-confidential-note".into(),
                    ..Default::default()
                })
                .expect("save password");
            vault
                .save_payment(&PaymentMethod {
                    nickname: "Personal Visa".into(),
                    cardholder: "Alice Secret".into(),
                    number: secret_card.into(),
                    exp_month: 12,
                    exp_year: 2029,
                    ..Default::default()
                })
                .expect("save payment");
            vault
                .save_document(&DocumentEntry {
                    label: "Main Passport".into(),
                    doc_type: "Passport".into(),
                    number: secret_doc.into(),
                    country: "US".into(),
                    ..Default::default()
                })
                .expect("save doc");
        }

        // Inspect both main SQLite file and WAL file (if present) for any plaintext leak.
        let mut combined_bytes = fs::read(&db_path).expect("read sqlite file");
        let wal_path = dir.path().join(format!("{VAULT_DB_FILE}-wal"));
        if wal_path.exists() {
            combined_bytes.extend_from_slice(&fs::read(&wal_path).expect("read wal"));
        }
        let haystack = String::from_utf8_lossy(&combined_bytes);
        assert!(!haystack.contains(secret_pass), "plaintext password leaked to SQLite!");
        assert!(!haystack.contains(secret_user), "plaintext username leaked to SQLite!");
        assert!(!haystack.contains("ultra-confidential-note"), "plaintext note leaked!");
        assert!(!haystack.contains(secret_card), "plaintext card number leaked!");
        assert!(!haystack.contains("Alice Secret"), "plaintext cardholder leaked!");
        assert!(!haystack.contains(secret_doc), "plaintext document number leaked!");
    }

    #[test]
    fn crud_for_all_four_kinds_and_counts_and_wipe() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join(VAULT_DB_FILE);
        let vault = Vault::open_with_key(&db_path, test_key(0x22)).expect("open");

        assert_eq!(vault.counts(), VaultCounts::default());

        // 1. Passwords: insert, list, origin match, update, delete, clear
        let saved_pw = vault
            .save_password(&PasswordEntry {
                origin: "https://GitHub.com:443/login".into(),
                username: "octocat".into(),
                password: "pw1".into(),
                note: "work".into(),
                ..Default::default()
            })
            .expect("insert password");
        assert!(saved_pw.id > 0);
        assert_eq!(saved_pw.origin, "https://github.com");

        let updated_pw = vault
            .save_password(&PasswordEntry {
                id: saved_pw.id,
                origin: "https://github.com".into(),
                username: "octocat".into(),
                password: "pw2".into(),
                note: "updated".into(),
                ..Default::default()
            })
            .expect("update password");
        assert_eq!(updated_pw.id, saved_pw.id);
        assert_eq!(updated_pw.password, "pw2");
        assert_eq!(updated_pw.created_at, saved_pw.created_at);

        let matched = vault.passwords_for_origin("https://github.com/settings").expect("match");
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].password, "pw2");
        let downgraded = vault.passwords_for_origin("http://github.com/login").expect("downgrade");
        assert!(downgraded.is_empty(), "HTTPS credential must never match HTTP page");

        // 2. Payments: insert, auto-derive brand & last4, update, delete
        let saved_pay = vault
            .save_payment(&PaymentMethod {
                nickname: "Travel Card".into(),
                cardholder: "Jane Doe".into(),
                number: "4532 0151 1283 0366".into(),
                exp_month: 8,
                exp_year: 2028,
                ..Default::default()
            })
            .expect("insert payment");
        assert_eq!(saved_pay.brand, "Visa");
        assert_eq!(saved_pay.last4, "0366");
        assert_eq!(saved_pay.number, "4532015112830366");

        let amex = vault
            .save_payment(&PaymentMethod {
                nickname: "Corp".into(),
                cardholder: "Jane Doe".into(),
                number: "3782-822463-10005".into(),
                exp_month: 1,
                exp_year: 2030,
                ..Default::default()
            })
            .expect("insert amex");
        assert_eq!(amex.brand, "Amex");
        assert_eq!(amex.last4, "0005");

        let mc = vault
            .save_payment(&PaymentMethod {
                nickname: "MC".into(),
                cardholder: "Jane Doe".into(),
                number: "5425233430109903".into(),
                exp_month: 5,
                exp_year: 2029,
                ..Default::default()
            })
            .expect("insert mc");
        assert_eq!(mc.brand, "Mastercard");
        assert_eq!(mc.last4, "9903");

        assert!(vault.delete_payment(amex.id).expect("delete amex"));
        assert!(!vault.delete_payment(amex.id).expect("delete missing"));

        // 3. Contacts: insert, update, list, delete
        let saved_contact = vault
            .save_contact(&ContactProfile {
                label: "Home".into(),
                full_name: "Jane Doe".into(),
                email: "jane@example.com".into(),
                phone: "+1-555-0100".into(),
                street: "123 Main St".into(),
                city: "Springfield".into(),
                postal_code: "12345".into(),
                country: "US".into(),
                ..Default::default()
            })
            .expect("insert contact");
        assert_eq!(vault.list_contacts().expect("list contacts").len(), 1);
        let updated_contact = vault
            .save_contact(&ContactProfile {
                id: saved_contact.id,
                city: "Shelbyville".into(),
                ..saved_contact.clone()
            })
            .expect("update contact");
        assert_eq!(updated_contact.city, "Shelbyville");

        // 4. Documents: insert, update, list, delete
        let saved_doc = vault
            .save_document(&DocumentEntry {
                label: "Passport".into(),
                doc_type: "Passport".into(),
                number: "X1234567".into(),
                country: "US".into(),
                issued_at: "2020-01-01".into(),
                expires_at: "2030-01-01".into(),
                notes: "Keep safe".into(),
                ..Default::default()
            })
            .expect("insert document");
        assert_eq!(vault.list_documents().expect("list docs").len(), 1);
        let updated_doc = vault
            .save_document(&DocumentEntry {
                id: saved_doc.id,
                notes: "Renew in 2029".into(),
                ..saved_doc.clone()
            })
            .expect("update document");
        assert_eq!(updated_doc.notes, "Renew in 2029");

        // Counts check
        assert_eq!(
            vault.counts(),
            VaultCounts { passwords: 1, payments: 2, contacts: 1, documents: 1 }
        );

        // Delete individual items & clear_passwords
        assert!(vault.delete_contact(saved_contact.id).expect("delete contact"));
        assert!(vault.delete_document(saved_doc.id).expect("delete doc"));
        assert!(vault.delete_password(saved_pw.id).expect("delete pw"));
        assert_eq!(
            vault.counts(),
            VaultCounts { passwords: 0, payments: 2, contacts: 0, documents: 0 }
        );

        vault
            .save_password(&PasswordEntry {
                origin: "https://a.test".into(),
                username: "u".into(),
                password: "p".into(),
                ..Default::default()
            })
            .expect("save pw");
        assert_eq!(vault.clear_passwords().expect("clear_passwords"), 1);
        assert_eq!(vault.counts().passwords, 0);

        // Wipe all
        assert_eq!(vault.wipe_all().expect("wipe_all"), 2);
        assert_eq!(vault.counts(), VaultCounts::default());
    }

    #[test]
    fn exported_cells_are_no_formulas_and_come_back_as_they_were() {
        for cell in ["=2+5", "=cmd|'/C calc'!A0", "@SUM(1)", "+A1+B2", "-1+cmd|x", "\t=1", "\r=1", "'=1", "''=1"] {
            let marked = as_text(cell);
            assert!(marked.starts_with('\'') && marked.len() == cell.len() + 1, "{marked}");
            assert_eq!(from_text(&marked), cell);
        }
        for cell in ["", "me@a.test", "+55 11 98765-4321", "-abc", "@someone", "'quoted'", "'"] {
            assert_eq!(as_text(cell), cell);
            assert_eq!(from_text(cell), cell);
        }
    }

    #[test]
    fn passwords_that_look_like_formulas_are_marked_and_come_back() {
        let dir = tempdir().expect("tempdir");
        let vault = Vault::open_with_key(&dir.path().join("a.sqlite3"), test_key(0x31)).expect("open");
        let passwords = [
            "=CMD|'/C calc'!A0", "+1+cmd|' /C calc'!A0", "-2+3+cmd|x", "@SUM(1+1)*cmd|x", "\t=1", "\r=1", "@P,a\"ss!",
            "'=CMD|x", "''", "'", "-abc", "+5511", "=", " =1", "\n=1", " +cmd|x", " ' =1", "' =1", "+A1", "plain", " a",
        ];
        for (i, password) in passwords.iter().enumerate() {
            let entry = PasswordEntry {
                origin: format!("https://site{i}.test"),
                username: password.to_string(),
                password: password.to_string(),
                note: password.to_string(),
                ..Default::default()
            };
            vault.save_password(&entry).expect("save");
        }
        let (csv, marked) = vault.export_passwords_csv().expect("export");
        assert!(csv.starts_with("name,url,username,password,note,password_apostrophe\n"));
        assert_eq!(marked, 11);
        for row in parse_rfc4180_records(&csv).iter().skip(1) {
            for cell in row {
                assert!(!is_formula(cell), "a spreadsheet would run {cell:?}");
            }
        }
        let again = Vault::open_with_key(&dir.path().join("b.sqlite3"), test_key(0x32)).expect("open");
        assert_eq!(again.import_passwords_csv(&csv).expect("import"), Some((passwords.len(), 0)));
        let there = again.list_passwords().expect("list");
        for password in passwords {
            let same = |e: &&PasswordEntry| e.password == password && e.username == password && e.note == password;
            assert_eq!(there.iter().filter(same).count(), 1, "{password:?}");
        }
        // Another program doesn't mark anything: there the apostrophe belongs to the password.
        let foreign = parse_passwords_csv("url,username,password\nhttps://a.test,me,'=CMD|x\n").expect("columns");
        assert_eq!(foreign[0].password, "'=CMD|x");
    }

    #[test]
    fn a_csv_without_known_columns_is_not_an_empty_one() {
        assert_eq!(parse_passwords_csv("https://a.test,me,secret\n"), None);
        assert_eq!(parse_passwords_csv(""), None);
        assert_eq!(parse_passwords_csv("url,password\n"), Some(vec![]));
    }

    #[test]
    fn csv_export_import_roundtrip_with_quotes_commas_and_multiline() {
        let dir = tempdir().expect("tempdir");
        let vault1 = Vault::open_with_key(&dir.path().join("v1.sqlite3"), test_key(0x31))
            .expect("open v1");

        vault1
            .save_password(&PasswordEntry {
                origin: "https://example.com".into(),
                username: "alice, \"admin\"".into(),
                password: "p@ss,w\"ord\nline2".into(),
                note: "line 1\nline \"2\", with comma".into(),
                ..Default::default()
            })
            .expect("save complex");
        vault1
            .save_password(&PasswordEntry {
                origin: "http://localhost:8080".into(),
                username: "dev".into(),
                password: "simple".into(),
                note: String::new(),
                ..Default::default()
            })
            .expect("save simple");

        let (csv, marked) = vault1.export_passwords_csv().expect("export");
        assert!(csv.starts_with("name,url,username,password,note\n"));
        assert_eq!(marked, 0);

        let vault2 = Vault::open_with_key(&dir.path().join("v2.sqlite3"), test_key(0x32))
            .expect("open v2");
        let (imported, skipped) = vault2.import_passwords_csv(&csv).expect("import 1").expect("known columns");
        assert_eq!((imported, skipped), (2, 0));

        // Re-importing the exact same CSV skips all duplicates.
        let (imported2, skipped2) = vault2.import_passwords_csv(&csv).expect("import 2").expect("known columns");
        assert_eq!((imported2, skipped2), (0, 2));

        let listed = vault2.list_passwords().expect("list");
        assert_eq!(listed.len(), 2);
        let complex = listed.iter().find(|p| p.origin == "https://example.com").expect("complex");
        assert_eq!(complex.username, "alice, \"admin\"");
        assert_eq!(complex.password, "p@ss,w\"ord\nline2");
        assert_eq!(complex.note, "line 1\nline \"2\", with comma");
    }

    #[test]
    fn csv_parser_supports_chrome_firefox_and_bitwarden_headers() {
        // Firefox logins.csv format (with BOM and CRLF)
        let firefox_csv = "\u{feff}\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\"\r\n\
\"https://mozilla.org/login\",\"fox\",\"secret123\",\"\",\"https://mozilla.org\"\r\n";
        let fx = parse_passwords_csv(firefox_csv).unwrap();
        assert_eq!(fx.len(), 1);
        assert_eq!(fx[0].origin, "https://mozilla.org");
        assert_eq!(fx[0].username, "fox");
        assert_eq!(fx[0].password, "secret123");

        // Bitwarden CSV format (includes non-login note row that must be skipped)
        let bitwarden_csv = "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n\
Work,0,login,GitLab,\"my, note\",,0,https://gitlab.com/users/sign_in,dev@co.io,bwPass!,\n\
Personal,0,note,WiFi,\"home wifi\",,0,,,,\n";
        let bw = parse_passwords_csv(bitwarden_csv).unwrap();
        assert_eq!(bw.len(), 1);
        assert_eq!(bw[0].origin, "https://gitlab.com");
        assert_eq!(bw[0].username, "dev@co.io");
        assert_eq!(bw[0].password, "bwPass!");
        assert_eq!(bw[0].note, "my, note");

        // Chrome / Edge / Brave format with Android app entry skipped and bare host upgraded
        let chrome_csv = "NAME,URL,USERNAME,PASSWORD,NOTE\n\
App,android://hash@com.app,u,p,\n\
Site,https://brave.com/login,user1,pass1,note1\n";
        let ch = parse_passwords_csv(chrome_csv).unwrap();
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].origin, "https://brave.com");
        assert_eq!(ch[0].username, "user1");
        assert_eq!(ch[0].password, "pass1");
        assert_eq!(ch[0].note, "note1");
    }

    #[test]
    fn private_browsing_ephemeral_mode_touches_no_disk_and_refuses_writes() {
        let dir = tempdir().expect("tempdir");
        let missing_dir = dir.path().join("never_created");

        let vault = Vault::open(&missing_dir, true).expect("open ephemeral");
        assert!(vault.is_ephemeral());
        assert!(!missing_dir.exists(), "ephemeral mode must not create directory");

        // Reads return empty
        assert!(vault.list_passwords().expect("list pw").is_empty());
        assert!(vault.passwords_for_origin("https://example.com").expect("match").is_empty());
        assert!(vault.list_payments().expect("list pay").is_empty());
        assert!(vault.list_contacts().expect("list contacts").is_empty());
        assert!(vault.list_documents().expect("list docs").is_empty());
        assert_eq!(vault.counts(), VaultCounts::default());
        assert_eq!(vault.export_passwords_csv().expect("export"), (CSV_HEADER.to_string(), 0));

        // Writes are refused with Private Browsing error
        for err in [
            vault.save_password(&PasswordEntry::default()).unwrap_err(),
            vault.delete_password(1).unwrap_err(),
            vault.clear_passwords().unwrap_err(),
            vault.save_payment(&PaymentMethod::default()).unwrap_err(),
            vault.delete_payment(1).unwrap_err(),
            vault.save_contact(&ContactProfile::default()).unwrap_err(),
            vault.delete_contact(1).unwrap_err(),
            vault.save_document(&DocumentEntry::default()).unwrap_err(),
            vault.delete_document(1).unwrap_err(),
            vault.wipe_all().unwrap_err(),
            vault
                .import_passwords_csv("url,username,password\nhttps://a.test,u,p\n")
                .unwrap_err(),
        ] {
            assert_eq!(err, PRIVATE_BROWSING_ERR);
        }

        assert!(!missing_dir.exists(), "ephemeral mode must never write to disk");
    }

    #[test]
    fn open_persists_os_protected_master_key_across_reopens() {
        let dir = tempdir().expect("tempdir");
        {
            let vault = Vault::open_in(dir.path(), false, None).expect("open 1");
            vault
                .save_password(&PasswordEntry {
                    origin: "https://persisted.test".into(),
                    username: "bob".into(),
                    password: "dpapi-protected-secret".into(),
                    ..Default::default()
                })
                .expect("save");
        }
        assert!(dir.path().join(VAULT_KEY_FILE).exists());
        assert!(dir.path().join(VAULT_DB_FILE).exists());

        let reopened = Vault::open_in(dir.path(), false, None).expect("open 2");
        let list = reopened.list_passwords().expect("list");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].username, "bob");
        assert_eq!(list[0].password, "dpapi-protected-secret");
    }

    #[test]
    fn a_secret_is_given_by_kind_and_number() {
        let dir = tempdir().expect("tempdir");
        let vault = Vault::open_in(dir.path(), false, None).expect("open");
        let entry = PasswordEntry { origin: "https://a.test".into(), password: "s3cret".into(), ..Default::default() };
        let password = vault.save_password(&entry).expect("save").id;
        let empty = vault.save_password(&PasswordEntry { origin: "https://b.test".into(), ..Default::default() });
        let card = vault.save_payment(&PaymentMethod { number: "4242424242424242".into(), ..Default::default() });
        let card = card.expect("save").id;

        assert_eq!(vault.secret(SecretKind::Password, password).expect("read").as_deref(), Some("s3cret"));
        assert_eq!(vault.secret(SecretKind::Payment, card).expect("read").as_deref(), Some("4242424242424242"));
        assert_eq!(vault.secret(SecretKind::Password, card).expect("read"), None, "the kind counts too");
        assert_eq!(vault.secret(SecretKind::Password, empty.expect("save").id).expect("read"), None);
    }

    #[test]
    fn one_damaged_item_does_not_hide_the_others() {
        let dir = tempdir().expect("tempdir");
        let vault = Vault::open_in(dir.path(), false, None).expect("open");
        let save = |n: usize| {
            let origin = format!("https://site{n}.test");
            vault.save_password(&PasswordEntry { origin, password: format!("p{n}"), ..Default::default() }).expect("save").id
        };
        let ids = [save(0), save(1), save(2)];
        let damage = |id: i64, with: &str| {
            let conn = &vault.inner.as_ref().expect("open").conn;
            conn.execute("UPDATE vault_items SET payload_enc = ?1 WHERE id = ?2", params![with, id]).expect("damage");
        };
        damage(ids[1], "AAAA");
        let left: Vec<_> = vault.list_passwords().expect("the others").into_iter().map(|p| p.password).collect();
        assert_eq!(left, ["p2", "p0"]);
        assert_eq!(vault.passwords_for_origin("https://site0.test/login").expect("a good one").len(), 1);
        assert_eq!(vault.counts().passwords, 3, "the page can tell that one is missing");
        assert!(vault.export_passwords_csv().is_ok());

        // Nothing can be read: that is another key, not three damaged items.
        damage(ids[0], "not base64 !");
        damage(ids[2], "");
        assert!(vault.list_passwords().is_err());
        assert!(vault.delete_password(ids[0]).expect("a damaged one can be deleted"));
    }

    #[test]
    fn a_lost_key_is_told_and_not_replaced() {
        let dir = tempdir().expect("tempdir");
        let key_path = dir.path().join(VAULT_KEY_FILE);
        let open = || Vault::open_in(dir.path(), false, None);
        drop(open().expect("a new vault"));

        // Nothing was saved yet: another key does no harm.
        fs::remove_file(&key_path).expect("lose the key");
        let vault = open().expect("a new key");
        let entry = PasswordEntry { origin: "https://a.test".into(), password: "p".into(), ..Default::default() };
        vault.save_password(&entry).expect("save");
        drop(vault);

        let key = fs::read(&key_path).expect("the key");
        fs::remove_file(&key_path).expect("lose the key");
        assert_eq!(open().err(), Some(OpenError::KeyMissing));
        assert!(!key_path.exists(), "no new key in its place");
        fs::write(&key_path, b"of another computer").expect("a key that can't be opened");
        assert_eq!(open().err(), Some(OpenError::KeyMissing));
        fs::write(&key_path, key).expect("the key is back");
        assert_eq!(open().expect("open again").list_passwords().expect("list").len(), 1);

        fs::write(dir.path().join(VAULT_DB_FILE), [7u8; 8192]).expect("damage the file");
        let _ = fs::remove_file(dir.path().join(format!("{VAULT_DB_FILE}-wal")));
        assert_eq!(open().err(), Some(OpenError::Damaged));
        Vault::erase(dir.path()).expect("erase");
        assert_eq!(open().expect("a new vault").counts(), VaultCounts::default());
    }

    #[test]
    fn a_changed_file_can_not_send_a_password_to_another_site() {
        let dir = tempdir().expect("tempdir");
        let vault = Vault::open_in(dir.path(), false, None).expect("open");
        let entry = PasswordEntry { origin: "https://bank.test".into(), password: "p".into(), ..Default::default() };
        vault.save_password(&entry).expect("save");
        let conn = &vault.inner.as_ref().expect("open").conn;
        conn.execute("UPDATE vault_items SET origin = 'https://evil.test'", []).expect("change the column");
        assert!(vault.passwords_for_origin("https://evil.test/").expect("read").is_empty());
    }

    #[test]
    fn any_password_comes_back_as_it_was() {
        let dir = tempdir().expect("tempdir");
        let vault = Vault::open_in(dir.path(), false, None).expect("open");
        for password in ["\"'\\ \t\n\r\u{0} \u{202e}</script>${x}%s", "senha çãõ 漢字 👩‍👩‍👧 e\u{301}", " spaces ", &"x".repeat(1_000_000)] {
            let entry = PasswordEntry { origin: "https://a.test".into(), password: password.into(), ..Default::default() };
            let id = vault.save_password(&entry).expect("save").id;
            assert!(vault.list_passwords().expect("list").iter().any(|p| p.id == id && p.password == password));
        }
    }

    #[derive(Default)]
    struct FakeKeyring {
        entries: Mutex<HashMap<String, Vec<u8>>>,
        locked: AtomicBool,
        /// The person erases the vault right after the key was saved.
        erase_after_store: AtomicBool,
        data_dir: Mutex<PathBuf>,
    }

    impl Keyring for FakeKeyring {
        fn load(&self, id: &str) -> Result<Vec<u8>, KeyringError> {
            if self.locked.load(Ordering::SeqCst) {
                return Err(KeyringError::Locked);
            }
            self.entries.lock().unwrap().get(id).cloned().ok_or(KeyringError::Missing)
        }

        fn unlock(&self, _id: &str) -> Result<(), KeyringError> {
            self.locked.store(false, Ordering::SeqCst);
            Ok(())
        }

        fn store(&self, id: &str, value: &[u8], ask: bool) -> Result<(), KeyringError> {
            if self.locked.load(Ordering::SeqCst) {
                if !ask {
                    return Err(KeyringError::Locked);
                }
                self.unlock(id)?;
            }
            self.entries.lock().unwrap().insert(id.into(), value.to_vec());
            if self.erase_after_store.load(Ordering::SeqCst) {
                Vault::erase_files(&self.data_dir.lock().unwrap()).1.expect("erase");
            }
            Ok(())
        }

        fn remove(&self, id: &str) -> Result<(), KeyringError> {
            self.entries.lock().unwrap().remove(id).map(drop).ok_or(KeyringError::Missing)
        }
    }

    #[test]
    fn erasing_takes_the_files_and_the_key_also_while_it_moves_to_the_keyring() {
        let dir = tempdir().expect("tempdir");
        let left = || fs::read_dir(dir.path()).expect("list").flatten().map(|f| f.file_name()).collect::<Vec<_>>();
        assert_eq!(Vault::erase_files(dir.path()), (None, Ok(())), "nothing was ever saved");

        let entry = PasswordEntry { origin: "https://a.test".into(), password: "secret".into(), ..Default::default() };
        let save = || Vault::open_in(dir.path(), false, None).expect("open").save_password(&entry).expect("save");
        save();
        let keyring = FakeKeyring::default();
        let key_path = dir.path().join(VAULT_KEY_FILE);
        move_key_to_keyring(&key_path, &keyring, true).expect("moved");
        let (id, erased) = Vault::erase_files(dir.path());
        assert_eq!((erased, left()), (Ok(()), vec![]));
        assert!(keyring.entries.lock().unwrap().contains_key(&id.expect("the key was in the keyring")));

        // A window that still has it open: Windows can't delete the file, but nothing is left in it.
        let open = Vault::open_in(dir.path(), false, None).expect("open");
        open.save_password(&entry).expect("save");
        assert_eq!(Vault::erase_files(dir.path()), (None, Ok(())));
        assert!(!has_items(&dir.path().join(VAULT_DB_FILE)) && !key_path.exists());
        open.save_password(&entry).ok();
        assert_eq!(empty(&dir.path().join(VAULT_DB_FILE)).is_ok(), cfg!(windows));
        drop(open);
        save();
        assert_eq!(Vault::erase_files(dir.path()), (None, Ok(())));

        save();
        let keyring = FakeKeyring::default();
        *keyring.data_dir.lock().unwrap() = dir.path().into();
        keyring.erase_after_store.store(true, Ordering::SeqCst);
        move_key_to_keyring(&key_path, &keyring, true).expect("nothing to move any more");
        assert!(left().is_empty() && keyring.entries.lock().unwrap().is_empty(), "the key came back: {:?}", left());
    }

    #[test]
    fn an_open_keyring_gets_a_new_key_before_any_file_does() {
        let dir = tempdir().expect("tempdir");
        let key_path = dir.path().join(VAULT_KEY_FILE);
        let keyring = FakeKeyring::default();
        let key = load_or_create_master_key(&key_path, Some(&keyring)).expect("key");
        let id = keyring_entry(&key_path).expect("the file only names the entry");
        assert_eq!(keyring.entries.lock().unwrap()[&id], key);
        assert!(!key_is_readable(dir.path()));
        assert_eq!(load_or_create_master_key(&key_path, Some(&keyring)), Ok(key));

        // A locked one is not asked here: the file has the key until it is open.
        fs::remove_file(&key_path).expect("remove");
        assert!(!key_is_readable(dir.path()), "no vault");
        keyring.locked.store(true, Ordering::SeqCst);
        let key = load_or_create_master_key(&key_path, Some(&keyring)).expect("key");
        assert_eq!(key_is_readable(dir.path()), cfg!(not(windows)));
        #[cfg(unix)]
        fs::hard_link(&key_path, dir.path().join("old")).expect("link");
        move_key_to_keyring(&key_path, &keyring, true).expect("moved");
        assert!(!key_is_readable(dir.path()));
        assert_eq!(load_or_create_master_key(&key_path, Some(&keyring)), Ok(key));
        #[cfg(unix)]
        assert_eq!(fs::read(dir.path().join("old")).expect("read"), [0; MASTER_KEY_LEN], "nothing is left on the disk");
        let names = fs::read_dir(dir.path()).expect("list").flatten().map(|f| f.file_name());
        assert_eq!(names.filter(|n| n != "old").collect::<Vec<_>>(), [VAULT_KEY_FILE]);
    }

    #[test]
    fn an_old_key_file_moves_to_the_keyring_and_the_passwords_stay_readable() {
        let dir = tempdir().expect("tempdir");
        let key_path = dir.path().join(VAULT_KEY_FILE);
        let keyring: &'static FakeKeyring = Box::leak(Box::default());
        let entry = PasswordEntry {
            origin: "https://moved.test".into(),
            username: "ana".into(),
            password: "secret".into(),
            ..Default::default()
        };
        Vault::open_in(dir.path(), false, None).expect("open").save_password(&entry).expect("save");
        let raw = fs::read(&key_path).expect("key file");

        // Locked and without asking: nothing changes.
        keyring.locked.store(true, Ordering::SeqCst);
        assert!(move_key_to_keyring(&key_path, keyring, false).is_err());
        assert_eq!(fs::read(&key_path).expect("key file"), raw);

        move_key_to_keyring(&key_path, keyring, true).expect("moved");
        let id = keyring_entry(&key_path).expect("the file names the entry");
        assert!(!fs::read(&key_path).expect("key file").windows(8).any(|w| raw.windows(8).any(|r| r == w)));

        let reopened = Vault::open_in(dir.path(), false, Some(keyring)).expect("open from the keyring");
        assert_eq!(reopened.list_passwords().expect("list")[0].password, "secret");
        // Windows does not delete a file that is still open.
        drop(reopened);

        // A locked or missing keyring is an error, never a new key over the old one.
        keyring.locked.store(true, Ordering::SeqCst);
        assert_eq!(Vault::open_in(dir.path(), false, Some(keyring)).err(), Some(OpenError::KeyringLocked));
        assert_eq!(Vault::open_in(dir.path(), false, None).err(), Some(OpenError::KeyringLocked));
        keyring.locked.store(false, Ordering::SeqCst);
        keyring.entries.lock().unwrap().clear();
        assert_eq!(Vault::open_in(dir.path(), false, Some(keyring)).err(), Some(OpenError::KeyMissing));
        assert_eq!(keyring_entry(&key_path), Some(id));

        // Then the only way forward is to erase it.
        Vault::erase(dir.path()).expect("erase");
        assert!(!key_path.exists() && !dir.path().join(VAULT_DB_FILE).exists());
        assert!(Vault::open_in(dir.path(), false, None).expect("new vault").list_passwords().expect("list").is_empty());
    }
}
