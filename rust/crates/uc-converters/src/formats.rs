//! Format identifiers and conversion result types.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Supported configuration formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigFormat {
    /// Native `key=value` configuration.
    Native,
    /// OpenBullet 1 LoliScript (`.loli`).
    Loli,
    /// OpenBullet 2 package (`.opk`, a ZIP archive).
    Opk,
    /// SilverBullet script (`.svb`).
    Svb,
}

impl ConfigFormat {
    /// Parse a CLI or GUI string.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().trim_start_matches('.').to_lowercase().as_str() {
            "native" | "txt" | "config" => Some(ConfigFormat::Native),
            "loli" | "loliqui" | "loliscript" => Some(ConfigFormat::Loli),
            "opk" | "zip" => Some(ConfigFormat::Opk),
            "svb" | "silverbullet" => Some(ConfigFormat::Svb),
            _ => None,
        }
    }

    /// Canonical file extension (without the dot).
    pub fn extension(&self) -> &'static str {
        match self {
            ConfigFormat::Native => "txt",
            ConfigFormat::Loli => "loli",
            ConfigFormat::Opk => "opk",
            ConfigFormat::Svb => "svb",
        }
    }

    /// Infer the format from a path's extension.
    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        path
            .extension()
            .and_then(|ext| ext.to_str())
            .and_then(ConfigFormat::parse)
    }
}

impl fmt::Display for ConfigFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.extension())
    }
}

/// Failure modes of the conversion engine.
#[derive(Debug, thiserror::Error)]
pub enum ConverterError {
    /// The requested format cannot be parsed from plain text.
    #[error("{0}")]
    Unsupported(String),
    /// Parsing failed, with the Python message prefix.
    #[error("Parsing error: {0}")]
    Parse(String),
    /// Serialization failed, with the Python message prefix.
    #[error("Serialization error: {0}")]
    Serialize(String),
    /// The OPK archive was invalid or unreadable.
    #[error("{0}")]
    Opk(String),
    /// A required placeholder was absent.
    #[error("{0}")]
    Invalid(String),
}

/// Outcome of a conversion operation.
///
/// `data` is either UTF-8 text or, for OPK output, the archive bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversionResult {
    /// Whether the conversion succeeded.
    pub success: bool,
    /// Converted payload.
    pub data: Option<ConversionPayload>,
    /// Failure description.
    pub error: Option<String>,
}

/// Converted payload: text for native/LoliScript/SVB, bytes for OPK.
#[derive(Debug, Clone, PartialEq)]
pub enum ConversionPayload {
    /// UTF-8 configuration text.
    Text(String),
    /// ZIP archive bytes of an `.opk` package.
    Bytes(Vec<u8>),
}

impl ConversionPayload {
    /// Read the payload as text, or decode bytes as UTF-8.
    pub fn as_text(&self) -> String {
        match self {
            ConversionPayload::Text(text) => text.clone(),
            ConversionPayload::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        }
    }

    /// Read the payload as raw bytes.
    pub fn as_bytes(&self) -> Vec<u8> {
        match self {
            ConversionPayload::Text(text) => text.as_bytes().to_vec(),
            ConversionPayload::Bytes(bytes) => bytes.clone(),
        }
    }

    /// True when the payload is a ZIP archive.
    pub fn is_bytes(&self) -> bool {
        matches!(self, ConversionPayload::Bytes(_))
    }
}

impl ConversionResult {
    /// Successful conversion with text output.
    pub fn ok_text(text: impl Into<String>) -> Self {
        Self {
            success: true,
            data: Some(ConversionPayload::Text(text.into())),
            error: None,
        }
    }

    /// Successful conversion with binary output.
    pub fn ok_bytes(bytes: Vec<u8>) -> Self {
        Self {
            success: true,
            data: Some(ConversionPayload::Bytes(bytes)),
            error: None,
        }
    }

    /// Failed conversion.
    pub fn fail(message: impl Into<String>) -> Self {
        Self {
            success: false,
            data: None,
            error: Some(message.into()),
        }
    }

    /// Unwrap the payload or raise the recorded error.
    pub fn into_result(self) -> Result<ConversionPayload, ConverterError> {
        match (self.success, self.data, self.error) {
            (true, Some(payload), _) => Ok(payload),
            (_, _, Some(error)) => Err(ConverterError::Invalid(error)),
            _ => Err(ConverterError::Invalid(
                "conversion produced no payload".to_string(),
            )),
        }
    }
}
