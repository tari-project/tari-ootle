//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use log::*;
use tari_consensus_types::{BlockId, Decision};
use tari_ootle_common_types::{Epoch, committee::CommitteeInfo};
use tari_ootle_storage::{
    StateStore,
    consensus_models::{TransactionPool, TransactionRecord},
};
use tari_ootle_transaction::{Transaction, TransactionId};
use tokio::sync::mpsc;

use crate::{
    hotstuff::error::HotStuffError,
    tracing::TraceTimer,
    traits::{BlockTransactionValidator, ConsensusSpec},
};

const LOG_TARGET: &str = "tari::ootle::consensus::hotstuff::on_receive_new_transaction";

/// Where a transaction entered consensus from, which determines how much validation it still requires.
enum TransactionSource {
    /// Received from our own mempool, where it has already passed full validation.
    OwnMempool,
    /// Loaded from our own transaction store during pool repair, having previously passed full validation.
    Resequenced,
    /// Requested from a peer as a missing transaction; not yet validated locally.
    Requested,
}

pub struct OnReceiveNewTransaction<TConsensusSpec: ConsensusSpec> {
    store: TConsensusSpec::StateStore,
    transaction_pool: TransactionPool<TConsensusSpec::StateStore>,
    validator: TConsensusSpec::TransactionValidator,
    tx_missing_transactions: mpsc::UnboundedSender<Vec<TransactionId>>,
}

impl<TConsensusSpec> OnReceiveNewTransaction<TConsensusSpec>
where TConsensusSpec: ConsensusSpec
{
    pub fn new(
        store: TConsensusSpec::StateStore,
        transaction_pool: TransactionPool<TConsensusSpec::StateStore>,
        validator: TConsensusSpec::TransactionValidator,
        tx_missing_transactions: mpsc::UnboundedSender<Vec<TransactionId>>,
    ) -> Self {
        Self {
            store,
            transaction_pool,
            validator,
            tx_missing_transactions,
        }
    }

    pub async fn process_requested(
        &mut self,
        current_epoch: Epoch,
        from: TConsensusSpec::Addr,
        block_id: BlockId,
        transactions: Vec<Transaction>,
        local_committee_info: &CommitteeInfo,
    ) -> Result<(), HotStuffError> {
        let _timer = TraceTimer::debug(LOG_TARGET, "OnReceiveRequestedTransactions");
        info!(target: LOG_TARGET, "Received {} requested transaction(s) for block {} from {:?}", transactions.len(), block_id, from);
        self.store.with_write_tx(|tx| {
            let recs = TransactionRecord::get_any_or_build(&**tx, transactions)?;
            let mut batch = Vec::with_capacity(recs.len());
            debug!(target: LOG_TARGET, "Processing {} requested transactions", recs.len());
            for transaction in recs {
                if let Some(validate_data) = self.validate_new_transaction(
                    tx,
                    current_epoch,
                    transaction,
                    local_committee_info,
                    TransactionSource::Requested,
                )? {
                    debug!(
                        target: LOG_TARGET,
                        "Transaction {} must sequence: {}.",
                        validate_data.transaction.id(),
                        validate_data.must_sequence
                    );
                    batch.push(validate_data);
                }
            }
            debug!(target: LOG_TARGET, "🎱 Adding {} transactions to pool", batch.len());

            self.transaction_pool.insert_new_batched(
                tx,
                local_committee_info.num_preshards(),
                local_committee_info.num_committees(),
                batch
                    .iter()
                    .filter(|data| data.must_sequence)
                    .map(|data| (&data.transaction, data.decision, true)),
            )?;

            // TODO: Could this cause a race-condition? Transaction could be proposed as LocalPrepare before the
            // unparked block is processed (however, if there's a parked block it's probably not our turn to
            // propose). Ideally we remove this channel because it's a work around
            self.tx_missing_transactions
                .send(batch.iter().map(|data| *data.transaction.id()).collect())
                .map_err(|_| HotStuffError::InternalChannelClosed {
                    context: "process_requested",
                })?;
            Ok(())
        })
    }

    pub fn try_sequence_transaction(
        &mut self,
        current_epoch: Epoch,
        transaction: TransactionRecord,
        local_committee_info: &CommitteeInfo,
    ) -> Result<Option<TransactionRecord>, HotStuffError> {
        self.store.with_write_tx(|tx| {
            let Some(validate_data) = self.validate_new_transaction(
                tx,
                current_epoch,
                transaction,
                local_committee_info,
                TransactionSource::OwnMempool,
            )?
            else {
                return Ok(None);
            };
            let NewTransactionValidation {
                transaction,
                decision,
                must_sequence,
            } = validate_data;

            debug!(
                target: LOG_TARGET,
                "Transaction {} must sequence: {}.",
                transaction.id(),
                must_sequence
            );

            if must_sequence {
                self.add_to_pool(tx, &transaction, decision, local_committee_info, true)?;
            }
            Ok(Some(transaction))
        })
    }

    /// Rebuilds pool records for transactions this node already holds but that are absent from the
    /// transaction pool.
    ///
    /// The pool holds derived per-transaction consensus state and is dropped independently of the
    /// transaction records - a state sync clears it wholesale. A proposal for a transaction whose
    /// record we still hold but whose pool record is gone is unvotable (`TransactionNotInPool`), and
    /// the missing-transaction request path cannot repair it because it only replaces absent records.
    ///
    /// A rebuilt record enters at the `New` pool stage and is inserted ready, so callers must
    /// pass only ids whose command in the block being validated is one the `New` stage serves. An id
    /// carrying a later command gains nothing here - the stage check rejects it either way - and the
    /// ready record would be proposed, putting a stale-stage command in every block this node leads.
    ///
    /// An id this node holds as finalized with an abort is offered too. A proposal that sequences a
    /// previously aborted id must be votable on every node whatever its local records remember, and
    /// a node whose records of the abort are gone sequences it like any new transaction. Safety comes
    /// from [`Self::validate_new_transaction`], which refuses to sequence an id that has already
    /// committed - by its finalized decision or by its receipt existing in state - and gives an
    /// aborted id a fresh lifecycle, so this can never resurrect a committed transaction.
    ///
    /// Returns the number of transactions put back in the pool.
    pub fn resequence_known_transactions<I: IntoIterator<Item = TransactionId>>(
        &self,
        tx: &mut <<TConsensusSpec as ConsensusSpec>::StateStore as StateStore>::WriteTransaction<'_>,
        current_epoch: Epoch,
        transaction_ids: I,
        local_committee_info: &CommitteeInfo,
    ) -> Result<usize, HotStuffError> {
        let mut unpooled = Vec::new();
        for id in transaction_ids {
            // Cheap membership check first: on the hot path almost every id is already pooled, and
            // this avoids loading its record to find that out.
            if self.transaction_pool.exists(&**tx, &id)? {
                continue;
            }
            unpooled.push(id);
        }
        if unpooled.is_empty() {
            return Ok(0);
        }

        let (recs, _) = TransactionRecord::get_any(&**tx, unpooled.iter())?;
        let mut batch = Vec::with_capacity(recs.len());
        for rec in recs {
            // A record is only ever persisted by `validate_new_transaction` below, after it has passed
            // full validation, so reading one back needs the epoch rules re-checked and nothing more.
            if let Some(validate_data) = self.validate_new_transaction(
                tx,
                current_epoch,
                rec,
                local_committee_info,
                TransactionSource::Resequenced,
            )? {
                batch.push(validate_data);
            }
        }

        if batch.is_empty() {
            return Ok(0);
        }

        let num_sequenced = batch.len();
        info!(
            target: LOG_TARGET,
            "🎱 Re-sequencing {num_sequenced} known transaction(s) that are missing from the pool",
        );
        self.transaction_pool.insert_new_batched(
            tx,
            local_committee_info.num_preshards(),
            local_committee_info.num_committees(),
            batch.iter().map(|data| (&data.transaction, data.decision, true)),
        )?;

        Ok(num_sequenced)
    }

    fn validate_new_transaction(
        &self,
        tx: &mut <<TConsensusSpec as ConsensusSpec>::StateStore as StateStore>::WriteTransaction<'_>,
        current_epoch: Epoch,
        rec: TransactionRecord,
        local_committee_info: &CommitteeInfo,
        source: TransactionSource,
    ) -> Result<Option<NewTransactionValidation>, HotStuffError> {
        validate_new_transaction_with(
            &self.transaction_pool,
            &self.validator,
            tx,
            current_epoch,
            rec,
            local_committee_info,
            source,
        )
    }

    fn add_to_pool(
        &self,
        tx: &mut <TConsensusSpec::StateStore as StateStore>::WriteTransaction<'_>,
        transaction: &TransactionRecord,
        decision: Decision,
        local_committee_info: &CommitteeInfo,
        is_ready: bool,
    ) -> Result<(), HotStuffError> {
        info!(
            target: LOG_TARGET,
            "🔥 Adding transaction {} {} ({} input(s)) to pool. Is ready: {}",
            transaction.id(),
            decision,
            transaction.transaction().inputs().len(),
            is_ready
        );
        self.transaction_pool.insert_new(
            tx,
            *transaction.id(),
            decision,
            &transaction.to_initial_evidence(
                local_committee_info.num_preshards(),
                local_committee_info.num_committees(),
            ),
            is_ready,
            transaction.transaction().is_global(),
            transaction.transaction().max_epoch(),
            transaction.transaction().calculate_transaction_weight().as_u64(),
        )?;
        Ok(())
    }
}

fn validate_new_transaction_with<TStore, TValidator>(
    transaction_pool: &TransactionPool<TStore>,
    validator: &TValidator,
    tx: &mut TStore::WriteTransaction<'_>,
    current_epoch: Epoch,
    rec: TransactionRecord,
    local_committee_info: &CommitteeInfo,
    source: TransactionSource,
) -> Result<Option<NewTransactionValidation>, HotStuffError>
where
    TStore: StateStore,
    TValidator: BlockTransactionValidator,
{
    if transaction_pool.exists(&**tx, rec.id())? {
        return Ok(None);
    }

    // Consensus refuses to re-sequence an id only once it has committed: a commit consumes the id
    // permanently (its effects, including fee payment, are in state). An abort is a circumstance,
    // not a verdict — it commits nothing, so the same transaction may be sequenced again and
    // either commit under current conditions or abort again. Deciding this on the commit decision
    // rather than on finalization keeps the outcome identical on every node regardless of what
    // its local records remember, so a proposal containing a previously-aborted id can never
    // split votes.
    let was_aborted = match TransactionRecord::get_finalized_decision(&**tx, rec.id())? {
        Some(decision) if decision.is_commit() => {
            warn!(
                target: LOG_TARGET, "Transaction {} is already committed. Consensus will ignore it.", rec.id()
            );
            return Ok(None);
        },
        Some(_) => true,
        None => false,
    };

    // The local records are only a cache: the receipt's existence in synced state proves the id
    // has committed even when this node's records no longer (or never) knew it — freshly synced
    // nodes included. The receipt's shard group is always involved because the receipt is a
    // known output of every transaction; shard groups that do not host it never observe the
    // receipt and rely on the receipt's home group refusing the replay.
    if TransactionRecord::receipt_exists(&**tx, rec.id())? {
        warn!(
            target: LOG_TARGET,
            "Transaction {} has a receipt in state and has therefore already committed. Consensus will ignore it.",
            rec.id()
        );
        return Ok(None);
    }

    // Mempool-originated and locally stored transactions have already passed full validation; their structural
    // properties are immutable, so only the epoch-dependent rules are re-checked. Peer-requested transactions have
    // not been validated locally and are validated in full.
    let result = match source {
        TransactionSource::OwnMempool | TransactionSource::Resequenced => {
            validator.validate_epoch(current_epoch, rec.transaction())
        },
        TransactionSource::Requested => validator.validate_full(current_epoch, rec.transaction()),
    };

    if let Err(err) = result {
        warn!(
            target: LOG_TARGET,
            "Transaction {} failed validation and will be ignored: {}", rec.id(), err
        );
        return Ok(None);
    }

    let is_involved_in_inputs_or_all_foreign_inputs = rec.is_involved_in_inputs(local_committee_info) ||
        rec.has_all_foreign_input_pledges(&**tx, local_committee_info)?;

    if !is_involved_in_inputs_or_all_foreign_inputs {
        if matches!(source, TransactionSource::Resequenced) {
            // Pool repair only rebuilds pool entries for local New-stage commands (`must_sequence`). On an output-only
            // shard group, transactions sequence only upon receiving a LocalAccept foreign proposal, so skip them
            // during pool repair without disturbing any finalized abort bookkeeping.
            return Ok(None);
        }
        debug!(
            target: LOG_TARGET,
            "Transaction {} has no local inputs or all foreign inputs. Will sequence once we have received the LocalAccept foreign proposal.",
            rec.id()
        );
    }

    if was_aborted {
        info!(
            target: LOG_TARGET,
            "🔄 Transaction {} was previously finalized as aborted. Removing the previous attempt and \
             sequencing it again.",
            rec.id()
        );
        // The aborted attempt's bookkeeping must not survive into the new lifecycle,
        // otherwise the stale execution could be returned as this id's finalized result
        // after the new attempt finalizes.
        TransactionRecord::remove_finalized(tx, rec.id())?;
    }

    rec.save(tx)?;

    Ok(Some(NewTransactionValidation {
        transaction: rec,
        decision: Decision::Commit,
        // If we dont have the required data, dont add to pool yet. We will add it once we have processed the
        // LocalAccept foreign proposal
        must_sequence: is_involved_in_inputs_or_all_foreign_inputs,
    }))
}

struct NewTransactionValidation {
    pub transaction: TransactionRecord,
    pub decision: Decision,
    pub must_sequence: bool,
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use tari_common_types::types::PrivateKey;
    use tari_consensus_types::LeafBlock;
    use tari_engine_types::{
        commit_result::{AbortReason, RejectReason},
        component::{Component, ComponentBody, ComponentHeader},
        substate::{SubstateId, SubstateValue},
    };
    use tari_ootle_common_types::{
        InputDeclaration,
        NodeHeight,
        NumPreshards,
        ShardGroup,
        SubstateVersion,
        VersionedSubstateId,
        VotePower,
        shard::Shard,
    };
    use tari_ootle_storage::{
        EpochCleanupStep,
        StateStoreReadTransaction,
        StateStoreWriteTransaction,
        StorageError,
        consensus_models::{
            Evidence,
            SubstateRecord,
            SubstateTransition,
            SubstateUpdateBatch,
            TransactionExecution,
            TransactionPoolRecord,
        },
    };
    use tari_ootle_transaction::Network;
    use tari_state_store_rocksdb::{DatabaseOptions, RocksDbStateStore};
    use tari_template_lib_types::{
        ComponentAddress,
        EntityId,
        ObjectKey,
        SubstateOwnerRule,
        TransactionReceiptAddress,
    };

    use super::*;

    const NUM_PRESHARDS: NumPreshards = NumPreshards::P256;

    type TestStore = RocksDbStateStore<String>;

    #[derive(Debug, thiserror::Error)]
    #[error("validation rejected transaction")]
    struct ValidationRejected;

    #[derive(Default)]
    struct ToggleValidator {
        reject_epoch: AtomicBool,
        reject_full: AtomicBool,
    }

    impl BlockTransactionValidator for ToggleValidator {
        type Error = ValidationRejected;

        fn validate_full(&self, _current_epoch: Epoch, _transaction: &Transaction) -> Result<(), Self::Error> {
            if self.reject_full.load(Ordering::SeqCst) {
                return Err(ValidationRejected);
            }
            Ok(())
        }

        fn validate_epoch(&self, _current_epoch: Epoch, _transaction: &Transaction) -> Result<(), Self::Error> {
            if self.reject_epoch.load(Ordering::SeqCst) {
                return Err(ValidationRejected);
            }
            Ok(())
        }
    }

    fn single_committee() -> CommitteeInfo {
        CommitteeInfo::new(
            NUM_PRESHARDS,
            1,
            1,
            ShardGroup::all_shards(NUM_PRESHARDS),
            Epoch(1),
            VotePower::of(1),
        )
    }

    fn two_committees() -> (CommitteeInfo, CommitteeInfo) {
        let sg0 = ShardGroup::new(Shard::first(), Shard::from(128));
        let sg1 = ShardGroup::new(Shard::from(129), NUM_PRESHARDS.as_u32().into());
        let c0 = CommitteeInfo::new(NUM_PRESHARDS, 1, 2, sg0, Epoch(1), VotePower::of(1));
        let c1 = CommitteeInfo::new(NUM_PRESHARDS, 1, 2, sg1, Epoch(1), VotePower::of(1));
        (c0, c1)
    }

    fn component_in(shard_group: ShardGroup) -> SubstateId {
        (0x20..=u8::MAX)
            .map(|seed| SubstateId::from(ComponentAddress::from_array([seed; ObjectKey::LENGTH])))
            .find(|id| {
                let shard = VersionedSubstateId::new(id.clone(), SubstateVersion::ZERO).to_shard(NUM_PRESHARDS);
                shard_group.contains(&shard)
            })
            .expect("seed in shard group")
    }

    fn dummy_substate_value() -> SubstateValue {
        Component {
            header: ComponentHeader {
                template_address: Default::default(),
                owner_rule: SubstateOwnerRule::None,
                access_rules: Default::default(),
                entity_id: EntityId::default(),
                upgrade_rule: Default::default(),
                rules_updater: None,
            },
            body: ComponentBody {
                state: tari_bor::Value::Null,
            },
        }
        .into()
    }

    fn build_tx_with_input(seed: u64, input: SubstateId) -> TransactionRecord {
        let tx = Transaction::builder_localnet(Epoch(1))
            .add_input(InputDeclaration::write(input))
            .build_and_seal(&PrivateKey::from(seed));
        TransactionRecord::new(tx)
    }

    fn store_finalized_abort(store: &TestStore, rec: &TransactionRecord, epoch: Epoch) {
        let pool_rec = TransactionPoolRecord::new_from_transaction(rec.transaction(), Evidence::empty());
        let leaf = LeafBlock {
            block_id: BlockId::new([7u8; 32]),
            height: NodeHeight(2),
            epoch,
            shard_group: ShardGroup::all_shards(NUM_PRESHARDS),
        };
        store
            .with_write_tx(|tx| {
                rec.save(tx)?;
                let reason = AbortReason::ExecutionFailure;
                TransactionExecution::abort(rec.id(), RejectReason::Abort { reason })
                    .for_block(leaf, *rec.id())
                    .insert_if_required(tx)?;
                TransactionRecord::finalize_all(tx, epoch, [(&pool_rec, None)])?;
                Ok::<_, StorageError>(())
            })
            .unwrap();
    }

    fn test_db_options() -> DatabaseOptions {
        DatabaseOptions::default().with_epoch_history_length(1)
    }

    #[test]
    fn rejected_validation_preserves_finalized_abort_bookkeeping() {
        let tmp = tempfile::tempdir().unwrap();
        let store = TestStore::open(tmp.path(), test_db_options()).unwrap();
        let pool = TransactionPool::<TestStore>::new();
        let committee = single_committee();
        let rec = build_tx_with_input(1, component_in(committee.shard_group()));
        let expected_abort = Decision::Abort(AbortReason::ExecutionFailure);

        store_finalized_abort(&store, &rec, Epoch(1));

        let validator = ToggleValidator {
            reject_epoch: AtomicBool::new(true),
            reject_full: AtomicBool::new(true),
        };

        for source in [
            TransactionSource::OwnMempool,
            TransactionSource::Resequenced,
            TransactionSource::Requested,
        ] {
            let res = store
                .with_write_tx(|tx| {
                    validate_new_transaction_with(&pool, &validator, tx, Epoch(2), rec.clone(), &committee, source)
                })
                .unwrap();
            assert!(res.is_none());
        }

        store
            .with_read_tx(|tx| {
                assert!(TransactionRecord::is_record_finalized(tx, rec.id())?);
                assert_eq!(
                    TransactionRecord::get_finalized_decision(tx, rec.id())?,
                    Some(expected_abort)
                );
                Ok::<_, StorageError>(())
            })
            .unwrap();

        // Epoch GC must still prune the finalized abort record once Epoch(1) ages past `epoch_history_length`.
        let pruned = store
            .with_write_tx(|tx| tx.epoch_cleanup_step(Epoch(2), EpochCleanupStep::FinalizedTransactions, 100))
            .unwrap();
        assert_eq!(pruned, 1);
        store
            .with_read_tx(|tx| {
                assert!(!TransactionRecord::exists(tx, rec.id())?);
                Ok::<_, StorageError>(())
            })
            .unwrap();
    }

    #[test]
    fn receipt_in_state_preserves_local_abort_bookkeeping_and_refuses_replay() {
        let tmp = tempfile::tempdir().unwrap();
        let store = TestStore::open(tmp.path(), DatabaseOptions::default()).unwrap();
        let pool = TransactionPool::<TestStore>::new();
        let validator = ToggleValidator::default();
        let committee = single_committee();
        let rec = build_tx_with_input(2, component_in(committee.shard_group()));

        store_finalized_abort(&store, &rec, Epoch(1));

        // Simulate a later commit synced via state sync while local abort bookkeeping is still present.
        let receipt_id = SubstateId::TransactionReceipt(TransactionReceiptAddress::from(*rec.id()));
        let shard = VersionedSubstateId::new(receipt_id.clone(), SubstateVersion::ZERO).to_shard(NUM_PRESHARDS);
        let mut batch = SubstateUpdateBatch::new(Network::LocalNet, Epoch(1));
        batch.with_transition(shard, 0).push(SubstateTransition::Up {
            id: receipt_id,
            version: SubstateVersion::ZERO,
            substate_or_hash: dummy_substate_value().into(),
        });
        store
            .with_write_tx(|tx| SubstateRecord::commit_batch(tx, batch))
            .unwrap();

        for source in [
            TransactionSource::OwnMempool,
            TransactionSource::Resequenced,
            TransactionSource::Requested,
        ] {
            let res = store
                .with_write_tx(|tx| {
                    validate_new_transaction_with(&pool, &validator, tx, Epoch(2), rec.clone(), &committee, source)
                })
                .unwrap();
            assert!(res.is_none());
        }

        store
            .with_read_tx(|tx| {
                assert!(TransactionRecord::is_record_finalized(tx, rec.id())?);
                assert_eq!(
                    TransactionRecord::get_finalized_decision(tx, rec.id())?,
                    Some(Decision::Abort(AbortReason::ExecutionFailure))
                );
                Ok::<_, StorageError>(())
            })
            .unwrap();
    }

    #[test]
    fn resequenced_output_only_abort_preserves_bookkeeping_for_epoch_gc() {
        let tmp = tempfile::tempdir().unwrap();
        let store = TestStore::open(tmp.path(), test_db_options()).unwrap();
        let pool = TransactionPool::<TestStore>::new();
        let validator = ToggleValidator::default();
        let (input_committee, output_only_committee) = two_committees();
        let aborted_out = build_tx_with_input(3, component_in(input_committee.shard_group()));

        store_finalized_abort(&store, &aborted_out, Epoch(1));

        let res = store
            .with_write_tx(|tx| {
                validate_new_transaction_with(
                    &pool,
                    &validator,
                    tx,
                    Epoch(2),
                    aborted_out.clone(),
                    &output_only_committee,
                    TransactionSource::Resequenced,
                )
            })
            .unwrap();
        assert!(res.is_none());

        store
            .with_read_tx(|tx| {
                assert!(TransactionRecord::is_record_finalized(tx, aborted_out.id())?);
                Ok::<_, StorageError>(())
            })
            .unwrap();

        let pruned = store
            .with_write_tx(|tx| tx.epoch_cleanup_step(Epoch(2), EpochCleanupStep::FinalizedTransactions, 100))
            .unwrap();
        assert_eq!(pruned, 1);
        store
            .with_read_tx(|tx| {
                assert!(!TransactionRecord::exists(tx, aborted_out.id())?);
                Ok::<_, StorageError>(())
            })
            .unwrap();
    }

    #[test]
    fn accepted_resubmission_clears_finalized_abort_and_respects_source_validation_tier() {
        let tmp = tempfile::tempdir().unwrap();
        let store = TestStore::open(tmp.path(), test_db_options()).unwrap();
        let pool = TransactionPool::<TestStore>::new();
        let (input_committee, output_only_committee) = two_committees();
        let input_id = component_in(input_committee.shard_group());
        let rec1 = build_tx_with_input(10, input_id.clone());
        let rec2 = build_tx_with_input(11, input_id);
        let expected_abort = Decision::Abort(AbortReason::ExecutionFailure);

        store_finalized_abort(&store, &rec1, Epoch(1));
        store_finalized_abort(&store, &rec2, Epoch(1));

        // Epoch validation passes, full validation rejects: `Requested` must reject and preserve abort bookkeeping,
        // while `OwnMempool` and `Resequenced` accept and clear it without re-running structural checks.
        let validator = ToggleValidator {
            reject_epoch: AtomicBool::new(false),
            reject_full: AtomicBool::new(true),
        };

        let req_res = store
            .with_write_tx(|tx| {
                validate_new_transaction_with(
                    &pool,
                    &validator,
                    tx,
                    Epoch(2),
                    rec1.clone(),
                    &input_committee,
                    TransactionSource::Requested,
                )
            })
            .unwrap();
        assert!(req_res.is_none());
        store
            .with_read_tx(|tx| {
                assert!(TransactionRecord::is_record_finalized(tx, rec1.id())?);
                assert_eq!(
                    TransactionRecord::get_finalized_decision(tx, rec1.id())?,
                    Some(expected_abort)
                );
                Ok::<_, StorageError>(())
            })
            .unwrap();

        let mem_res = store
            .with_write_tx(|tx| {
                validate_new_transaction_with(
                    &pool,
                    &validator,
                    tx,
                    Epoch(2),
                    rec1.clone(),
                    &input_committee,
                    TransactionSource::OwnMempool,
                )
            })
            .unwrap()
            .expect("OwnMempool accepted");
        assert!(mem_res.must_sequence);

        let reseq_res = store
            .with_write_tx(|tx| {
                validate_new_transaction_with(
                    &pool,
                    &validator,
                    tx,
                    Epoch(2),
                    rec2.clone(),
                    &input_committee,
                    TransactionSource::Resequenced,
                )
            })
            .unwrap()
            .expect("Resequenced accepted");
        assert!(reseq_res.must_sequence);

        let pruned = store
            .with_write_tx(|tx| tx.epoch_cleanup_step(Epoch(2), EpochCleanupStep::FinalizedTransactions, 100))
            .unwrap();
        assert_eq!(pruned, 0);

        store
            .with_read_tx(|tx| {
                for rec in [&rec1, &rec2] {
                    assert!(!TransactionRecord::is_record_finalized(tx, rec.id())?);
                    assert_eq!(TransactionRecord::get_finalized_decision(tx, rec.id())?, None);
                    assert!(TransactionRecord::exists(tx, rec.id())?);
                }
                Ok::<_, StorageError>(())
            })
            .unwrap();

        // On an output-only committee, `OwnMempool` and `Requested` still return `must_sequence = false` and clear the
        // finalized abort marker when validation succeeds.
        let accepting = ToggleValidator::default();
        for source in [TransactionSource::OwnMempool, TransactionSource::Requested] {
            store_finalized_abort(&store, &rec1, Epoch(1));
            let out_res = store
                .with_write_tx(|tx| {
                    validate_new_transaction_with(
                        &pool,
                        &accepting,
                        tx,
                        Epoch(2),
                        rec1.clone(),
                        &output_only_committee,
                        source,
                    )
                })
                .unwrap()
                .expect("output-only resubmission accepted");
            assert!(!out_res.must_sequence);
            store
                .with_read_tx(|tx| {
                    assert!(!TransactionRecord::is_record_finalized(tx, rec1.id())?);
                    assert_eq!(TransactionRecord::get_finalized_decision(tx, rec1.id())?, None);
                    Ok::<_, StorageError>(())
                })
                .unwrap();
        }
    }
}
