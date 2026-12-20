//! Reporting primitives shared by the checker and the command line.
//!
//! Ports two Python modules:
//!
//! * `engine/reporting/csv_exporter.py` — dump any SQLite table to CSV with the
//!   same SQL-injection guard, row handling, and `False`-on-empty contract.
//! * `engine/registry/captcha_stats.py` — the single authoritative
//!   `CaptchaStatsManager`, a process-wide singleton persisting to JSON with an
//!   atomic `.tmp` + replace write.
//!
//! The Tkinter dashboard (`engine/registry/gui_captcha_stats.py`) is replaced by
//! a textual renderer ([`render_summary`]) consumed by the `uc stats` command.

pub mod captcha_stats;
pub mod csv_export;
pub mod delivery;
pub mod error;
pub mod rows;

pub use captcha_stats::{
    global_stats, render_summary, CaptchaStats, CaptchaStatsManager, ServiceStats,
};
pub use csv_export::{export_table_to_csv, validate_table_name};
pub use delivery::{
    capture_details, compose_valid_account_message, save_valid_account, append_valid_account,
    write_captured_info, CaptureSettings, CaptureSource, SaveOutcome, TelegramClient,
    TelegramSettings, TelegramTransport,
};
pub use error::ReportingError;
pub use rows::{read_table_rows, rows_to_json, ExportedRow};
