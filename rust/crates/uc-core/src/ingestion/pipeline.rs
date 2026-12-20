//! Ingestion validation and database persistence.
//!
//! Port of `IngestionPipeline`, its session-bound field encryption helpers
//! (`_encrypt_field`, `_decrypt_field`, `_credential_token`), and the batched
//! writer `populate_db_from_log_scan_batch` / `populate_db_from_log_scan`,
//! together with the `accounts` schema bootstrap and lookup helpers.
//!
//! Records from archive sources are encrypted with an AES-256-GCM key generated
//! once per process and never written to disk. The `credential_token` column
//! holds an HMAC-SHA256 of `email:password` under that same key, so lookups work
//! whether the password column holds cleartext or ciphertext.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::aes::cipher::consts::U12;
use aes_gcm::{Aes256Gcm, Nonce};
use rand::RngCore;
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::error::{UcError, UcResult};
use crate::ingestion::scanner::ScanHit;

/// Score/insert batch size.
const BATCH_SIZE: usize = 500;

/// Rejection threshold for invalid records.
const INVALID_THRESHOLD: f64 = 0.05;

/// Labels that mark decoy credentials.
const HONEYPOTS: [&str; 6] = [
    "decoy",
    "honeypot",
    "trap",
    "testaccount",
    "admin_honey",
    "fake_user",
];

/// One record as produced by a scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedRecord {
    /// Login or email.
    pub email: String,
    /// Password as found in the source.
    pub password: String,
    /// Cookie jar paired with the credential.
    pub cookie_path: Option<String>,
    /// Whether the record came from an archive, which triggers encryption.
    pub is_archive: bool,
}

impl From<ScanHit> for ScannedRecord {
    fn from(hit: ScanHit) -> Self {
        Self {
            email: hit.email,
            password: hit.password,
            cookie_path: hit.cookie_path.map(|path| path.display().to_string()),
            is_archive: hit.is_archive,
        }
    }
}

impl ScannedRecord {
    /// A record from a flat file or folder source.
    pub fn new(email: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            email: email.into(),
            password: password.into(),
            cookie_path: None,
            is_archive: false,
        }
    }

    /// Mark the record as archive-sourced so it is encrypted before storage.
    pub fn from_archive(mut self) -> Self {
        self.is_archive = true;
        self
    }

    /// Attach a cookie jar path.
    pub fn with_cookie_path(mut self, path: impl Into<String>) -> Self {
        self.cookie_path = Some(path.into());
        self
    }
}

/// A record that passed pipeline validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidRecord {
    /// Login or email.
    pub email: String,
    /// Password as found in the source.
    pub password: String,
    /// Cookie jar paired with the credential.
    pub cookie_path: Option<String>,
    /// Whether the record came from an archive and must be encrypted.
    pub is_archive: bool,
}

/// Validation and execution failures.
#[derive(Debug, thiserror::Error)]
pub enum IngestionError {
    /// More than 5% of a batch failed validation.
    #[error("Ingestion rejected: invalid records fraction {0:.2}% exceeds 5% threshold.")]
    Rejected(f64),
    /// Database failure that is not corruption.
    #[error("database error: {0}")]
    Database(String),
}

/// The session AES-256-GCM key, generated on first use and never persisted.
fn session_key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(|| {
        let mut key = [0u8; 32];
        rand::rng().fill_bytes(&mut key);
        key
    })
}

/// AES-256-GCM encrypt a field; the 12-byte nonce prefixes the ciphertext.
///
/// An empty input yields an empty blob, as in the reference.
pub fn encrypt_field(plaintext: &str) -> Vec<u8> {
    if plaintext.is_empty() {
        return Vec::new();
    }
    let cipher = Aes256Gcm::new_from_slice(session_key()).expect("session key is 32 bytes");
    let mut nonce_bytes = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::<U12>::try_from(&nonce_bytes[..]).expect("12-byte nonce");
    match cipher.encrypt(&nonce, plaintext.as_bytes()) {
        Ok(ciphertext) => {
            let mut blob = Vec::with_capacity(12 + ciphertext.len());
            blob.extend_from_slice(&nonce_bytes);
            blob.extend_from_slice(&ciphertext);
            blob
        }
        Err(_) => Vec::new(),
    }
}

/// Decrypt a stored field; short or non-GCM blobs are returned as UTF-8 text.
pub fn decrypt_field(blob: &[u8]) -> String {
    if blob.len() < 13 {
        return String::from_utf8(blob.to_vec()).unwrap_or_default();
    }
    let cipher = Aes256Gcm::new_from_slice(session_key()).expect("session key is 32 bytes");
    let Ok(nonce) = Nonce::<U12>::try_from(&blob[..12]) else {
        return String::new();
    };
    match cipher.decrypt(&nonce, &blob[12..]) {
        Ok(plaintext) => String::from_utf8_lossy(&plaintext).into_owned(),
        Err(_) => String::new(),
    }
}

/// Deterministic session-bound lookup token for a credential pair.
pub fn credential_token(email: &str, password: &str) -> String {
    let digest = hmac_sha256(session_key(), format!("{email}:{password}").as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;

    let mut block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner_pad = [0x36u8; BLOCK_SIZE];
    let mut outer_pad = [0x5cu8; BLOCK_SIZE];
    for index in 0..BLOCK_SIZE {
        inner_pad[index] ^= block[index];
        outer_pad[index] ^= block[index];
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_digest);
    outer.finalize().into()
}

/// A field bound into `accounts`, keeping cleartext as TEXT and ciphertext as BLOB.
#[derive(Clone)]
enum StoredField {
    Text(String),
    Blob(Vec<u8>),
}

impl StoredField {
    fn value(&self) -> rusqlite::types::Value {
        match self {
            Self::Text(text) => rusqlite::types::Value::Text(text.clone()),
            Self::Blob(bytes) => rusqlite::types::Value::Blob(bytes.clone()),
        }
    }
}

/// Multi-stage validation applied to a batch before persistence.
pub struct IngestionPipeline;

impl IngestionPipeline {
    /// True when the record has a valid email, a password of at least four
    /// characters, and none of the honeypot markers.
    pub fn validate_record(email: &str, password: &str) -> bool {
        static EMAIL: OnceLock<Regex> = OnceLock::new();
        let pattern =
            EMAIL.get_or_init(|| Regex::new(r"^[^@\s]+@[^@\s]+\.[^@\s]+$").expect("email regex"));
        if !pattern.is_match(email) {
            return false;
        }
        if password.chars().count() < 4 {
            return false;
        }
        let email_lower = email.to_lowercase();
        let password_lower = password.to_lowercase();
        !HONEYPOTS
            .iter()
            .any(|marker| email_lower.contains(marker) || password_lower.contains(marker))
    }

    /// Validate a batch, rejecting it when more than 5% of records are invalid.
    pub fn process(records: &[ScannedRecord]) -> Result<Vec<ValidRecord>, IngestionError> {
        if records.is_empty() {
            return Ok(Vec::new());
        }
        let mut valid = Vec::new();
        let mut invalid = 0usize;
        for record in records {
            if Self::validate_record(&record.email, &record.password) {
                valid.push(ValidRecord {
                    email: record.email.clone(),
                    password: record.password.clone(),
                    cookie_path: record.cookie_path.clone(),
                    is_archive: record.is_archive,
                });
            } else {
                invalid += 1;
            }
        }
        let total = records.len();
        let fraction = invalid as f64 / total as f64;
        if fraction > INVALID_THRESHOLD {
            return Err(IngestionError::Rejected(fraction * 100.0));
        }
        Ok(valid)
    }
}

/// Create the `accounts` table, add missing columns, and index the lookup token.
pub fn setup_database(db_path: impl AsRef<Path>) -> UcResult<()> {
    let db_path = db_path.as_ref();
    if let Some(parent) = db_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| UcError::io(parent.display(), error))?;
        }
    }
    let connection =
        Connection::open(db_path).map_err(|error| UcError::Database(error.to_string()))?;
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS accounts (
                email TEXT NOT NULL,
                password TEXT NOT NULL,
                checked INTEGER NOT NULL DEFAULT 0,
                cookie_path TEXT DEFAULT NULL,
                credential_token TEXT DEFAULT NULL,
                PRIMARY KEY (email, password)
            )",
        )
        .map_err(|error| UcError::Database(error.to_string()))?;

    let mut columns: Vec<String> = Vec::new();
    {
        let mut statement = connection
            .prepare("PRAGMA table_info(accounts)")
            .map_err(|error| UcError::Database(error.to_string()))?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|error| UcError::Database(error.to_string()))?;
        for name in rows.flatten() {
            columns.push(name);
        }
    }
    if !columns.iter().any(|name| name == "cookie_path") {
        connection
            .execute_batch("ALTER TABLE accounts ADD COLUMN cookie_path TEXT DEFAULT NULL")
            .map_err(|error| UcError::Database(error.to_string()))?;
    }
    if !columns.iter().any(|name| name == "credential_token") {
        connection
            .execute_batch(
                "ALTER TABLE accounts ADD COLUMN credential_token TEXT DEFAULT NULL;
                 CREATE INDEX IF NOT EXISTS idx_accounts_token ON accounts (credential_token);",
            )
            .map_err(|error| UcError::Database(error.to_string()))?;
    }
    connection
        .execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_accounts_token ON accounts (credential_token)",
        )
        .map_err(|error| UcError::Database(error.to_string()))?;
    Ok(())
}

/// Rename a corrupted database so execution can continue.
///
/// Returns `true` when the file was rotated or removed, `false` when it is
/// locked or cannot be moved.
pub fn handle_db_corruption(db_path: impl AsRef<Path>) -> bool {
    let db_path = db_path.as_ref();
    if !db_path.exists() {
        return true;
    }
    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default();
    let mut rotated = db_path.as_os_str().to_owned();
    rotated.push(format!(".corrupt.{suffix}"));
    let rotated = PathBuf::from(rotated);
    if std::fs::rename(db_path, &rotated).is_ok() {
        tracing::warn!("[DB] rotated corrupted database to {}", rotated.display());
        return true;
    }
    tracing::error!(
        "[DB] failed to rotate {}; attempting removal",
        db_path.display()
    );
    std::fs::remove_file(db_path).is_ok()
}

/// Insert scanned records into `accounts`, returning `(inserted, updated)`.
///
/// Records from archives store an encrypted password and cookie path; other
/// sources stay cleartext for the checker. Inserts are ignored when the
/// `(email, password)` pair already exists, and an existing row with an empty
/// cookie path is back-filled through its credential token.
pub fn populate_db_from_log_scan_batch(
    records: &[ScannedRecord],
    db_path: impl AsRef<Path>,
    use_database: bool,
) -> Result<(usize, usize), IngestionError> {
    if !use_database || records.is_empty() {
        return Ok((0, 0));
    }
    let db_path = db_path.as_ref().to_path_buf();
    let valid = IngestionPipeline::process(records).map_err(|error| {
        tracing::error!("[IngestionPipeline] Batch validation failed: {error}");
        error
    })?;

    let mut inserted = 0usize;
    let mut updated = 0usize;
    let connect = || -> rusqlite::Result<Connection> {
        let connection = Connection::open(&db_path)?;
        connection.busy_timeout(std::time::Duration::from_secs(30))?;
        connection.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        Ok(connection)
    };

    let connection = match connect() {
        Ok(connection) => connection,
        Err(error) => {
            tracing::error!("[DB Batch Error] {error}");
            return Ok((inserted, updated));
        }
    };

    let outcome = (|| -> rusqlite::Result<()> {
        let mut pending: Vec<(String, StoredField, Option<StoredField>, String)> = Vec::new();
        let mut backfills: Vec<(StoredField, String)> = Vec::new();

        let flush = |connection: &Connection,
                     pending: &mut Vec<(String, StoredField, Option<StoredField>, String)>,
                     backfills: &mut Vec<(StoredField, String)>,
                     inserted: &mut usize,
                     updated: &mut usize|
         -> rusqlite::Result<()> {
            if pending.is_empty() {
                return Ok(());
            }
            {
                let mut statement = connection.prepare(
                    "INSERT OR IGNORE INTO accounts (email, password, cookie_path, credential_token, checked) VALUES (?, ?, ?, ?, 0)",
                )?;
                for (email, password, cookie_path, token) in pending.iter() {
                    *inserted += statement.execute(params![
                        email,
                        password.value(),
                        cookie_path.as_ref().map(StoredField::value),
                        token
                    ])?;
                }
            }
            if !backfills.is_empty() {
                let mut statement = connection.prepare(
                    "UPDATE accounts SET cookie_path=? WHERE credential_token=? AND (cookie_path IS NULL OR cookie_path='')",
                )?;
                for (cookie_path, token) in backfills.iter() {
                    *updated += statement.execute(params![cookie_path.value(), token])?;
                }
            }
            connection.execute_batch("COMMIT;")?;
            connection.execute_batch("BEGIN;")?;
            pending.clear();
            backfills.clear();
            Ok(())
        };

        connection.execute_batch("BEGIN;")?;
        for record in &valid {
            if record.email.is_empty() || record.password.is_empty() {
                continue;
            }
            let (stored_password, stored_cookie) = if record.is_archive {
                (
                    StoredField::Blob(encrypt_field(&record.password)),
                    record
                        .cookie_path
                        .as_ref()
                        .map(|path| StoredField::Blob(encrypt_field(path))),
                )
            } else {
                (
                    StoredField::Text(record.password.clone()),
                    record
                        .cookie_path
                        .as_ref()
                        .map(|path| StoredField::Text(path.clone())),
                )
            };
            let token = credential_token(&record.email, &record.password);
            if let Some(cookie) = &stored_cookie {
                backfills.push((cookie.clone(), token.clone()));
            }
            pending.push((record.email.clone(), stored_password, stored_cookie, token));
            if pending.len() >= BATCH_SIZE {
                flush(
                    &connection,
                    &mut pending,
                    &mut backfills,
                    &mut inserted,
                    &mut updated,
                )?;
            }
        }
        flush(
            &connection,
            &mut pending,
            &mut backfills,
            &mut inserted,
            &mut updated,
        )?;
        connection.execute_batch("COMMIT;")?;
        Ok(())
    })();

    if let Err(error) = outcome {
        let message = error.to_string();
        let lowered = message.to_lowercase();
        if lowered.contains("malformed") || lowered.contains("corrupt") {
            handle_db_corruption(&db_path);
            let _ = setup_database(&db_path);
        } else {
            tracing::error!("[DB Batch Error] {message}");
        }
    }
    Ok((inserted, updated))
}

/// Legacy shim returning only the inserted count.
pub fn populate_db_from_log_scan(
    records: &[ScannedRecord],
    db_path: impl AsRef<Path>,
    use_database: bool,
) -> Result<usize, IngestionError> {
    populate_db_from_log_scan_batch(records, db_path, use_database).map(|(inserted, _)| inserted)
}

/// True when the account's stored `checked` flag is set.
pub fn account_already_checked(
    email: &str,
    password: &str,
    db_path: impl AsRef<Path>,
    use_database: bool,
) -> bool {
    if !use_database {
        return false;
    }
    let token = credential_token(email, password);
    let Ok(connection) = Connection::open(db_path.as_ref()) else {
        return false;
    };
    let checked: Option<i64> = connection
        .query_row(
            "SELECT checked FROM accounts WHERE credential_token=?",
            params![token],
            |row| row.get(0),
        )
        .optional()
        .unwrap_or(None);
    checked == Some(1)
}

/// Mark an account as checked, inserting the row when it is missing.
///
/// Mirrors `mark_account_checked`: the insert is `OR IGNORE` on
/// `(email, password)`, then the row is flagged through its credential token,
/// carrying the cookie path when one is supplied.
pub fn mark_account_checked(
    email: &str,
    password: &str,
    cookie_path: Option<&str>,
    db_path: impl AsRef<Path>,
    use_database: bool,
) -> Result<(), IngestionError> {
    if !use_database {
        return Ok(());
    }
    let token = credential_token(email, password);
    let connection = Connection::open(db_path.as_ref())
        .map_err(|error| IngestionError::Database(error.to_string()))?;
    connection
        .execute(
            "INSERT OR IGNORE INTO accounts (email, password, cookie_path, credential_token, checked) VALUES (?, ?, ?, ?, 0)",
            params![email, password, cookie_path, token],
        )
        .map_err(|error| IngestionError::Database(error.to_string()))?;
    match cookie_path {
        Some(cookie_path) => connection
            .execute(
                "UPDATE accounts SET checked=1, cookie_path=?, credential_token=? WHERE credential_token=?",
                params![cookie_path, token, token],
            )
            .map_err(|error| IngestionError::Database(error.to_string()))?,
        None => connection
            .execute(
                "UPDATE accounts SET checked=1, credential_token=? WHERE credential_token=?",
                params![token, token],
            )
            .map_err(|error| IngestionError::Database(error.to_string()))?,
    };
    Ok(())
}

/// Look up the cookie path stored for an account, if the file still exists.
pub fn get_cookie_path_for_account(
    email: &str,
    password: &str,
    db_path: impl AsRef<Path>,
) -> Option<String> {
    let token = credential_token(email, password);
    let connection = Connection::open(db_path.as_ref()).ok()?;
    let stored: Option<rusqlite::types::Value> = connection
        .query_row(
            "SELECT cookie_path FROM accounts WHERE credential_token=?",
            params![token],
            |row| row.get(0),
        )
        .optional()
        .unwrap_or(None);
    match stored {
        Some(rusqlite::types::Value::Text(path)) if !path.is_empty() => {
            Path::new(&path).exists().then_some(path)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc_4231_vector() {
        let digest = hmac_sha256(&[0x0b; 20], b"Hi There");
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn validates_email_length_and_honeypots() {
        assert!(IngestionPipeline::validate_record(
            "user@example.com",
            "secret1"
        ));
        assert!(!IngestionPipeline::validate_record(
            "not-an-email",
            "secret1"
        ));
        assert!(!IngestionPipeline::validate_record(
            "user@example.com",
            "abc"
        ));
        assert!(!IngestionPipeline::validate_record(
            "decoy@example.com",
            "secret1"
        ));
        assert!(!IngestionPipeline::validate_record(
            "user@example.com",
            "Honeypot1"
        ));
        assert!(!IngestionPipeline::validate_record("user@example.com", ""));
    }

    #[test]
    fn process_rejects_batches_over_five_percent() {
        let mut mixed = vec![ScannedRecord::new("a@test.dev", "secret1"); 18];
        mixed.push(ScannedRecord::new("b@test.dev", "abc"));
        assert!(IngestionPipeline::process(&mixed).is_err());

        let mut exactly_five = vec![ScannedRecord::new("a@test.dev", "secret1"); 19];
        exactly_five.push(ScannedRecord::new("b@test.dev", "abc"));
        // 1/20 is exactly 5%, which the reference accepts.
        assert!(IngestionPipeline::process(&exactly_five).is_ok());

        assert!(IngestionPipeline::process(&[]).expect("empty").is_empty());
    }

    #[test]
    fn rejection_message_matches_the_reference_format() {
        let mut records = vec![ScannedRecord::new("a@test.dev", "secret1"); 9];
        records.push(ScannedRecord::new("b@test.dev", "abc"));
        let error = IngestionPipeline::process(&records).expect_err("rejected");
        assert_eq!(
            error.to_string(),
            "Ingestion rejected: invalid records fraction 10.00% exceeds 5% threshold."
        );
    }

    #[test]
    fn encrypts_with_unique_nonces_and_decrypts_round_trip() {
        let first = encrypt_field("hunter2");
        let second = encrypt_field("hunter2");
        assert_ne!(first, second);
        assert_eq!(decrypt_field(&first), "hunter2");
        assert!(encrypt_field("").is_empty());
        assert_eq!(decrypt_field(b"legacy"), "legacy");
        assert_eq!(decrypt_field(b"hunte"), "hunte");
        assert_eq!(decrypt_field(&[0xff, 0x00, 0x41]), "");
    }

    #[test]
    fn tokens_are_deterministic_hex() {
        let token = credential_token("a@test.dev", "secret");
        assert_eq!(token.len(), 64);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(token, credential_token("a@test.dev", "secret"));
        assert_ne!(token, credential_token("a@test.dev", "secret2"));
    }

    #[test]
    fn inserts_new_records_and_is_idempotent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("accounts.db");
        setup_database(&db).expect("schema");

        let records = vec![
            ScannedRecord::new("a@test.dev", "secret1"),
            ScannedRecord::new("b@test.dev", "secret2"),
        ];
        assert_eq!(
            populate_db_from_log_scan_batch(&records, &db, true).expect("insert"),
            (2, 0)
        );
        assert_eq!(
            populate_db_from_log_scan_batch(&records, &db, true).expect("duplicate"),
            (0, 0)
        );
        assert_eq!(
            populate_db_from_log_scan_batch(&records, &db, false).expect("disabled"),
            (0, 0)
        );
    }

    #[test]
    fn archive_records_are_encrypted_and_cookie_paths_back_fill_cleartext_rows() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("accounts.db");
        let cookie = dir.path().join("cookies.json");
        std::fs::write(&cookie, "[]").expect("cookie");

        setup_database(&db).expect("schema");
        populate_db_from_log_scan_batch(&[ScannedRecord::new("a@test.dev", "secret1")], &db, true)
            .expect("plain insert");
        let (_, updated) = populate_db_from_log_scan_batch(
            &[ScannedRecord::new("a@test.dev", "secret1")
                .with_cookie_path(cookie.display().to_string())],
            &db,
            true,
        )
        .expect("backfill");
        assert_eq!(updated, 1);
        assert_eq!(
            get_cookie_path_for_account("a@test.dev", "secret1", &db).as_deref(),
            Some(cookie.display().to_string().as_str())
        );

        populate_db_from_log_scan_batch(
            &[ScannedRecord::new("z@test.dev", "secret9").from_archive()],
            &db,
            true,
        )
        .expect("archive insert");
        let connection = Connection::open(&db).expect("open");
        let blob: Vec<u8> = connection
            .query_row(
                "SELECT password FROM accounts WHERE email='z@test.dev'",
                [],
                |row| row.get(0),
            )
            .expect("blob");
        assert_ne!(blob, b"secret9".to_vec());
        assert_eq!(decrypt_field(&blob), "secret9");
    }

    #[test]
    fn checked_flag_round_trips() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("accounts.db");
        setup_database(&db).expect("schema");
        populate_db_from_log_scan_batch(&[ScannedRecord::new("a@test.dev", "secret1")], &db, true)
            .expect("insert");
        assert!(!account_already_checked("a@test.dev", "secret1", &db, true));
        {
            let connection = Connection::open(&db).expect("open");
            connection
                .execute("UPDATE accounts SET checked=1 WHERE email='a@test.dev'", [])
                .expect("mark");
        }
        assert!(account_already_checked("a@test.dev", "secret1", &db, true));
        assert!(!account_already_checked(
            "a@test.dev",
            "secret1",
            &db,
            false
        ));
    }

    #[test]
    fn missing_cookie_files_are_not_returned() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("accounts.db");
        setup_database(&db).expect("schema");
        populate_db_from_log_scan_batch(
            &[ScannedRecord::new("a@test.dev", "secret1")
                .with_cookie_path(dir.path().join("gone.json").display().to_string())],
            &db,
            true,
        )
        .expect("insert");
        assert!(get_cookie_path_for_account("a@test.dev", "secret1", &db).is_none());
    }

    #[test]
    fn marking_checked_inserts_and_updates_through_the_token() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("accounts.db");
        setup_database(&db).expect("schema");
        mark_account_checked("a@test.dev", "secret1", None, &db, true).expect("mark");
        assert!(account_already_checked("a@test.dev", "secret1", &db, true));

        let cookie = dir.path().join("cookies.json");
        std::fs::write(&cookie, "[]").expect("cookie");
        mark_account_checked(
            "b@test.dev",
            "secret2",
            Some(cookie.display().to_string().as_str()),
            &db,
            true,
        )
        .expect("mark with cookie");
        assert!(account_already_checked("b@test.dev", "secret2", &db, true));
        assert_eq!(
            get_cookie_path_for_account("b@test.dev", "secret2", &db).as_deref(),
            Some(cookie.display().to_string().as_str())
        );
        mark_account_checked("c@test.dev", "secret3", None, &db, false).expect("disabled");
        assert!(!account_already_checked("c@test.dev", "secret3", &db, true));
    }

    #[test]
    fn corrupt_databases_are_rotated_before_use() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("accounts.db");
        std::fs::write(&db, b"this is not a sqlite database").expect("write");
        assert!(handle_db_corruption(&db));
        assert!(!db.exists());
        setup_database(&db).expect("recreated");
        assert!(db.exists());
        assert!(handle_db_corruption(dir.path().join("absent.db")));
    }
}
