//! Service selection, CAPTCHA type constants, and solver telemetry.
//!
//! Port of `ai_captcha/captcha_dispatcher.py`. Every attempt is recorded in the
//! canonical [`CaptchaStatsManager`]: one request before the call, then exactly
//! one success or failure with the elapsed wall time, regardless of whether the
//! provider raised.

use std::time::Instant;

use serde_json::{Map, Value};

use uc_core::config::CaptchaService;
use uc_reporting::{global_stats, CaptchaStatsManager};

use crate::providers::{
    AntiCaptchaApi, CapsolverApi, TaskApi, TwoCaptchaApi, ANTICAPTCHA_BASE_URL, CAPSOLVER_BASE_URL,
    TWOCAPTCHA_BASE_URL,
};

/// Fixed-length alphanumeric CAPTCHA.
pub const TYPE_6CHAR: &str = "6char_alphanum";
/// Free-text CAPTCHA with variable length.
pub const TYPE_TEXT: &str = "text_variable";
/// Arithmetic CAPTCHA.
pub const TYPE_MATH: &str = "math_captcha";
/// Grid image-selection CAPTCHA.
pub const TYPE_IMG_SELECT: &str = "image_select";
/// Audio CAPTCHA.
pub const TYPE_AUDIO: &str = "audio_captcha";
/// reCAPTCHA v2.
pub const TYPE_RECAPTCHA: &str = "recaptcha_v2";
/// hCaptcha.
pub const TYPE_HCAPTCHA: &str = "hcaptcha";
/// Let the solver decide.
pub const TYPE_AUTO: &str = "auto";

/// Routes solve requests to the configured provider and records telemetry.
pub struct CaptchaDispatcher {
    service: CaptchaService,
    service_name: &'static str,
    api: Option<TaskApi>,
    stats: Option<&'static CaptchaStatsManager>,
}

impl CaptchaDispatcher {
    /// Build a dispatcher for `service` (`"capsolver"`, `"2captcha"`,
    /// `"anticaptcha"`, or `"local"`).
    ///
    /// An unrecognised service logs a warning and leaves the dispatcher without
    /// a client, exactly like the Python constructor.
    pub fn new(service: &str, api_key: impl Into<String>) -> Self {
        let api_key = api_key.into();
        let client = reqwest::Client::new();
        let (parsed, service_name, api) = match service {
            "capsolver" => (
                CaptchaService::Capsolver,
                "capsolver",
                Some(
                    CapsolverApi::with_client(client, api_key)
                        .task_api()
                        .clone(),
                ),
            ),
            "2captcha" => (
                CaptchaService::Twocaptcha,
                "2captcha",
                Some(
                    TwoCaptchaApi::with_client(client, api_key)
                        .task_api()
                        .clone(),
                ),
            ),
            "anticaptcha" => (
                CaptchaService::Anticaptcha,
                "anticaptcha",
                Some(
                    AntiCaptchaApi::with_client(client, api_key)
                        .task_api()
                        .clone(),
                ),
            ),
            other => {
                tracing::warn!("[CaptchaDispatcher] Unknown service {other:?} — no API client.");
                (CaptchaService::parse(other), "local", None)
            }
        };

        CaptchaDispatcher {
            service: parsed,
            service_name,
            api,
            stats: Some(global_stats()),
        }
    }

    /// Build a dispatcher around an existing task client (shared HTTP client or
    /// a test endpoint).
    pub fn from_task_api(service: CaptchaService, api: TaskApi) -> Self {
        let service_name = match service {
            CaptchaService::Capsolver => "capsolver",
            CaptchaService::Twocaptcha => "2captcha",
            CaptchaService::Anticaptcha => "anticaptcha",
            CaptchaService::Local => "local",
        };
        CaptchaDispatcher {
            service,
            service_name,
            api: Some(api),
            stats: Some(global_stats()),
        }
    }

    /// Replace the statistics store (tests, alternate report location).
    pub fn with_stats(mut self, stats: &'static CaptchaStatsManager) -> Self {
        self.stats = Some(stats);
        self
    }

    /// Selected service.
    pub fn service(&self) -> CaptchaService {
        self.service
    }

    /// Service name used in telemetry (`capsolver`, `2captcha`, `anticaptcha`,
    /// `local`).
    pub fn service_name(&self) -> &'static str {
        self.service_name
    }

    /// Whether a provider client is configured.
    pub fn has_client(&self) -> bool {
        self.api.is_some()
    }

    /// Dispatch one solve and record its outcome.
    ///
    /// Returns `None` on any failure, including a missing client, matching the
    /// Python `Optional[str]` contract.
    pub async fn solve(&self, task_type: &str, params: Map<String, Value>) -> Option<Value> {
        let Some(api) = &self.api else {
            tracing::error!(
                "[CaptchaDispatcher] No API client configured for service {:?}.",
                self.service_name
            );
            return None;
        };

        if let Some(stats) = self.stats {
            stats.record_request(self.service_name);
        }

        let started = Instant::now();
        let result = api.solve(task_type, params).await;
        let elapsed = started.elapsed().as_secs_f64();

        if let Some(stats) = self.stats {
            match &result {
                Ok(_) => stats.record_success(self.service_name, elapsed),
                Err(_) => stats.record_failure(self.service_name, elapsed),
            }
        }

        match result {
            Ok(solution) => Some(solution),
            Err(error) => {
                tracing::error!(
                    "[CaptchaDispatcher] Solve error ({}/{}): {error}",
                    self.service_name,
                    task_type
                );
                None
            }
        }
    }
}

/// Build a dispatcher for `service`, preferring the first entry of `api_keys`.
///
/// `force_new` and `force_proxy` are accepted for signature parity with
/// `ai_captcha.get_dispatcher`; the Python factory ignores both.
pub fn get_dispatcher(
    service: &str,
    api_key: &str,
    api_keys: Option<&[String]>,
    _force_new: bool,
    _force_proxy: bool,
) -> CaptchaDispatcher {
    let resolved = match api_keys {
        Some(keys) if !keys.is_empty() => keys[0].clone(),
        _ => api_key.to_string(),
    };
    CaptchaDispatcher::new(service, resolved)
}

/// Base URL for a provider, used by callers that build their own task client.
pub fn provider_base_url(service: CaptchaService) -> Option<&'static str> {
    match service {
        CaptchaService::Capsolver => Some(CAPSOLVER_BASE_URL),
        CaptchaService::Twocaptcha => Some(TWOCAPTCHA_BASE_URL),
        CaptchaService::Anticaptcha => Some(ANTICAPTCHA_BASE_URL),
        CaptchaService::Local => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::test_support::{fast_polling, scripted_server};
    use uc_reporting::CaptchaStatsManager;

    /// A private stats store so a test never touches the shared document.
    fn isolated_stats(label: &str) -> &'static CaptchaStatsManager {
        let path =
            std::env::temp_dir().join(format!("uc-dispatcher-{label}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Box::leak(Box::new(CaptchaStatsManager::new(path)))
    }

    fn params(pairs: &[(&str, Value)]) -> Map<String, Value> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect()
    }

    fn task_api(base_url: String) -> TaskApi {
        let (interval, attempts) = fast_polling(4);
        TaskApi::with_client(reqwest::Client::new(), "key-123", base_url)
            .with_polling(interval, attempts)
    }

    #[test]
    fn known_services_select_their_provider() {
        for (raw, service, name) in [
            ("capsolver", CaptchaService::Capsolver, "capsolver"),
            ("2captcha", CaptchaService::Twocaptcha, "2captcha"),
            ("anticaptcha", CaptchaService::Anticaptcha, "anticaptcha"),
        ] {
            let dispatcher = CaptchaDispatcher::new(raw, "key");
            assert_eq!(dispatcher.service(), service, "{raw} service");
            assert_eq!(dispatcher.service_name(), name, "{raw} telemetry name");
            assert!(dispatcher.has_client(), "{raw} builds a client");
        }
    }

    #[test]
    fn an_unknown_service_keeps_the_parsed_default_without_a_client() {
        let dispatcher = CaptchaDispatcher::new("mystery", "key");
        assert_eq!(
            dispatcher.service(),
            CaptchaService::Capsolver,
            "CaptchaService::parse defaults an unknown name to Capsolver"
        );
        assert_eq!(dispatcher.service_name(), "local");
        assert!(!dispatcher.has_client());
    }

    #[test]
    fn from_task_api_names_every_service() {
        for (service, name) in [
            (CaptchaService::Capsolver, "capsolver"),
            (CaptchaService::Twocaptcha, "2captcha"),
            (CaptchaService::Anticaptcha, "anticaptcha"),
            (CaptchaService::Local, "local"),
        ] {
            let dispatcher =
                CaptchaDispatcher::from_task_api(service, task_api("http://127.0.0.1:1".into()));
            assert_eq!(dispatcher.service(), service);
            assert_eq!(dispatcher.service_name(), name);
            assert!(dispatcher.has_client());
        }
    }

    #[tokio::test]
    async fn solve_without_a_client_returns_none_and_records_nothing() {
        let stats = isolated_stats("no-client");
        let dispatcher = CaptchaDispatcher::new("mystery", "key").with_stats(stats);

        assert!(dispatcher.solve(TYPE_RECAPTCHA, Map::new()).await.is_none());

        let recorded = stats.get_stats();
        assert_eq!(recorded.total_requests, 0);
        assert_eq!(recorded.successful_solves, 0);
        assert_eq!(recorded.failed_solves, 0);
    }

    #[tokio::test]
    async fn a_successful_solve_is_recorded_once() {
        let (base_url, captured, handle) = scripted_server(vec![
            r#"{"errorId":0,"taskId":"task-1"}"#,
            r#"{"errorId":0,"status":"ready","solution":{"gRecaptchaResponse":"token"}}"#,
        ])
        .await;
        let stats = isolated_stats("success");
        let dispatcher =
            CaptchaDispatcher::from_task_api(CaptchaService::Capsolver, task_api(base_url))
                .with_stats(stats);

        let solution = dispatcher
            .solve(TYPE_RECAPTCHA, params(&[]))
            .await
            .expect("solution");
        assert_eq!(solution["gRecaptchaResponse"], "token");
        handle.await.expect("server task");

        let recorded = stats.get_stats();
        assert_eq!(recorded.total_requests, 1);
        assert_eq!(recorded.successful_solves, 1);
        assert_eq!(recorded.failed_solves, 0);
        let service = recorded
            .service_stats
            .get("capsolver")
            .expect("capsolver entry");
        assert_eq!(service.requests, 1);
        assert_eq!(service.successes, 1);
        assert_eq!(service.failures, 0);
        assert!(service.total_time >= 0.0);

        let requests = captured.lock().await;
        assert_eq!(requests.len(), 2, "one createTask and one poll");
        assert!(requests[0].starts_with("POST /createTask "));
    }

    #[tokio::test]
    async fn a_failed_solve_is_recorded_as_a_failure() {
        let (base_url, _captured, handle) = scripted_server(vec![
            r#"{"errorId":12,"errorCode":"ERROR_KEY_DENIED","errorDescription":"bad key"}"#,
        ])
        .await;
        let stats = isolated_stats("failure");
        let dispatcher =
            CaptchaDispatcher::from_task_api(CaptchaService::Twocaptcha, task_api(base_url))
                .with_stats(stats);

        assert!(dispatcher.solve(TYPE_HCAPTCHA, Map::new()).await.is_none());
        handle.await.expect("server task");

        let recorded = stats.get_stats();
        assert_eq!(recorded.total_requests, 1);
        assert_eq!(recorded.successful_solves, 0);
        assert_eq!(recorded.failed_solves, 1);
        let service = recorded
            .service_stats
            .get("2captcha")
            .expect("2captcha entry");
        assert_eq!(service.failures, 1);
        assert_eq!(service.successes, 0);
    }

    #[test]
    fn get_dispatcher_resolves_a_client_for_every_known_service() {
        let keys = vec!["first".to_string(), "second".to_string()];
        for (raw, service) in [
            ("capsolver", CaptchaService::Capsolver),
            ("2captcha", CaptchaService::Twocaptcha),
            ("anticaptcha", CaptchaService::Anticaptcha),
        ] {
            let dispatcher = get_dispatcher(raw, "fallback", Some(&keys), false, false);
            assert_eq!(dispatcher.service(), service);
            assert!(dispatcher.has_client());
        }

        let without_keys = get_dispatcher("capsolver", "fallback", None, true, true);
        assert!(without_keys.has_client());
        let with_empty_keys = get_dispatcher("capsolver", "fallback", Some(&[]), false, false);
        assert!(with_empty_keys.has_client());
    }

    #[test]
    fn provider_base_url_maps_every_service() {
        assert_eq!(
            provider_base_url(CaptchaService::Capsolver),
            Some(CAPSOLVER_BASE_URL)
        );
        assert_eq!(
            provider_base_url(CaptchaService::Twocaptcha),
            Some(TWOCAPTCHA_BASE_URL)
        );
        assert_eq!(
            provider_base_url(CaptchaService::Anticaptcha),
            Some(ANTICAPTCHA_BASE_URL)
        );
        assert_eq!(provider_base_url(CaptchaService::Local), None);
    }

    #[test]
    fn captcha_type_constants_match_the_python_catalogue() {
        assert_eq!(TYPE_6CHAR, "6char_alphanum");
        assert_eq!(TYPE_TEXT, "text_variable");
        assert_eq!(TYPE_MATH, "math_captcha");
        assert_eq!(TYPE_IMG_SELECT, "image_select");
        assert_eq!(TYPE_AUDIO, "audio_captcha");
        assert_eq!(TYPE_RECAPTCHA, "recaptcha_v2");
        assert_eq!(TYPE_HCAPTCHA, "hcaptcha");
        assert_eq!(TYPE_AUTO, "auto");
    }
}
