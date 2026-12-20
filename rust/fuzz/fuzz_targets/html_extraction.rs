#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Frames are decoded as UTF-8 in production, but a page can hand back any
    // bytes; lossy decoding keeps the fuzzer exploring the marker bytes too.
    let input = String::from_utf8_lossy(data);
    uc_fuzz::exercise_html(&input);
});
