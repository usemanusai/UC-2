//! Cookie file detection and parsing.
//!
//! Port of `CookieFileDetector`. A stealer log can carry cookies as a JSON
//! array (browser export or CDP dump), as a Netscape `cookies.txt`, or as a
//! browser SQLite jar. Detection tries the known names in that order and then
//! scans any `.json` in the directory for a payload that validates.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// JSON cookie file names (lower-case).
pub const JSON_VARIANTS: [&str; 7] = [
    "cookies.json",
    "cookie.json",
    "cookies_raw.json",
    "netscape_cookies.json",
    "browser_cookies.json",
    "all_cookies.json",
    "chrome_cookies.json",
];

/// Netscape cookie text file names (lower-case).
pub const TXT_VARIANTS: [&str; 3] = ["cookies.txt", "cookie.txt", "netscape.txt"];

/// SQLite cookie jar names (lower-case).
pub const SQLITE_VARIANTS: [&str; 5] = [
    "cookies",
    "cookies.sqlite",
    "cookies.db",
    "Cookies",
    "Cookies.sqlite",
];

/// Chrome's epoch offset between Windows FILETIME and Unix seconds.
const CHROME_EPOCH_OFFSET_SECONDS: i64 = 11_644_473_600;

/// One cookie as it appears in a log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cookie {
    /// Host or domain the cookie belongs to.
    pub domain: String,
    /// Cookie name.
    pub name: String,
    /// Cookie value.
    pub value: String,
    /// Cookie path.
    pub path: String,
    /// Sent over HTTPS only.
    pub secure: bool,
    /// Hidden from `document.cookie`.
    #[serde(rename = "httpOnly", alias = "http_only", alias = "httponly")]
    pub http_only: bool,
    /// Expiry in Unix seconds; 0 for session cookies.
    pub expires: i64,
}

impl Cookie {
    /// Render the value as asterisks so it can be printed safely.
    pub fn masked_value(&self) -> String {
        let length = self.value.chars().count();
        if length == 0 {
            String::new()
        } else {
            format!("<{} chars>", length)
        }
    }
}

/// Detector and parser for cookie files.
pub struct CookieFileDetector;

impl CookieFileDetector {
    /// Resolve a cookie file inside `dirpath`.
    ///
    /// JSON variants win outright; a text candidate must start with a Netscape
    /// or Mozilla HTTP cookie header; SQLite jars come last. When no known name
    /// matches, every `.json` in the directory is validated as a cookie array.
    pub fn detect(
        dirpath: impl AsRef<Path>,
        filenames_lower: &BTreeMap<String, String>,
    ) -> Option<PathBuf> {
        let dir = dirpath.as_ref();
        for variant in JSON_VARIANTS {
            if let Some(real) = filenames_lower.get(variant) {
                return Some(abspath(&dir.join(real)));
            }
        }
        for variant in TXT_VARIANTS {
            if let Some(real) = filenames_lower.get(variant) {
                let candidate = abspath(&dir.join(real));
                if let Ok(text) = std::fs::read(&candidate) {
                    let first_line = String::from_utf8_lossy(&text)
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_string();
                    if netscape_header().is_match(&first_line) {
                        return Some(candidate);
                    }
                }
            }
        }
        for variant in SQLITE_VARIANTS {
            if let Some(real) = filenames_lower.get(variant) {
                return Some(abspath(&dir.join(real)));
            }
        }
        let mut names: Vec<(&String, &String)> = filenames_lower.iter().collect();
        names.sort_by(|left, right| left.0.cmp(right.0));
        for (lower, real) in names {
            if !lower.ends_with(".json") {
                continue;
            }
            let candidate = abspath(&dir.join(real));
            if Self::validate(&Self::parse_json(&candidate)) {
                return Some(candidate);
            }
        }
        None
    }

    /// Parse `path`, choosing the format from its extension and base name.
    pub fn parse(path: impl AsRef<Path>) -> Vec<Cookie> {
        let path = path.as_ref();
        let extension = path
            .extension()
            .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
            .unwrap_or_default();
        let base = path
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let sqlite_names: Vec<String> = SQLITE_VARIANTS
            .iter()
            .map(|name| name.to_lowercase())
            .collect();
        let json_names: Vec<String> = JSON_VARIANTS
            .iter()
            .map(|name| name.to_lowercase())
            .collect();

        if extension == ".sqlite" || extension == ".db" || sqlite_names.contains(&base) {
            let cookies = Self::parse_sqlite(path);
            if !cookies.is_empty() {
                return cookies;
            }
        }
        if extension == ".json" || json_names.contains(&base) {
            return Self::parse_json(path);
        }
        if extension == ".txt" || extension.is_empty() {
            let cookies = Self::parse_netscape(path);
            if !cookies.is_empty() {
                return cookies;
            }
            return Self::parse_json(path);
        }
        for cookies in [
            Self::parse_json(path),
            Self::parse_netscape(path),
            Self::parse_sqlite(path),
        ] {
            if Self::validate(&cookies) {
                return cookies;
            }
        }
        Vec::new()
    }

    /// Parse a JSON array, or an object holding one under `cookies`/`Cookies`/`data`.
    pub fn parse_json(path: impl AsRef<Path>) -> Vec<Cookie> {
        let Ok(bytes) = std::fs::read(path) else {
            return Vec::new();
        };
        let text = String::from_utf8_lossy(&bytes);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let Ok(document) = serde_json::from_str::<Value>(trimmed) else {
            return Vec::new();
        };
        let entries = match &document {
            Value::Array(items) => items.as_slice(),
            Value::Object(map) => {
                let mut found: &[Value] = &[];
                for key in ["cookies", "Cookies", "data"] {
                    if let Some(Value::Array(items)) = map.get(key) {
                        found = items;
                        break;
                    }
                }
                found
            }
            _ => &[],
        };
        entries
            .iter()
            .filter(|entry| entry.is_object())
            .filter_map(cookie_from_json)
            .collect()
    }

    /// Parse Netscape `cookies.txt` rows.
    pub fn parse_netscape(path: impl AsRef<Path>) -> Vec<Cookie> {
        let Ok(bytes) = std::fs::read(path) else {
            return Vec::new();
        };
        let text = String::from_utf8_lossy(&bytes);
        let pattern = netscape_line();
        let mut cookies = Vec::new();
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some(captures) = pattern.captures(line) else {
                continue;
            };
            let expires = captures[5].trim();
            cookies.push(Cookie {
                domain: captures[1].trim().to_string(),
                path: match captures[3].trim() {
                    "" => "/".to_string(),
                    value => value.to_string(),
                },
                secure: captures[4].trim().eq_ignore_ascii_case("TRUE"),
                expires: if expires.is_empty() {
                    0
                } else {
                    expires
                        .parse::<f64>()
                        .map(|value| value as i64)
                        .unwrap_or(0)
                },
                name: captures[6].trim().to_string(),
                value: captures[7].trim().to_string(),
                http_only: false,
            });
        }
        cookies
    }

    /// Parse a Chrome (`cookies`) or Firefox (`moz_cookies`) SQLite jar.
    ///
    /// The database is copied to a temporary file first so a live browser's
    /// lock cannot block the read, mirroring the reference implementation.
    pub fn parse_sqlite(path: impl AsRef<Path>) -> Vec<Cookie> {
        let path = path.as_ref();
        let Some(scratch) = TempCopy::create(path) else {
            return Vec::new();
        };
        let Ok(connection) = rusqlite::Connection::open(scratch.path()) else {
            return Vec::new();
        };
        let mut cookies = Vec::new();

        let chrome = connection.prepare(
            "SELECT host_key, name, value, path, secure, httponly, expires_utc FROM cookies",
        );
        if let Ok(mut statement) = chrome {
            if let Ok(rows) = statement.query_map([], |row| {
                let host: String = row.get::<_, Option<String>>(0)?.unwrap_or_default();
                let name: String = row.get::<_, Option<String>>(1)?.unwrap_or_default();
                let value: String = row.get::<_, Option<String>>(2)?.unwrap_or_default();
                let cookie_path: String = row.get::<_, Option<String>>(3)?.unwrap_or_default();
                let secure: i64 = row.get::<_, Option<i64>>(4)?.unwrap_or(0);
                let http_only: i64 = row.get::<_, Option<i64>>(5)?.unwrap_or(0);
                let raw_expiry: i64 = row.get::<_, Option<i64>>(6)?.unwrap_or(0);
                Ok(Cookie {
                    domain: host,
                    name,
                    value,
                    path: if cookie_path.is_empty() {
                        "/".to_string()
                    } else {
                        cookie_path
                    },
                    secure: secure != 0,
                    http_only: http_only != 0,
                    expires: if raw_expiry == 0 {
                        0
                    } else {
                        raw_expiry / 1_000_000 - CHROME_EPOCH_OFFSET_SECONDS
                    },
                })
            }) {
                cookies.extend(rows.flatten());
            }
            return cookies;
        }

        let firefox = connection.prepare(
            "SELECT host, name, value, path, isSecure, isHttpOnly, expiry FROM moz_cookies",
        );
        if let Ok(mut statement) = firefox {
            if let Ok(rows) = statement.query_map([], |row| {
                let host: String = row.get::<_, Option<String>>(0)?.unwrap_or_default();
                let name: String = row.get::<_, Option<String>>(1)?.unwrap_or_default();
                let value: String = row.get::<_, Option<String>>(2)?.unwrap_or_default();
                let cookie_path: String = row.get::<_, Option<String>>(3)?.unwrap_or_default();
                let secure: i64 = row.get::<_, Option<i64>>(4)?.unwrap_or(0);
                let http_only: i64 = row.get::<_, Option<i64>>(5)?.unwrap_or(0);
                let expiry: i64 = row.get::<_, Option<i64>>(6)?.unwrap_or(0);
                Ok(Cookie {
                    domain: host,
                    name,
                    value,
                    path: if cookie_path.is_empty() {
                        "/".to_string()
                    } else {
                        cookie_path
                    },
                    secure: secure != 0,
                    http_only: http_only != 0,
                    expires: expiry,
                })
            }) {
                cookies.extend(rows.flatten());
            }
        }
        cookies
    }

    /// True when at least one cookie carries both a name and a domain.
    pub fn validate(cookies: &[Cookie]) -> bool {
        cookies
            .iter()
            .any(|cookie| !cookie.name.is_empty() && !cookie.domain.is_empty())
    }
}

fn cookie_from_json(entry: &Value) -> Option<Cookie> {
    let text = |key: &str| -> String {
        match entry.get(key) {
            Some(Value::String(value)) => value.clone(),
            Some(Value::Number(number)) => number.to_string(),
            Some(Value::Bool(value)) => value.to_string(),
            _ => String::new(),
        }
    };
    let flag = |keys: &[&str]| -> bool {
        keys.iter().any(|key| match entry.get(*key) {
            Some(Value::Bool(value)) => *value,
            Some(Value::Number(number)) => number.as_i64().unwrap_or(0) != 0,
            Some(Value::String(value)) => value.eq_ignore_ascii_case("true"),
            _ => false,
        })
    };
    let expiry = ["expires", "expirationDate", "expiry", "expires_utc"]
        .iter()
        .find_map(|key| match entry.get(*key) {
            Some(Value::Number(number)) => number.as_f64().map(|value| value as i64),
            Some(Value::String(value)) => value.parse::<f64>().ok().map(|value| value as i64),
            _ => None,
        })
        .unwrap_or(0);
    Some(Cookie {
        domain: {
            let domain = text("domain");
            if domain.is_empty() {
                text("host")
            } else {
                domain
            }
        },
        name: text("name"),
        value: text("value"),
        path: match text("path") {
            path if path.is_empty() => "/".to_string(),
            path => path,
        },
        secure: flag(&["secure", "isSecure"]),
        http_only: flag(&["httpOnly", "http_only", "httponly", "isHttpOnly"]),
        expires: expiry,
    })
}

fn netscape_header() -> &'static Regex {
    static HEADER: OnceLock<Regex> = OnceLock::new();
    HEADER.get_or_init(|| {
        Regex::new(r"(?i)^#\s*(Netscape|Mozilla)\s*HTTP\s*Cookie").expect("netscape header regex")
    })
}

fn netscape_line() -> &'static Regex {
    static LINE: OnceLock<Regex> = OnceLock::new();
    LINE.get_or_init(|| {
        Regex::new(r"^([^	]+)	([^	]+)	([^	]+)	([^	]+)	([^	]+)	([^	]+)	([^	]*)$")
            .expect("netscape line regex")
    })
}

fn abspath(path: &Path) -> PathBuf {
    crate::ingestion::credentials::abspath(path)
}

/// A temporary copy of a SQLite jar, removed on drop.
struct TempCopy {
    path: PathBuf,
}

impl TempCopy {
    fn create(source: &Path) -> Option<Self> {
        let unique = format!(
            "uc-cookies-{}-{}.sqlite",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        );
        let path = std::env::temp_dir().join(unique);
        std::fs::copy(source, &path).ok()?;
        Some(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_array_and_wrapped_documents() {
        let dir = tempfile::tempdir().expect("tempdir");
        let array = dir.path().join("cookies.json");
        std::fs::write(
            &array,
            r#"[{"domain":".bank.test","name":"sid","value":"abc","path":"/","secure":true,"httpOnly":true,"expires":1700000000}]"#,
        )
        .expect("write");
        let cookies = CookieFileDetector::parse(&array);
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].domain, ".bank.test");
        assert!(cookies[0].secure && cookies[0].http_only);
        assert_eq!(cookies[0].expires, 1_700_000_000);

        let wrapped = dir.path().join("wrapped.json");
        std::fs::write(
            &wrapped,
            r#"{"cookies":[{"domain":"a.test","name":"n","value":"v"}]}"#,
        )
        .expect("write");
        let cookies = CookieFileDetector::parse(&wrapped);
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].path, "/");
        assert!(!cookies[0].secure);
    }

    #[test]
    fn parses_netscape_rows_and_skips_comments() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("cookies.txt");
        std::fs::write(
            &path,
            "# Netscape HTTP Cookie File\n.bank.test\tTRUE\t/secure\tTRUE\t1700000000\tsid\tabc\n\nbad line\n",
        )
        .expect("write");
        let cookies = CookieFileDetector::parse(&path);
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].domain, ".bank.test");
        assert_eq!(cookies[0].path, "/secure");
        assert!(cookies[0].secure);
        assert_eq!(cookies[0].expires, 1_700_000_000);
        assert_eq!(cookies[0].name, "sid");
    }

    #[test]
    fn parses_chrome_and_firefox_sqlite_jars() {
        let dir = tempfile::tempdir().expect("tempdir");

        let chrome = dir.path().join("Cookies");
        let connection = rusqlite::Connection::open(&chrome).expect("open");
        connection
            .execute_batch(
                "CREATE TABLE cookies (host_key TEXT, name TEXT, value TEXT, path TEXT, secure INTEGER, httponly INTEGER, expires_utc INTEGER);
                 INSERT INTO cookies VALUES ('.bank.test','sid','abc','/',1,1,13340000000000000);",
            )
            .expect("seed");
        drop(connection);
        let cookies = CookieFileDetector::parse(&chrome);
        assert_eq!(cookies.len(), 1);
        assert_eq!(
            cookies[0].expires,
            13_340_000_000 - CHROME_EPOCH_OFFSET_SECONDS
        );
        assert!(cookies[0].http_only);

        let firefox = dir.path().join("firefox_cookies.sqlite");
        let connection = rusqlite::Connection::open(&firefox).expect("open");
        connection
            .execute_batch(
                "CREATE TABLE moz_cookies (host TEXT, name TEXT, value TEXT, path TEXT, isSecure INTEGER, isHttpOnly INTEGER, expiry INTEGER);
                 INSERT INTO moz_cookies VALUES ('.mail.test','auth','xyz','/mail',0,1,1700000001);",
            )
            .expect("seed");
        drop(connection);
        let cookies = CookieFileDetector::parse(&firefox);
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].domain, ".mail.test");
        assert_eq!(cookies[0].expires, 1_700_000_001);
        assert!(cookies[0].http_only && !cookies[0].secure);
    }

    #[test]
    fn dispatch_uses_extension_and_falls_back_to_json() {
        let dir = tempfile::tempdir().expect("tempdir");
        let text = dir.path().join("dump.txt");
        std::fs::write(&text, r#"[{"domain":"a.test","name":"n","value":"v"}]"#).expect("write");
        assert_eq!(CookieFileDetector::parse(&text).len(), 1);

        let unknown = dir.path().join("jar.dat");
        std::fs::write(&unknown, "not a cookie jar").expect("write");
        assert!(CookieFileDetector::parse(&unknown).is_empty());
    }

    #[test]
    fn detects_known_names_then_validating_json() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("cookies.json"),
            r#"[{"domain":"a.test","name":"n","value":"v"}]"#,
        )
        .expect("write");
        let map = BTreeMap::from([("cookies.json".to_string(), "cookies.json".to_string())]);
        let detected = CookieFileDetector::detect(dir.path(), &map).expect("detected");
        assert!(detected.is_absolute() && detected.ends_with("cookies.json"));

        let other = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            other.path().join("Export.JSON"),
            r#"[{"name":"n","domain":"b.test","value":"v"}]"#,
        )
        .expect("write");
        std::fs::write(other.path().join("junk.json"), "{\"x\":1}").expect("write");
        let map = BTreeMap::from([
            ("export.json".to_string(), "Export.JSON".to_string()),
            ("junk.json".to_string(), "junk.json".to_string()),
        ]);
        let detected = CookieFileDetector::detect(other.path(), &map).expect("adaptive");
        assert!(detected.ends_with("Export.JSON"));
        assert!(CookieFileDetector::detect(other.path(), &BTreeMap::new()).is_none());
    }

    #[test]
    fn text_candidate_requires_netscape_header() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("cookies.txt"), "not a cookie file\n").expect("write");
        let map = BTreeMap::from([("cookies.txt".to_string(), "cookies.txt".to_string())]);
        assert!(CookieFileDetector::detect(dir.path(), &map).is_none());
    }

    #[test]
    fn validate_requires_name_and_domain() {
        let empty = Cookie {
            domain: String::new(),
            name: "n".into(),
            value: "v".into(),
            path: "/".into(),
            secure: false,
            http_only: false,
            expires: 0,
        };
        assert!(!CookieFileDetector::validate(std::slice::from_ref(&empty)));
        let complete = Cookie {
            domain: "a.test".into(),
            ..empty
        };
        assert!(CookieFileDetector::validate(&[complete]));
    }

    #[test]
    fn masks_values_for_display() {
        let cookie = Cookie {
            domain: "a.test".into(),
            name: "sid".into(),
            value: "abcdef".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            expires: 10,
        };
        assert_eq!(cookie.masked_value(), "<6 chars>");
    }
}
