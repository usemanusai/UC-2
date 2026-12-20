#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(input) = std::str::from_utf8(data) {
        uc_fuzz::exercise_config(input);
    }
    // OPK bundles arrive as bytes, so the archive path is fed raw input too.
    let _ = uc_converters::from_opk_bytes(data);
});
