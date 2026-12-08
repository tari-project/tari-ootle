// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

//! Resolving the exhaust burn rate an epoch runs at.
//!
//! The rate reaches execution through the block header — `LockedEpoch` reads it off the block a
//! transaction is sequenced in — so it is resolved from state exactly twice per epoch: once by the
//! leader proposing the end-of-epoch block that opens the next epoch, and once by every replica
//! voting on that block. Between those two points it is a header field, never a substate read.
//!
//! The rate an epoch opens at governs the transactions a shard group settles on its own. A
//! transaction that spans shard groups settles at the rate named by the block it is pinned to,
//! which a foreign proposal carries in its proven block metadata, so shard groups need not agree on
//! the rate an epoch opened at for every group to settle that transaction alike.

use log::*;
use tari_engine_types::{
    fees::{ExhaustBurnRate, resolve_exhaust_burn_rate},
    substate::{SubstateId, SubstateValue},
};
use tari_ootle_common_types::{Epoch, optional::Optional};
use tari_ootle_storage::{StateStoreReadTransaction, consensus_models::SubstateRecord};
use tari_ootle_transaction::Network;
use tari_template_lib_types::{constants::BURN_RATE_GOVERNANCE_COMPONENT_ADDRESS, governance::BurnRateGovernanceState};

use crate::hotstuff::HotStuffError;

const LOG_TARGET: &str = "tari::ootle::consensus::hotstuff::exhaust_burn_rate";

/// The exhaust burn rate `epoch` opens at for this shard group.
///
/// Reads committed state rather than anything pending. A council transaction cannot name an
/// activation epoch less than `MIN_BURN_RATE_ACTIVATION_LEAD_EPOCHS` ahead of the epoch it executes
/// in: the template measures the lead time from the transaction's pinned epoch, and consensus aborts
/// a governance call executing in any other epoch. The end-of-epoch block of epoch `N` resolves the
/// rate for `N + 1`, so every change that can reach `N + 1` executed in `N - 1` at the latest.
///
/// Each shard group commits a change on its own schedule, so two groups can open the same epoch at
/// different rates. That governs only the transactions each group settles on its own: a transaction
/// spanning groups settles at the rate its pinning block names.
pub fn resolve_epoch_exhaust_burn_rate<TTx: StateStoreReadTransaction>(
    tx: &TTx,
    network: Network,
    epoch: Epoch,
) -> Result<ExhaustBurnRate, HotStuffError> {
    let governance = read_governance_rate(tx, epoch)?;
    Ok(resolve_exhaust_burn_rate(network, epoch, governance))
}

/// The rate the governance component holds for `epoch`.
///
/// `None` covers a council that has scheduled nothing reaching `epoch` and a component that is
/// absent, destroyed or holding something this binary cannot decode. All of them mean the same thing
/// to the caller — the table governs — and none of them may stop an epoch opening, which is why a
/// component that will not decode is logged and treated as silent rather than propagated.
fn read_governance_rate<TTx: StateStoreReadTransaction>(
    tx: &TTx,
    epoch: Epoch,
) -> Result<Option<ExhaustBurnRate>, HotStuffError> {
    let substate_id = SubstateId::Component(BURN_RATE_GOVERNANCE_COMPONENT_ADDRESS);
    let Some(record) = SubstateRecord::get_latest(tx, &substate_id).optional()? else {
        return Ok(None);
    };
    if record.is_destroyed() {
        return Ok(None);
    }

    let Some(SubstateValue::Component(component)) = record.substate_value() else {
        return Ok(None);
    };

    let state: BurnRateGovernanceState = match tari_bor::from_value(component.state()) {
        Ok(state) => state,
        Err(err) => {
            warn!(
                target: LOG_TARGET,
                "🔥 Burn rate governance component did not decode ({err}). Resolving {epoch} from the rate schedule."
            );
            return Ok(None);
        },
    };

    Ok(state.rate_at(epoch.as_u64()).and_then(ExhaustBurnRate::try_new))
}

#[cfg(test)]
mod tests {
    use tari_engine_types::{
        SubstateVersion,
        component::{Component, ComponentBody, ComponentHeader},
    };
    use tari_ootle_common_types::{NumPreshards, VersionedSubstateId};
    use tari_ootle_storage::{
        StateStore,
        consensus_models::{SubstateTransition, SubstateUpdateBatch},
    };
    use tari_state_store_rocksdb::{DatabaseOptions, RocksDbStateStore};
    use tari_template_lib_types::{
        EntityId,
        SubstateOwnerRule,
        TemplateAddress,
        access_rules::{ComponentAccessRules, UpdateRule},
        governance::BurnRateChange,
    };

    use super::*;

    fn governance_component(state: &BurnRateGovernanceState) -> SubstateValue {
        SubstateValue::Component(Component {
            header: ComponentHeader {
                template_address: TemplateAddress::default(),
                owner_rule: SubstateOwnerRule::None,
                access_rules: ComponentAccessRules::new(),
                entity_id: EntityId::default(),
                upgrade_rule: UpdateRule::Locked,
                rules_updater: None,
            },
            body: ComponentBody::from_cbor_value(tari_bor::to_value(state).unwrap()),
        })
    }

    #[test]
    fn destroyed_unpruned_governance_component_falls_back_to_schedule() {
        let dir = tempfile::tempdir().unwrap();
        let store = RocksDbStateStore::<String>::open(dir.path(), DatabaseOptions::default()).unwrap();
        let substate_id = SubstateId::Component(BURN_RATE_GOVERNANCE_COMPONENT_ADDRESS);
        let versioned = VersionedSubstateId::new(substate_id.clone(), SubstateVersion::ZERO);
        let shard = versioned.to_shard(NumPreshards::P256);

        let state = BurnRateGovernanceState {
            schedule: vec![BurnRateChange {
                activation_epoch: 5,
                rate_bps: 7_500,
            }],
            retired_from: None,
        };

        store
            .with_write_tx(|tx| {
                let mut batch = SubstateUpdateBatch::new(Network::LocalNet, Epoch(1));
                batch.with_transition(shard, 1).push(SubstateTransition::Up {
                    id: substate_id.clone(),
                    version: SubstateVersion::ZERO,
                    substate_or_hash: governance_component(&state).into(),
                });
                SubstateRecord::commit_batch(tx, batch)
            })
            .unwrap();

        let live_rate = store
            .with_read_tx(|tx| read_governance_rate(tx, Epoch(5)))
            .unwrap();
        assert_eq!(live_rate, Some(ExhaustBurnRate::try_new(7_500).unwrap()));

        store
            .with_write_tx(|tx| {
                let mut batch = SubstateUpdateBatch::new(Network::LocalNet, Epoch(2));
                batch.with_transition(shard, 2).push(SubstateTransition::Down {
                    id: versioned.clone(),
                });
                SubstateRecord::commit_batch(tx, batch)
            })
            .unwrap();

        store
            .with_read_tx(|tx| {
                let record = SubstateRecord::get_latest(tx, &substate_id).unwrap();
                assert!(record.is_destroyed());
                assert!(record.substate_value().is_some());
                assert_eq!(read_governance_rate(tx, Epoch(5)).unwrap(), None);
                assert_eq!(
                    resolve_epoch_exhaust_burn_rate(tx, Network::LocalNet, Epoch(5)).unwrap(),
                    resolve_exhaust_burn_rate(Network::LocalNet, Epoch(5), None)
                );
                Ok::<_, HotStuffError>(())
            })
            .unwrap();
    }
}
