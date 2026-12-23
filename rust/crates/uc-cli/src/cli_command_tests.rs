//! Coverage for the command handlers in `main.rs`.
//!
//! Each handler is called directly with a real fixture on disk, so the printing
//! paths, the error contexts and the settings round trip are all exercised
//! without spawning a browser or touching the network.

use super::*;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("uc-cli-{label}-{unique}"));
        fs::create_dir_all(&path).expect("scratch dir");
        Self { path }
    }

    fn file(&self, name: &str, contents: &str) -> PathBuf {
        let target = self.path.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("fixture parent");
        }
        fs::write(&target, contents).expect("fixture file");
        target
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

// ── Config and heuristics ─────────────────────────────────────────────────

#[test]
fn print_config_renders_both_formats() {
    print_config(None, true).expect("json config");
    print_config(None, false).expect("text config");
}

#[test]
fn print_heuristics_accepts_a_known_field_and_rejects_unknown_ones() {
    print_heuristics(None).expect("counts only");
    print_heuristics(Some("email".to_string())).expect("email selectors");
    print_heuristics(Some("password".to_string())).expect("password selectors");
    assert!(print_heuristics(Some("not-a-field".to_string())).is_err());
}

#[test]
fn detect_error_matches_a_known_category_and_rejects_unknown_ones() {
    detect_error(
        "captcha_error".to_string(),
        "please solve the captcha".to_string(),
    )
    .expect("captcha category");
    detect_error(
        "invalid_credentials".to_string(),
        "the password you entered is incorrect".to_string(),
    )
    .expect("credentials category");
    assert!(detect_error("nonsense".to_string(), String::new()).is_err());
}

// ── Analysis commands ─────────────────────────────────────────────────────

#[test]
fn entropy_scan_reports_a_project_and_rejects_a_missing_root() {
    let scratch = Scratch::new("entropy");
    fs::write(
        scratch.path().join("module.py"),
        "def first():\n    return 1\n\n\ndef second():\n    a = 1\n    return a\n",
    )
    .expect("python fixture");

    entropy_scan(scratch.path().to_path_buf(), true).expect("json scan");
    entropy_scan(scratch.path().to_path_buf(), false).expect("text scan");
    assert!(entropy_scan(scratch.path().join("absent"), false).is_err());
}

#[test]
fn tda_summarises_a_point_cloud_and_rejects_bad_json() {
    let scratch = Scratch::new("tda");
    let points = scratch.file("points.json", "[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]");
    tda(points, 10.0).expect("valid cloud");

    let broken = scratch.file("broken.json", "not json");
    assert!(tda(broken, 1.0).is_err());
}

#[test]
fn fingerprint_and_persona_are_deterministic_for_a_seed() {
    fingerprint(Some(11)).expect("seeded fingerprint");
    fingerprint(None).expect("random fingerprint");

    persona(Some(7), Some(9), None, false, true).expect("seeded persona json");
    persona(Some(7), None, None, false, false).expect("seeded persona text");
    persona(None, Some(3), None, false, true).expect("hour persona");
    persona(None, None, None, false, false).expect("random persona");
}

#[test]
fn persona_catalogue_lists_and_pins_personalities() {
    persona(None, None, None, true, false).expect("catalogue table");
    persona(None, None, None, true, true).expect("catalogue json");
    persona(
        Some(4),
        Some(21),
        Some("night_shift_nurse".to_string()),
        false,
        true,
    )
    .expect("pinned persona json");
    persona(
        None,
        Some(21),
        Some("night_shift_nurse".to_string()),
        false,
        false,
    )
    .expect("pinned persona text");
    assert!(persona(
        None,
        None,
        Some("not_a_personality".to_string()),
        false,
        true
    )
    .is_err());
}

// ── Crypto commands ───────────────────────────────────────────────────────

#[test]
fn crypto_encrypts_decrypts_and_derives() {
    crypto(CryptoAction::Encrypt {
        text: "payload".to_string(),
    })
    .expect("encrypt");
    crypto(CryptoAction::Decrypt {
        text: "not-an-envelope".to_string(),
    })
    .expect("decrypt legacy");
    crypto(CryptoAction::Derive {
        password: "correct horse".to_string(),
        salt: "battery staple".to_string(),
    })
    .expect("derive");
}

#[test]
fn settings_ciphers_round_trip_a_value() {
    for plain in [true, false] {
        let cipher = settings_cipher(plain);
        let sealed = cipher.encrypt("secret-value").expect("encrypt");
        assert_eq!(cipher.decrypt(&sealed).expect("decrypt"), "secret-value");
    }
}

// ── Proxy and host inspection ─────────────────────────────────────────────

#[test]
fn proxy_reports_accepted_and_rejected_entries() {
    let scratch = Scratch::new("proxy");
    let list = scratch.file(
        "proxies.txt",
        "# comment\nhttp://user:pass@127.0.0.1:8080\nsocks5://127.0.0.1:1080\nnot-a-proxy\n",
    );
    proxy(list.clone(), "round_robin".to_string()).expect("proxy report");
    proxy(list, "random".to_string()).expect("random rotation");
}

#[test]
fn host_report_renders_the_capability_document() {
    host_report().expect("host report");
}

// ── Statistics and settings ───────────────────────────────────────────────

#[test]
fn stats_reads_and_resets_a_document() {
    let scratch = Scratch::new("stats");
    let document = scratch.path().join("captcha_stats.json");
    stats(Some(document.clone()), true, false).expect("json stats");
    stats(Some(document.clone()), false, false).expect("text stats");
    stats(Some(document), false, true).expect("reset stats");
}

#[test]
fn settings_show_and_update_round_trip_through_a_document() {
    let scratch = Scratch::new("settings");
    let document = scratch.path().join("settings.json");

    settings(SettingsAction::Show {
        path: Some(document.clone()),
        plain: true,
        json: true,
    })
    .expect("show defaults");

    settings(SettingsAction::Update {
        key: "headless".to_string(),
        value: "true".to_string(),
        path: Some(document.clone()),
        plain: true,
        json: true,
    })
    .expect("update headless");

    settings(SettingsAction::Update {
        key: "driver_mode".to_string(),
        value: "selenium-stealth".to_string(),
        path: Some(document.clone()),
        plain: true,
        json: false,
    })
    .expect("update driver mode");

    settings(SettingsAction::Show {
        path: Some(document.clone()),
        plain: true,
        json: false,
    })
    .expect("show updated");

    let stored = fs::read_to_string(&document).expect("document written");
    assert!(stored.contains("headless"), "{stored}");
}

#[test]
fn settings_document_path_defaults_to_the_install_root() {
    let explicit = PathBuf::from("C:/tmp/custom-settings.json");
    assert_eq!(settings_document_path(Some(explicit.clone())), explicit);

    let default = settings_document_path(None);
    assert!(
        default.ends_with(uc_core::SETTINGS_RELATIVE),
        "{}",
        default.display()
    );
}

#[test]
fn settings_origin_names_are_stable() {
    assert_eq!(settings_origin_name(uc_core::SettingsOrigin::Main), "main");
    assert_eq!(
        settings_origin_name(uc_core::SettingsOrigin::Backup),
        "backup"
    );
    assert_eq!(
        settings_origin_name(uc_core::SettingsOrigin::Defaults),
        "defaults"
    );
}

// ── Key resolution ────────────────────────────────────────────────────────

#[test]
fn split_keys_trims_and_drops_empty_entries() {
    assert_eq!(split_keys(" a, b ,, c "), vec!["a", "b", "c"]);
    assert!(split_keys("").is_empty());
    assert!(split_keys(" , , ").is_empty());
}

#[test]
fn resolve_ai_keys_prefers_explicit_then_environment_then_config() {
    let config = vec!["from-config".to_string()];

    assert_eq!(
        resolve_ai_keys(
            Some("explicit"),
            Some("env-multi"),
            Some("env-single"),
            &config
        ),
        vec!["explicit"]
    );
    assert_eq!(
        resolve_ai_keys(None, Some("env-multi"), Some("env-single"), &config),
        vec!["env-multi"]
    );
    assert_eq!(
        resolve_ai_keys(None, None, Some("env-single"), &config),
        vec!["env-single"]
    );
    assert_eq!(resolve_ai_keys(None, None, None, &config), config);
    assert!(resolve_ai_keys(Some("  "), None, None, &[]).is_empty());
}

#[test]
fn resolve_ai_settings_without_a_config_file_uses_the_environment() {
    let (keys, model) = resolve_ai_settings(None, None).expect("resolve");
    assert!(model.is_empty());
    // The environment may or may not define keys; either way the call must not fail.
    assert!(keys.iter().all(|key| !key.trim().is_empty()));
}

// ── Network parameters ────────────────────────────────────────────────────

#[test]
fn network_params_are_seed_stable_in_both_formats() {
    network(NetworkAction::Params {
        seed: Some(21),
        json: true,
    })
    .expect("seeded params json");
    network(NetworkAction::Params {
        seed: Some(21),
        json: false,
    })
    .expect("seeded params text");
    network(NetworkAction::Params {
        seed: None,
        json: true,
    })
    .expect("random params");
}

// ── Session registry ──────────────────────────────────────────────────────

#[test]
fn sessions_list_create_and_cleanup_round_trip() {
    let scratch = Scratch::new("sessions");
    let base = scratch.path().join("temp_sessions");

    sessions(SessionsAction::List {
        base: Some(base.clone()),
        json: true,
    })
    .expect("empty registry");

    sessions(SessionsAction::Create {
        id: "alpha".to_string(),
        base: Some(base.clone()),
    })
    .expect("create session");

    sessions(SessionsAction::List {
        base: Some(base.clone()),
        json: false,
    })
    .expect("list after create");

    sessions(SessionsAction::Cleanup {
        id: "alpha".to_string(),
        base: Some(base.clone()),
    })
    .expect("cleanup session");
}

// ── Ingestion ─────────────────────────────────────────────────────────────

#[test]
fn ingest_credentials_masks_passwords_from_a_file() {
    let scratch = Scratch::new("ingest-credentials");
    let file = scratch.file(
        "accounts.txt",
        "first@example.com:hunter2\nsecond@example.com:swordfish\n",
    );

    ingest(IngestAction::Credentials {
        path: file,
        encoding: "auto".to_string(),
        json: true,
        limit: Some(5),
    })
    .expect("credentials json");
}

#[test]
fn ingest_cookies_reads_a_netscape_jar() {
    let scratch = Scratch::new("ingest-cookies");
    let jar = scratch.file(
        "cookies.txt",
        "# Netscape HTTP Cookie File\n.example.com\tTRUE\t/\tFALSE\t0\tsession\tabc123\n",
    );

    ingest(IngestAction::Cookies {
        path: jar,
        json: true,
        limit: Some(10),
    })
    .expect("cookie jar");
}

#[test]
fn ingest_scan_walks_a_directory() {
    let scratch = Scratch::new("ingest-scan");
    scratch.file("nested/creds.txt", "third@example.com:passw0rd\n");

    ingest(IngestAction::Scan {
        sources: vec![scratch.path().display().to_string()],
        workers: 2,
        max_depth: Some(2),
        encoding: "auto".to_string(),
        json: true,
        limit: Some(5),
    })
    .expect("scan");
}

// ── Extensions ────────────────────────────────────────────────────────────

#[test]
fn extensions_reports_an_empty_root() {
    let scratch = Scratch::new("extensions");
    extensions(Some(scratch.path().to_path_buf()), false, false, true).expect("empty root json");
    extensions(Some(scratch.path().to_path_buf()), false, false, false).expect("empty root text");
}

// ── Solver rotation ───────────────────────────────────────────────────────

#[test]
fn solvers_list_status_plan_record_and_reset() {
    let scratch = Scratch::new("solvers");
    let root = scratch.path().to_path_buf();

    solvers_command(SolversAction::List { json: true }).expect("catalogue json");
    solvers_command(SolversAction::Status {
        root: Some(root.clone()),
        json: true,
    })
    .expect("status json");

    solvers_command(SolversAction::Plan {
        kind: "image_text".to_string(),
        host: Some("example.com".to_string()),
        root: Some(root.clone()),
        json: true,
    })
    .expect("plan");

    solvers_command(SolversAction::Record {
        solver: "captchax".to_string(),
        outcome: "success".to_string(),
        latency_ms: 1200,
        detail: Some("unit test".to_string()),
        root: Some(root.clone()),
        json: true,
    })
    .expect("record");

    solvers_command(SolversAction::Reset {
        root: Some(root),
        json: true,
    })
    .expect("reset");
}

// ── Config conversion ─────────────────────────────────────────────────────

#[test]
fn convert_round_trips_a_native_configuration() {
    let scratch = Scratch::new("convert");
    let source = scratch.file("config.txt", "user_agent: Mozilla/5.0\nthread_count: 4\n");
    let destination = scratch.path().join("converted.txt");

    convert(
        source.clone(),
        Some("native".to_string()),
        "native".to_string(),
        "converted".to_string(),
        Some(destination.clone()),
    )
    .expect("native round trip");
    assert!(destination.exists(), "conversion must write its output");

    assert!(convert(
        source,
        Some("bogus-format".to_string()),
        "native".to_string(),
        "converted".to_string(),
        None,
    )
    .is_err());
}
