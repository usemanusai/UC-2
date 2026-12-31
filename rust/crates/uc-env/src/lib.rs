//! Host integration for the UC validator.
//!
//! Ports the environment-facing Python modules:
//!
//! * `locator.py` — project-root resolution, absolute path joining, and the
//!   Chrome user-data / executable locations.
//! * `engine/utils/driver_config.py` — Chrome binary discovery (fixed paths,
//!   then the Windows `BLBeacon` registry key), major-version extraction, and
//!   the `DriverConfig` consumed by the browser factory.
//! * `engine/utils/profile_editor.py` — the Chrome `Preferences` pre-seeder that
//!   disables notification/pop-up prompts, sign-in, translate, and the restore
//!   bubble while pinning the solver extensions.

pub mod chrome;
pub mod crx;
pub mod driver_updater;
pub mod error;
pub mod extensions;
pub mod paths;
pub mod profile;
pub mod registry;
pub mod solvers;
pub mod updater;

pub use chrome::{
    chrome_major_version, find_chrome_binary, find_existing_chromedriver, parse_major_version,
    DriverConfig,
};
pub use crx::{
    background_entry, clean_manifest, default_unpack_root, discover_all_extension_dirs,
    inject_rektcaptcha_force_on, inject_solver_force_on, load_chrome_extensions,
    load_chrome_extensions_for_solver, manifest_summary, md5_hex, merge_load_extension_arg,
    patch_rektcaptcha_defaults, patch_solver_defaults, recover_from_profile, remove_metadata,
    solver_force_on_code, unpack_crx, ExtensionLoadReport, InjectOutcome, PatchOutcome,
    FORBIDDEN_MANIFEST_KEY, FORBIDDEN_METADATA_DIR, MAX_PATCH_BYTES, PROFILE_RECOVERY_SUFFIX,
    REKTCAPTCHA_FLAGS_OFF, REKTCAPTCHA_FLAGS_ON, REKTCAPTCHA_FORCE_ON_CODE,
    REKTCAPTCHA_FORCE_ON_END, REKTCAPTCHA_FORCE_ON_START, SOLVER_FORCE_ON_END,
    SOLVER_FORCE_ON_START, UNPACK_ROOT,
};
pub use driver_updater::{
    cache_chromedriver, cached_chromedriver, chrome_for_testing_platform, driver_cache_candidates,
    driver_executable_name, prewarm_chromedriver, purge_driver_caches, select_download,
    ChromeDriverUpdater, DriverDownload, KNOWN_GOOD_VERSIONS_URL, PREWARM_TIMEOUT,
};
pub use error::{EnvError, EnvResult};
pub use extensions::{
    collect_extension_ids, discover_extension_dirs, extension_id_from_bytes,
    extension_id_from_path, extension_load_arg, lexical_absolute, manifest_key_extension_id,
    pin_extensions_in_preferences, read_manifest, seed_profile_for_extensions,
    seed_profile_with_platform, verified_contents_extension_id, HostPlatform, SeedReport,
    EXTENSION_ROOTS,
};
pub use paths::{absolute_path, chrome_exe_path, chrome_user_data_dir, install_root};
pub use profile::ProfileEditor;
pub use registry::{
    catalogue, catalogue_by_id, catalogue_by_slug, configured_source, install, install_configured,
    install_configured_async, installed, is_installed, load as load_registry, load_async,
    parse_index, validate_index, ArtifactFormat, RegistryError, RegistryExtension, RegistryIndex,
    RegistryKind, RegistryPatch, RegistrySource, DEFAULT_REGISTRY_URL, REGISTRY_ENV,
    REGISTRY_OFFLINE_ENV, REGISTRY_SCHEMA_VERSION,
};
pub use solvers::{
    chrome_store_url, crx_download_url, crx_extension_id, crx_zip_offset, download_solver_crx,
    host_matches, is_solver_dir, plan_launch_dirs, sha256_hex, solver_by_id, solver_by_slug,
    solver_for_dir, solver_for_manifest, solvers, storage_set_script, ActivationContext,
    BundlePatch, CaptchaKind, SolverArtifact, SolverCapability, SolverExtension, SolverLaunchPlan,
    SolverPackageFormat, SolverSecretField, SolverSecrets, SolverStorage, StorageArea,
    CAPTCHA_HELPER_SETTINGS_VERSION, CHROME_WEB_STORE_CRX_ENDPOINT, CHROME_WEB_STORE_DETAIL_BASE,
    CLOUD_VISION_KEY_ENV, CRX_PRODUCT_VERSION, GEMINI_KEY_ENV, GEMINI_MODEL_ENV,
    INPAINTING_SLIDER_EXTENSION_DIR_ENV, INPAINTING_SLIDER_EXTENSION_PATH, MIN_CRX_BYTES,
    RAPTOR_TURNSTILE_SETTINGS_VERSION, REA_EXTENSION_DIR_ENV, REA_EXTENSION_PATH, SOLVERS,
    SOLVER_CRX_PREFIX,
};
pub use updater::{
    apply_archive, pick_asset_url, version_tuple, ApplicationUpdater, UpdateInfo, UpdateSummary,
    GITHUB_API_URL,
};
