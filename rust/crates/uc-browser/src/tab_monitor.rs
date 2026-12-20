//! Chrome CDP tab monitor.
//!
//! Port of `tab_monitor.py`: find the debugging port Chrome is listening on,
//! then poll `/json` every half second and append the open tabs to a log. The
//! reference is a standalone script with a blocking loop; here the discovery and
//! polling are library functions so `uc tab-monitor` can run them and tests can
//! drive them against a local HTTP fixture.

use std::io::{Read, Write};
#[cfg(test)]
use std::net::TcpListener;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Log file the monitor appends to.
pub const LOG_FILE: &str = "tab_monitor.log";

/// Ports `browser_factory` commonly picks, probed first.
pub const CANDIDATE_PORTS: [u16; 10] =
    [15117, 9222, 9223, 9224, 9225, 9226, 9227, 9228, 9229, 9230];

/// First port of the brute-force scan.
pub const SCAN_START: u16 = 10_000;

/// Last port of the brute-force scan.
pub const SCAN_END: u16 = 20_000;

/// Size of one brute-force chunk.
pub const SCAN_CHUNK: u16 = 500;

/// Poll cadence.
pub const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// How often the port is rediscovered, in poll iterations.
pub const REDISCOVER_EVERY: usize = 20;

/// Connect timeout for a candidate probe.
pub const CANDIDATE_TIMEOUT: Duration = Duration::from_millis(100);

/// Connect timeout for a scan probe.
pub const SCAN_TIMEOUT: Duration = Duration::from_millis(20);

/// HTTP timeout for the DevTools endpoints.
pub const HTTP_TIMEOUT: Duration = Duration::from_millis(500);

/// One open page tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabInfo {
    /// Target id.
    pub id: String,
    /// Current URL.
    pub url: String,
    /// Target type as reported (`page`).
    pub target_type: String,
}

/// Parse a `/json` target list into pages.
pub fn parse_tabs(document: &serde_json::Value) -> Vec<TabInfo> {
    document
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|target| target.get("type").and_then(|value| value.as_str()) == Some("page"))
        .map(|target| TabInfo {
            id: target
                .get("id")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string(),
            url: target
                .get("url")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string(),
            target_type: "page".to_string(),
        })
        .collect()
}

/// Render one poll line, with one indented line per tab.
///
/// The reference prints the id truncated to 8 characters and the URL cut at 120.
pub fn render_tab_line(timestamp: &str, port: u16, tabs: &[TabInfo]) -> String {
    let mut line = format!("[{timestamp}] PORT={port} TABS={}", tabs.len());
    for tab in tabs {
        let id: String = tab.id.chars().take(8).collect();
        let url: String = tab.url.chars().take(120).collect();
        line.push_str(&format!("\n         [{id}] {url}"));
    }
    line
}

/// Whether a local port accepts a connection.
pub fn port_open(port: u16, timeout: Duration) -> bool {
    let Ok(address) = format!("127.0.0.1:{port}").parse::<SocketAddr>() else {
        return false;
    };
    TcpStream::connect_timeout(&address, timeout).is_ok()
}

/// Perform one blocking `GET` and return the body.
fn http_get(port: u16, path: &str, timeout: Duration) -> Option<String> {
    let address = format!("127.0.0.1:{port}").parse::<SocketAddr>().ok()?;
    let mut stream = TcpStream::connect_timeout(&address, timeout).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;

    let mut raw = Vec::new();
    let mut buffer = [0u8; 4096];
    let deadline = Instant::now() + timeout;
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => raw.extend_from_slice(&buffer[..read]),
            Err(_) => break,
        }
        if Instant::now() >= deadline {
            break;
        }
    }
    let text = String::from_utf8_lossy(&raw).into_owned();
    let split = text.find("\r\n\r\n")?;
    Some(text[split + 4..].to_string())
}

/// Read `/json/version` and report whether it answers as Chrome.
pub fn is_chrome_devtools(port: u16) -> bool {
    let Some(body) = http_get(port, "/json/version", HTTP_TIMEOUT) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|value| {
            value
                .get("Browser")
                .and_then(|browser| browser.as_str())
                .map(|banner| banner.contains("Chrom"))
        })
        .unwrap_or(false)
}

/// Read the page targets Chrome reports.
pub fn fetch_tabs(port: u16) -> Option<Vec<TabInfo>> {
    let body = http_get(port, "/json", HTTP_TIMEOUT)?;
    let document: serde_json::Value = serde_json::from_str(&body).ok()?;
    Some(parse_tabs(&document))
}

/// Port discovery with the reference's candidate-then-scan order.
#[derive(Debug, Clone)]
pub struct TabMonitor {
    candidates: Vec<u16>,
    scan: std::ops::RangeInclusive<u16>,
    chunk: u16,
    interval: Duration,
    log_path: PathBuf,
}

impl Default for TabMonitor {
    fn default() -> Self {
        TabMonitor {
            candidates: CANDIDATE_PORTS.to_vec(),
            scan: SCAN_START..=SCAN_END,
            chunk: SCAN_CHUNK,
            interval: POLL_INTERVAL,
            log_path: PathBuf::from(LOG_FILE),
        }
    }
}

impl TabMonitor {
    /// A monitor writing to `log_path`.
    pub fn new(log_path: impl AsRef<Path>) -> Self {
        TabMonitor {
            log_path: log_path.as_ref().to_path_buf(),
            ..TabMonitor::default()
        }
    }

    /// Override the poll interval.
    pub fn with_interval(mut self, interval: Duration) -> Self {
        self.interval = interval;
        self
    }

    /// Override the scan range (tests narrow it to one port).
    pub fn with_scan_range(mut self, range: std::ops::RangeInclusive<u16>) -> Self {
        self.scan = range;
        self
    }

    /// Override the candidate list.
    pub fn with_candidates(mut self, candidates: Vec<u16>) -> Self {
        self.candidates = candidates;
        self
    }

    /// Ports probed before the scan, in order.
    pub fn candidates(&self) -> &[u16] {
        &self.candidates
    }

    /// Find Chrome's debugging port, caching a discovered port at the front so
    /// the next discovery hits it first.
    pub fn find_chrome_port(&mut self) -> Option<u16> {
        for port in self.candidates.clone() {
            if port_open(port, CANDIDATE_TIMEOUT) && is_chrome_devtools(port) {
                return Some(port);
            }
        }

        let start = *self.scan.start();
        let end = *self.scan.end();
        let chunk = self.chunk.max(1);
        let mut base = start;
        while base <= end {
            let chunk_end = base.saturating_add(chunk - 1).min(end);
            let open: Vec<u16> = (base..=chunk_end)
                .filter(|port| port_open(*port, SCAN_TIMEOUT))
                .collect();
            for port in open {
                if is_chrome_devtools(port) {
                    self.candidates.insert(0, port);
                    return Some(port);
                }
            }
            if chunk_end == u16::MAX {
                break;
            }
            base = chunk_end + 1;
        }
        None
    }

    /// Poll until `iterations` polls complete, or forever when `None`.
    ///
    /// Returns the number of polls that reported tabs.
    pub fn run(&mut self, iterations: Option<usize>, report: impl FnMut(&str)) -> usize {
        let mut sink = report;
        self.poll(iterations, None, &mut sink)
    }

    /// Poll until `stop` is set, `iterations` complete, or forever for neither.
    pub fn run_until(
        &mut self,
        iterations: Option<usize>,
        stop: &std::sync::atomic::AtomicBool,
        mut report: impl FnMut(&str),
    ) -> usize {
        self.poll(iterations, Some(stop), &mut report)
    }

    fn poll(
        &mut self,
        iterations: Option<usize>,
        stop: Option<&std::sync::atomic::AtomicBool>,
        report: &mut dyn FnMut(&str),
    ) -> usize {
        let mut current_port: Option<u16> = None;
        let mut completed = 0usize;
        let mut with_tabs = 0usize;

        if let Some(parent) = self.log_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let mut log = match std::fs::File::create(&self.log_path) {
            Ok(file) => file,
            Err(error) => {
                tracing::error!(
                    "[TabMonitor] Cannot write {}: {error}",
                    self.log_path.display()
                );
                return 0;
            }
        };
        let _ = writeln!(log, "TabMonitor started at {}", started_at());
        let _ = log.flush();
        report(&format!(
            "[TabMonitor] Starting — writing to {}",
            self.log_path.display()
        ));

        loop {
            if let Some(limit) = iterations {
                if completed >= limit {
                    break;
                }
            }
            if stop
                .map(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))
                .unwrap_or(false)
            {
                break;
            }
            completed += 1;
            let stamp = timestamp();

            if current_port.is_none() || completed.is_multiple_of(REDISCOVER_EVERY) {
                match self.find_chrome_port() {
                    Some(found) => {
                        if current_port != Some(found) {
                            let line = format!("[{stamp}] Discovered Chrome CDP on port {found}");
                            let _ = writeln!(log, "{line}");
                            let _ = log.flush();
                            report(&line);
                        }
                        current_port = Some(found);
                    }
                    None => {
                        if current_port.is_some() {
                            let line = format!("[{stamp}] Lost Chrome — scanning...");
                            let _ = writeln!(log, "{line}");
                            let _ = log.flush();
                            report(&line);
                        }
                        current_port = None;
                    }
                }
            }

            if let Some(port) = current_port {
                match fetch_tabs(port) {
                    Some(tabs) => {
                        let line = render_tab_line(&stamp, port, &tabs);
                        let _ = writeln!(log, "{line}");
                        let _ = log.flush();
                        report(&line);
                        with_tabs += 1;
                    }
                    None => current_port = None,
                }
            }

            if iterations.map(|limit| completed >= limit).unwrap_or(false) {
                break;
            }
            if stop
                .map(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))
                .unwrap_or(false)
            {
                break;
            }
            std::thread::sleep(self.interval);
        }
        with_tabs
    }
}

/// Local `HH:MM:SS.mmm`, matching the reference's `%H:%M:%S.%f` cut to millis.
pub fn timestamp() -> String {
    chrono::Local::now().format("%H:%M:%S%.3f").to_string()
}

/// Local date and time with microseconds, as the reference's header line prints it.
pub fn started_at() -> String {
    chrono::Local::now()
        .format("%Y-%m-%d %H:%M:%S%.6f")
        .to_string()
}

/// Serve canned DevTools endpoints until the test sets `stop`.
///
/// Answers by request path, because the port probe opens an unanswered
/// connection before every HTTP request the monitor makes.
#[cfg(test)]
fn serve_devtools(
    listener: TcpListener,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    version: &'static str,
    tabs: &'static str,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        // Serve until the test says it is done, so a starved runner cannot
        // close the fixture between the port probe and the /json request.
        let deadline = Instant::now() + Duration::from_secs(30);
        listener.set_nonblocking(true).expect("nonblocking");
        while !stop.load(std::sync::atomic::Ordering::SeqCst) && Instant::now() < deadline {
            let mut stream = match listener.accept() {
                Ok((stream, _peer)) => stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                Err(_) => break,
            };
            // Windows hands the accepted socket back in the listener's
            // non-blocking mode, so the request would be lost; read in blocking
            // mode with a bound instead.
            if stream.set_nonblocking(false).is_err() {
                continue;
            }
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buffer = [0u8; 1024];
            let Ok(read) = stream.read(&mut buffer) else {
                continue;
            };
            if read == 0 {
                continue;
            }
            let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
            let body = if request.contains("/json/version") {
                version
            } else {
                tabs
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn page_targets_are_extracted_and_others_ignored() {
        let document = json!([
            {"id": "AAAABBBBCCCC", "type": "page", "url": "https://app.test/login"},
            {"id": "DDDD", "type": "service_worker", "url": "https://app.test/sw.js"},
            {"id": "EEEE", "type": "page", "url": "about:blank"}
        ]);
        let tabs = parse_tabs(&document);
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].id, "AAAABBBBCCCC");
        assert_eq!(tabs[1].url, "about:blank");
        assert!(parse_tabs(&json!({})).is_empty());
    }

    #[test]
    fn the_line_matches_the_reference_shape() {
        let tabs = vec![TabInfo {
            id: "AAAABBBBCCCC".to_string(),
            url: format!("https://app.test/{}", "x".repeat(200)),
            target_type: "page".to_string(),
        }];
        let line = render_tab_line("10:00:00.500", 9222, &tabs);
        let mut lines = line.lines();
        assert_eq!(lines.next(), Some("[10:00:00.500] PORT=9222 TABS=1"));
        let tab_line = lines.next().expect("tab line");
        assert!(tab_line.starts_with("         [AAAABBBB] https://app.test/xxx"));
        assert_eq!(tab_line.chars().count(), 9 + 1 + 8 + 1 + 1 + 120);
        assert_eq!(
            render_tab_line("10:00:00.000", 1, &[]),
            "[10:00:00.000] PORT=1 TABS=0"
        );
    }

    #[test]
    fn timestamps_are_hms_with_millis() {
        let stamp = timestamp();
        assert_eq!(stamp.len(), 12);
        assert_eq!(&stamp[2..3], ":");
        assert_eq!(&stamp[5..6], ":");
        assert_eq!(&stamp[8..9], ".");
    }

    #[test]
    fn port_probe_sees_a_listening_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        assert!(port_open(port, Duration::from_millis(200)));
        drop(listener);
        assert!(!port_open(port, Duration::from_millis(50)));
    }

    #[test]
    fn discovery_scans_the_configured_range_and_caches_the_port() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let server = serve_devtools(
            listener,
            stop.clone(),
            r#"{"Browser":"Chrome/159.0.7390.54"}"#,
            "[]",
        );

        let mut monitor = TabMonitor::default()
            .with_candidates(Vec::new())
            .with_scan_range(port..=port);
        assert_eq!(monitor.find_chrome_port(), Some(port));
        assert_eq!(monitor.candidates().first().copied(), Some(port));
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        server.join().expect("server");

        // A closed port finds nothing.
        let closed = TcpListener::bind("127.0.0.1:0").expect("bind");
        let closed_port = closed.local_addr().expect("addr").port();
        drop(closed);
        let mut empty = TabMonitor::default()
            .with_candidates(Vec::new())
            .with_scan_range(closed_port..=closed_port);
        assert_eq!(empty.find_chrome_port(), None);
    }

    #[test]
    fn a_monitor_run_writes_the_log_and_reports_lines() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let server = serve_devtools(
            listener,
            stop.clone(),
            r#"{"Browser":"Chrome/159"}"#,
            r#"[{"id":"AAAABBBBCCCC","type":"page","url":"https://app.test/a"}]"#,
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let log_path = dir.path().join("tab_monitor.log");
        let mut monitor = TabMonitor::new(&log_path)
            .with_candidates(vec![port])
            .with_scan_range(1..=1)
            .with_interval(Duration::from_millis(1));
        let mut lines = Vec::new();
        let with_tabs = monitor.run(Some(1), |line| lines.push(line.to_string()));
        assert_eq!(with_tabs, 1);
        assert!(lines
            .iter()
            .any(|line| line.contains("Discovered Chrome CDP")));
        assert!(lines.iter().any(|line| line.contains("TABS=1")));
        let written = std::fs::read_to_string(&log_path).expect("log");
        assert!(written.contains("TabMonitor started at"));
        assert!(written.contains("PORT="));

        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = server.join();
    }
}
