//! Hard-isolation engine: process purges, fingerprint-state wipes, and a
//! vector-clock-guarded `MachineGuid` rotation.
//!
//! Port of `browser_reinstaller.py`. The reference has three entry points:
//! `full_purge` (kill automation Chrome, drop every cached ChromeDriver, delete
//! the Chrome `User Data` tree), `rotate_hwid` (write a fresh `MachineGuid` and
//! `DigitalProductId` to an entropy-validated value, guarded by a causal clock
//! so two processes never rotate over each other), and
//! `reinstall_portable_chrome` (strip every fingerprint-bearing directory and
//! file from a sandbox profile).
//!
//! Two behaviours are load-bearing and easy to get wrong:
//!
//! * `--load-extension`-style automation Chrome is identified by its command
//!   line, not by image name, so the user's own browser windows survive a purge.
//! * The rotation order is fixed: the registry write happens first and the
//!   clock row second, so an interrupted rotation is retried rather than
//!   recorded as complete.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rand::Rng;
use uc_math::crypto::{decrypt_string, encrypt_string};
use uc_math::entropy::{
    check_two_sided_divergence, generate_stratified_reference, load_telemetry_distributions,
    vectorize_profile, CalibrationMode, DirichletBayesianUpdater,
};
use uc_math::state::{ClockOrder, LockFreeStateDb, VectorClock};

/// Profile subdirectories that persist fingerprintable browser state.
pub const FINGERPRINT_STATE_DIRS: [&str; 14] = [
    "Cache",
    "Code Cache",
    "GPUCache",
    "Network",
    "Sessions",
    "IndexedDB",
    "Local Storage",
    "Session Storage",
    "databases",
    "FileSystem",
    "QuotaManager",
    "Extension State",
    "Service Worker",
    "blob_storage",
];

/// Profile files that persist fingerprintable browser state.
pub const FINGERPRINT_STATE_FILES: [&str; 11] = [
    "Cookies",
    "Cookies-journal",
    "Visited Links",
    "History",
    "History-journal",
    "Web Data",
    "Web Data-journal",
    "Origin Bound Certs",
    "Network Action Predictor",
    "QuotaManager",
    "TransportSecurity",
];

/// Command-line fragments that mark a process as automation-spawned.
pub const AUTOMATION_MARKERS: [&str; 3] = [
    "--remote-debugging-port",
    "--disable-blink-features=automationcontrolled",
    "temp_sessions",
];

/// Registry key holding the machine identifier.
pub const REGISTRY_CRYPTOGRAPHY: &str = r"SOFTWARE\Microsoft\Cryptography";

/// Registry key holding the product identifier.
pub const REGISTRY_CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

/// Registry value carrying the machine GUID.
pub const MACHINE_GUID_VALUE: &str = "MachineGuid";

/// Registry value carrying the binary product id.
pub const DIGITAL_PRODUCT_ID_VALUE: &str = "DigitalProductId";

/// Length of a synthetic `DigitalProductId` blob.
pub const DIGITAL_PRODUCT_ID_LEN: usize = 164;

/// Rows keyed by this value hold the rotation state.
pub const HWID_KEY: &str = "global_hwid";

/// Fingerprint attempts before the fallback profile is accepted.
pub const ENTROPY_ATTEMPTS: usize = 10;

/// Distance the synthetic profile must keep from the compromised reference.
pub const THETA_REJECTION: f64 = 0.8;

/// Distance the synthetic profile must keep to the stratified target.
pub const EPSILON: f64 = 0.5;

/// Bins used for the telemetry vectors, matching `vectorize_profile`'s default.
pub const TELEMETRY_BINS: usize = 50;

/// Upper bound on the OS-build draw, matching the reference range.
pub const OS_BUILD_RANGE: std::ops::RangeInclusive<u32> = 22000..=23000;

/// Processor counts the synthetic profile may report.
pub const PROCESSOR_COUNTS: [u32; 4] = [4, 8, 12, 16];

/// Retries for one registry transaction, matching the state-db default.
pub const STATE_DB_RETRIES: usize = 3;

/// Outcome of a purge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PurgeReport {
    /// Automation Chrome processes terminated.
    pub chrome_processes: usize,
    /// ChromeDriver caches deleted and recreated.
    pub driver_caches: Vec<PathBuf>,
    /// Chrome `User Data` tree that was deleted.
    pub user_data: Option<PathBuf>,
    /// Whether the `User Data` tree existed and was removed.
    pub user_data_removed: bool,
}

/// Outcome of a portable-profile wipe.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PortableReport {
    /// Directories removed recursively.
    pub wiped_dirs: Vec<PathBuf>,
    /// Individual files removed.
    pub removed_files: Vec<PathBuf>,
    /// Paths that could not be removed.
    pub failures: Vec<PathBuf>,
    /// Whether the target directory had to be created.
    pub created: bool,
}

/// Result of one rotation attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HwidOutcome {
    /// The registry was rewritten and the clock advanced.
    Rotated {
        /// New machine GUID.
        guid: String,
        /// Whether the entropy gate accepted the synthetic profile.
        entropy_validated: bool,
    },
    /// Another node had already advanced the clock; nothing was written.
    SkippedByClock {
        /// GUID that node recorded, when present.
        guid: Option<String>,
    },
    /// Rotation is only defined on Windows.
    UnsupportedPlatform,
    /// The registry rejected the write because the process is not elevated.
    PermissionDenied,
    /// Any other failure, with the reason.
    Failed(String),
}

/// Failure modes of a registry write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    /// Access denied; the process is not elevated.
    PermissionDenied,
    /// The platform has no registry.
    Unsupported,
    /// Any other failure, with the reason.
    Other(String),
}

/// Where a rotation writes its values.
pub trait RegistryWriter {
    /// Write a `REG_SZ` value.
    fn set_string(&self, key_path: &str, name: &str, value: &str) -> Result<(), RegistryError>;

    /// Write a `REG_BINARY` value.
    fn set_binary(&self, key_path: &str, name: &str, value: &[u8]) -> Result<(), RegistryError>;
}

/// The real registry, through `winreg` on Windows.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemRegistry;

#[cfg(windows)]
impl RegistryWriter for SystemRegistry {
    fn set_string(&self, key_path: &str, name: &str, value: &str) -> Result<(), RegistryError> {
        use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS};
        use winreg::RegKey;

        let root = RegKey::predef(HKEY_LOCAL_MACHINE);
        let key = root
            .open_subkey_with_flags(key_path, KEY_ALL_ACCESS)
            .map_err(map_registry_error)?;
        key.set_value(name, &value.to_string())
            .map_err(map_registry_error)
    }

    fn set_binary(&self, key_path: &str, name: &str, value: &[u8]) -> Result<(), RegistryError> {
        use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS};
        use winreg::RegKey;

        let root = RegKey::predef(HKEY_LOCAL_MACHINE);
        let key = root
            .open_subkey_with_flags(key_path, KEY_ALL_ACCESS)
            .map_err(map_registry_error)?;
        key.set_raw_value(
            name,
            &winreg::RegValue {
                bytes: value.to_vec().into(),
                vtype: winreg::enums::RegType::REG_BINARY,
            },
        )
        .map_err(map_registry_error)
    }
}

#[cfg(not(windows))]
impl RegistryWriter for SystemRegistry {
    fn set_string(&self, _key_path: &str, _name: &str, _value: &str) -> Result<(), RegistryError> {
        Err(RegistryError::Unsupported)
    }

    fn set_binary(&self, _key_path: &str, _name: &str, _value: &[u8]) -> Result<(), RegistryError> {
        Err(RegistryError::Unsupported)
    }
}

#[cfg(windows)]
fn map_registry_error(error: std::io::Error) -> RegistryError {
    match error.kind() {
        std::io::ErrorKind::PermissionDenied => RegistryError::PermissionDenied,
        _ => RegistryError::Other(error.to_string()),
    }
}

/// Locations touched by a purge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeOptions {
    /// Chrome `User Data` tree to delete.
    pub user_data: Option<PathBuf>,
    /// Driver caches to delete and recreate; `None` uses every candidate.
    pub driver_caches: Option<Vec<PathBuf>>,
    /// Terminate automation Chrome and ChromeDriver processes.
    ///
    /// Disabled by callers that only want the filesystem half, and by tests so
    /// a purge never signals a browser another test is driving.
    pub kill_processes: bool,
}

impl Default for PurgeOptions {
    fn default() -> Self {
        PurgeOptions {
            user_data: Some(uc_env::paths::chrome_user_data_dir()),
            driver_caches: None,
            kill_processes: true,
        }
    }
}

/// Inputs for one rotation attempt.
#[derive(Debug, Clone)]
pub struct HwidOptions<'a> {
    /// Vector-clock node identity; derived from host and pid when absent.
    pub node_id: Option<&'a str>,
    /// Skip the entropy gate and accept any generated profile.
    pub disable_entropy: bool,
    /// Directory holding `temp_sessions/sessions_registry.db`.
    pub base_dir: PathBuf,
}

impl Default for HwidOptions<'_> {
    fn default() -> Self {
        HwidOptions {
            node_id: None,
            disable_entropy: false,
            base_dir: uc_env::install_root(),
        }
    }
}

/// Hard isolation entry points.
pub struct BrowserReinstaller;

impl BrowserReinstaller {
    /// Kill automation Chrome, drop the driver caches, and delete the Chrome
    /// `User Data` tree.
    pub fn full_purge() -> PurgeReport {
        purge(&PurgeOptions::default())
    }

    /// Rotate `MachineGuid` and `DigitalProductId` on Windows.
    pub fn rotate_hwid(node_id: Option<&str>, disable_entropy: bool) -> HwidOutcome {
        if !cfg!(windows) {
            return HwidOutcome::UnsupportedPlatform;
        }
        let options = HwidOptions {
            node_id,
            disable_entropy,
            base_dir: uc_env::install_root(),
        };
        rotate_hwid_with(&options, &SystemRegistry)
    }

    /// Wipe every fingerprint-bearing entry from `target_dir`.
    pub fn reinstall_portable_chrome(target_dir: impl AsRef<Path>) -> PortableReport {
        wipe_fingerprint_state(target_dir)
    }
}

/// Kill automation Chrome and drop the driver caches.
///
/// Only processes whose command line carries an [`AUTOMATION_MARKERS`] fragment
/// are terminated, so a personal browser session survives; every ChromeDriver
/// and `undetected_chromedriver` process is terminated regardless.
pub fn kill_automation_processes() -> usize {
    #[cfg(windows)]
    {
        let filters: Vec<String> = AUTOMATION_MARKERS
            .iter()
            .map(|marker| format!("$commandLine.Contains('{marker}')"))
            .collect();
        let script = format!(
            "$total = 0; \
             Get-CimInstance Win32_Process -Filter \"Name='chrome.exe'\" | ForEach-Object {{ \
                 $commandLine = $_.CommandLine; \
                 if ($commandLine -and ({})) {{ \
                     Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue; \
                     $total++ \
                 }} \
             }}; \
             Get-Process -Name chromedriver,undetected_chromedriver -ErrorAction SilentlyContinue | \
                 ForEach-Object {{ Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue; $total++ }}; \
             Write-Output $total",
            filters.join(" -or ")
        );
        let Some(output) = command_output("powershell", &["-NoProfile", "-Command", &script])
        else {
            return 0;
        };
        output.trim().parse::<usize>().unwrap_or(0)
    }

    #[cfg(not(windows))]
    {
        let mut killed = 0usize;
        for marker in AUTOMATION_MARKERS {
            let pattern = format!("chrome.*{marker}");
            if let Some(output) = command_output("pgrep", &["-f", &pattern]) {
                killed += output
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .count();
                let _ = command_output("pkill", &["-9", "-f", &pattern]);
            }
        }
        if let Some(output) = command_output("pgrep", &["-x", "chromedriver"]) {
            killed += output
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count();
            let _ = command_output("pkill", &["-9", "-x", "chromedriver"]);
        }
        killed
    }
}

/// Execute the purge described by `options`.
pub fn purge(options: &PurgeOptions) -> PurgeReport {
    let mut report = PurgeReport {
        chrome_processes: if options.kill_processes {
            kill_automation_processes()
        } else {
            0
        },
        ..PurgeReport::default()
    };
    report.driver_caches = match &options.driver_caches {
        Some(caches) => purge_driver_cache_dirs(caches),
        None => uc_env::driver_updater::purge_driver_caches(),
    };

    if let Some(user_data) = &options.user_data {
        if user_data.is_dir() {
            report.user_data_removed = std::fs::remove_dir_all(user_data).is_ok();
            report.user_data = Some(user_data.clone());
            if report.user_data_removed {
                tracing::info!(
                    "[Reinstaller] Purged Chrome User Data: {}",
                    user_data.display()
                );
            } else {
                tracing::error!(
                    "[Reinstaller] Failed to purge Chrome data: {}",
                    user_data.display()
                );
            }
        }
    }
    report
}

/// Delete and recreate each driver cache directory.
pub fn purge_driver_cache_dirs(caches: &[PathBuf]) -> Vec<PathBuf> {
    let mut purged = Vec::new();
    for cache in caches {
        if !cache.is_dir() {
            continue;
        }
        if std::fs::remove_dir_all(cache).is_err() {
            tracing::error!(
                "[Reinstaller] Failed to purge driver cache {}",
                cache.display()
            );
            continue;
        }
        if let Err(error) = std::fs::create_dir_all(cache) {
            tracing::warn!(
                "[Reinstaller] Recreating {} failed: {error}",
                cache.display()
            );
        }
        tracing::info!(
            "[Reinstaller] Full purge of cache directory: {}",
            cache.display()
        );
        purged.push(cache.clone());
    }
    purged
}

/// Remove every fingerprint-bearing directory and file under `target_dir`.
pub fn wipe_fingerprint_state(target_dir: impl AsRef<Path>) -> PortableReport {
    let target_dir = target_dir.as_ref();
    let mut report = PortableReport::default();
    if !target_dir.exists() {
        match std::fs::create_dir_all(target_dir) {
            Ok(()) => {
                report.created = true;
                tracing::info!(
                    "[Reinstaller] Created fresh sandbox dir: {}",
                    target_dir.display()
                );
            }
            Err(error) => {
                tracing::error!(
                    "[Reinstaller] reinstall_portable_chrome critically failed: {error}"
                );
                return report;
            }
        }
        return report;
    }

    let mut stack = vec![target_dir.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
            if is_dir {
                if FINGERPRINT_STATE_DIRS.contains(&name.as_str()) {
                    if std::fs::remove_dir_all(&path).is_ok() {
                        tracing::info!("[Reinstaller] Wiped state dir: {}", path.display());
                        report.wiped_dirs.push(path);
                    } else {
                        report.failures.push(path);
                    }
                } else {
                    stack.push(path);
                }
            } else if FINGERPRINT_STATE_FILES.contains(&name.as_str()) {
                match std::fs::remove_file(&path) {
                    Ok(()) => {
                        tracing::info!(
                            "[Reinstaller] Removed fingerprint file: {}",
                            path.display()
                        );
                        report.removed_files.push(path);
                    }
                    Err(_) => report.failures.push(path),
                }
            }
        }
    }
    tracing::info!(
        "[Reinstaller] Portable Chrome sandbox fully prepared at: {}",
        target_dir.display()
    );
    report
}

/// Whether a process command line belongs to an automation-spawned Chrome.
pub fn is_automation_command_line(command_line: &str) -> bool {
    let lowered = command_line.to_lowercase();
    AUTOMATION_MARKERS
        .iter()
        .any(|marker| lowered.contains(marker))
}

/// Whether this node may rotate the identifier.
///
/// Rotation happens when the merged local clock is at least as new as the
/// stored clock, which is the reference's `B_BEFORE_A`/`EQUAL` test.
pub fn should_rotate(local: &HashMap<String, u64>, stored: &HashMap<String, u64>) -> bool {
    matches!(
        VectorClock::compare(local, stored),
        ClockOrder::BBeforeA | ClockOrder::Equal
    )
}

/// A random version-4 UUID, formatted as `uuid.uuid4()` renders it.
pub fn uuid_v4() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// Rotate the identifier through an injectable registry.
///
/// The platform gate lives in [`BrowserReinstaller::rotate_hwid`]; this function
/// performs the full flow so a test can drive it with a recording writer.
pub fn rotate_hwid_with(options: &HwidOptions<'_>, registry: &dyn RegistryWriter) -> HwidOutcome {
    let node_id = match options.node_id {
        Some(node_id) => node_id.to_string(),
        None => format!("node_{}_{}", host_name(), std::process::id()),
    };

    let db_parent = options.base_dir.join("temp_sessions");
    if let Err(error) = std::fs::create_dir_all(&db_parent) {
        return HwidOutcome::Failed(format!("creating {}: {error}", db_parent.display()));
    }
    let mut state_db = match LockFreeStateDb::new(db_parent.join("sessions_registry.db")) {
        Ok(db) => db,
        Err(error) => return HwidOutcome::Failed(error.to_string()),
    };
    if let Err(error) = state_db.run_concurrent_write(ensure_state_registry, STATE_DB_RETRIES) {
        return HwidOutcome::Failed(error.to_string());
    }

    let stored = match state_db.run_concurrent_write(read_hwid_row, STATE_DB_RETRIES) {
        Ok(row) => row,
        Err(error) => return HwidOutcome::Failed(error.to_string()),
    };
    let (stored_guid, stored_clock) = match stored {
        Some((guid, clock)) => (
            guid.and_then(|raw| decrypt_string(&raw).ok()),
            clock
                .and_then(|raw| decrypt_string(&raw).ok())
                .and_then(|plain| serde_json::from_str::<HashMap<String, u64>>(&plain).ok())
                .unwrap_or_default(),
        ),
        None => (None, HashMap::new()),
    };

    let mut local_clock = VectorClock::new(node_id.clone());
    local_clock.update(&stored_clock);
    if !should_rotate(&local_clock.serialize(), &stored_clock) {
        tracing::info!(
            "[Reinstaller] HWID already rotated by another node in causal logical time (GUID: {stored_guid:?}). Skipping registry write."
        );
        return HwidOutcome::SkippedByClock { guid: stored_guid };
    }

    let (guid, digital_product_id, entropy_validated) = if options.disable_entropy {
        tracing::info!(
            "[Reinstaller] Eco Mode active: Bypassing Thermodynamic Fingerprint divergence validation."
        );
        (uuid_v4(), random_product_id(), false)
    } else {
        generate_validated_identity(&options.base_dir)
    };

    if let Err(error) = registry.set_string(REGISTRY_CRYPTOGRAPHY, MACHINE_GUID_VALUE, &guid) {
        return registry_failure(error, "MachineGuid");
    }
    if let Err(error) = registry.set_binary(
        REGISTRY_CURRENT_VERSION,
        DIGITAL_PRODUCT_ID_VALUE,
        &digital_product_id,
    ) {
        return registry_failure(error, "DigitalProductId");
    }

    local_clock.increment();
    let clock_document = serde_json::to_string(&local_clock.serialize()).unwrap_or_default();
    let encrypted_guid = encrypt_string(&guid).unwrap_or_else(|_| guid.clone());
    let encrypted_clock = encrypt_string(&clock_document).unwrap_or(clock_document);
    let updated_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0);

    let mut write_error = None;
    let result = state_db.run_concurrent_write(
        |connection| {
            connection
                .execute(
                    "INSERT OR REPLACE INTO state_registry \
                     (key, data_dir, clock_json, last_node, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![
                        HWID_KEY,
                        encrypted_guid,
                        encrypted_clock,
                        node_id,
                        updated_at
                    ],
                )
                .map_err(|error| uc_math::MathError::Database(error.to_string()))?;
            Ok(())
        },
        STATE_DB_RETRIES,
    );
    if let Err(error) = result {
        write_error = Some(error.to_string());
    }
    if let Some(error) = write_error {
        return HwidOutcome::Failed(format!("recording rotation: {error}"));
    }

    tracing::info!(
        "[Reinstaller] HWID (MachineGuid + DigitalProductId) Rotated successfully: {guid}"
    );
    HwidOutcome::Rotated {
        guid,
        entropy_validated,
    }
}

fn registry_failure(error: RegistryError, field: &str) -> HwidOutcome {
    match error {
        RegistryError::PermissionDenied => {
            tracing::warn!(
                "[Reinstaller] Permission denied rotating HWID. Run as Admin if required."
            );
            HwidOutcome::PermissionDenied
        }
        RegistryError::Unsupported => HwidOutcome::UnsupportedPlatform,
        RegistryError::Other(reason) => {
            tracing::error!("[Reinstaller] HWID rotation failed on {field}: {reason}");
            HwidOutcome::Failed(reason)
        }
    }
}

/// Generate a profile that clears the two-sided divergence gate.
///
/// Up to [`ENTROPY_ATTEMPTS`] candidates are checked; if none passes, the
/// reference falls back to an unvalidated profile rather than failing.
fn generate_validated_identity(base_dir: &Path) -> (String, Vec<u8>, bool) {
    let updater = DirichletBayesianUpdater::default();
    let weights = updater.get_weights();
    let distributions =
        load_telemetry_distributions(base_dir, CalibrationMode::ThreatMimicry, TELEMETRY_BINS);
    let stratified = generate_stratified_reference(&weights, &distributions);

    let mut rng = rand::rng();
    for attempt in 0..ENTROPY_ATTEMPTS {
        let candidate_guid = uuid_v4();
        let candidate_id = random_product_id();
        let profile = synthetic_profile(&candidate_guid, &candidate_id, &mut rng);
        let vector = vectorize_profile(&profile, TELEMETRY_BINS);
        let (valid, kl_d4, kl_r) = check_two_sided_divergence(
            &vector,
            &distributions.d4,
            &stratified,
            THETA_REJECTION,
            EPSILON,
        );
        if valid {
            tracing::info!(
                "[Reinstaller] Synthetic HWID fingerprint validated successfully (KL D4: {kl_d4:.4}, KL R: {kl_r:.4})."
            );
            return (candidate_guid, candidate_id, true);
        }
        tracing::warn!(
            "[Reinstaller] Fingerprint validation failed (KL D4: {kl_d4:.4} <= {THETA_REJECTION} or KL R: {kl_r:.4} >= {EPSILON}). Retrying generation (attempt {}/{}).",
            attempt + 1,
            ENTROPY_ATTEMPTS
        );
    }
    tracing::warn!(
        "[Reinstaller] Exceeded max attempts to minimize KL divergence. Falling back to default generated profile."
    );
    (uuid_v4(), random_product_id(), false)
}

fn synthetic_profile<R: Rng>(
    guid: &str,
    digital_product_id: &[u8],
    rng: &mut R,
) -> HashMap<String, serde_json::Value> {
    let build = rng.random_range(OS_BUILD_RANGE);
    let processors = PROCESSOR_COUNTS[rng.random_range(0..PROCESSOR_COUNTS.len())];
    let mut profile = HashMap::new();
    profile.insert("MachineGuid".to_string(), serde_json::json!(guid));
    profile.insert(
        "DigitalProductId".to_string(),
        serde_json::json!(hex_lower(digital_product_id)),
    );
    profile.insert(
        "OSVersion".to_string(),
        serde_json::json!(format!("10.0.{build}")),
    );
    profile.insert(
        "ProcessorCount".to_string(),
        serde_json::json!(processors.to_string()),
    );
    profile
}

fn random_product_id() -> Vec<u8> {
    let mut bytes = vec![0u8; DIGITAL_PRODUCT_ID_LEN];
    rand::rng().fill(&mut bytes[..]);
    bytes
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn ensure_state_registry(connection: &rusqlite::Connection) -> Result<(), uc_math::MathError> {
    const EXPECTED: [&str; 6] = [
        "key",
        "port",
        "data_dir",
        "clock_json",
        "last_node",
        "updated_at",
    ];
    let existing = connection
        .prepare("PRAGMA table_info(state_registry)")
        .and_then(|mut statement| {
            let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
            rows.collect::<Result<Vec<String>, _>>()
        })
        .unwrap_or_default();
    if !existing.is_empty() {
        let matches = existing.len() == EXPECTED.len()
            && EXPECTED
                .iter()
                .all(|column| existing.iter().any(|name| name == column));
        if matches {
            return Ok(());
        }
        tracing::warn!(
            "[Reinstaller] Schema drift detected in state_registry: expected {EXPECTED:?}, got {existing:?}. Recreating table."
        );
        connection
            .execute("DROP TABLE state_registry;", [])
            .map_err(|error| uc_math::MathError::Database(error.to_string()))?;
    }
    connection
        .execute(
            "CREATE TABLE state_registry (\
                 key TEXT PRIMARY KEY, \
                 port INTEGER, \
                 data_dir TEXT, \
                 clock_json TEXT, \
                 last_node TEXT, \
                 updated_at REAL\
             );",
            [],
        )
        .map_err(|error| uc_math::MathError::Database(error.to_string()))?;
    Ok(())
}

/// `(data_dir, clock_json)` as the registry stores them.
type HwidRow = (Option<String>, Option<String>);

fn read_hwid_row(connection: &rusqlite::Connection) -> Result<Option<HwidRow>, uc_math::MathError> {
    use rusqlite::OptionalExtension;
    connection
        .query_row(
            "SELECT data_dir, clock_json FROM state_registry WHERE key = ?1",
            rusqlite::params![HWID_KEY],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| uc_math::MathError::Database(error.to_string()))
}

fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "unknown".to_string())
}

fn command_output(program: &str, arguments: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(arguments)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Cadence at which a caller may re-run an interrupted purge.
pub const PURGE_RETRY_DELAY: Duration = Duration::from_secs(2);

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct RecordingRegistry {
        strings: RefCell<Vec<(String, String, String)>>,
        binaries: RefCell<Vec<(String, String, usize)>>,
        result: Option<RegistryError>,
    }

    impl RegistryWriter for RecordingRegistry {
        fn set_string(&self, key: &str, name: &str, value: &str) -> Result<(), RegistryError> {
            if let Some(error) = &self.result {
                return Err(error.clone());
            }
            self.strings
                .borrow_mut()
                .push((key.to_string(), name.to_string(), value.to_string()));
            Ok(())
        }

        fn set_binary(&self, key: &str, name: &str, value: &[u8]) -> Result<(), RegistryError> {
            if let Some(error) = &self.result {
                return Err(error.clone());
            }
            self.binaries
                .borrow_mut()
                .push((key.to_string(), name.to_string(), value.len()));
            Ok(())
        }
    }

    #[test]
    fn automation_markers_identify_only_our_chrome() {
        assert!(is_automation_command_line(
            r"C:\Chrome\chrome.exe --remote-debugging-port=9333 --user-data-dir=C:\uc\temp_sessions\session_a"
        ));
        assert!(is_automation_command_line(
            "chrome --disable-blink-features=AutomationControlled"
        ));
        assert!(!is_automation_command_line(
            r"C:\Chrome\chrome.exe --profile-directory=Default"
        ));
    }

    #[test]
    fn portable_wipe_removes_state_and_keeps_configuration() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("profile");
        let nested = target.join("Profile 1");
        std::fs::create_dir_all(nested.join("Cache")).expect("cache");
        std::fs::create_dir_all(nested.join("Code Cache")).expect("code cache");
        std::fs::create_dir_all(nested.join("Extensions")).expect("extensions");
        std::fs::write(nested.join("Cookies"), b"cookies").expect("cookies");
        std::fs::write(nested.join("History-journal"), b"history").expect("history");
        std::fs::write(nested.join("Preferences"), b"{}").expect("prefs");

        let report = wipe_fingerprint_state(&target);
        assert!(!report.created);
        assert!(!nested.join("Cache").exists());
        assert!(!nested.join("Code Cache").exists());
        assert!(!nested.join("Cookies").exists());
        assert!(!nested.join("History-journal").exists());
        assert!(nested.join("Extensions").is_dir());
        assert!(nested.join("Preferences").is_file());
        assert_eq!(report.wiped_dirs.len(), 2);
        assert_eq!(report.removed_files.len(), 2);
        assert!(report.failures.is_empty());

        let created = dir.path().join("fresh");
        let report = wipe_fingerprint_state(&created);
        assert!(report.created);
        assert!(created.is_dir());
        assert!(report.wiped_dirs.is_empty());
    }

    #[test]
    fn purge_reports_driver_caches_and_user_data() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = dir.path().join("undetected_chromedriver").join("nested");
        std::fs::create_dir_all(&cache).expect("cache");
        std::fs::write(cache.join("chromedriver.exe"), b"binary").expect("driver");
        let user_data = dir.path().join("User Data");
        std::fs::create_dir_all(user_data.join("Default")).expect("profile");

        let options = PurgeOptions {
            user_data: Some(user_data.clone()),
            driver_caches: Some(vec![
                dir.path().join("undetected_chromedriver"),
                dir.path().join("absent"),
            ]),
            kill_processes: false,
        };
        let report = purge(&options);
        assert!(report.user_data_removed);
        assert_eq!(report.user_data.as_deref(), Some(user_data.as_path()));
        assert_eq!(report.driver_caches.len(), 1);
        assert!(report.driver_caches[0].is_dir());
        assert!(!report.driver_caches[0].join("nested").exists());
        assert!(!user_data.exists());

        let again = purge(&PurgeOptions {
            user_data: Some(user_data),
            driver_caches: Some(Vec::new()),
            kill_processes: false,
        });
        assert!(!again.user_data_removed);
    }

    #[test]
    fn clock_comparison_decides_rotation() {
        let empty: HashMap<String, u64> = HashMap::new();
        let mut stored = HashMap::new();
        stored.insert("other".to_string(), 3);
        let mut merged = stored.clone();
        merged.insert("mine".to_string(), 1);
        assert!(should_rotate(&merged, &stored));
        assert!(should_rotate(&empty, &empty));
        assert!(!should_rotate(&stored, &merged));
    }

    #[test]
    fn uuids_render_as_version_four() {
        let guid = uuid_v4();
        assert_eq!(guid.len(), 36);
        let groups: Vec<&str> = guid.split('-').collect();
        assert_eq!(
            groups.iter().map(|part| part.len()).collect::<Vec<_>>(),
            vec![8, 4, 4, 4, 12]
        );
        assert!(guid
            .chars()
            .all(|character| character == '-' || character.is_ascii_hexdigit()));
        assert_eq!(guid.chars().filter(|c| *c == '-').count(), 4);
        assert_eq!(&guid[14..15], "4");
        assert!(matches!(&guid[19..20], "8" | "9" | "a" | "b"));
        assert_ne!(uuid_v4(), uuid_v4());
    }

    #[test]
    fn rotation_writes_registry_and_records_the_clock() {
        let dir = tempfile::tempdir().expect("tempdir");
        let registry = RecordingRegistry::default();
        let options = HwidOptions {
            node_id: Some("node_test"),
            disable_entropy: true,
            base_dir: dir.path().to_path_buf(),
        };
        let outcome = rotate_hwid_with(&options, &registry);
        let HwidOutcome::Rotated {
            guid,
            entropy_validated,
        } = outcome
        else {
            panic!("expected rotation, got {outcome:?}");
        };
        assert!(!entropy_validated);
        assert_eq!(guid.len(), 36);

        {
            let strings = registry.strings.borrow();
            assert_eq!(strings.len(), 1);
            assert_eq!(strings[0].0, REGISTRY_CRYPTOGRAPHY);
            assert_eq!(strings[0].1, MACHINE_GUID_VALUE);
            assert_eq!(strings[0].2, guid);
        }
        {
            let binaries = registry.binaries.borrow();
            assert_eq!(binaries.len(), 1);
            assert_eq!(binaries[0].0, REGISTRY_CURRENT_VERSION);
            assert_eq!(binaries[0].1, DIGITAL_PRODUCT_ID_VALUE);
            assert_eq!(binaries[0].2, DIGITAL_PRODUCT_ID_LEN);
        }

        let mut db = LockFreeStateDb::new(
            dir.path()
                .join("temp_sessions")
                .join("sessions_registry.db"),
        )
        .expect("db");
        let row: (String, String, String) = db
            .run_concurrent_write(
                |connection| {
                    connection
                        .query_row(
                            "SELECT data_dir, clock_json, last_node FROM state_registry WHERE key = ?1",
                            rusqlite::params![HWID_KEY],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        )
                        .map_err(|error| uc_math::MathError::Database(error.to_string()))
                },
                STATE_DB_RETRIES,
            )
            .expect("row");
        assert_eq!(decrypt_string(&row.0).expect("decrypt"), guid);
        let clock: HashMap<String, u64> =
            serde_json::from_str(&decrypt_string(&row.1).expect("decrypt")).expect("json");
        assert_eq!(clock.get("node_test"), Some(&1));
        assert_eq!(row.2, "node_test");

        let second = rotate_hwid_with(&options, &registry);
        let HwidOutcome::Rotated { guid: rotated, .. } = second else {
            panic!("expected a second rotation, got {second:?}");
        };
        assert_ne!(rotated, guid);
        assert_eq!(registry.strings.borrow().len(), 2);
    }

    #[test]
    fn permission_denied_is_reported_without_recording() {
        let dir = tempfile::tempdir().expect("tempdir");
        let registry = RecordingRegistry {
            result: Some(RegistryError::PermissionDenied),
            ..RecordingRegistry::default()
        };
        let options = HwidOptions {
            node_id: Some("node_test"),
            disable_entropy: true,
            base_dir: dir.path().to_path_buf(),
        };
        assert_eq!(
            rotate_hwid_with(&options, &registry),
            HwidOutcome::PermissionDenied
        );
        assert!(registry.strings.borrow().is_empty());
    }

    #[test]
    fn schema_drift_recreates_the_registry_table() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("sessions_registry.db");
        {
            let connection = rusqlite::Connection::open(&db_path).expect("open");
            connection
                .execute_batch("CREATE TABLE state_registry (key TEXT PRIMARY KEY, value TEXT);")
                .expect("legacy schema");
        }
        let mut db = LockFreeStateDb::new(&db_path).expect("db");
        db.run_concurrent_write(ensure_state_registry, STATE_DB_RETRIES)
            .expect("ensure");
        let columns: Vec<String> = db
            .run_concurrent_write(
                |connection| {
                    let mut statement = connection
                        .prepare("PRAGMA table_info(state_registry)")
                        .map_err(|error| uc_math::MathError::Database(error.to_string()))?;
                    let rows = statement
                        .query_map([], |row| row.get::<_, String>(1))
                        .map_err(|error| uc_math::MathError::Database(error.to_string()))?;
                    rows.collect::<Result<Vec<String>, _>>()
                        .map_err(|error| uc_math::MathError::Database(error.to_string()))
                },
                STATE_DB_RETRIES,
            )
            .expect("columns");
        assert_eq!(
            columns,
            vec![
                "key",
                "port",
                "data_dir",
                "clock_json",
                "last_node",
                "updated_at"
            ]
        );
    }
}
