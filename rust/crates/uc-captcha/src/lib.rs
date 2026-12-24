//! CAPTCHA solving integrations.
//!
//! Ports the `ai_captcha` package:
//!
//! * `capsolver_api.py`, `twocaptcha_api.py`, `anticaptcha_api.py` — the three
//!   task-based provider clients. All three share one JSON contract
//!   (`POST /createTask`, then `POST /getTaskResult` up to 30 times every two
//!   seconds until `status == "ready"`), so they are one client parameterised by
//!   base URL.
//! * `captcha_dispatcher.py` — service selection, captcha-type constants, and
//!   per-attempt telemetry in the canonical statistics store.
//! * `claude_proxy_bridge.py` — health-checked routing of solver HTTP calls
//!   through the local Claude proxy, plus SMT verification of action sequences
//!   returned by the model.
//! * `ocr_engine.py` — the local CPU OCR tier that reads a text CAPTCHA before
//!   any vision-model call is spent, over a stdin/stdout command contract.
//! * `puzzle_router.py` — per-kind route plans, vendor task mapping, and
//!   structural answer verification for every puzzle kind.

pub mod dispatcher;
pub mod error;
pub mod ocr;
pub mod providers;
pub mod proxy_bridge;
pub mod puzzle;
pub mod solver_rotation;

pub use dispatcher::{
    get_dispatcher, CaptchaDispatcher, TYPE_6CHAR, TYPE_AUDIO, TYPE_AUTO, TYPE_HCAPTCHA,
    TYPE_IMG_SELECT, TYPE_MATH, TYPE_RECAPTCHA, TYPE_TEXT,
};
pub use error::{CaptchaError, CaptchaResult};
pub use ocr::{
    normalize_captcha_text, CommandOcrBackend, LocalOcrTier, OcrBackend, OcrConfig, OcrReading,
    DEFAULT_COMMAND, DEFAULT_EARLY_EXIT_SCORE, DEFAULT_MIN_CONFIDENCE, DEFAULT_MODE,
};
pub use providers::{
    AntiCaptchaApi, CapsolverApi, TaskApi, TwoCaptchaApi, ANTICAPTCHA_BASE_URL, CAPSOLVER_BASE_URL,
    DEFAULT_POLL_ATTEMPTS, DEFAULT_POLL_INTERVAL, TWOCAPTCHA_BASE_URL,
};
pub use proxy_bridge::{
    build_proxy_config, get_proxy_config_if_available, intercept_and_verify_response,
    is_proxy_healthy, proxy_defaults, verify_llm_action_sequence, ProxyDefaults,
};
pub use puzzle::{
    evaluate_arithmetic, extract_arithmetic_expression, normalize_vision_answer, png_dimensions,
    puzzle_kind, required_capability, route_plan, vendor_task, verify_answer, vision_prompt,
    BoxFuture, Confirmer, ExtensionSolver, OcrReader, Puzzle, PuzzleAnswer, PuzzleRouter, Route,
    RouteAttempt, VendorSolver, Verification, VisionReader, ALL_KINDS, NORMALIZED_GRID,
};
pub use solver_rotation::{
    cooldown_for, host_is_scoped, host_specific_solver, now_ms, RotationAction, RotationError,
    RotationEvent, RotationPlan, RotationPolicy, RotationState, SkipReason, SolverAttemptStats,
    SolverRotation, SolverSelection, SolverSkip, SolverStatusRow, DEFAULT_COOLDOWN_MS,
    DEFAULT_MAX_CONSECUTIVE_FAILURES, DEFAULT_MAX_COOLDOWN_MS, DEFAULT_MAX_HISTORY,
    ROTATION_STATE_FILE, ROTATION_STATE_VERSION,
};
