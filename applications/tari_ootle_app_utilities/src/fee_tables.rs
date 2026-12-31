//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! Fee tables for Tari DAN transaction execution.
//!
//! This module defines the fee structure for executing transactions on the Tari Digital Asset Network (DAN).
//! Fees are charged based on various resource consumption metrics to incentivize efficient smart contract
//! design and prevent abuse.
//!
//! # Fee Components
//!
//! ## Transaction-Level Fees
//!
//! - **`per_transaction_weight_cost`**: Cost per unit of transaction weight. Transaction weight is calculated based on
//!   the transaction size and complexity.
//!
//! - **`per_module_call_cost`**: Cost charged for each runtime module call (e.g., component method invocations). This
//!   fee applies each time a WASM template function is called during transaction execution.
//!
//! ## Template Loading Fees
//!
//! - **`per_template_load_cost_unit`**: Cost per "load unit" when a template (smart contract WASM code) is loaded from
//!   storage into the execution environment.
//!
//!   **How it's calculated:**
//!   - Template load units = `(bytes_loaded / 3000)` (i.e., 3 KB = 1 unit)
//!   - Total fee = `template_load_units × per_template_load_cost_unit`
//!
//!   **Example:** Loading a 15 KB template:
//!   - Load units = 15,000 / 3,000 = 5 units
//!   - Fee = 5 units × 1 = 5 (for testnet)
//!
//!   This incentivizes compact smart contract code and caches templates that are frequently used.
//!
//! ## Storage Fees
//!
//! - **`per_byte_storage_cost`**: Cost per byte of data written to persistent storage (substates), divided by
//!   `storage_cost_divisor`. The shipped table sets that divisor to 1: storage is the only indefinite-liability
//!   category, so the full byte cost stands until a rent or endowment model lands.
//!
//! - **`per_substate_create_cost`**: Flat charge per newly-created substate, on top of its bytes. It prices what a
//!   substate costs the store beyond its value: a record shell and head-index entry that outlive pruning, and a
//!   state-tree leaf held for as long as the substate is up.
//!
//! - **`log_bytes_cost_divisor`**: Divides the per-byte storage rate when charging for a log message
//!   (`per_byte_storage_cost × message_bytes / log_bytes_cost_divisor`). A log is retained in every validator's
//!   execution record but is not consensus state and is prunable, so it is priced below a persisted byte.
//!
//! ## Input Fees
//!
//! Every declared input is loaded by each validator that executes the transaction, and pledged to every other shard
//! group the transaction's inputs fall in. Both are priced by the encoded size of the inputs' values, global
//! substates excepted, and charged before the fee intent runs, so they stand even when the main intent is rejected.
//!
//! - **`input_load_bytes_cost_divisor`**: `per_byte_storage_cost × input_bytes / input_load_bytes_cost_divisor`.
//! - **`input_fanout_bytes_cost_divisor`**: `per_byte_storage_cost × input_bytes × input_fanout /
//!   input_fanout_bytes_cost_divisor`, where `input_fanout` is `Transaction::input_fanout` for the executing shard
//!   layout. A transaction whose inputs all fall in one shard group pays none.
//!
//! ## Template Publishing Fees
//!
//! A published template's binary is priced by its own model instead of the flat per-byte storage rate, since it is
//! the largest single payload a caller can commit to permanent state:
//!
//! - `per_template_publish_cost` — flat, charged once per publish.
//! - `template_size_premium_free_bytes` — priced at `per_byte_storage_cost`, no premium.
//! - `per_template_size_premium_unit_cost × units²` — where `units = (size − free) / template_size_premium_unit_bytes`.
//!
//! The quadratic term is what makes oversized templates expensive; the flat term sets the floor, because a small
//! template's size is dominated by fixed `template_lib` machinery rather than by anything its author wrote.
//!
//! ## Cryptographic Operation Fees
//!
//! Cryptography a template invokes runs as an intrinsic and is priced by
//! `tari_engine_types::limits::NativeExecutionPoints` in metering points, not by a rate in this
//! table — its cost tracks measured CPU time, which a flat per-operation fee cannot.
//!
//! # Fee Timing
//!
//! Fees are assessed at different points during transaction execution:
//! 1. **On Initialize**: Transaction weight costs
//! 2. **During Execution**: Module calls, template loads, signature verifications
//! 3. **Before Finalize**: Storage costs, WASM execution costs
//!
//! # Exhaust Burn
//!
//! The fee table is the whole of the user's price. The exhaust burn (`ConsensusConstants::exhaust_burn_rate`)
//! is a share of what a transaction paid, split off at settlement between leaders and the burn, so it neither
//! raises what a transaction is charged nor enters a fee estimate.

use tari_engine_types::fees::{FeeRates, FeeScaleSchedule, FeeTable};
use tari_ootle_transaction::Network;

/// Returns the fee table for the specified network.
///
/// Delegates to [`FeeTable::for_network`].
///
/// # Example
///
/// ```no_run
/// use tari_ootle_app_utilities::fee_tables::get_fee_table_by_network;
/// use tari_ootle_transaction::Network;
///
/// let fee_table = get_fee_table_by_network(Network::Igor);
/// println!(
///     "Template load cost per unit: {}",
///     fee_table.per_template_load_cost_unit()
/// );
/// ```
pub const fn get_fee_table_by_network(network: Network) -> &'static FeeTable {
    FeeTable::for_network(network)
}

/// The rates a static estimate of a transaction's cost on `network` is computed from, at the newest
/// fee scale this release schedules for it (see [`FeeScaleSchedule::latest`]).
pub fn fee_rates_by_network(network: Network) -> FeeRates {
    get_fee_table_by_network(network).to_rates(FeeScaleSchedule::latest(network))
}

#[cfg(test)]
mod tests {
    use tari_engine_types::fees::FEE_ESTIMATE_ALLOWANCE;

    use super::*;

    /// Every shipped network, so a table added for one of them cannot slip past the check below.
    const NETWORKS: [Network; 6] = [
        Network::MainNet,
        Network::StageNet,
        Network::NextNet,
        Network::Igor,
        Network::Esmeralda,
        Network::LocalNet,
    ];

    /// `FEE_ESTIMATE_ALLOWANCE` is restated in `tari_engine_types`, which cannot see a `FeeTable`.
    /// Every shipped table must come in under it at every fee scale its network is scheduled at, or
    /// a dry run under-states what a real submission costs.
    #[test]
    fn fee_estimate_allowance_covers_every_shipped_network() {
        for network in NETWORKS {
            for scale in FeeScaleSchedule::scheduled(network) {
                let derived = get_fee_table_by_network(network).fee_estimate_allowance_at(scale);
                assert!(
                    derived <= FEE_ESTIMATE_ALLOWANCE,
                    "{network} at {}bps needs an allowance of {derived}, above the restated {FEE_ESTIMATE_ALLOWANCE}",
                    scale.as_bps()
                );
            }
        }
    }
}
