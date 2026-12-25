//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use tari_consensus::{
    hotstuff::substate_store::{
        InputLoad,
        InputPledge,
        LockFailedError,
        PendingSubstateStore,
        SubstateOverlay,
        SubstateStoreError,
    },
    traits::{BlockTransactionExecutorError, CertificateStore, ReadableSubstateStore, WriteableSubstateStore},
};
use tari_consensus_types::{BlockId, LeafBlock};
use tari_engine_types::{
    ValidatorFeePool,
    ValidatorFeeWithdrawal,
    component::{Component, ComponentBody, ComponentHeader},
    substate::{Substate, SubstateDiff, SubstateId, SubstateValue},
};
use tari_ootle_common_types::{
    Epoch,
    NodeHeight,
    NumPreshards,
    ShardGroup,
    SubstateAddress,
    SubstateLockType,
    SubstateRequirement,
    SubstateVersion,
    VersionedSubstateId,
    optional::IsNotFoundError,
    shard::Shard,
};
use tari_ootle_p2p::PeerAddress;
use tari_ootle_storage::{
    StateStore,
    consensus_models::{
        Block,
        RequireLockIntentRef,
        SubstateChange,
        SubstateRecord,
        SubstateTransition,
        SubstateUpdateBatch,
        VersionedSubstateIdLockIntent,
    },
};
use tari_ootle_transaction::Network;
use tari_state_store_rocksdb::{DatabaseOptions, RocksDbStateStore};
use tari_template_lib_types::{
    ComponentAddress,
    EntityId,
    ObjectKey,
    SubstateOwnerRule,
    ValidatorFeePoolAddress,
    crypto::RistrettoPublicKeyBytes,
};
use tempfile::TempDir;

use crate::support::{TEST_NUM_PRESHARDS, logging::setup_logger};

type TestStore = RocksDbStateStore<PeerAddress>;

#[test]
fn it_allows_substate_up_for_v0() {
    let (store, _tmp) = create_store();

    let id = new_substate_id(0);
    let value = new_substate_value(0);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);
    // Cannot put version 1
    store
        .put(SubstateChange::Up {
            id: id.clone(),
            shard: Shard::first(),
            substate: Box::new(Substate::new(SubstateVersion::new(1), value.clone())),
        })
        .unwrap_err();

    store
        .put(SubstateChange::Up {
            id: id.clone(),
            shard: Shard::first(),
            substate: Box::new(Substate::new(SubstateVersion::ZERO, value)),
        })
        .unwrap();

    let s = store.get_latest_change(&id).unwrap().into_up().unwrap();
    assert_substate_eq(s, new_substate(0, SubstateVersion::ZERO));
}

#[test]
fn it_allows_down_then_up() {
    setup_logger();
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    let s = store.get_latest_change(id.substate_id()).unwrap().into_up().unwrap();
    assert_substate_eq(s, new_substate(0, SubstateVersion::ZERO));

    store
        .put(SubstateChange::Down {
            id: id.clone(),
            shard: Shard::first(),
        })
        .unwrap();

    let next_version = id.to_next_version();
    store
        .put(SubstateChange::Up {
            id: next_version.substate_id().clone(),
            shard: Shard::first(),
            substate: Box::new(new_substate(1, next_version.version())),
        })
        .unwrap();

    let s = store.get(id.to_next_version().as_versioned_ref()).unwrap();
    assert_substate_eq(s, new_substate(1, SubstateVersion::new(1)));
    let s = store.get_latest_change(id.substate_id()).unwrap().into_up().unwrap();
    assert_substate_eq(s, new_substate(1, SubstateVersion::new(1)));
}

#[test]
fn it_fails_if_previous_version_is_not_down() {
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);
    let err = store
        .put(SubstateChange::Up {
            id: id.substate_id().clone(),
            shard: Shard::first(),
            substate: Box::new(new_substate(1, id.version().next())),
        })
        .unwrap_err();

    assert!(matches!(err, SubstateStoreError::ExpectedSubstateDown { .. }));
}

#[test]
fn it_disallows_more_than_one_write_lock_non_local_only() {
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Read),
            true,
        )
        .unwrap();
    store
        .try_lock(
            tx_id(2),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Read),
            true,
        )
        .unwrap();

    let lock = store.new_locks().get(id.substate_id()).unwrap();
    let n = lock.iter().filter(|l| l.is_read()).count();
    assert_eq!(n, 2);

    let err = store
        .try_lock(
            tx_id(3),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Write),
            false,
        )
        .unwrap_err();

    assert!(matches!(
        err.ok_lock_failed().unwrap(),
        LockFailedError::LockConflict { .. }
    ));
}

#[test]
fn it_allows_an_input_and_an_output_lock_within_one_transaction() {
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Write),
            false,
        )
        .unwrap();
    // Another transaction cannot lock the same substate
    let err = store
        .try_lock(
            tx_id(2),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::new(1), SubstateLockType::Output),
            false,
        )
        .unwrap_err();
    assert!(matches!(
        err.ok_lock_failed().unwrap(),
        LockFailedError::LockConflict { .. }
    ));

    // The same transaction is able to lock the version it will create as an output
    store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::new(1), SubstateLockType::Output),
            false,
        )
        .unwrap();

    let n = store.new_locks().get(id.substate_id()).unwrap().len();
    assert_eq!(n, 2);
}

#[test]
fn an_output_lock_over_a_write_lock_requires_the_version_to_not_exist() {
    // A WRITE lock over v0 says nothing about which version the OUTPUT lock claims. Granting OUTPUT over a live
    // version would let the transaction UP a version that already exists.
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Write),
            false,
        )
        .unwrap();

    let err = store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Output),
            false,
        )
        .unwrap_err();

    assert!(matches!(
        err.ok_lock_failed().unwrap(),
        LockFailedError::SubstateExists { .. }
    ));
}

#[test]
fn an_output_lock_over_a_read_lock_requires_the_version_to_not_exist() {
    // Local-only rules allow an OUTPUT lock alongside another transaction's READ lock. The claimed version must
    // still not exist, otherwise two transactions in one block UP the same version.
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Read),
            true,
        )
        .unwrap();

    let err = store
        .try_lock(
            tx_id(2),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Output),
            true,
        )
        .unwrap_err();

    assert!(matches!(
        err.ok_lock_failed().unwrap(),
        LockFailedError::SubstateExists { .. }
    ));

    // The version the transaction will actually create is still lockable
    store
        .try_lock(
            tx_id(2),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::new(1), SubstateLockType::Output),
            true,
        )
        .unwrap();
}

#[test]
fn an_output_lock_for_a_live_version_is_a_hard_conflict() {
    // try_lock_all classifies SubstateExists as a hard conflict, so the transaction ABORTs rather than being deferred
    // to a later block: the version it claims is taken for good.
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Read),
            true,
        )
        .unwrap();

    let lock_status = store
        .try_lock_all(
            tx_id(2),
            [RequireLockIntentRef::new(
                id.substate_id(),
                SubstateVersion::ZERO,
                SubstateLockType::Output,
            )],
            true,
        )
        .unwrap();

    assert!(lock_status.is_hard_conflict());
    assert!(!lock_status.is_deferrable_conflict());
    assert!(matches!(
        lock_status.hard_conflict().unwrap(),
        LockFailedError::SubstateExists { .. }
    ));
}

#[test]
fn an_unversioned_lock_conflict_is_deferrable() {
    // The proposer skips a transaction whose locks failed without a hard conflict, and the replica no-votes any
    // block that sequences one. Both sides read the same predicate, so it must hold for the contended case.
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Write),
            false,
        )
        .unwrap();

    // An unversioned input requirement: the transaction may be proposed later at whatever version is live then
    let intent = VersionedSubstateIdLockIntent::write(id.clone(), false);
    let lock_status = store.try_lock_all(tx_id(2), [&intent], false).unwrap();

    assert!(lock_status.is_any_failed());
    assert!(!lock_status.is_hard_conflict());
    assert!(lock_status.is_deferrable_conflict());
}

#[test]
fn a_versioned_lock_conflict_is_not_deferrable() {
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Write),
            false,
        )
        .unwrap();

    let intent = VersionedSubstateIdLockIntent::write(id.clone(), true);
    let lock_status = store.try_lock_all(tx_id(2), [&intent], false).unwrap();

    assert!(lock_status.is_hard_conflict());
    assert!(!lock_status.is_deferrable_conflict());
}

#[test]
fn locking_without_failures_is_not_a_deferrable_conflict() {
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    let intent = VersionedSubstateIdLockIntent::write(id.clone(), true);
    let lock_status = store.try_lock_all(tx_id(1), [&intent], false).unwrap();

    assert!(!lock_status.is_any_failed());
    assert!(!lock_status.is_deferrable_conflict());
}

#[test]
fn checking_input_locks_reports_a_write_lock_held_by_another_transaction() {
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    // Local-only rules admit no input lock over a WRITE lock either
    store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Write),
            true,
        )
        .unwrap();

    let unversioned = VersionedSubstateIdLockIntent::read(id.clone(), false);
    let lock_status = store.check_input_locks(&tx_id(2), [&unversioned]).unwrap();
    assert!(lock_status.is_deferrable_conflict());

    let versioned = VersionedSubstateIdLockIntent::read(id.clone(), true);
    let lock_status = store.check_input_locks(&tx_id(2), [&versioned]).unwrap();
    assert!(lock_status.is_hard_conflict());

    let lock_status = store.check_input_locks(&tx_id(1), [&unversioned]).unwrap();
    assert!(!lock_status.is_any_failed());

    // Checking locks nothing, so the lock is still the first transaction's
    let lock = store.get_latest_lock_by_id(id.substate_id()).unwrap().unwrap();
    assert_eq!(*lock.transaction_id(), tx_id(1));
}

#[test]
fn checking_input_locks_ignores_a_lock_an_input_may_share() {
    let (store, _tmp) = create_store();

    let read_locked = add_substate(&store, 0, SubstateVersion::ZERO);
    let output_locked = add_substate(&store, 1, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(read_locked.substate_id(), SubstateVersion::ZERO, SubstateLockType::Read),
            false,
        )
        .unwrap();
    store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(
                output_locked.substate_id(),
                SubstateVersion::new(1),
                SubstateLockType::Output,
            ),
            true,
        )
        .unwrap();

    // An executed transaction may only read a write-declared input, and may lock under local-only rules
    let intents = [
        VersionedSubstateIdLockIntent::write(read_locked.clone(), false),
        VersionedSubstateIdLockIntent::write(output_locked.clone(), false),
    ];
    let lock_status = store.check_input_locks(&tx_id(2), &intents).unwrap();
    assert!(!lock_status.is_any_failed());
}

#[test]
fn a_substate_with_no_live_version_is_a_skippable_lock_failure() {
    // A substate with no live version (e.g. surfaced by put_diff at propose time when an input version was
    // already spent) must be classified as a recoverable lock failure. The proposer relies on
    // ok_lock_failed() to skip such transactions instead of propagating the error, which would otherwise
    // crash consensus.
    let id = VersionedSubstateId::new(new_substate_id(0), SubstateVersion::ZERO);
    let err = SubstateStoreError::SubstateNotFound { id };
    assert!(matches!(
        err.ok_lock_failed(),
        Ok(LockFailedError::SubstateNotFound { .. })
    ));
}

#[test]
fn a_substate_with_no_live_version_is_not_fatal_to_input_resolution() {
    // prepare() treats anything that is not a not-found error as fatal and propagates it out of consensus.
    // Resolving an input whose version was already spent must stay on the recoverable side of that test so
    // the transaction aborts on its own.
    let id = VersionedSubstateId::new(new_substate_id(0), SubstateVersion::ZERO);
    assert!(SubstateStoreError::SubstateNotFound { id: id.clone() }.is_not_found_error());
    assert!(
        BlockTransactionExecutorError::SubstateStoreError(SubstateStoreError::SubstateNotFound { id })
            .is_not_found_error()
    );
}

#[test]
fn an_output_lock_for_a_destroyed_version_is_rejected() {
    // An OUTPUT lock names the version the transaction will create. A version that an earlier command in the block
    // destroyed has existed, so claiming it would UP a version that was already spent.
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    store
        .try_lock(
            tx_id(1),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Write),
            true,
        )
        .unwrap();
    store.put_diff(&write_diff(&id)).unwrap();

    let err = store
        .try_lock(
            tx_id(2),
            &RequireLockIntentRef::new(id.substate_id(), SubstateVersion::ZERO, SubstateLockType::Output),
            true,
        )
        .unwrap_err();

    assert!(matches!(
        err.ok_lock_failed().unwrap(),
        LockFailedError::SubstateExists { .. }
    ));
}

#[test]
fn a_put_diff_over_a_spent_input_is_a_skippable_lock_failure() {
    // The proposer skips a transaction whose diff no longer applies and the replica no-votes any block that
    // sequences one. Both depend on this failure classifying as a lock failure rather than a fatal store error.
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    store.put_diff(&write_diff(&id)).unwrap();

    let err = store.put_diff(&write_diff(&id)).unwrap_err();

    assert!(matches!(
        err.ok_lock_failed().unwrap(),
        LockFailedError::SubstateNotFound { .. }
    ));
}

#[test]
fn a_put_diff_upping_over_a_live_version_is_fatal() {
    // Only lock failures are deferred. A diff that UPs a version whose predecessor is still live is a broken
    // execution result, and both the proposer and the replica must propagate it.
    let (store, _tmp) = create_store();

    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);

    let mut diff = SubstateDiff::new();
    diff.up(id.substate_id().clone(), new_substate(1, id.version().next()));

    let err = store.put_diff(&diff).unwrap_err();

    assert!(matches!(
        err.ok_lock_failed().unwrap_err(),
        SubstateStoreError::ExpectedSubstateDown { .. }
    ));
}

#[test]
fn a_put_diff_that_fails_part_way_leaves_the_store_unchanged() {
    let (store, _tmp) = create_store();
    let a = add_substate(&store, 0, SubstateVersion::ZERO);
    let b = add_substate(&store, 1, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);
    store.put_diff(&write_diff(&b)).unwrap();
    let b_v1 = b.to_next_version();
    let changes = change_addresses(store.changes());
    let output_bytes = store.max_shard_output_bytes();

    // The first two DOWNs apply, one over a version the block has not touched and one over a version it created.
    // The third names a version the block already spent.
    let mut diff = SubstateDiff::new();
    diff.down(a.substate_id().clone(), a.version());
    diff.down(b_v1.substate_id().clone(), b_v1.version());
    diff.down(b.substate_id().clone(), b.version());
    let err = store.put_diff(&diff).unwrap_err();
    assert!(matches!(
        err.ok_lock_failed().unwrap(),
        LockFailedError::SubstateNotFound { .. }
    ));

    assert_eq!(change_addresses(store.changes()), changes);
    assert_eq!(store.max_shard_output_bytes(), output_bytes);
    for (id, version) in [(&a, a.version()), (&b, b_v1.version())] {
        let latest = store.get_latest_version(id.substate_id()).unwrap();
        assert_eq!(latest.version(), version);
        assert!(latest.is_up());
    }
    store.lock_assert_is_up(a.as_versioned_ref()).unwrap();
    store.lock_assert_is_up(b_v1.as_versioned_ref()).unwrap();

    // The store goes on to apply a diff over the versions the failed one would have spent
    store.put_diff(&write_diff(&a)).unwrap();
    store.put_diff(&write_diff(&b_v1)).unwrap();
}

#[test]
fn a_put_diff_whose_withdrawal_fails_restores_a_pool_it_withdrew_from() {
    let (store, _tmp) = create_store();
    let pool = add_fee_pool(&store, 100);
    let missing_pool = SubstateId::from(ValidatorFeePoolAddress::from_array([8; ObjectKey::LENGTH]));

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);
    store.put_diff(&withdraw_diff(&pool, 10)).unwrap();
    let changes = change_addresses(store.changes());

    // The first withdrawal rewrites the pool's UP in place. The second names a pool that does not exist.
    let mut diff = SubstateDiff::new();
    diff.set_once_fee_withdrawals(vec![
        ValidatorFeeWithdrawal {
            address: pool.as_validator_fee_pool_address().unwrap(),
            amount: 5,
        },
        ValidatorFeeWithdrawal {
            address: missing_pool.as_validator_fee_pool_address().unwrap(),
            amount: 5,
        },
    ]);
    let err = store.put_diff(&diff).unwrap_err();
    assert!(matches!(
        err.ok_lock_failed().unwrap(),
        LockFailedError::SubstateNotFound { .. }
    ));

    assert_eq!(change_addresses(store.changes()), changes);
    assert_eq!(fee_pool_amount(&store.get_latest_change(&pool).unwrap()), 90);
}

#[test]
fn an_input_pledged_by_two_commands_is_counted_once() {
    let (store, _tmp) = create_store();
    let a = add_substate(&store, 0, SubstateVersion::ZERO);
    let b = add_substate(&store, 1, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);
    let pledge = store.pledge_inputs([a.as_versioned_ref()], usize::MAX).unwrap();
    assert_eq!(pledge, InputPledge::Pledged);
    let one_input = store.pledge_bytes();
    assert!(one_input > 0);

    store
        .pledge_inputs([a.as_versioned_ref(), b.as_versioned_ref()], usize::MAX)
        .unwrap();
    // Both substates have values of the same size
    assert_eq!(store.pledge_bytes(), 2 * one_input);
}

#[test]
fn a_proposing_store_refuses_inputs_past_its_pledge_budget() {
    let (store, _tmp) = create_store();
    let a = add_substate(&store, 0, SubstateVersion::ZERO);
    let b = add_substate(&store, 1, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let one_input = {
        let mut store = create_pending_store::<TestStore>(&tx);
        store.pledge_inputs([a.as_versioned_ref()], usize::MAX).unwrap();
        store.pledge_bytes()
    };

    let mut store = create_pending_store::<TestStore>(&tx).with_pledge_budget(one_input);
    assert_eq!(
        store.pledge_inputs([a.as_versioned_ref()], usize::MAX).unwrap(),
        InputPledge::Pledged
    );
    assert_eq!(
        store.pledge_inputs([b.as_versioned_ref()], usize::MAX).unwrap(),
        InputPledge::BlockBudgetReached {
            total_bytes: 2 * one_input,
            max_bytes: one_input,
        }
    );
    // An input already in the block's pledge adds nothing to it
    assert_eq!(
        store.pledge_inputs([a.as_versioned_ref()], usize::MAX).unwrap(),
        InputPledge::Pledged
    );
    assert_eq!(store.pledge_bytes(), one_input);
}

#[test]
fn inputs_over_the_transaction_limit_are_not_pledged() {
    let (store, _tmp) = create_store();
    let a = add_substate(&store, 0, SubstateVersion::ZERO);
    let b = add_substate(&store, 1, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);
    store.pledge_inputs([a.as_versioned_ref()], usize::MAX).unwrap();
    let one_input = store.pledge_bytes();

    let mut store = create_pending_store::<TestStore>(&tx);
    assert_eq!(
        store
            .pledge_inputs([a.as_versioned_ref(), b.as_versioned_ref()], one_input)
            .unwrap(),
        InputPledge::TransactionTooLarge { bytes: 2 * one_input }
    );
    assert_eq!(store.pledge_bytes(), 0);
}

/// The bytes the first version of the pool [`add_fee_pool`] commits with `amount` adds to a block pledge.
fn fee_pool_pledge_bytes(pool: &SubstateId, amount: u64) -> usize {
    tari_bor::encoded_len(pool) +
        tari_bor::encoded_len(&Substate::new(
            SubstateVersion::ZERO,
            ValidatorFeePool::new(RistrettoPublicKeyBytes::default(), amount),
        ))
}

#[test]
fn a_locked_input_put_down_in_place_by_the_block_is_pledged_at_the_locked_version() {
    let (store, _tmp) = create_store();
    let pool = add_fee_pool(&store, 100);
    let locked = VersionedSubstateId::new(pool.clone(), SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);
    // The withdrawal updates the pool in place, putting the locked version DOWN
    store.put_diff(&withdraw_diff(&pool, 10)).unwrap();

    assert!(matches!(
        store.pledge_inputs([locked.as_versioned_ref()], usize::MAX),
        Err(SubstateStoreError::SubstateNotFound { .. })
    ));
    assert_eq!(store.pledge_bytes(), 0);
    assert_eq!(
        store
            .pledge_locked_inputs([locked.as_versioned_ref()], usize::MAX)
            .unwrap(),
        InputPledge::Pledged
    );
    assert_eq!(store.pledge_bytes(), fee_pool_pledge_bytes(&pool, 100));
}

#[test]
fn a_locked_input_created_and_put_down_in_place_by_the_block_is_pledged_at_the_locked_version() {
    let (store, _tmp) = create_store();
    let pool = SubstateId::from(ValidatorFeePoolAddress::from_array([9; ObjectKey::LENGTH]));
    let locked = VersionedSubstateId::new(pool.clone(), SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);
    store
        .put(SubstateChange::Up {
            id: pool.clone(),
            shard: Shard::first(),
            substate: Box::new(Substate::new(
                SubstateVersion::ZERO,
                ValidatorFeePool::new(RistrettoPublicKeyBytes::default(), 100),
            )),
        })
        .unwrap();
    store
        .put(SubstateChange::Down {
            id: locked.clone(),
            shard: Shard::first(),
        })
        .unwrap();

    assert_eq!(
        store
            .pledge_locked_inputs([locked.as_versioned_ref()], usize::MAX)
            .unwrap(),
        InputPledge::Pledged
    );
    assert_eq!(store.pledge_bytes(), fee_pool_pledge_bytes(&pool, 100));
}

#[test]
fn a_locked_input_whose_down_is_committed_is_pledged_at_the_locked_version() {
    let (store, _tmp) = create_store();
    let pool = add_fee_pool(&store, 100);
    let locked = VersionedSubstateId::new(pool.clone(), SubstateVersion::ZERO);
    let mut batch = SubstateUpdateBatch::new_unrecorded(Network::LocalNet, Epoch::zero());
    let transitions = batch.with_transition(Shard::first(), 1);
    transitions.push(SubstateTransition::Down { id: locked.clone() });
    transitions.push(SubstateTransition::Up {
        id: pool.clone(),
        version: SubstateVersion::new(1),
        substate_or_hash: SubstateValue::from(ValidatorFeePool::new(RistrettoPublicKeyBytes::default(), 90)).into(),
    });
    store
        .with_write_tx(|tx| SubstateRecord::commit_batch(tx, batch))
        .unwrap();

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);
    assert!(matches!(
        store.pledge_inputs([locked.as_versioned_ref()], usize::MAX),
        Err(SubstateStoreError::SubstateNotFound { .. })
    ));
    assert_eq!(
        store
            .pledge_locked_inputs([locked.as_versioned_ref()], usize::MAX)
            .unwrap(),
        InputPledge::Pledged
    );
    assert_eq!(store.pledge_bytes(), fee_pool_pledge_bytes(&pool, 100));

    // A version that never existed has nothing to pledge
    let missing = VersionedSubstateId::new(pool, SubstateVersion::new(2));
    assert!(matches!(
        store.pledge_locked_inputs([missing.as_versioned_ref()], usize::MAX),
        Err(SubstateStoreError::SubstateNotFound { .. })
    ));
}

#[test]
fn a_block_pledges_a_substate_at_one_version() {
    let (store, _tmp) = create_store();
    let other = add_substate(&store, 0, SubstateVersion::ZERO);
    let pool = add_fee_pool(&store, 100);
    let locked = VersionedSubstateId::new(pool.clone(), SubstateVersion::ZERO);
    let latest = locked.to_next_version();

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);
    // The withdrawal updates the pool in place, so the locked version and the latest one can both be pledged
    store.put_diff(&withdraw_diff(&pool, 10)).unwrap();

    assert_eq!(
        store
            .pledge_locked_inputs([locked.as_versioned_ref()], usize::MAX)
            .unwrap(),
        InputPledge::Pledged
    );
    let pledge_bytes = store.pledge_bytes();

    let inputs = [other.as_versioned_ref(), latest.as_versioned_ref()];
    let conflict = InputPledge::ConflictingVersion {
        substate_id: pool.clone(),
        pledged: locked.version(),
        requested: latest.version(),
    };
    assert_eq!(store.pledge_inputs(inputs, usize::MAX).unwrap(), conflict);
    assert_eq!(store.pledge_locked_inputs(inputs, usize::MAX).unwrap(), conflict);
    // Inputs too large for any block are refused as such whatever this block pledges
    assert!(matches!(
        store.pledge_inputs(inputs, 1).unwrap(),
        InputPledge::TransactionTooLarge { .. }
    ));
    assert_eq!(store.pledge_bytes(), pledge_bytes);

    // The locked version is still the one pledged, and the refused transaction's other input is not
    assert_eq!(
        store
            .pledge_locked_inputs([locked.as_versioned_ref()], usize::MAX)
            .unwrap(),
        InputPledge::Pledged
    );
    assert_eq!(store.pledge_bytes(), pledge_bytes);
    assert_eq!(
        store.pledge_inputs([other.as_versioned_ref()], usize::MAX).unwrap(),
        InputPledge::Pledged
    );
    assert!(store.pledge_bytes() > pledge_bytes);
}

/// The requirement each substate is loaded for, as a transaction declares it.
fn requirement(id: &VersionedSubstateId) -> (SubstateRequirement, SubstateVersion) {
    (SubstateRequirement::unversioned(id.substate_id().clone()), id.version())
}

#[test]
fn every_load_of_an_input_counts_toward_the_block() {
    let (store, _tmp) = create_store();
    let a = add_substate(&store, 0, SubstateVersion::ZERO);
    let b = add_substate(&store, 1, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut store = create_pending_store::<TestStore>(&tx);
    let InputLoad::Loaded(loaded) = store.load_inputs([requirement(&a)], usize::MAX).unwrap() else {
        panic!("expected the input to load");
    };
    assert_eq!(loaded.len(), 1);
    let one_input = store.input_load_bytes();
    assert!(one_input > 0);

    // Both substates have values of the same size, and a substate loaded again is counted again
    let InputLoad::Loaded(loaded) = store
        .load_inputs([requirement(&a), requirement(&b)], usize::MAX)
        .unwrap()
    else {
        panic!("expected the inputs to load");
    };
    assert_eq!(loaded.len(), 2);
    assert_eq!(store.input_load_bytes(), 3 * one_input);
}

#[test]
fn inputs_over_the_transaction_load_limit_stop_loading_and_abort() {
    let (store, _tmp) = create_store();
    let a = add_substate(&store, 0, SubstateVersion::ZERO);
    let b = add_substate(&store, 1, SubstateVersion::ZERO);
    let c = add_substate(&store, 2, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let one_input = {
        let mut store = create_pending_store::<TestStore>(&tx);
        store.load_inputs([requirement(&a)], usize::MAX).unwrap();
        store.input_load_bytes()
    };

    let mut store = create_pending_store::<TestStore>(&tx);
    let load = store
        .load_inputs([requirement(&a), requirement(&b), requirement(&c)], one_input)
        .unwrap();
    // Loading stops at the second input, which is the first past the limit, so the third is never read
    assert!(
        matches!(load, InputLoad::TransactionTooLarge { bytes } if bytes == 2 * one_input),
        "{load:?}"
    );
    // What was loaded still counts toward the block, because validators load it again to reach the same verdict
    assert_eq!(store.input_load_bytes(), 2 * one_input);
}

#[test]
fn a_budgeted_store_refuses_inputs_past_its_load_budget() {
    let (store, _tmp) = create_store();
    let a = add_substate(&store, 0, SubstateVersion::ZERO);
    let b = add_substate(&store, 1, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let one_input = {
        let mut store = create_pending_store::<TestStore>(&tx);
        store.load_inputs([requirement(&a)], usize::MAX).unwrap();
        store.input_load_bytes()
    };

    let mut store = create_pending_store::<TestStore>(&tx).with_input_load_budget(one_input);
    assert!(matches!(
        store.load_inputs([requirement(&a)], usize::MAX).unwrap(),
        InputLoad::Loaded(_)
    ));
    // Unlike a pledge, loading the same substate again is more work, so it is refused
    let load = store.load_inputs([requirement(&a)], usize::MAX).unwrap();
    assert!(
        matches!(
            load,
            InputLoad::BlockBudgetReached { total_bytes, max_bytes } if total_bytes == 2 * one_input && max_bytes == one_input
        ),
        "{load:?}"
    );
    let load = store.load_inputs([requirement(&b)], usize::MAX).unwrap();
    assert!(matches!(load, InputLoad::BlockBudgetReached { .. }), "{load:?}");
    // A refused transaction adds nothing to the block
    assert_eq!(store.input_load_bytes(), one_input);
}

#[test]
fn an_overlay_reads_its_own_writes_across_a_chain_of_diffs() {
    let (store, _tmp) = create_store();
    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let base = create_pending_store::<TestStore>(&tx);
    let mut overlay = base.overlay();

    overlay.put_diff(&write_diff(&id)).unwrap();
    let v1 = id.to_next_version();
    overlay.put_diff(&write_diff(&v1)).unwrap();
    let v2 = v1.to_next_version();

    assert_eq!(
        overlay.get_latest_version(id.substate_id()).unwrap().version(),
        v2.version()
    );
    assert_substate_eq(
        overlay.get(v2.as_versioned_ref()).unwrap(),
        new_substate(1, v2.version()),
    );
    for spent in [&id, &v1] {
        assert!(matches!(
            overlay.get(spent.as_versioned_ref()).unwrap_err(),
            SubstateStoreError::SubstateNotFound { .. }
        ));
    }
    assert_eq!(overlay.changes().len(), 4);
}

#[test]
fn an_overlay_reads_the_changes_its_base_made() {
    let (store, _tmp) = create_store();
    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut base = create_pending_store::<TestStore>(&tx);
    base.put_diff(&write_diff(&id)).unwrap();
    let v1 = id.to_next_version();

    let mut overlay = base.overlay();
    assert_eq!(
        overlay.get_latest_version(id.substate_id()).unwrap().version(),
        v1.version()
    );
    overlay.lock_assert_is_up(v1.as_versioned_ref()).unwrap();

    // A diff that spends the version the base already spent no longer applies
    let err = overlay.put_diff(&write_diff(&id)).unwrap_err();
    assert!(matches!(
        err.ok_lock_failed().unwrap(),
        LockFailedError::SubstateNotFound { .. }
    ));
    assert!(overlay.changes().is_empty());

    overlay.put_diff(&write_diff(&v1)).unwrap();
    assert_eq!(
        overlay.get_latest_version(id.substate_id()).unwrap().version(),
        v1.version().next()
    );
}

#[test]
fn an_overlay_leaves_its_base_unchanged() {
    let (store, _tmp) = create_store();
    let id = add_substate(&store, 0, SubstateVersion::ZERO);

    let tx = store.create_read_tx().unwrap();
    let mut base = create_pending_store::<TestStore>(&tx);
    let other = new_substate_id(1);
    base.put(SubstateChange::Up {
        id: other.clone(),
        shard: Shard::first(),
        substate: Box::new(new_substate(1, SubstateVersion::ZERO)),
    })
    .unwrap();
    let base_changes = change_addresses(base.changes());

    let mut overlay = base.overlay();
    overlay.put_diff(&write_diff(&id)).unwrap();
    let created = new_substate_id(2);
    overlay
        .put(SubstateChange::Up {
            id: created.clone(),
            shard: Shard::first(),
            substate: Box::new(new_substate(2, SubstateVersion::ZERO)),
        })
        .unwrap();
    drop(overlay);

    assert_eq!(change_addresses(base.changes()), base_changes);
    assert_eq!(
        base.get_latest_version(id.substate_id()).unwrap().version(),
        id.version()
    );
    assert_substate_eq(base.get(id.as_versioned_ref()).unwrap(), new_substate(0, id.version()));
    assert!(!base.exists(&created).unwrap());
    assert_eq!(base.max_shard_output_bytes(), 0);
}

#[test]
fn an_overlay_withdraws_in_place_from_a_pool_its_base_changed() {
    // The base and the overlay together must end where the base alone would after both diffs
    let (store, _tmp) = create_store();
    let pool = add_fee_pool(&store, 100);

    let tx = store.create_read_tx().unwrap();
    let mut serial = create_pending_store::<TestStore>(&tx);
    serial.put_diff(&withdraw_diff(&pool, 10)).unwrap();
    serial.put_diff(&withdraw_diff(&pool, 5)).unwrap();

    let mut base = create_pending_store::<TestStore>(&tx);
    base.put_diff(&withdraw_diff(&pool, 10)).unwrap();
    let mut overlay = base.overlay();
    overlay.put_diff(&withdraw_diff(&pool, 5)).unwrap();

    let expected = serial.get_latest_change(&pool).unwrap();
    let speculated = overlay.get_latest_change(&pool).unwrap();
    assert_eq!(speculated.to_substate_address(), expected.to_substate_address());
    assert_eq!(fee_pool_amount(&speculated), fee_pool_amount(&expected));
    assert_eq!(fee_pool_amount(&speculated), 85);
    assert_eq!(fee_pool_amount(&base.get_latest_change(&pool).unwrap()), 90);
}

#[test]
fn overlays_of_one_base_run_on_separate_threads() {
    fn assert_sync<T: Sync>() {}
    fn assert_send_sync<T: Send + Sync>() {}
    type ReadTx<'a> = <TestStore as StateStore>::ReadTransaction<'a>;
    assert_sync::<PendingSubstateStore<'_, ReadTx<'_>>>();
    assert_send_sync::<SubstateOverlay<'_, '_, ReadTx<'_>>>();

    let (store, _tmp) = create_store();
    let ids = (0..4u8)
        .map(|seed| add_substate(&store, seed, SubstateVersion::ZERO))
        .collect::<Vec<_>>();

    let tx = store.create_read_tx().unwrap();
    let base = create_pending_store::<TestStore>(&tx);
    let changes = std::thread::scope(|scope| {
        let handles = ids
            .iter()
            .map(|id| {
                let base = &base;
                scope.spawn(move || {
                    let mut overlay = base.overlay();
                    overlay.put_diff(&write_diff(id)).unwrap();
                    overlay.changes().clone()
                })
            })
            .collect::<Vec<_>>();
        handles.into_iter().map(|h| h.join().unwrap()).collect::<Vec<_>>()
    });

    assert!(changes.iter().all(|c| c.len() == 2));
    assert!(base.changes().is_empty());
}

/// The diff of a transaction that takes `id` as a WRITE input: it spends the locked version and creates the next.
fn write_diff(id: &VersionedSubstateId) -> SubstateDiff {
    let mut diff = SubstateDiff::new();
    diff.down(id.substate_id().clone(), id.version());
    diff.up(id.substate_id().clone(), new_substate(1, id.version().next()));
    diff
}

fn add_substate(store: &TestStore, seed: u8, version: SubstateVersion) -> VersionedSubstateId {
    let id = new_substate_id(seed);
    let value = new_substate_value(seed);
    let mut batch = SubstateUpdateBatch::new_unrecorded(Network::LocalNet, Epoch::zero());
    batch.with_transition(Shard::first(), 0).push(SubstateTransition::Up {
        id: id.clone(),
        version,
        substate_or_hash: value.into(),
    });

    store
        .with_write_tx(|tx| SubstateRecord::commit_batch(tx, batch))
        .unwrap();

    VersionedSubstateId::new(id, version)
}

fn add_fee_pool(store: &TestStore, amount: u64) -> SubstateId {
    let id = SubstateId::from(ValidatorFeePoolAddress::from_array([9; ObjectKey::LENGTH]));
    let mut batch = SubstateUpdateBatch::new_unrecorded(Network::LocalNet, Epoch::zero());
    batch.with_transition(Shard::first(), 0).push(SubstateTransition::Up {
        id: id.clone(),
        version: SubstateVersion::ZERO,
        substate_or_hash: SubstateValue::from(ValidatorFeePool::new(RistrettoPublicKeyBytes::default(), amount)).into(),
    });
    store
        .with_write_tx(|tx| SubstateRecord::commit_batch(tx, batch))
        .unwrap();
    id
}

fn withdraw_diff(pool: &SubstateId, amount: u64) -> SubstateDiff {
    let mut diff = SubstateDiff::new();
    diff.set_once_fee_withdrawals(vec![ValidatorFeeWithdrawal {
        address: pool.as_validator_fee_pool_address().unwrap(),
        amount,
    }]);
    diff
}

fn change_addresses(changes: &[SubstateChange]) -> Vec<(SubstateAddress, bool)> {
    changes.iter().map(|c| (c.to_substate_address(), c.is_up())).collect()
}

fn fee_pool_amount(change: &SubstateChange) -> u64 {
    change
        .up_substate()
        .unwrap()
        .substate_value()
        .as_validator_fee_pool()
        .unwrap()
        .amount()
}

fn create_store() -> (TestStore, TempDir) {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = RocksDbStateStore::open(&temp_dir, DatabaseOptions::default().with_debugging_data(true)).unwrap();
    store
        .with_write_tx(|tx| {
            let zero = Block::zero_block(Network::LocalNet, NumPreshards::P256);
            zero.justify().save(tx)?;
            zero.insert(tx)
        })
        .unwrap();
    (store, temp_dir)
}

fn create_pending_store<'a, 'tx, TStore: StateStore>(
    tx: &'a TStore::ReadTransaction<'tx>,
) -> PendingSubstateStore<'a, TStore::ReadTransaction<'tx>> {
    PendingSubstateStore::init(
        tx,
        LeafBlock {
            block_id: BlockId::zero(),
            height: NodeHeight::zero(),
            epoch: Epoch::zero(),
            shard_group: ShardGroup::all_shards(TEST_NUM_PRESHARDS),
        },
        TEST_NUM_PRESHARDS,
    )
    .unwrap()
}

fn new_substate_id(seed: u8) -> SubstateId {
    ComponentAddress::from_array([seed; ObjectKey::LENGTH]).into()
}

fn new_substate(seed: u8, version: SubstateVersion) -> Substate {
    Substate::new(version, new_substate_value(seed))
}

fn new_substate_value(seed: u8) -> SubstateValue {
    Component {
        header: ComponentHeader {
            template_address: Default::default(),
            owner_rule: SubstateOwnerRule::None,
            access_rules: Default::default(),
            entity_id: [seed; EntityId::LENGTH].into(),
            upgrade_rule: Default::default(),
            rules_updater: None,
        },
        body: ComponentBody {
            state: tari_bor::Value::Null,
        },
    }
    .into()
}

fn tx_id(seed: u8) -> tari_ootle_transaction::TransactionId {
    [seed; tari_ootle_transaction::TransactionId::byte_size()].into()
}

fn assert_substate_eq(a: Substate, b: Substate) {
    assert_eq!(a.version(), b.version());
    assert_eq!(
        a.substate_value().as_component().unwrap().entity_id(),
        b.substate_value().as_component().unwrap().entity_id()
    );
}
