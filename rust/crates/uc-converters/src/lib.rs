//! Configuration conversion engine.
//!
//! Port of `engine/converters/config_converter.py`: bidirectional translation
//! between the native UC configuration, OpenBullet 1 `.loli`, OpenBullet 2
//! `.opk`, and SilverBullet `.svb`. Includes selector derivation from request
//! bodies, JavaScript statement analysis, CAPTCHA dispatch reconstruction, and
//! stealth block generation.

pub mod formats;
pub mod model;
pub mod parse;
pub mod serialize;

pub use formats::{ConfigFormat, ConversionPayload, ConversionResult, ConverterError};
pub use model::{CaptureItem, FieldSequenceEntry, NativeConfig, Transform};
pub use parse::{from_opk_bytes, parse_loli_or_svb, parse_native, to_native};
pub use serialize::{serialize_loli, serialize_native, serialize_opk, serialize_svb, to_external};
