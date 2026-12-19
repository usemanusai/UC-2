//! Ingestion of credential and cookie files produced by stealer logs.
//!
//! Port of `validator_pro_v2.py`'s `CredentialFileDetector` (and the cookie
//! detectors that build on the same encodings). The parsers are deliberately
//! tolerant about framing — block records, inline colon, tab, pipe — and
//! deliberately strict about field content, because metadata lines such as
//! `URL:` and `Profile:` look like credentials to a naive splitter.

pub mod cookies;
pub mod credentials;
pub mod pipeline;
pub mod scanner;

pub use credentials::{CredentialFileDetector, CredentialPair, PASSWORD_FILE_VARIANTS};
