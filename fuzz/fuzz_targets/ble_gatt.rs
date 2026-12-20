#![no_main]

use coucou_core::{ble::BleHandshakeGate, crypto::DeviceIdentity};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let id = DeviceIdentity::generate();
    let mut gate = BleHandshakeGate::new(&id, [0x5Au8; 16]);
    let _ = gate.accept_hello(data, 1_700_000_000);
});
