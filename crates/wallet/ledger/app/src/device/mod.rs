//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

#[cfg(all(any(ledger_device = "nanosplus", ledger_device = "nanox"), not(feature = "nbgl")))]
mod bagl;
#[cfg(all(any(ledger_device = "nanosplus", ledger_device = "nanox"), not(feature = "nbgl")))]
pub use bagl::*;

#[cfg(any(
    ledger_device = "stax",
    ledger_device = "flex",
    ledger_device = "apex_p",
    feature = "nbgl"
))]
mod nbgl;
#[cfg(any(
    ledger_device = "stax",
    ledger_device = "flex",
    ledger_device = "apex_p",
    feature = "nbgl"
))]
pub use nbgl::*;
