#![no_main]

use eikogram_cgm::Document;
use libfuzzer_sys::fuzz_target;
use std::panic::catch_unwind;

fuzz_target!(|data: &[u8]| {
    // Typed parse errors are expected for malformed input. A panic is a bug:
    // fail outside the catch so libFuzzer records the crashing input.
    let _ = catch_unwind(|| Document::parse(data)).expect("binary parser panicked");
});
