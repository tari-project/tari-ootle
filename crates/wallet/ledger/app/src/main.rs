//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

#![no_std]
#![no_main]

extern crate alloc;

mod constants;
pub(crate) mod handlers;
mod request;
mod status;

use crate::state::State;

mod device;

mod crypto;
mod hashing;
mod key_derive;
mod state;

#[cfg(not(any(
    ledger_device = "nanosplus",
    ledger_device = "nanox",
    ledger_device = "stax",
    ledger_device = "flex",
    ledger_device = "apex_p"
)))]
compile_error!("Unsupported Ledger device. This app supports Ledger Nano S Plus, Nano X, Stax, Flex, and Apex Pro.");

ledger_device_sdk::set_panic!(ledger_device_sdk::exiting_panic);

#[unsafe(no_mangle)]
extern "C" fn sample_main() {
    let mut state = State::default();
    device::run(&mut state);
}
