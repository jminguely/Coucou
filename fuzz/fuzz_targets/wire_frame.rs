#![no_main]

use coucou_core::protocol::{MAX_FRAME_BYTES, decode_wire_frame};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = decode_wire_frame(data, MAX_FRAME_BYTES);
});
