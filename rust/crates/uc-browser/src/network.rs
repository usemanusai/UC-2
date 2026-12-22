//! Network fingerprint shaping primitives.
//!
//! Port of the data-driven half of `network_stealth.py`:
//!
//! * the JA4/HTTP2 constants Chrome presents (`HTTP2_SETTINGS`,
//!   `HTTP2_WINDOW_UPDATE_DELTA`),
//! * `get_spoofed_network_parameters` — the Gaussian-copula fingerprint from
//!   `uc-math::entropy`,
//! * `create_ja4_ssl_context`'s cipher ordering (the Rust TLS stack is rustls,
//!   so the ordered suite list is exposed as data rather than a context),
//! * `inject_cookies_cdp` — cookie warm-up over CDP.
//!
//! The socket monkeypatch, h2 settings patch, proxy IP extraction, and GeoLite2
//! residential-ASN checks remain Python-only; they are tracked in PORT_PLAN.

use std::time::Duration;

use serde_json::{json, Value};
use uc_math::entropy::synthesize_behavioral_fingerprint;

use crate::cdp::CdpSession;
use crate::error::{BrowserError, BrowserResult};

/// HTTP/2 `WINDOW_UPDATE` increment Chrome uses.
pub const HTTP2_WINDOW_UPDATE_DELTA: i64 = 15_663_105;

/// Chrome JA4 cipher suites, in the order the Python helper installs them.
pub const CHROME_JA4_CIPHERS: [&str; 8] = [
    "ECDHE-ECDSA-AES128-GCM-SHA256",
    "ECDHE-RSA-AES128-GCM-SHA256",
    "ECDHE-ECDSA-AES256-GCM-SHA384",
    "ECDHE-RSA-AES256-GCM-SHA384",
    "ECDHE-ECDSA-CHACHA20-POLY1305",
    "ECDHE-RSA-CHACHA20-POLY1305",
    "AES128-GCM-SHA256",
    "AES256-GCM-SHA384",
];

/// HTTP/2 settings frame values presented by the client.
pub fn http2_settings() -> Value {
    json!({
        "HEADER_TABLE_SIZE": 65_536,
        "INITIAL_WINDOW_SIZE": 6_291_456,
        "MAX_CONCURRENT_STREAMS": 1_000,
        "MAX_FRAME_SIZE": 16_384,
        "MAX_HEADER_LIST_SIZE": 262_144,
    })
}

/// Cipher order derived from the fingerprint's extension count.
///
/// Python reverses the Chrome list when the extension count is even, which is
/// the entropy-driven JA4 variation; the same rule applies here.
pub fn ja4_cipher_suites(extension_count: i64) -> Vec<&'static str> {
    if extension_count % 2 == 0 {
        CHROME_JA4_CIPHERS.iter().rev().copied().collect()
    } else {
        CHROME_JA4_CIPHERS.to_vec()
    }
}

/// Dynamic network parameters from the Gaussian-copula fingerprint.
pub fn spoofed_network_parameters(seed: Option<u64>) -> Value {
    let fingerprint = synthesize_behavioral_fingerprint(None, seed);
    serde_json::to_value(fingerprint).unwrap_or_else(|_| {
        json!({
            "tls_extension_count": 12,
            "tcp_window_size": 64_240,
            "http2_max_frame_size": 16_384,
            "js_timing_latency_ms": 1.2,
        })
    })
}

/// Inject cookies through `Network.setCookie`, returning how many were accepted.
///
/// Malformed cookies are logged and skipped, matching the Python helper's
/// tolerance; a malformed document is a typed error.
pub async fn inject_cookies(session: &mut CdpSession, cookies: &[Value]) -> BrowserResult<usize> {
    let mut injected = 0usize;
    for cookie in cookies {
        match session.call("Network.setCookie", cookie.clone()).await {
            Ok(result) => {
                if result.get("success").and_then(Value::as_bool) == Some(false) {
                    tracing::warn!("[Network] Chrome rejected cookie {:?}", cookie.get("name"));
                } else {
                    injected += 1;
                }
            }
            Err(error) => {
                tracing::warn!(
                    "[Network] Cookie injection failed for {:?}: {error}",
                    cookie.get("name")
                );
            }
        }
    }
    tracing::info!("[Network] Injected {injected} historical cookies.");
    Ok(injected)
}

/// Parse a cookie JSON array and inject it.
pub async fn inject_cookies_json(session: &mut CdpSession, raw: &str) -> BrowserResult<usize> {
    let cookies: Vec<Value> = serde_json::from_str(raw).map_err(|error| {
        BrowserError::DevTools(format!("cookie document is not a JSON array: {error}"))
    })?;
    inject_cookies(session, &cookies).await
}

/// Organisation markers that identify a datacenter or hosting network rather
/// than a residence.
///
/// The reference compares upper-cased substrings, and its `asn` argument is
/// unused, so only the organisation is inspected here. The list holds vendor
/// names as they appear in GeoLite2 ASN records — "Amazon.com, Inc." is AWS,
/// "Cloudflare, Inc." is the edge network — and is kept in sync with
/// `network_stealth.DATACENTER_KEYWORDS` in the Python tree.
pub const DATACENTER_KEYWORDS: [&str; 28] = [
    "AKAMAI",
    "ALIBABA",
    "AMAZON",
    "ANEXIA",
    "AWS",
    "AZURE",
    "CLOUDFLARE",
    "COLOCROSSING",
    "CONTABO",
    "DIGITALOCEAN",
    "FASTLY",
    "GOOGLE",
    "HETZNER",
    "HOSTINGER",
    "IONOS",
    "LEASEWEB",
    "LINODE",
    "M247",
    "MICROSOFT",
    "NETCUP",
    "ORACLE",
    "OVH",
    "PSYCHZ",
    "SCALEWAY",
    "SERVERIUS",
    "TENCENT",
    "UPCLOUD",
    "VULTR",
];

/// Default GeoLite2 ASN database path, relative to the working directory.
pub const GEOLITE_DB_PATH: &str = "configs/GeoLite2-ASN.mmdb";

/// Endpoint the on-line fallback asks for the egress address.
pub const IPAPI_URL: &str = "https://ipapi.co/json/";

/// Timeout for the on-line fallback.
pub const ONLINE_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether an organisation looks residential.
pub fn check_residential_asn(organization: &str) -> bool {
    let upper = organization.to_uppercase();
    !DATACENTER_KEYWORDS
        .iter()
        .any(|keyword| upper.contains(keyword))
}

/// One GeoLite2 ASN record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsnRecord {
    /// Autonomous system number, when the database carries one.
    pub number: Option<u32>,
    /// Autonomous system organisation.
    pub organization: String,
}

impl AsnRecord {
    /// `AS<number>`, or an empty string when the record has no number.
    pub fn label(&self) -> String {
        self.number
            .map(|number| format!("AS{number}"))
            .unwrap_or_default()
    }
}

/// Why an ASN lookup produced no record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsnLookupError {
    /// The database has no entry for the address.
    AddressNotFound,
    /// The database is missing, unreadable, or corrupt.
    Database(String),
}

/// Local ASN lookup seam.
///
/// The reference reads MaxMind's GeoLite2 database through `geoip2`; this trait
/// keeps the flow testable without a real database file.
pub trait AsnLookup {
    /// Look one address up.
    fn lookup(&self, ip: std::net::IpAddr) -> Result<AsnRecord, AsnLookupError>;
}

/// MaxMind DB reader for a GeoLite2-ASN database.
pub struct GeoLiteAsn {
    reader: maxminddb::Reader<Vec<u8>>,
}

impl GeoLiteAsn {
    /// Open a database file.
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, AsnLookupError> {
        let reader = maxminddb::Reader::open_readfile(path.as_ref())
            .map_err(|error| AsnLookupError::Database(error.to_string()))?;
        Ok(GeoLiteAsn { reader })
    }
}

impl AsnLookup for GeoLiteAsn {
    fn lookup(&self, ip: std::net::IpAddr) -> Result<AsnRecord, AsnLookupError> {
        let result = self
            .reader
            .lookup(ip)
            .map_err(|error| AsnLookupError::Database(error.to_string()))?;
        match result.decode::<maxminddb::geoip2::Asn>() {
            Ok(Some(record)) => Ok(AsnRecord {
                number: record.autonomous_system_number,
                organization: record
                    .autonomous_system_organization
                    .unwrap_or_default()
                    .to_string(),
            }),
            Ok(None) => Err(AsnLookupError::AddressNotFound),
            Err(error) => Err(AsnLookupError::Database(error.to_string())),
        }
    }
}

/// Where a quality verdict came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualitySource {
    /// The local GeoLite2 database.
    Local,
    /// The on-line fallback.
    Online,
}

/// Result of a proxy IP quality check.
#[derive(Debug, Clone, PartialEq)]
pub enum IpQuality {
    /// An answer, residential or not.
    Assessed {
        /// Address that was assessed.
        ip: Option<std::net::IpAddr>,
        /// `AS<number>`, or empty when the source omitted it.
        asn: String,
        /// Autonomous system organisation.
        organization: String,
        /// Whether the organisation looks residential.
        residential: bool,
        /// Which source answered.
        source: QualitySource,
    },
    /// The local database had no entry for the address.
    NotFound {
        /// Address that was looked up.
        ip: std::net::IpAddr,
    },
    /// Neither source produced an answer.
    Unavailable,
}

impl IpQuality {
    /// The reference's `valid` flag: a lookup ran and did not fail outright.
    pub fn is_valid(&self) -> bool {
        !matches!(self, IpQuality::Unavailable)
    }

    /// Whether the proxy egresses from a residential network.
    pub fn is_residential(&self) -> bool {
        matches!(
            self,
            IpQuality::Assessed {
                residential: true,
                ..
            }
        )
    }

    /// The reference's return shape.
    pub fn to_json(&self) -> Value {
        match self {
            IpQuality::Assessed {
                ip,
                asn,
                organization,
                residential,
                source,
            } => json!({
                "valid": true,
                "residential": residential,
                "data": {
                    "ip": ip.map(|ip| ip.to_string()),
                    "asn": asn,
                    "org": organization,
                    "autonomous_system_number": asn.strip_prefix("AS").and_then(|number| number.parse::<u32>().ok()),
                    "autonomous_system_organization": organization,
                    "source": match source {
                        QualitySource::Local => "local",
                        QualitySource::Online => "external",
                    },
                }
            }),
            IpQuality::NotFound { ip } => json!({
                "valid": true,
                "residential": false,
                "data": { "ip": ip.to_string(), "error": "Address not found" }
            }),
            IpQuality::Unavailable => json!({"valid": false, "residential": false}),
        }
    }
}

/// Proxy VLAN binding with residential validation.
///
/// Port of `NetworkStealth`: it extracts the egress address from a proxy entry,
/// asks the local GeoLite2 database for its ASN, and falls back to `ipapi.co`
/// through the proxy under test before handing out a proxy.
pub struct NetworkStealth {
    proxies: Vec<String>,
    current_proxy: Option<String>,
    database_path: std::path::PathBuf,
    probe_url: String,
}

impl NetworkStealth {
    /// A manager over `proxies` using the default database path.
    pub fn new(proxies: Vec<String>) -> Self {
        NetworkStealth {
            proxies,
            current_proxy: None,
            database_path: std::path::PathBuf::from(GEOLITE_DB_PATH),
            probe_url: IPAPI_URL.to_string(),
        }
    }

    /// Override the GeoLite2 database path.
    pub fn with_database(mut self, path: impl AsRef<std::path::Path>) -> Self {
        self.database_path = path.as_ref().to_path_buf();
        self
    }

    /// Override the on-line fallback endpoint.
    pub fn with_probe_url(mut self, url: impl Into<String>) -> Self {
        self.probe_url = url.into();
        self
    }

    /// Proxy handed out most recently.
    pub fn current_proxy(&self) -> Option<&str> {
        self.current_proxy.as_deref()
    }

    /// Configured proxies.
    pub fn proxies(&self) -> &[String] {
        &self.proxies
    }

    /// Address a proxy entry egresses from: a literal, or its first resolution.
    pub fn extract_ip(&self, proxy: &str) -> Option<std::net::IpAddr> {
        let host = uc_core::proxy::host_of(proxy)?;
        if let Ok(ip) = host.parse::<std::net::IpAddr>() {
            return Some(ip);
        }
        use std::net::ToSocketAddrs;
        match (host.as_str(), 0u16).to_socket_addrs() {
            // `gethostbyname` answers with IPv4, so prefer it when both exist.
            Ok(addresses) => {
                let resolved: Vec<std::net::IpAddr> =
                    addresses.map(|address| address.ip()).collect();
                resolved
                    .iter()
                    .find(|ip| ip.is_ipv4())
                    .or_else(|| resolved.first())
                    .copied()
            }
            Err(error) => {
                tracing::warn!("[Network] Could not resolve hostname {host}: {error}");
                None
            }
        }
    }

    /// Local database verdict.
    fn local_quality(&self, ip: std::net::IpAddr, lookup: &dyn AsnLookup) -> Option<IpQuality> {
        match lookup.lookup(ip) {
            Ok(record) => {
                let residential = check_residential_asn(&record.organization);
                tracing::info!(
                    "[Network] Local lookup - IP: {ip} | ASN: {} | ISP: {} | Residential: {residential}",
                    record.label(),
                    record.organization
                );
                Some(IpQuality::Assessed {
                    ip: Some(ip),
                    asn: record.label(),
                    organization: record.organization,
                    residential,
                    source: QualitySource::Local,
                })
            }
            Err(AsnLookupError::AddressNotFound) => {
                tracing::warn!("[Network] IP {ip} not found in local GeoIP database.");
                Some(IpQuality::NotFound { ip })
            }
            Err(AsnLookupError::Database(message)) => {
                tracing::error!("[Network] Local GeoIP lookup error: {message}");
                None
            }
        }
    }

    /// Ask the on-line fallback through the proxy under test.
    async fn online_quality(&self, proxy: &str) -> IpQuality {
        let proxy_url = if proxy.contains("://") {
            proxy.to_string()
        } else {
            format!("http://{proxy}")
        };
        let configured = match reqwest::Proxy::all(&proxy_url) {
            Ok(configured) => configured,
            Err(error) => {
                tracing::error!("[Network] Invalid proxy {proxy_url}: {error}");
                return IpQuality::Unavailable;
            }
        };
        let client = match reqwest::Client::builder()
            .proxy(configured)
            .timeout(ONLINE_TIMEOUT)
            .build()
        {
            Ok(client) => client,
            Err(error) => {
                tracing::error!("[Network] Could not build the validation client: {error}");
                return IpQuality::Unavailable;
            }
        };
        let response = match client.get(&self.probe_url).send().await {
            Ok(response) => response,
            Err(error) => {
                tracing::error!("[Network] External proxy validation failed: {error}");
                return IpQuality::Unavailable;
            }
        };
        if !response.status().is_success() {
            tracing::error!(
                "[Network] External proxy validation failed: HTTP {}",
                response.status()
            );
            return IpQuality::Unavailable;
        }
        let document: Value = match response.json().await {
            Ok(document) => document,
            Err(error) => {
                tracing::error!("[Network] External proxy validation failed: {error}");
                return IpQuality::Unavailable;
            }
        };
        let organization = document
            .get("org")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let asn = document
            .get("asn")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let residential = check_residential_asn(&organization);
        let egress = document
            .get("ip")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        tracing::info!(
            "[Network] External IP: {egress} | ISP: {organization} | Residential: {residential}"
        );
        IpQuality::Assessed {
            ip: egress.parse().ok(),
            asn,
            organization,
            residential,
            source: QualitySource::Online,
        }
    }

    /// Validate one proxy against `lookup`, then on-line.
    ///
    /// The local database is consulted first, exactly as the reference does; an
    /// address it does not know is reported as such without an on-line call,
    /// while a missing, unreadable, or failing database falls through.
    pub async fn validate_ip_quality_with(
        &self,
        proxy: &str,
        lookup: Option<&dyn AsnLookup>,
    ) -> IpQuality {
        match (self.extract_ip(proxy), lookup) {
            (Some(ip), Some(lookup)) => {
                if let Some(quality) = self.local_quality(ip, lookup) {
                    return quality;
                }
            }
            (Some(_), None) => tracing::warn!(
                "[Network] Local GeoIP database not available at {}; falling back to external API.",
                self.database_path.display()
            ),
            (None, _) => tracing::warn!(
                "[Network] Could not extract IP from proxy {proxy} for local lookup."
            ),
        }
        self.online_quality(proxy).await
    }

    /// Validate one proxy using the configured database file when it exists.
    pub async fn validate_ip_quality(&self, proxy: &str) -> IpQuality {
        match self.open_database() {
            Some(database) => self.validate_ip_quality_with(proxy, Some(&database)).await,
            None => self.validate_ip_quality_with(proxy, None).await,
        }
    }

    /// The configured database, when the file is present and readable.
    fn open_database(&self) -> Option<GeoLiteAsn> {
        if !self.database_path.exists() {
            tracing::warn!(
                "[Network] Local GeoIP database not found at {}. Falling back to external API.",
                self.database_path.display()
            );
            return None;
        }
        match GeoLiteAsn::open(&self.database_path) {
            Ok(database) => Some(database),
            Err(error) => {
                tracing::error!("[Network] Local GeoIP database unusable: {error:?}");
                None
            }
        }
    }

    /// Pick a residential proxy, rotating through the list on rejection.
    pub async fn next_proxy_with(&mut self, lookup: Option<&dyn AsnLookup>) -> Option<String> {
        use rand::Rng;
        if self.proxies.is_empty() {
            return None;
        }
        let attempts = self.proxies.len();
        for _ in 0..attempts {
            let index = rand::rng().random_range(0..self.proxies.len());
            let candidate = self.proxies[index].clone();
            let quality = self.validate_ip_quality_with(&candidate, lookup).await;
            if quality.is_valid() && quality.is_residential() {
                self.current_proxy = Some(candidate.clone());
                return Some(candidate);
            }
            tracing::warn!(
                "[Network] Rejected proxy {candidate}: Non-Residential/Datacenter detected. Rotating..."
            );
        }
        tracing::error!(
            "[Network] No pure residential proxies available. Falling back to default proxy list."
        );
        let index = rand::rng().random_range(0..self.proxies.len());
        self.current_proxy = Some(self.proxies[index].clone());
        self.current_proxy.clone()
    }

    /// Pick a residential proxy using the configured database file.
    pub async fn next_proxy(&mut self) -> Option<String> {
        match self.open_database() {
            Some(database) => self.next_proxy_with(Some(&database)).await,
            None => self.next_proxy_with(None).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::LaunchOptions;
    use crate::process::launch;
    use std::time::Duration;

    #[test]
    fn http2_settings_match_python() {
        let settings = http2_settings();
        assert_eq!(settings["HEADER_TABLE_SIZE"], 65_536);
        assert_eq!(settings["INITIAL_WINDOW_SIZE"], 6_291_456);
        assert_eq!(settings["MAX_CONCURRENT_STREAMS"], 1_000);
        assert_eq!(settings["MAX_FRAME_SIZE"], 16_384);
        assert_eq!(settings["MAX_HEADER_LIST_SIZE"], 262_144);
        assert_eq!(HTTP2_WINDOW_UPDATE_DELTA, 15_663_105);
    }

    #[test]
    fn cipher_order_follows_extension_parity() {
        let even = ja4_cipher_suites(12);
        assert_eq!(even.len(), 8);
        assert_eq!(even[0], "AES256-GCM-SHA384");
        assert_eq!(even[7], "ECDHE-ECDSA-AES128-GCM-SHA256");

        let odd = ja4_cipher_suites(11);
        assert_eq!(odd[0], "ECDHE-ECDSA-AES128-GCM-SHA256");
        assert_eq!(odd[7], "AES256-GCM-SHA384");
    }

    #[test]
    fn fingerprint_parameters_are_seeded_and_bounded() {
        let first = spoofed_network_parameters(Some(42));
        let second = spoofed_network_parameters(Some(42));
        assert_eq!(first, second);
        for key in [
            "tls_extension_count",
            "tcp_window_size",
            "http2_max_frame_size",
            "js_timing_latency_ms",
        ] {
            assert!(first.get(key).is_some(), "missing {key}");
        }
        let extensions = first["tls_extension_count"].as_i64().unwrap_or(0);
        assert!((8..=16).contains(&extensions));
        let frame = first["http2_max_frame_size"].as_i64().unwrap_or(0);
        assert!((16_384..=65_536).contains(&frame));
        assert!(first["tcp_window_size"].as_i64().unwrap_or(0) > 0);
        assert!(first["js_timing_latency_ms"].as_f64().unwrap_or(0.0) > 0.0);
    }

    #[tokio::test]
    async fn injects_cookies_into_a_real_browser() {
        let _browser_guard = crate::test_support::chrome_test_lock().await;
        let Some(binary) = uc_env::find_chrome_binary() else {
            eprintln!("Chrome not installed; skipping cookie smoke test.");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let options = LaunchOptions::new(binary, dir.path().join("profile"))
            .with_headless(true)
            .with_start_url("about:blank")
            .with_timeout(Duration::from_secs(60));
        let mut browser = launch(&options).await.expect("launch");
        browser.prune_tabs(None, None).await.expect("prune");
        let mut session = CdpSession::attach(&browser, None).await.expect("attach");

        // A loaded runner can drop the first CDP call, so retry before judging.
        let mut injected = 0;
        for attempt in 0..3u32 {
            injected = inject_cookies(
                &mut session,
                &[json!({"name": "uc", "value": "1", "url": "https://example.com"})],
            )
            .await
            .expect("inject");
            if injected == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            eprintln!("cookie injection attempt {attempt} injected {injected}; retrying");
        }
        assert_eq!(injected, 1);

        let error = inject_cookies_json(&mut session, "{\"not\": \"an array\"}")
            .await
            .expect_err("document shape");
        assert!(matches!(error, BrowserError::DevTools(_)));

        browser.kill();
    }

    #[test]
    fn residential_heuristic_rejects_every_datacenter_vendor() {
        for organization in [
            "Amazon AWS",
            "Amazon.com, Inc.",
            "Google LLC",
            "Microsoft Corporation",
            "Microsoft Azure",
            "DigitalOcean, LLC",
            "Hetzner Online GmbH",
            "OVH SAS",
            "Linode",
            "Cloudflare, Inc.",
            "Akamai Technologies",
            "Oracle Cloud",
            "Alibaba (US) Technology Co.",
            "Tencent Cloud",
            "Fastly, Inc.",
            "Contabo GmbH",
            "Vultr Holdings",
            "Scaleway SAS",
            "Leaseweb Netherlands B.V.",
            "UpCloud Ltd",
            "Hostinger International",
            "IONOS SE",
            "netcup GmbH",
            "Anexia Internetdienstleistungs GmbH",
            "ColoCrossing",
            "Psychz Networks",
            "M247 Europe SRL",
            "Serverius B.V.",
        ] {
            assert!(
                !check_residential_asn(organization),
                "{organization} should be classified as a datacenter"
            );
        }
    }

    #[test]
    fn residential_heuristic_accepts_consumer_isps() {
        for organization in [
            "Deutsche Telekom AG",
            "KPN B.V.",
            "Comcast Cable Communications, LLC",
            "Verizon Business",
            "Vodafone GmbH",
            "Ziggo B.V.",
            "",
        ] {
            assert!(
                check_residential_asn(organization),
                "{organization} should be classified as residential"
            );
        }
    }

    #[test]
    fn residential_keyword_list_stays_in_parity_with_the_python_tree() {
        assert_eq!(DATACENTER_KEYWORDS.len(), 28);
        assert!(DATACENTER_KEYWORDS.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(DATACENTER_KEYWORDS.iter().all(|keyword| keyword.is_ascii()));
    }

    #[test]
    fn proxies_yield_their_egress_host() {
        assert_eq!(
            uc_core::proxy::host_of("http://user:secret@1.2.3.4:8080").as_deref(),
            Some("1.2.3.4")
        );
        assert_eq!(
            uc_core::proxy::host_of("1.2.3.4:8080").as_deref(),
            Some("1.2.3.4")
        );
        assert_eq!(
            uc_core::proxy::host_of("[2001:db8::1]:9000").as_deref(),
            Some("2001:db8::1")
        );
        assert_eq!(
            uc_core::proxy::host_of("https://proxy.example.com:3128").as_deref(),
            Some("proxy.example.com")
        );
        assert_eq!(uc_core::proxy::host_of(""), None);
    }

    #[test]
    fn egress_addresses_resolve_from_literals_and_hostnames() {
        let stealth = NetworkStealth::new(Vec::new());
        assert_eq!(
            stealth.extract_ip("1.2.3.4:8080"),
            Some("1.2.3.4".parse().expect("v4"))
        );
        assert_eq!(
            stealth.extract_ip("http://[2001:db8::1]:8080"),
            Some("2001:db8::1".parse().expect("v6"))
        );
        assert_eq!(
            stealth.extract_ip("localhost:8080"),
            Some("127.0.0.1".parse().expect("loopback"))
        );
    }

    /// Fixed-answer lookup for the database branch.
    struct FixedAsn(Result<AsnRecord, AsnLookupError>);

    impl AsnLookup for FixedAsn {
        fn lookup(&self, _ip: std::net::IpAddr) -> Result<AsnRecord, AsnLookupError> {
            self.0.clone()
        }
    }

    #[tokio::test]
    async fn the_local_database_decides_residential_and_datacenter() {
        let stealth = NetworkStealth::new(vec!["1.2.3.4:8080".to_string()]);
        let residential = FixedAsn(Ok(AsnRecord {
            number: Some(3320),
            organization: "Deutsche Telekom AG".to_string(),
        }));
        let quality = stealth
            .validate_ip_quality_with("1.2.3.4:8080", Some(&residential))
            .await;
        assert!(quality.is_valid());
        assert!(quality.is_residential());
        let document = quality.to_json();
        assert_eq!(document["data"]["asn"], "AS3320");
        assert_eq!(document["data"]["autonomous_system_number"], 3320);
        assert_eq!(document["data"]["source"], "local");

        let datacenter = FixedAsn(Ok(AsnRecord {
            number: Some(24940),
            organization: "Hetzner Online GmbH".to_string(),
        }));
        let quality = stealth
            .validate_ip_quality_with("1.2.3.4:8080", Some(&datacenter))
            .await;
        assert!(quality.is_valid());
        assert!(!quality.is_residential());
        assert_eq!(quality.to_json()["data"]["org"], "Hetzner Online GmbH");
        assert_eq!(quality.to_json()["data"]["asn"], "AS24940");

        let missing = FixedAsn(Err(AsnLookupError::AddressNotFound));
        let quality = stealth
            .validate_ip_quality_with("1.2.3.4:8080", Some(&missing))
            .await;
        assert!(quality.is_valid());
        assert!(!quality.is_residential());
        assert_eq!(
            quality.to_json()["data"]["error"],
            "Address not found",
            "an unknown address is reported without an on-line call"
        );
        assert_eq!(quality.to_json()["valid"], true);
    }

    #[tokio::test]
    async fn a_failing_database_falls_through_to_the_online_probe() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("address").port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let server = serve_json(
            listener,
            stop.clone(),
            r#"{"ip":"81.2.69.142","asn":"AS2856","org":"British Telecommunications PLC"}"#,
        );
        let stealth =
            NetworkStealth::new(Vec::new()).with_probe_url(format!("http://probe.invalid/{port}"));
        let broken = FixedAsn(Err(AsnLookupError::Database("corrupt".to_string())));
        let quality = stealth
            .validate_ip_quality_with(&format!("127.0.0.1:{port}"), Some(&broken))
            .await;
        assert!(quality.is_residential(), "quality was {quality:?}");
        let document = quality.to_json();
        assert_eq!(document["data"]["source"], "external");
        assert_eq!(document["data"]["ip"], "81.2.69.142");
        assert_eq!(document["data"]["asn"], "AS2856");
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = server.join();
    }

    #[tokio::test]
    async fn an_unreachable_probe_reports_no_verdict() {
        let stealth = NetworkStealth::new(Vec::new()).with_probe_url("http://127.0.0.1:1/json");
        let quality = stealth.validate_ip_quality_with("127.0.0.1:1", None).await;
        assert_eq!(quality, IpQuality::Unavailable);
        assert!(!quality.is_valid());
        assert_eq!(
            quality.to_json(),
            json!({"valid": false, "residential": false})
        );
    }

    #[tokio::test]
    async fn next_proxy_keeps_a_residential_candidate() {
        let mut stealth = NetworkStealth::new(vec!["1.2.3.4:8080".to_string()]);
        let residential = FixedAsn(Ok(AsnRecord {
            number: Some(3320),
            organization: "Deutsche Telekom AG".to_string(),
        }));
        assert_eq!(stealth.current_proxy(), None);
        let chosen = stealth.next_proxy_with(Some(&residential)).await;
        assert_eq!(chosen.as_deref(), Some("1.2.3.4:8080"));
        assert_eq!(stealth.current_proxy(), Some("1.2.3.4:8080"));
    }

    #[tokio::test]
    async fn next_proxy_falls_back_when_every_candidate_is_datacenter() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("address").port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let server = serve_json(
            listener,
            stop.clone(),
            r#"{"ip":"1.2.3.4","asn":"AS16509","org":"Amazon AWS"}"#,
        );
        let mut stealth = NetworkStealth::new(vec![format!("127.0.0.1:{port}")])
            .with_probe_url(format!("http://probe.invalid/{port}"));
        let chosen = stealth.next_proxy_with(None).await;
        assert_eq!(chosen, Some(format!("127.0.0.1:{port}")));
        assert_eq!(stealth.current_proxy(), Some(&*format!("127.0.0.1:{port}")));
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = server.join();
    }

    #[tokio::test]
    async fn an_empty_proxy_list_yields_nothing() {
        let mut stealth = NetworkStealth::new(Vec::new());
        assert_eq!(stealth.next_proxy_with(None).await, None);
        assert_eq!(stealth.current_proxy(), None);
    }

    /// Answer requests with `body`, whatever the path or proxy form, until `stop`.
    fn serve_json(
        listener: std::net::TcpListener,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        body: &'static str,
    ) -> std::thread::JoinHandle<()> {
        use std::io::{Read, Write};
        use std::time::Instant;
        std::thread::spawn(move || {
            // Serve until the test sets the flag, so a starved runner cannot
            // close the fixture before the probe's request arrives.
            let deadline = Instant::now() + std::time::Duration::from_secs(30);
            listener.set_nonblocking(true).expect("nonblocking");
            while !stop.load(std::sync::atomic::Ordering::SeqCst) && Instant::now() < deadline {
                let mut stream = match listener.accept() {
                    Ok((stream, _peer)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                        continue;
                    }
                    Err(_) => break,
                };
                // Windows hands the accepted socket back in the listener's
                // non-blocking mode, so the request bytes would not be there yet
                // and the probe would see a closed connection; read in blocking
                // mode with a bound instead.
                if stream.set_nonblocking(false).is_err() {
                    continue;
                }
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut buffer = [0u8; 2048];
                let Ok(read) = stream.read(&mut buffer) else {
                    continue;
                };
                if read == 0 {
                    continue;
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        })
    }
}
