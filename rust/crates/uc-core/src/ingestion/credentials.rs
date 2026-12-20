//! Credential file detection and parsing.
//!
//! Port of `CredentialFileDetector`. A stealer log can present the same pair as
//! `email:password`, `login<TAB>password`, `login|password`, or a block record of
//! `URL:` / `Login:` / `Password:` lines, with metadata lines interleaved. The
//! parser walks lines, tracks block state, rejects label-like logins and null
//! passwords, and deduplicates case-insensitively on the login.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

/// File names (lower-case) that identify a credential dump.
pub const PASSWORD_FILE_VARIANTS: [&str; 27] = [
    "passwords.txt",
    "password.txt",
    "logins.txt",
    "login.txt",
    "accounts.txt",
    "account.txt",
    "credentials.txt",
    "creds.txt",
    "combo.txt",
    "combolist.txt",
    "userpass.txt",
    "user_pass.txt",
    "all_passwords.txt",
    "pass.txt",
    "passes.txt",
    "logs.txt",
    "output.txt",
    "results.txt",
    "harvested.txt",
    "stealer.txt",
    "data.txt",
    "dump.txt",
    "leaked.txt",
    "extract.txt",
    "autofill.txt",
    "saved_passwords.txt",
    "brute.txt",
];

/// Encoding chain tried when decoding a credential file.
pub const ENCODING_CHAIN: [&str; 4] = ["utf-8", "utf-16", "latin-1", "cp1252"];

/// Values that look like passwords but are semantically null.
pub const NULL_PASSWORDS: [&str; 31] = [
    "",
    "none",
    "null",
    "n/a",
    "na",
    "undefined",
    "unknown",
    "empty",
    "-",
    "--",
    "---",
    "n",
    "no",
    "not set",
    "not_set",
    "notset",
    "placeholder",
    "****",
    "***",
    "**",
    "*",
    "(none)",
    "(null)",
    "(empty)",
    "(unknown)",
    "password",
    "passwd",
    "pass",
    "pwd",
    "your_password",
    "yourpassword",
];

/// Minimum password length.
pub const MIN_PASSWORD_LEN: usize = 2;
/// Minimum login length.
pub const MIN_LOGIN_LEN: usize = 2;

/// One parsed credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialPair {
    /// Login as written in the dump (trimmed).
    pub login: String,
    /// Password as written in the dump (trimmed).
    pub password: String,
}

impl CredentialPair {
    /// Render the password as asterisks, never revealing the secret.
    pub fn masked_password(&self) -> String {
        mask_password(&self.password)
    }

    /// Render the pair for output without exposing the secret.
    pub fn masked(&self) -> String {
        format!("{}:{}", self.login, self.masked_password())
    }
}

struct Patterns {
    email: Regex,
    colon: Regex,
    pipe: Regex,
    block_url: Regex,
    block_login: Regex,
    block_password: Regex,
    label_skip: Regex,
    url: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| Patterns {
        email: Regex::new(
            r"^([a-zA-Z0-9._%+\-]+@[a-zA-Z0-9.\-]+\.[a-zA-Z]{2,})[:|\t](.+)$",
        )
        .expect("email regex"),
        colon: Regex::new(r"^([^:\r\n\t|]{1,128})[:|\t](.+)$").expect("colon regex"),
        pipe: Regex::new(r"^([^|\r\n]{1,128})\|(.+)$").expect("pipe regex"),
        block_url: Regex::new(
            r"(?i)^(?:URL|Host|Hostname|Website|Link|Url|HREF)\s*:\s*(.+)$",
        )
        .expect("block url regex"),
        block_login: Regex::new(
            r"(?i)^(?:Login|Username|Email|User|Account|UserName)\s*:\s*(.+)$",
        )
        .expect("block login regex"),
        block_password: Regex::new(r"(?i)^(?:Password|Pass|Passwd|Pwd)\s*:\s*(.+)$")
            .expect("block password regex"),
        label_skip: Regex::new(concat!(
            r"(?i)^(?:",
            r#"URL|Host|Hostname|Website|Link|Href|Application|App|Software|Soft|Browser|Profile|Program|Source|Origin|Target|Field|Type|Form|Method|Action|Referer|Referrer|Domain|Subdomain|Path|Port|Protocol|Scheme|Param|Query|Request|Response|Location|Redirect|Date|Time|Timestamp|Created|Modified|Last\s*Used|Last\s*Modified|Saved|Note|Comment|Tag|Category|Group|Label|Autofill|AutoFill|Credit\s*Card|CreditCard|Card|Expiry|Expiration|CVV|CVC|Name|First\s*Name|Last\s*Name|FullName|Full\s*Name|Address|Street|City|State|Zip|ZipCode|Country|Phone|Mobile|IP|IPAddress|IP\s*Address|MAC|UserAgent|User\s*Agent|OS|Operating\s*System|Version|Build|Hash|Checksum|Signature|Token|Session|Cookie|Extension|Ext|OTP|2FA|TOTP|MFA|Secret|Key|API\s*Key|APIKey|Service|Server|Product|Environment|Env|HWID|Hardware|Device|Machine|Computer|Hostname2|Country2|Timezone|Language|Locale|Encoding|Charset"#,
            r")\s*:"
        ))
        .expect("label regex"),
        url: Regex::new(r"(?i)^(?:https?://|ftp://|ftps://|sftp://|file://|/jms/|/login/|/auth/)")
            .expect("url regex"),
    })
}

/// Detector and parser for credential dumps.
pub struct CredentialFileDetector;

impl CredentialFileDetector {
    /// Resolve a credential file inside `dirpath`.
    ///
    /// `filenames_lower` maps each lower-cased file name in the directory to its
    /// real name, matching the Python scanner's precomputed map.
    pub fn detect(
        dirpath: impl AsRef<Path>,
        filenames_lower: &BTreeMap<String, String>,
    ) -> Option<PathBuf> {
        for variant in PASSWORD_FILE_VARIANTS {
            if let Some(real) = filenames_lower.get(variant) {
                return Some(abspath(&dirpath.as_ref().join(real)));
            }
        }
        None
    }

    /// Decode `path`, trying `preferred` first and then the encoding chain.
    pub fn read_text(path: impl AsRef<Path>, preferred: &str) -> std::io::Result<String> {
        let bytes = std::fs::read(path)?;
        let mut chain: Vec<&str> = Vec::new();
        if preferred != "auto" {
            chain.push(preferred);
        }
        chain.extend(ENCODING_CHAIN);
        for encoding in chain {
            if let Some(text) = decode(&bytes, encoding) {
                return Ok(text);
            }
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Parse `path`, returning deduplicated pairs; unreadable files are empty.
    pub fn parse(path: impl AsRef<Path>, encoding: &str) -> Vec<CredentialPair> {
        match Self::read_text(path, encoding) {
            Ok(text) => Self::parse_text(&text),
            Err(_) => Vec::new(),
        }
    }

    /// Decode `bytes` with one encoding, without any fallback chain.
    pub fn read_text_from_bytes(bytes: &[u8], encoding: &str) -> Option<String> {
        decode(bytes, encoding)
    }

    /// Parse `path`, surfacing I/O failures to the caller.
    pub fn try_parse(
        path: impl AsRef<Path>,
        encoding: &str,
    ) -> std::io::Result<Vec<CredentialPair>> {
        let text = Self::read_text(path, encoding)?;
        Ok(Self::parse_text(&text))
    }

    /// Parse already-decoded credential text.
    pub fn parse_text(text: &str) -> Vec<CredentialPair> {
        let patterns = patterns();
        let mut seen: Vec<(String, String)> = Vec::new();
        let mut results: Vec<CredentialPair> = Vec::new();

        let mut block_login: Option<String> = None;
        let mut block_password: Option<String> = None;
        let mut in_block = false;

        let emit = |login: &str,
                    password: &str,
                    seen: &mut Vec<(String, String)>,
                    results: &mut Vec<CredentialPair>| {
            let login = login.trim();
            let password = password.trim();
            if !Self::is_valid_login(login) || !Self::is_valid_password(password) {
                return;
            }
            let key = (login.to_lowercase(), password.to_string());
            if seen.contains(&key) {
                return;
            }
            seen.push(key);
            results.push(CredentialPair {
                login: login.to_string(),
                password: password.to_string(),
            });
        };

        for raw_line in split_lines(text) {
            let line = raw_line.trim();

            if line.is_empty() {
                if in_block {
                    if let (Some(login), Some(password)) = (&block_login, &block_password) {
                        emit(login, password, &mut seen, &mut results);
                    }
                }
                block_login = None;
                block_password = None;
                in_block = false;
                continue;
            }

            if patterns.block_url.is_match(line) {
                if in_block {
                    if let (Some(login), Some(password)) = (&block_login, &block_password) {
                        emit(login, password, &mut seen, &mut results);
                    }
                }
                block_login = None;
                block_password = None;
                in_block = true;
                continue;
            }

            if let Some(captures) = patterns.block_login.captures(line) {
                block_login = Some(captures[1].trim().to_string());
                block_password = None;
                in_block = true;
                continue;
            }

            if in_block {
                if let Some(captures) = patterns.block_password.captures(line) {
                    block_password = Some(captures[1].trim().to_string());
                    let login = block_login.clone().unwrap_or_default();
                    let password = block_password.clone().unwrap_or_default();
                    emit(&login, &password, &mut seen, &mut results);
                    block_login = None;
                    block_password = None;
                    in_block = false;
                    continue;
                }
            }

            if patterns.label_skip.is_match(line) {
                continue;
            }

            let candidate = patterns
                .email
                .captures(line)
                .or_else(|| patterns.colon.captures(line))
                .or_else(|| patterns.pipe.captures(line));
            if let Some(captures) = candidate {
                let login = captures[1].trim();
                let password = captures[2].trim();
                let label_probe = format!("{login}:");
                if patterns.label_skip.is_match(&label_probe) {
                    continue;
                }
                if patterns.url.is_match(password) {
                    continue;
                }
                emit(login, password, &mut seen, &mut results);
            }
        }

        if in_block {
            if let (Some(login), Some(password)) = (&block_login, &block_password) {
                emit(login, password, &mut seen, &mut results);
            }
        }

        results
    }

    /// True when `login` is a plausible username or email, not a URL or label.
    pub fn is_valid_login(login: &str) -> bool {
        if login.chars().count() < MIN_LOGIN_LEN {
            return false;
        }
        let patterns = patterns();
        if patterns.url.is_match(login) {
            return false;
        }
        if patterns.label_skip.is_match(&format!("{login}:")) {
            return false;
        }
        if login.contains("://") || login.starts_with("/jms/") || login.starts_with("/login") {
            return false;
        }
        true
    }

    /// True when `password` is a real secret, not null/URL/JSON/binary noise.
    pub fn is_valid_password(password: &str) -> bool {
        if password.is_empty() {
            return false;
        }
        let normalized = password.trim().to_lowercase();
        if NULL_PASSWORDS.contains(&normalized.as_str()) {
            return false;
        }
        let stripped = password.trim();
        if stripped.chars().count() < MIN_PASSWORD_LEN {
            return false;
        }
        if patterns().url.is_match(stripped) {
            return false;
        }
        if stripped.starts_with('{') || stripped.starts_with('[') {
            return false;
        }
        if stripped.chars().count() > 256 {
            return false;
        }
        true
    }
}

/// Split like Python's `str.splitlines`, which also breaks on form feed, unit
/// separators, NEL, and the Unicode line/paragraph separators.
/// Render a secret as asterisks, never revealing it.
pub fn mask_password(password: &str) -> String {
    let length = password.chars().count();
    let mut masked = "*".repeat(length.min(8));
    if length > 8 {
        masked.push('…');
    }
    masked
}

fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        let break_len = match bytes[index] {
            b'\r' if bytes.get(index + 1) == Some(&b'\n') => 2,
            b'\n' | b'\r' | 0x0b | 0x0c | 0x1c | 0x1d | 0x1e => 1,
            0xc2 if bytes.get(index + 1) == Some(&0x85) => 2,
            0xe2 if bytes.get(index + 1) == Some(&0x80)
                && matches!(bytes.get(index + 2), Some(0xa8) | Some(0xa9)) =>
            {
                3
            }
            _ => {
                index += 1;
                continue;
            }
        };
        lines.push(&text[start..index]);
        index += break_len;
        start = index;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Resolve `path` to an absolute path without touching the filesystem,
/// mirroring `os.path.abspath`.
pub(crate) fn abspath(path: &Path) -> PathBuf {
    use std::path::Component;

    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut normalised = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalised.pop();
            }
            other => normalised.push(other.as_os_str()),
        }
    }
    normalised
}

fn decode(bytes: &[u8], encoding: &str) -> Option<String> {
    match encoding.to_lowercase().as_str() {
        "utf-8" | "utf8" => std::str::from_utf8(bytes).ok().map(str::to_string),
        "utf-16" | "utf16" => decode_utf16(bytes),
        "latin-1" | "latin1" | "iso-8859-1" => {
            Some(bytes.iter().map(|byte| char::from(*byte)).collect())
        }
        "cp1252" => decode_cp1252(bytes),
        other => decode(bytes, "utf-8").or_else(|| {
            tracing::warn!("[Ingestion] Unknown encoding {other}; falling back to UTF-8");
            None
        }),
    }
}

fn decode_utf16(bytes: &[u8]) -> Option<String> {
    let (little_endian, payload) = match bytes {
        [0xff, 0xfe, rest @ ..] => (true, rest),
        [0xfe, 0xff, rest @ ..] => (false, rest),
        _ => return None,
    };
    let units: Vec<u16> = payload
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes([pair[0], pair[1]])
            } else {
                u16::from_be_bytes([pair[0], pair[1]])
            }
        })
        .collect();
    String::from_utf16(&units).ok()
}

fn decode_cp1252(bytes: &[u8]) -> Option<String> {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    let mut text = String::with_capacity(bytes.len());
    for byte in bytes {
        if (0x80..=0x9f).contains(byte) {
            text.push(HIGH[(byte - 0x80) as usize]);
        } else {
            text.push(char::from(*byte));
        }
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_inline_email_colon_tab_and_pipe() {
        let text = "alice@example.com:hunter2\nbob@example.com\tcorrect horse\ncarol@example.com|s3cret!\n";
        let pairs = CredentialFileDetector::parse_text(text);
        assert_eq!(pairs.len(), 3);
        assert_eq!(
            pairs[0],
            CredentialPair {
                login: "alice@example.com".into(),
                password: "hunter2".into()
            }
        );
        assert_eq!(pairs[1].login, "bob@example.com");
        assert_eq!(pairs[2].password, "s3cret!");
    }

    #[test]
    fn parses_redline_blocks_and_skips_metadata() {
        let text = "URL: https://site.test/login\nApplication: Chrome\nLogin: dave@example.com\nPassword: pa55word\n\nURL: https://other.test\nLogin: erin@example.com\nPassword: swordfish\n";
        let pairs = CredentialFileDetector::parse_text(text);
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0].login, "dave@example.com");
        assert_eq!(pairs[1].password, "swordfish");
    }

    #[test]
    fn block_without_blank_line_flushes_on_next_url() {
        let text = "URL: https://a.test\nLogin: a@test.dev\nPassword: first\nURL: https://b.test\nLogin: b@test.dev\nPassword: second\n";
        let pairs = CredentialFileDetector::parse_text(text);
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0].password, "first");
        assert_eq!(pairs[1].password, "second");
    }

    #[test]
    fn trailing_block_is_flushed_at_eof() {
        let pairs = CredentialFileDetector::parse_text(
            "URL: https://x.test\nLogin: x@test.dev\nPassword: final",
        );
        assert_eq!(pairs.len(), 1);
    }

    #[test]
    fn rejects_null_passwords_urls_and_metadata() {
        let text = "a@test.dev:password\nb@test.dev:none\nc@test.dev:http://evil\nHost: x.test\nIP: 1.2.3.4\nname: Bob\n";
        let pairs = CredentialFileDetector::parse_text(text);
        assert!(pairs.is_empty(), "{pairs:?}");
    }

    #[test]
    fn rejects_short_fields_json_passwords_and_long_blobs() {
        let short = "a@test.dev:x";
        assert!(CredentialFileDetector::parse_text(short).is_empty());
        assert!(CredentialFileDetector::parse_text("ab:{\"json\":true}").is_empty());
        let long = format!("ab:{}", "x".repeat(300));
        assert!(CredentialFileDetector::parse_text(&long).is_empty());
        assert!(CredentialFileDetector::parse_text("a:password").is_empty());
    }

    #[test]
    fn deduplicates_case_insensitively_on_login_but_keeps_distinct_passwords() {
        let pairs = CredentialFileDetector::parse_text(
            "Alice@Test.dev:one\n alice@test.dev:one \nALICE@test.dev:two\n",
        );
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0].login, "Alice@Test.dev");
        assert_eq!(pairs[1].password, "two");
    }

    #[test]
    fn detects_known_file_names_case_insensitively() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("Passwords.TXT");
        std::fs::write(&path, "a@test.dev:secret").expect("write");
        let map = BTreeMap::from([("passwords.txt".to_string(), "Passwords.TXT".to_string())]);
        let detected = CredentialFileDetector::detect(dir.path(), &map).expect("detected");
        assert!(detected.ends_with("Passwords.TXT"));
        assert!(CredentialFileDetector::detect(dir.path(), &BTreeMap::new()).is_none());
    }

    #[test]
    fn reads_utf16_and_latin1_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let utf16 = dir.path().join("utf16.txt");
        let mut bytes = vec![0xff, 0xfe];
        for unit in "café@test.dev:sëcret".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(&utf16, bytes).expect("write");
        let pairs = CredentialFileDetector::parse(&utf16, "auto");
        assert_eq!(pairs.len(), 1);
        assert!(pairs[0].login.contains("café"));

        let latin = dir.path().join("latin.txt");
        std::fs::write(&latin, b"ren\xe9@test.dev:mot\xe0de").expect("write");
        let pairs = CredentialFileDetector::parse(&latin, "auto");
        assert_eq!(pairs[0].login, "rené@test.dev");
    }

    #[test]
    fn unreadable_paths_yield_no_pairs() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(CredentialFileDetector::parse(dir.path().join("absent.txt"), "auto").is_empty());
    }

    #[test]
    fn splits_on_python_line_boundaries() {
        let text =
            "a@test.dev:one\u{0c}b@test.dev:two\u{85}c@test.dev:three\u{2028}d@test.dev:four";
        let pairs = CredentialFileDetector::parse_text(text);
        assert_eq!(pairs.len(), 4, "{pairs:?}");
    }

    #[test]
    fn detect_returns_absolute_paths_even_for_missing_files() {
        let map = BTreeMap::from([("passwords.txt".to_string(), "ghost.txt".to_string())]);
        let detected = CredentialFileDetector::detect(".", &map).expect("detected");
        assert!(detected.is_absolute());
        assert!(detected.ends_with("ghost.txt"));
    }

    #[test]
    fn masks_passwords_for_display() {
        let pair = CredentialPair {
            login: "a@test.dev".into(),
            password: "supersecretvalue".into(),
        };
        let masked = pair.masked();
        assert!(masked.starts_with("a@test.dev:********"));
        assert!(!masked.contains("supersecret"));
        assert_eq!(masked.chars().filter(|c| *c == '*').count(), 8);
    }
}
