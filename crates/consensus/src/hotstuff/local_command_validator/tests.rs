//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! Each test proposes one transaction command that differs from what an honest proposer sends in a single way, and
//! asserts the reason a replica gives for refusing it.

use std::{
    collections::HashMap,
    num::NonZeroU64,
    sync::{Arc, Mutex},
    time::Duration,
};

use tari_common_types::types::PrivateKey;
use tari_consensus_types::{Decision, PcId, ProposalCertificate, ShardGroupAccumulatedData};
use tari_crypto::{ristretto::RistrettoPublicKey, tari_utilities::epoch_time::EpochTime};
use tari_engine_types::{
    ValidatorFeePool,
    ValidatorFeeWithdrawal,
    commit_result::{AbortReason, ExecuteResult, FeeIntentFallback, FinalizeResult, RejectReason, TransactionResult},
    component::{Component, ComponentBody, ComponentHeader},
    creation_check::CreationCheck,
    fees::{FeeBreakdown, FeeReceipt, FeeSource},
    substate::{Substate, SubstateDiff, SubstateId, SubstateValue},
    transaction_receipt::{FinalizeOutcome, TransactionReceipt},
};
use tari_ootle_common_types::{
    Epoch,
    ExtraData,
    LockIntent,
    NodeHeight,
    NumPreshards,
    ProtocolVersion,
    ShardGroup,
    SubstateLockType,
    SubstateRequirement,
    SubstateVersion,
    VersionedSubstateId,
    VotePower,
    committee::CommitteeInfo,
    derive_fee_pool_address,
    hashing::hash_execution_outcome,
};
use tari_ootle_storage::{
    EpochCleanupStep,
    StateStore,
    StateStoreReadTransaction,
    StateStoreWriteTransaction,
    StorageError,
    consensus_models::{
        Block,
        BlockCommands,
        BlockHeader,
        BlockTransactionExecution,
        Command,
        Evidence,
        InvalidEvidenceReason,
        LeaderFee,
        LocalOnlyAtom,
        LockedEpoch,
        MultiShardAtom,
        NoVoteReason,
        SubstateChange,
        SubstatePledge,
        SubstateRecord,
        SubstateTransition,
        SubstateUpdateBatch,
        TransactionExecution,
        TransactionPoolRecord,
        TransactionPoolStage,
        TransactionPoolStatusUpdate,
        TransactionRecord,
        VersionedSubstateIdLockIntent,
        calculate_leader_fee,
    },
};
use tari_ootle_transaction::{Network, Transaction, TransactionId, TransactionIntent};
use tari_sidechain::{FixedHash, QuorumDecision};
use tari_state_store_rocksdb::{DatabaseOptions, RocksDbStateStore};
use tari_template_lib_types::{
    ComponentAddress,
    EntityId,
    Hash32,
    ObjectKey,
    SubstateOwnerRule,
    TransactionReceiptAddress,
    constants::TARI_TOKEN,
    crypto::RistrettoPublicKeyBytes,
};
use tempfile::TempDir;

use super::LocalCommandValidator;
use crate::{
    hotstuff::{
        apply_leader_fee_to_substate_store,
        block_change_set::ProposedBlockChangeSet,
        command_derivation::pin_new_transaction,
        command_sequencer::{BlockTotals, CommandSequencer, Sequencing},
        substate_store::PendingSubstateStore,
        transaction_manager::{
            ConsensusTransactionManager,
            EvidenceOrExecution,
            PreparedTransaction,
            adopt_fee_intent_commit,
        },
    },
    traits::{BlockTransactionExecutor, BlockTransactionExecutorError, CertificateStore, UncommittedChainTemplates},
};

const NETWORK: Network = Network::LocalNet;
const NUM_PRESHARDS: NumPreshards = NumPreshards::P256;
const FEE: u64 = 1_900;
/// What a scripted fee claim withdraws from each validator fee pool it writes.
const FEE_CLAIM: u64 = 500;

type TestStore = RocksDbStateStore<String>;

/// What the scripted engine produces for a transaction.
#[derive(Debug, Clone, Default)]
struct Script {
    commit: bool,
    /// Substates the transaction creates, besides the next version of each input it writes and its receipt.
    new_outputs: Vec<SubstateId>,
    /// Substates the committed diff downs besides the inputs it writes.
    extra_downs: Vec<VersionedSubstateId>,
    /// Substates the execution reports reading at version zero besides the inputs it is given.
    extra_reads: Vec<SubstateId>,
    /// A committed execution settles a fee intent that creates only the receipt.
    fee_intent: bool,
}

/// Stands in for the engine: a transaction executes as its script says, writing every input it is given that is not
/// read-only.
#[derive(Debug, Clone, Default)]
struct ScriptedExecutor {
    scripts: Arc<Mutex<HashMap<TransactionId, Script>>>,
}

impl ScriptedExecutor {
    fn script(&self, transaction_id: TransactionId, script: Script) {
        self.scripts.lock().unwrap().insert(transaction_id, script);
    }
}

impl BlockTransactionExecutor<TestStore> for ScriptedExecutor {
    fn execute(
        &self,
        transaction: &Transaction,
        _locked_epoch: LockedEpoch,
        _input_fanout: u32,
        resolved_inputs: &HashMap<SubstateRequirement, Substate>,
        _templates: &UncommittedChainTemplates,
        _creation_check: &dyn CreationCheck,
    ) -> Result<TransactionExecution, BlockTransactionExecutorError> {
        let id = transaction.calculate_id();
        let script = self
            .scripts
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .unwrap_or_else(|| panic!("no script for transaction {id}"));

        let inputs = resolved_inputs
            .iter()
            .map(|(requirement, substate)| {
                let lock_type = if requirement.substate_id().is_read_only() {
                    SubstateLockType::Read
                } else {
                    SubstateLockType::Write
                };
                VersionedSubstateIdLockIntent::new(
                    VersionedSubstateId::new(requirement.substate_id().clone(), substate.version()),
                    lock_type,
                    requirement.version().is_some(),
                )
                .with_pledged_value(substate.substate_value())
            })
            .chain(script.extra_reads.iter().map(|id| {
                VersionedSubstateIdLockIntent::new(
                    VersionedSubstateId::new(id.clone(), SubstateVersion::ZERO),
                    SubstateLockType::Read,
                    false,
                )
            }))
            .collect::<Vec<_>>();

        if !script.commit {
            let result = execute_result(
                transaction,
                TransactionResult::Reject(RejectReason::execution_failure_unclassified("scripted abort")),
            );
            return Ok(TransactionExecution::new(result, inputs, Vec::new()));
        }

        let receipt = SubstateId::TransactionReceipt(TransactionReceiptAddress::from(id));
        let mut diff = SubstateDiff::new();
        let mut outputs = Vec::new();
        let mut fee_withdrawals = Vec::new();
        for input in inputs.iter().filter(|input| input.lock_type().is_write()) {
            let id = input.versioned_substate_id();
            // A fee claim withdraws from the pool in place, as the engine's claim does
            if let SubstateId::ValidatorFeePool(address) = id.substate_id() {
                fee_withdrawals.push(ValidatorFeeWithdrawal {
                    address: *address,
                    amount: FEE_CLAIM,
                });
                continue;
            }
            diff.down(id.substate_id().clone(), id.version());
            let next = id.to_next_version();
            diff.up(next.substate_id().clone(), component(next.version()));
            outputs.push(next);
        }
        if !fee_withdrawals.is_empty() {
            diff.set_once_fee_withdrawals(fee_withdrawals);
        }
        for id in script.extra_downs {
            diff.down(id.substate_id().clone(), id.version());
        }
        for id in script.new_outputs {
            diff.up(id.clone(), component(SubstateVersion::ZERO));
            outputs.push(VersionedSubstateId::new(id, SubstateVersion::ZERO));
        }
        let receipt_substate = receipt_substate(transaction);
        diff.up(receipt.clone(), receipt_substate.clone());
        outputs.push(VersionedSubstateId::new(receipt.clone(), SubstateVersion::ZERO));
        let fee_intent = script.fee_intent.then(|| {
            let mut fee_intent_diff = SubstateDiff::new();
            fee_intent_diff.up(receipt, receipt_substate);
            FeeIntentFallback {
                diff: fee_intent_diff,
                events: Vec::new(),
                logs: Vec::new(),
                fee_receipt: fee_receipt(),
            }
        });

        let outputs = outputs.into_iter().map(VersionedSubstateIdLockIntent::output).collect();
        let result = execute_result(transaction, TransactionResult::Accept(diff));
        Ok(TransactionExecution::new(result, inputs, outputs).with_fee_intent_fallback(fee_intent))
    }
}

/// The receipt the scripted engine creates when it commits `transaction`.
fn receipt_substate(transaction: &Transaction) -> Substate {
    Substate::new(SubstateVersion::ZERO, TransactionReceipt {
        outcome: FinalizeOutcome::Commit,
        diff_summary: Default::default(),
        fee_withdrawals: Default::default(),
        events: Default::default(),
        fee_receipt: fee_receipt(),
        epoch: Epoch::zero(),
        intent_commitment: transaction.calculate_intent_commitment(),
    })
}

/// A fully-paid fee receipt in which [FEE] is the leader's share, with a 5% burn on top.
fn fee_receipt() -> FeeReceipt {
    let exhaust_burn = FEE / 19;
    let paid = FEE + exhaust_burn;
    let mut cost_breakdown = FeeBreakdown::default();
    cost_breakdown.add(FeeSource::WasmExecution, paid);
    FeeReceipt::builder()
        .with_total_fee_payment(paid)
        .with_total_fees_paid(paid)
        .with_total_fee_overcharge(0)
        .with_cost_breakdown(cost_breakdown)
        .with_exhaust_burn(exhaust_burn)
        .build()
}

fn execute_result(transaction: &Transaction, result: TransactionResult) -> ExecuteResult {
    ExecuteResult {
        finalize: FinalizeResult::new(
            transaction.calculate_id().into_array().into(),
            vec![],
            vec![],
            result,
            fee_receipt(),
        ),
        execution_time: Duration::ZERO,
        execute_epoch: None,
        wasm_execution_points: 1_000,
        native_execution_points: 0,
    }
}

fn component(version: SubstateVersion) -> Substate {
    Substate::new(version, component_value())
}

fn component_value() -> SubstateValue {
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

fn tari_token() -> SubstateId {
    TARI_TOKEN.into()
}

/// A component address. A seed must not repeat the object key of another substate the test uses, such as
/// [TARI_TOKEN]'s, because a substate's address is its object key and version.
fn component_id(seed: u8) -> SubstateId {
    ComponentAddress::from_array([seed; ObjectKey::LENGTH]).into()
}

/// A component address in `shard_group`.
fn component_id_in(shard_group: ShardGroup) -> SubstateId {
    (0x20..=u8::MAX)
        .map(component_id)
        .find(|id| {
            let shard = VersionedSubstateId::new(id.clone(), SubstateVersion::ZERO).to_shard(NUM_PRESHARDS);
            shard_group.contains(&shard)
        })
        .expect("some seed falls in the shard group")
}

/// A chain of the zero block, an uncommitted child of it, and the block a replica evaluates extending that child.
struct Replica {
    store: TestStore,
    executor: ScriptedExecutor,
    manager: ConsensusTransactionManager<ScriptedExecutor, TestStore>,
    committee: CommitteeInfo,
    parent: Block,
    /// The stored block a replica evaluates commands in.
    candidate: Block,
    public_key: RistrettoPublicKey,
    _tmp: TempDir,
}

impl Replica {
    /// A replica whose committee is the only one in the network.
    fn new() -> Self {
        Self::in_committee(ShardGroup::all_shards(NUM_PRESHARDS), 1)
    }

    /// A replica whose committee covers `shard_group` of a network split into `num_committees`.
    fn in_committee(shard_group: ShardGroup, num_committees: u32) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let store = TestStore::open(tmp.path(), DatabaseOptions::default()).unwrap();
        let zero = Block::zero_block(NETWORK, NUM_PRESHARDS);
        let parent = child(&zero, shard_group, BlockCommands::empty());
        let candidate = child(&parent, shard_group, BlockCommands::empty());
        store
            .with_write_tx(|tx| {
                for block in [&zero, &parent, &candidate] {
                    block.justify().save(tx)?;
                    block.insert(tx)?;
                }
                Ok::<_, StorageError>(())
            })
            .unwrap();
        let executor = ScriptedExecutor::default();
        let replica = Self {
            store,
            manager: ConsensusTransactionManager::new(executor.clone(), NETWORK, 2160, usize::MAX, usize::MAX),
            executor,
            committee: CommitteeInfo::new(
                NUM_PRESHARDS,
                1,
                num_committees,
                shard_group,
                Epoch::zero(),
                VotePower::of(1),
            ),
            parent,
            candidate,
            public_key: RistrettoPublicKey::default(),
            _tmp: tmp,
        };
        // Every transaction reads the fee resource
        replica.add_substate(&tari_token());
        replica
    }

    /// Commits version zero of `id` to the store.
    fn add_substate(&self, id: &SubstateId) {
        let shard = VersionedSubstateId::new(id.clone(), SubstateVersion::ZERO).to_shard(NUM_PRESHARDS);
        let mut batch = SubstateUpdateBatch::new(NETWORK, Epoch::zero());
        batch.with_transition(shard, 0).push(SubstateTransition::Up {
            id: id.clone(),
            version: SubstateVersion::ZERO,
            substate_or_hash: component_value().into(),
        });
        self.store
            .with_write_tx(|tx| SubstateRecord::commit_batch(tx, batch))
            .unwrap();
    }

    /// Commits version zero of the validator fee pool of `claim_key` at the start of this replica's shard group,
    /// where the leader fees of its blocks are deposited, holding `amount`.
    fn add_fee_pool(&self, claim_key: &RistrettoPublicKeyBytes, amount: u64) -> SubstateId {
        let shard = self.committee.shard_group().start();
        let id = SubstateId::from(derive_fee_pool_address(claim_key, NUM_PRESHARDS, shard).unwrap());
        let mut batch = SubstateUpdateBatch::new(NETWORK, Epoch::zero());
        batch.with_transition(shard, 0).push(SubstateTransition::Up {
            id: id.clone(),
            version: SubstateVersion::ZERO,
            substate_or_hash: SubstateValue::from(ValidatorFeePool::new(*claim_key, amount)).into(),
        });
        self.store
            .with_write_tx(|tx| SubstateRecord::commit_batch(tx, batch))
            .unwrap();
        id
    }

    /// Stores the deposit of `leader_fee` into the fee pool of `claim_key` as a change the parent block made, as the
    /// leader of a fee-paying block does when the block ends.
    fn deposit_leader_fee_in_parent(&self, claim_key: &RistrettoPublicKeyBytes, leader_fee: u64) {
        let parent = self.parent.as_leaf();
        let shard = self.committee.shard_group().start();
        self.store
            .with_write_tx(|tx| {
                let mut substate_store = PendingSubstateStore::init(&**tx, parent, NUM_PRESHARDS)?;
                apply_leader_fee_to_substate_store(&mut substate_store, claim_key, NUM_PRESHARDS, shard, leader_fee)
                    .unwrap();
                let (changes, _) = substate_store.into_parts();
                tx.block_diffs_insert(parent.block_id(), &changes)
            })
            .unwrap();
    }

    /// Commits the deposit of `leader_fee` into the fee pool of `claim_key`, as a committed block that deposited it
    /// would.
    fn commit_leader_fee_deposit(&self, claim_key: &RistrettoPublicKeyBytes, leader_fee: u64) {
        let shard = self.committee.shard_group().start();
        let changes = self
            .store
            .with_read_tx(|tx| {
                let mut substate_store = PendingSubstateStore::init(tx, self.parent.as_leaf(), NUM_PRESHARDS)?;
                apply_leader_fee_to_substate_store(&mut substate_store, claim_key, NUM_PRESHARDS, shard, leader_fee)
                    .unwrap();
                let (changes, _) = substate_store.into_parts();
                Ok::<_, StorageError>(changes)
            })
            .unwrap();
        let mut batch = SubstateUpdateBatch::new(NETWORK, Epoch::zero());
        let transitions = batch.with_transition(shard, 1);
        for change in changes {
            transitions.push(match change {
                SubstateChange::Down { id, .. } => SubstateTransition::Down { id },
                SubstateChange::Up { id, substate, .. } => SubstateTransition::Up {
                    id,
                    version: substate.version(),
                    substate_or_hash: substate.into_substate_value().into(),
                },
            });
        }
        self.store
            .with_write_tx(|tx| SubstateRecord::commit_batch(tx, batch))
            .unwrap();
    }

    /// Pools a new transaction that writes `inputs` and executes as `script` says.
    /// The transaction's receipt is created in this replica's shard group, so the receipt alone never makes it
    /// cross-shard.
    fn pool_transaction(&self, seed: u64, inputs: &[&SubstateId], script: Script) -> TransactionId {
        self.pool_transaction_with_readiness(seed, inputs, script, true)
    }

    /// Pools a transaction like [`Self::pool_transaction`], ready to leave the New stage only if `is_ready`.
    fn pool_transaction_with_readiness(
        &self,
        seed: u64,
        inputs: &[&SubstateId],
        script: Script,
        is_ready: bool,
    ) -> TransactionId {
        let requirements = inputs
            .iter()
            .map(|id| SubstateRequirement::unversioned((*id).clone()))
            .collect::<Vec<_>>();
        self.pool_transaction_with_requirements(seed, &requirements, script, is_ready)
    }

    fn pool_transaction_with_requirements(
        &self,
        seed: u64,
        inputs: &[SubstateRequirement],
        script: Script,
        is_ready: bool,
    ) -> TransactionId {
        let transaction = (0..)
            .map(|attempt| {
                let mut builder = Transaction::builder_localnet(Epoch(100));
                for input in inputs {
                    builder = builder.add_input(input.clone());
                }
                builder.build_and_seal(&PrivateKey::from(seed * 1_000 + attempt))
            })
            .find(|transaction| {
                let receipt =
                    SubstateId::TransactionReceipt(TransactionReceiptAddress::from(transaction.calculate_id()));
                self.committee.includes_substate_id(&receipt)
            })
            .expect("some seal key puts the receipt in the shard group");
        let id = transaction.calculate_id();
        self.executor.script(id, script);
        self.store
            .with_write_tx(|tx| {
                TransactionRecord::new(transaction).insert(tx)?;
                tx.transaction_pool_insert_new(id, Decision::Commit, &Evidence::empty(), is_ready, false, Epoch(100), 0)
            })
            .unwrap();
        id
    }

    /// Moves a pooled transaction to `stage` in a pending update at the parent block.
    fn move_to_stage(&self, id: &TransactionId, stage: TransactionPoolStage) {
        let parent = self.parent.as_leaf();
        self.store
            .with_write_tx(|tx| {
                let mut rec = tx
                    .transaction_pool_get_all(usize::MAX)?
                    .into_iter()
                    .find(|rec| rec.id() == id)
                    .unwrap();
                rec.set_next_stage_and_readiness(stage, parent.shard_group()).unwrap();
                tx.transaction_pool_add_pending_update(&parent, &TransactionPoolStatusUpdate::new(rec, false))
            })
            .unwrap();
    }

    /// Pins a pooled transaction to `locked_epoch` in a pending update at the parent block, as processing a foreign
    /// proposal does.
    fn pin_in_parent(&self, id: &TransactionId, locked_epoch: LockedEpoch) {
        self.update_in_parent(id, |rec| {
            rec.update_locked_epoch(locked_epoch);
        });
    }

    /// Records in a pending update at the parent block that another shard group accepted a pooled transaction with
    /// `outcome_hash`, as processing a foreign proposal does.
    fn record_outcome_in_parent(&self, id: &TransactionId, outcome_hash: Hash32) {
        self.update_in_parent(id, |rec| {
            assert!(rec.record_outcome_hash(outcome_hash));
        });
    }

    fn update_in_parent(&self, id: &TransactionId, update: impl FnOnce(&mut TransactionPoolRecord)) {
        let parent = self.parent.as_leaf();
        self.store
            .with_write_tx(|tx| {
                let mut rec = tx
                    .transaction_pool_get_all(usize::MAX)?
                    .into_iter()
                    .find(|rec| rec.id() == id)
                    .unwrap();
                update(&mut rec);
                tx.transaction_pool_add_pending_update(&parent, &TransactionPoolStatusUpdate::new(rec, false))
            })
            .unwrap();
    }

    /// Evaluates `atoms` in order as the LocalOnly commands of one block, stopping at the first refusal.
    fn evaluate_local_only(&self, atoms: &[LocalOnlyAtom]) -> Evaluation {
        let commands = atoms.iter().cloned().map(Command::LocalOnly).collect::<Vec<_>>();
        self.evaluate(&commands)
    }

    /// Evaluates `commands` in order as the transaction commands of one block, stopping at the first refusal.
    fn evaluate(&self, commands: &[Command]) -> Evaluation {
        self.evaluate_after(commands, |_| {})
    }

    /// Evaluates `commands` like [`Self::evaluate`], in a block whose change set `before` has already updated, as
    /// the block's foreign proposals do.
    fn evaluate_after(&self, commands: &[Command], before: impl FnOnce(&mut ProposedBlockChangeSet)) -> Evaluation {
        self.evaluate_in_block(commands, before, &[], false)
    }

    /// Evaluates `commands` like [`Self::evaluate`], in a block in which another transaction has already locked each
    /// of `outputs` as its output.
    fn evaluate_with_outputs_locked(&self, commands: &[Command], outputs: &[VersionedSubstateId]) -> Evaluation {
        self.evaluate_in_block(commands, |_| {}, outputs, false)
    }

    /// Evaluates `commands` like [`Self::evaluate`], in a block whose next epoch changes the number of committees.
    fn evaluate_before_layout_change(&self, commands: &[Command]) -> Evaluation {
        self.evaluate_in_block(commands, |_| {}, &[], true)
    }

    /// Evaluates `commands` like [`Self::evaluate_with_outputs_locked`], in a block whose next epoch changes the
    /// number of committees.
    fn evaluate_with_outputs_locked_before_layout_change(
        &self,
        commands: &[Command],
        outputs: &[VersionedSubstateId],
    ) -> Evaluation {
        self.evaluate_in_block(commands, |_| {}, outputs, true)
    }

    fn evaluate_in_block(
        &self,
        commands: &[Command],
        before: impl FnOnce(&mut ProposedBlockChangeSet),
        locked_outputs: &[VersionedSubstateId],
        next_epoch_changes_layout: bool,
    ) -> Evaluation {
        let block = &self.candidate;
        let validator = LocalCommandValidator::new(&self.manager, &self.public_key);
        self.store
            .with_read_tx(|tx| {
                let mut substate_store = PendingSubstateStore::init(tx, block.as_leaf(), NUM_PRESHARDS)?;
                let lock_status = substate_store
                    .try_lock_all(
                        TransactionId::new([0xee; 32]),
                        locked_outputs
                            .iter()
                            .cloned()
                            .map(VersionedSubstateIdLockIntent::output),
                        false,
                    )
                    .unwrap();
                assert!(lock_status.failures().is_empty(), "{lock_status:?}");
                let mut change_set = ProposedBlockChangeSet::new(block.as_leaf());
                before(&mut change_set);
                let mut evaluation = Evaluation::default();
                let mut totals = BlockTotals::default();
                for command in commands {
                    evaluation.no_vote = match command {
                        Command::LocalOnly(atom) => validator.evaluate_local_only_command(
                            tx,
                            block,
                            atom,
                            &self.committee,
                            &mut substate_store,
                            &mut change_set,
                            &mut totals,
                        ),
                        Command::LocalPrepare(atom) => validator.evaluate_local_prepare_command(
                            tx,
                            block,
                            atom,
                            &self.committee,
                            &mut substate_store,
                            &mut change_set,
                            &mut totals,
                        ),
                        Command::LocalAccept(atom) => validator.evaluate_local_accept_command(
                            tx,
                            block,
                            atom,
                            &self.committee,
                            next_epoch_changes_layout,
                            &mut substate_store,
                            &mut change_set,
                            &mut totals,
                        ),
                        Command::AllAccept(atom) => validator.evaluate_all_accept_command(
                            tx,
                            block,
                            atom,
                            &self.committee,
                            &mut substate_store,
                            &mut change_set,
                            &mut totals,
                        ),
                        Command::SomeAccept(atom) => validator.evaluate_some_accept_command(
                            tx,
                            block,
                            atom,
                            &self.committee,
                            &mut substate_store,
                            &mut change_set,
                            &mut totals,
                        ),
                        command => panic!("unsupported command {command}"),
                    }
                    .unwrap();
                    evaluation.total_leader_fee = totals.leader_fee;
                    evaluation.total_exhaust_burn = totals.exhaust_burn;
                    if evaluation.no_vote.is_some() {
                        break;
                    }
                    let id = command.transaction().expect("transaction command").id();
                    let rec = change_set
                        .get_transaction_pool_record(tx, substate_store.parent_chain(), id)
                        .unwrap();
                    evaluation.stages.push(rec.current_stage());
                    evaluation.decisions.push(rec.current_decision());
                    let execution = change_set.transaction_execution(id);
                    evaluation.executed.push(execution.is_some());
                    evaluation
                        .reject_reasons
                        .push(execution.and_then(|execution| execution.result().finalize.reject().cloned()));
                }
                evaluation.pledge_bytes = substate_store.pledge_bytes();
                let (changes, _) = substate_store.into_parts();
                evaluation.ups = changes
                    .iter()
                    .filter(|change| matches!(change, SubstateChange::Up { .. }))
                    .map(|change| change.substate_id().clone())
                    .collect();
                Ok::<_, StorageError>(evaluation)
            })
            .unwrap()
    }

    /// Evaluates the LocalPrepare `atom` in the parent block and stores what it changes, with the parent justified.
    fn prepare_in_parent(&self, atom: &MultiShardAtom) {
        self.store
            .with_write_tx(|tx| {
                // Reading what a block left pending walks back to the commit block
                tx.blocks_set_qcs(self.parent.parent(), Some(&PcId::zero()), None)
            })
            .unwrap();
        self.store_in_parent(&Command::LocalPrepare(atom.clone()));
    }

    /// Evaluates the LocalAccept `atom` in the parent block and stores what it changes, with the parent justified.
    fn accept_in_parent(&self, atom: &MultiShardAtom) {
        self.store_in_parent(&Command::LocalAccept(atom.clone()));
    }

    fn store_in_parent(&self, command: &Command) {
        let block = &self.parent;
        let validator = LocalCommandValidator::new(&self.manager, &self.public_key);
        self.store
            .with_write_tx(|tx| {
                let mut change_set = ProposedBlockChangeSet::new(block.as_leaf());
                let mut substate_store = PendingSubstateStore::init(&**tx, block.as_leaf(), NUM_PRESHARDS)?;
                let (no_vote, atom) = match command {
                    Command::LocalPrepare(atom) => (
                        validator.evaluate_local_prepare_command(
                            &**tx,
                            block,
                            atom,
                            &self.committee,
                            &mut substate_store,
                            &mut change_set,
                            &mut BlockTotals::default(),
                        ),
                        atom,
                    ),
                    Command::LocalAccept(atom) => (
                        validator.evaluate_local_accept_command(
                            &**tx,
                            block,
                            atom,
                            &self.committee,
                            false,
                            &mut substate_store,
                            &mut change_set,
                            &mut BlockTotals::default(),
                        ),
                        atom,
                    ),
                    command => panic!("unsupported command {command}"),
                };
                let no_vote = no_vote.unwrap();
                assert!(no_vote.is_none(), "{no_vote:?}");
                let mut rec = change_set
                    .get_transaction_pool_record(&**tx, substate_store.parent_chain(), &atom.id)
                    .unwrap();
                let (_, locks) = substate_store.into_parts();
                change_set.set_substate_locks(locks);
                let evidence = rec.evidence_mut().add_shard_group(self.committee.shard_group());
                if command.is_local_prepare() {
                    evidence.set_prepare_qc(PcId::zero());
                } else {
                    evidence.set_accept_qc(PcId::zero());
                }
                rec.set_ready(rec.is_ready_for_pending_stage(self.committee.shard_group()));
                change_set.set_next_transaction_update(rec).unwrap();
                change_set.save(tx)
            })
            .unwrap();
    }

    /// Makes the candidate the parent and evaluates commands in a new child of it.
    fn extend(&mut self) {
        let candidate = child(&self.candidate, self.committee.shard_group(), BlockCommands::empty());
        self.store
            .with_write_tx(|tx| {
                candidate.justify().save(tx)?;
                candidate.insert(tx)
            })
            .unwrap();
        self.parent = std::mem::replace(&mut self.candidate, candidate);
    }

    /// The pool record of transaction `id` as the candidate block reads it.
    fn pending_record(&self, id: &TransactionId) -> TransactionPoolRecord {
        let block = &self.candidate;
        self.store
            .with_read_tx(|tx| {
                let substate_store = PendingSubstateStore::init(tx, block.as_leaf(), NUM_PRESHARDS)?;
                ProposedBlockChangeSet::new(block.as_leaf()).get_transaction_pool_record(
                    tx,
                    substate_store.parent_chain(),
                    id,
                )
            })
            .unwrap()
    }

    /// The execution of transaction `id` pending in the parent block.
    fn pending_execution(&self, id: &TransactionId) -> TransactionExecution {
        self.store
            .with_read_tx(|tx| BlockTransactionExecution::get_pending_for_block(tx, id, &self.candidate.as_leaf()))
            .unwrap()
            .into_transaction_execution()
    }

    /// Stores pledges of version zero of each of `inputs` from `shard_group` for transaction `id`.
    fn receive_input_pledges(&self, id: &TransactionId, shard_group: ShardGroup, inputs: &[&SubstateId]) {
        let pledges = inputs
            .iter()
            .map(|input| SubstatePledge::Input {
                substate_id: VersionedSubstateId::new((*input).clone(), SubstateVersion::ZERO),
                is_write: !input.is_read_only(),
                substate: Box::new(component_value()),
            })
            .collect();
        self.store
            .with_write_tx(|tx| tx.foreign_substate_pledges_save(id, shard_group, &pledges))
            .unwrap();
    }

    /// The command an honest proposer sends for a New transaction that involves foreign shard groups: LocalAccept if
    /// it aborts or this shard group only creates its outputs, otherwise LocalPrepare.
    fn honest_new_multishard_command(&self, id: &TransactionId) -> Command {
        let block = &self.candidate;
        self.store
            .with_read_tx(|tx| {
                let mut substate_store = PendingSubstateStore::init(tx, block.as_leaf(), NUM_PRESHARDS)?;
                let change_set = ProposedBlockChangeSet::new(block.as_leaf());
                let mut rec = change_set
                    .get_transaction_pool_record(tx, substate_store.parent_chain(), id)
                    .unwrap();
                pin_new_transaction(&mut rec, None, &block.to_locked_epoch(), self.committee.shard_group()).unwrap();
                let prepared = self
                    .manager
                    .prepare_for_proposal(&mut substate_store, &self.committee, &rec, block.as_leaf(), &change_set)
                    .unwrap();
                let PreparedTransaction::MultiShard(multishard) = prepared else {
                    panic!("transaction {id} did not prepare as multi-shard: {prepared:?}");
                };
                let local = self.committee.shard_group();
                match multishard.into_evidence_or_execution() {
                    EvidenceOrExecution::Execution { execution, .. } => {
                        rec.update_from_execution(NUM_PRESHARDS, self.committee.num_committees(), &execution);
                        rec.evidence_mut().add_shard_group(local);
                        if execution.decision().is_commit() && !rec.evidence().has_inputs(local) {
                            let involved = NonZeroU64::new(rec.evidence().num_shard_groups() as u64).unwrap();
                            rec.set_leader_fee(rec.calculate_leader_fee(involved));
                        }
                    },
                    EvidenceOrExecution::Evidence { evidence } => {
                        rec.set_local_decision(Decision::Commit).merge_evidence(evidence);
                    },
                }
                let atom = rec.get_current_multi_shard_atom().unwrap();
                let command = if rec.current_decision().is_abort() || rec.evidence().is_committee_output_only(local) {
                    Command::LocalAccept(atom)
                } else {
                    Command::LocalPrepare(atom)
                };
                Ok::<_, StorageError>(command)
            })
            .unwrap()
    }
}

/// A block of `shard_group` extending `parent` and carrying `commands`.
fn child(parent: &Block, shard_group: ShardGroup, commands: BlockCommands) -> Block {
    let justify = ProposalCertificate::new(
        *parent.id().hash(),
        *parent.id(),
        parent.height(),
        parent.epoch(),
        ShardGroup::all_shards(NUM_PRESHARDS),
        ProposalCertificate::genesis_signatures(),
        QuorumDecision::Accept,
    );
    let header = BlockHeader::create_unsigned(
        NETWORK,
        ProtocolVersion::V0,
        *parent.id(),
        justify.calculate_id(),
        None,
        parent.height() + NodeHeight(1),
        Epoch::zero(),
        shard_group,
        RistrettoPublicKeyBytes::default(),
        FixedHash::zero(),
        &commands,
        0,
        EpochTime::now().as_u64(),
        FixedHash::zero(),
        ShardGroupAccumulatedData::default(),
        ExtraData::new(),
    )
    .unwrap();
    Block::new(header, justify, commands, None)
}

#[derive(Debug, Default)]
struct Evaluation {
    no_vote: Option<NoVoteReason>,
    total_leader_fee: u64,
    total_exhaust_burn: u128,
    pledge_bytes: usize,
    /// The pending stage of each transaction voted for.
    stages: Vec<TransactionPoolStage>,
    /// The pending decision of each transaction voted for.
    decisions: Vec<Decision>,
    /// Whether each transaction voted for has an execution in the block.
    executed: Vec<bool>,
    /// The reject reason of each voted-for transaction's execution in the block, if it has a rejected execution.
    reject_reasons: Vec<Option<RejectReason>>,
    /// The substates the block puts up.
    ups: Vec<SubstateId>,
}

fn commits() -> Script {
    Script {
        commit: true,
        ..Default::default()
    }
}

fn exhaust_burn() -> u64 {
    FEE / 19
}

/// The leader fee of a transaction that commits in one shard group.
fn local_leader_fee() -> LeaderFee {
    calculate_leader_fee(FEE, exhaust_burn(), NonZeroU64::new(1).unwrap())
}

/// What an honest proposer sends for a transaction that commits.
fn committing(id: TransactionId) -> LocalOnlyAtom {
    LocalOnlyAtom {
        id,
        decision: Decision::Commit,
        transaction_fee: FEE,
        leader_fee: Some(local_leader_fee()),
    }
}

/// What an honest proposer sends for a transaction that aborts with `reason`.
fn aborting(id: TransactionId, reason: AbortReason) -> LocalOnlyAtom {
    LocalOnlyAtom {
        id,
        decision: Decision::Abort(reason),
        transaction_fee: 0,
        leader_fee: None,
    }
}

/// Two committees that each cover half the shards, the first holding the fee resource every transaction reads.
fn local_and_foreign_halves() -> (ShardGroup, ShardGroup) {
    let mut groups = NUM_PRESHARDS.all_shard_groups_iter(2);
    let (lower, upper) = (groups.next().unwrap(), groups.next().unwrap());
    let tari_token = VersionedSubstateId::new(tari_token(), SubstateVersion::ZERO).to_shard(NUM_PRESHARDS);
    if lower.contains(&tari_token) {
        (lower, upper)
    } else {
        (upper, lower)
    }
}

mod local_only {
    use super::*;

    #[test]
    fn a_hard_input_conflict_with_foreign_outputs_is_a_local_abort_even_when_cached() {
        let (local, foreign) = local_and_foreign_halves();
        let replica = Replica::in_committee(local, 2);
        let input = component_id_in(local);
        replica.add_substate(&input);
        let blocker = replica.pool_transaction(1, &[&input, &component_id_in(foreign)], commits());
        let command = replica.honest_new_multishard_command(&blocker);
        replica.prepare_in_parent(&multishard_atom(&command));
        let id = replica.pool_transaction_with_requirements(
            2,
            &[SubstateRequirement::versioned(input, SubstateVersion::ZERO)],
            Script {
                commit: true,
                new_outputs: vec![component_id_in(foreign)],
                ..Default::default()
            },
            true,
        );
        let derived = replica
            .store
            .with_read_tx(|tx| {
                let block = replica.candidate.as_leaf();
                let mut store = PendingSubstateStore::init(tx, block, NUM_PRESHARDS)?;
                let changes = ProposedBlockChangeSet::new(block);
                let mut rec = changes
                    .get_transaction_pool_record(tx, store.parent_chain(), &id)
                    .unwrap();
                pin_new_transaction(&mut rec, None, &replica.candidate.to_locked_epoch(), local).unwrap();
                let prepared = replica
                    .manager
                    .prepare_for_proposal(&mut store, &replica.committee, &rec, block, &changes)
                    .unwrap();
                let PreparedTransaction::LocalOnly(prepared) = prepared else {
                    panic!("expected a local abort, got {prepared:?}");
                };
                assert!(
                    store
                        .new_locks()
                        .iter()
                        .all(|(_, locks)| locks.iter().all(|lock| lock.transaction_id() != &id))
                );
                assert_eq!(store.pledge_bytes(), 0);
                Ok::<_, StorageError>(
                    crate::hotstuff::command_derivation::derive_local_only_command(rec, *prepared, &replica.committee)
                        .unwrap(),
                )
            })
            .unwrap();
        assert!(
            matches!(&derived.command, Command::LocalOnly(atom) if atom.decision == Decision::Abort(AbortReason::LockInputsFailed))
        );
        let uncached = replica.evaluate(std::slice::from_ref(&derived.command));
        assert_voted(&uncached, TransactionPoolStage::LocalOnly, true);
        replica
            .store
            .with_write_tx(|tx| {
                derived
                    .execution
                    .unwrap()
                    .for_block(replica.candidate.as_leaf(), id)
                    .insert_if_required(tx)
            })
            .unwrap();
        let cached = replica.evaluate(&[derived.command]);
        assert_voted(&cached, TransactionPoolStage::LocalOnly, true);
    }

    #[test]
    fn an_honest_commit_is_voted_for() {
        let replica = Replica::new();
        let input = component_id(0x20);
        replica.add_substate(&input);
        let id = replica.pool_transaction(1, &[&input], commits());

        let evaluation = replica.evaluate_local_only(&[committing(id)]);

        assert!(evaluation.no_vote.is_none(), "{:?}", evaluation.no_vote);
        assert_eq!(evaluation.stages, [TransactionPoolStage::LocalOnly]);
        assert_eq!(evaluation.executed, [true]);
        assert_eq!(evaluation.total_leader_fee, local_leader_fee().fee());
        assert_eq!(
            evaluation.total_exhaust_burn,
            u128::from(local_leader_fee().exhaust_burn())
        );
    }

    #[test]
    fn an_honest_abort_is_voted_for() {
        let replica = Replica::new();
        let input = component_id(0x20);
        replica.add_substate(&input);
        let id = replica.pool_transaction(1, &[&input], Script::default());

        let evaluation = replica.evaluate_local_only(&[aborting(id, AbortReason::ExecutionFailure)]);

        assert!(evaluation.no_vote.is_none(), "{:?}", evaluation.no_vote);
        assert_eq!(evaluation.stages, [TransactionPoolStage::LocalOnly]);
        assert_eq!(evaluation.executed, [true]);
        assert_eq!(evaluation.total_leader_fee, 0);
        assert_eq!(evaluation.total_exhaust_burn, 0);
    }

    #[test]
    fn a_transaction_missing_from_the_pool_is_refused() {
        let replica = Replica::new();

        let evaluation = replica.evaluate_local_only(&[committing(TransactionId::new([9; 32]))]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::TransactionNotInPool)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_transaction_past_the_new_stage_is_refused() {
        let replica = Replica::new();
        let input = component_id(0x20);
        replica.add_substate(&input);
        let id = replica.pool_transaction(1, &[&input], commits());
        replica.move_to_stage(&id, TransactionPoolStage::LocalOnly);

        let evaluation = replica.evaluate_local_only(&[committing(id)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::StageDisagreement {
                    stage: TransactionPoolStage::LocalOnly,
                    expected: TransactionPoolStage::New,
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_abort_proposed_for_a_commit_is_refused() {
        let replica = Replica::new();
        let input = component_id(0x20);
        replica.add_substate(&input);
        let id = replica.pool_transaction(1, &[&input], commits());

        let evaluation = replica.evaluate_local_only(&[aborting(id, AbortReason::ExecutionFailure)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    local: Decision::Commit,
                    remote: Decision::Abort(AbortReason::ExecutionFailure),
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_commit_proposed_for_an_execution_abort_is_refused() {
        let replica = Replica::new();
        let input = component_id(0x20);
        replica.add_substate(&input);
        let id = replica.pool_transaction(1, &[&input], Script::default());

        let evaluation = replica.evaluate_local_only(&[committing(id)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    remote: Decision::Commit,
                    ..
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_commit_proposed_for_a_missing_input_is_refused() {
        let replica = Replica::new();
        let id = replica.pool_transaction(1, &[&component_id(0x20)], commits());

        let evaluation = replica.evaluate_local_only(&[committing(id)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    remote: Decision::Commit,
                    ..
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_different_transaction_fee_is_refused() {
        let replica = Replica::new();
        let input = component_id(0x20);
        replica.add_substate(&input);
        let id = replica.pool_transaction(1, &[&input], commits());

        let evaluation = replica.evaluate_local_only(&[LocalOnlyAtom {
            transaction_fee: FEE + 1,
            ..committing(id)
        }]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::FeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_commit_without_a_leader_fee_is_refused() {
        let replica = Replica::new();
        let input = component_id(0x20);
        replica.add_substate(&input);
        let id = replica.pool_transaction(1, &[&input], commits());

        let evaluation = replica.evaluate_local_only(&[LocalOnlyAtom {
            leader_fee: None,
            ..committing(id)
        }]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::NoLeaderFee)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_different_leader_fee_is_refused() {
        let replica = Replica::new();
        let input = component_id(0x20);
        replica.add_substate(&input);
        let id = replica.pool_transaction(1, &[&input], commits());

        let evaluation = replica.evaluate_local_only(&[LocalOnlyAtom {
            leader_fee: Some(calculate_leader_fee(FEE, exhaust_burn(), NonZeroU64::new(2).unwrap())),
            ..committing(id)
        }]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::LeaderFeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_transaction_whose_diff_spends_what_an_earlier_one_in_the_block_spent_is_refused() {
        let replica = Replica::new();
        let spent = component_id(0x20);
        let other = component_id(0x21);
        replica.add_substate(&spent);
        replica.add_substate(&other);
        let first = replica.pool_transaction(1, &[&spent], commits());
        let second = replica.pool_transaction(2, &[&other], Script {
            commit: true,
            extra_downs: vec![VersionedSubstateId::new(spent, SubstateVersion::ZERO)],
            ..Default::default()
        });

        let evaluation = replica.evaluate_local_only(&[committing(first), committing(second)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::ConflictingTransactionProposed { transaction_id, .. }) if transaction_id == second
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_transaction_writing_what_an_earlier_one_in_the_block_read_locked_is_refused() {
        let replica = Replica::new();
        let shared = component_id(0x20);
        let other = component_id(0x21);
        replica.add_substate(&shared);
        replica.add_substate(&other);
        let first = replica.pool_transaction(1, &[&other], Script {
            commit: true,
            extra_reads: vec![shared.clone()],
            ..Default::default()
        });
        let second = replica.pool_transaction(2, &[&shared], commits());

        let evaluation = replica.evaluate_local_only(&[committing(first), committing(second)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::ConflictingTransactionProposed { transaction_id, .. }) if transaction_id == second
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_transaction_with_a_foreign_output_is_refused() {
        let (local, foreign) = local_and_foreign_halves();
        let replica = Replica::in_committee(local, 2);
        let input = component_id_in(local);
        replica.add_substate(&input);
        let id = replica.pool_transaction(1, &[&input], Script {
            commit: true,
            new_outputs: vec![component_id_in(foreign)],
            ..Default::default()
        });

        let evaluation = replica.evaluate_local_only(&[committing(id)]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::LocalOnlyProposedForMultiShard)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_local_only_execution_with_evidence_in_a_foreign_shard_group_is_refused() {
        let (local, foreign) = local_and_foreign_halves();
        let replica = Replica::in_committee(local, 2);
        let input = component_id_in(local);
        let foreign_read = component_id_in(foreign);
        replica.add_substate(&input);
        // Locking a read needs the substate in this replica's store
        replica.add_substate(&foreign_read);
        let id = replica.pool_transaction(1, &[&input], Script {
            commit: true,
            extra_reads: vec![foreign_read],
            ..Default::default()
        });

        let evaluation = replica.evaluate_local_only(&[committing(id)]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::LocalOnlyProposedForMultiShard)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_honest_early_abort_is_voted_for() {
        let replica = Replica::new();
        let id = replica.pool_transaction(1, &[&component_id(0x20)], commits());

        let evaluation = replica.evaluate_local_only(&[aborting(id, AbortReason::OneOrMoreInputsNotFound)]);

        assert!(evaluation.no_vote.is_none(), "{:?}", evaluation.no_vote);
        assert_eq!(evaluation.stages, [TransactionPoolStage::LocalOnly]);
    }

    #[test]
    fn an_early_abort_proposed_for_a_different_reason_is_refused() {
        let replica = Replica::new();
        let id = replica.pool_transaction(1, &[&component_id(0x20)], commits());

        let evaluation = replica.evaluate_local_only(&[aborting(id, AbortReason::ExecutionFailure)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    local: Decision::Abort(AbortReason::OneOrMoreInputsNotFound),
                    remote: Decision::Abort(AbortReason::ExecutionFailure),
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_early_abort_with_a_transaction_fee_is_refused() {
        let replica = Replica::new();
        let id = replica.pool_transaction(1, &[&component_id(0x20)], commits());

        let evaluation = replica.evaluate_local_only(&[LocalOnlyAtom {
            transaction_fee: FEE,
            ..aborting(id, AbortReason::OneOrMoreInputsNotFound)
        }]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::FeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_abort_with_a_leader_fee_is_refused() {
        let replica = Replica::new();
        let input = component_id(0x20);
        replica.add_substate(&input);
        let id = replica.pool_transaction(1, &[&input], Script::default());

        let evaluation = replica.evaluate_local_only(&[LocalOnlyAtom {
            leader_fee: Some(local_leader_fee()),
            ..aborting(id, AbortReason::ExecutionFailure)
        }]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::LeaderFeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_transaction_waiting_on_foreign_pledges_is_refused() {
        let (replica, id, _) = output_only_waiting_on_pledges();

        let evaluation = replica.evaluate_local_only(&[committing(id)]);

        assert_proposed_before_ready(&evaluation, "LocalOnly");
    }

    #[test]
    fn a_transaction_with_a_deferrable_lock_conflict_is_refused() {
        let (local, foreign) = local_and_foreign_halves();
        let replica = Replica::in_committee(local, 2);
        let shared = component_id_in(local);
        let other = (0x20..=u8::MAX)
            .map(component_id)
            .find(|id| {
                *id != shared &&
                    local.contains(
                        &VersionedSubstateId::new(id.clone(), SubstateVersion::ZERO).to_shard(NUM_PRESHARDS),
                    )
            })
            .unwrap();
        replica.add_substate(&shared);
        replica.add_substate(&other);
        let holder = replica.pool_transaction(1, &[&shared, &component_id_in(foreign)], commits());
        let prepare_cmd = replica.honest_new_multishard_command(&holder);
        let conflicting = replica.pool_transaction(2, &[&other], Script {
            commit: true,
            extra_reads: vec![shared],
            ..Default::default()
        });

        let evaluation = replica.evaluate(&[prepare_cmd, Command::LocalOnly(committing(conflicting))]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::ConflictingTransactionProposed { transaction_id, .. })
                    if transaction_id == conflicting
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn put_diff_with_duplicate_up_version_rolls_back_and_refuses_conflicting_transaction() {
        use crate::{hotstuff::substate_store::LockFailedError, traits::WriteableSubstateStore};

        let replica = Replica::new();
        let substate_id = component_id(0x20);
        let v0 = VersionedSubstateId::new(substate_id.clone(), SubstateVersion::ZERO);

        replica
            .store
            .with_read_tx(|tx| {
                let mut store = PendingSubstateStore::init(tx, replica.candidate.as_leaf(), NUM_PRESHARDS)?;
                let mut diff = SubstateDiff::new();
                diff.up(substate_id.clone(), component(SubstateVersion::ZERO));
                diff.up(substate_id, component(SubstateVersion::ZERO));

                let err = store.put_diff(&diff).unwrap_err();
                assert!(
                    matches!(err.ok_lock_failed(), Ok(LockFailedError::SubstateExists { id }) if id == v0),
                );
                assert!(store.changes().is_empty(), "{:?}", store.changes());
                assert_eq!(store.max_shard_output_bytes(), 0);
                Ok::<_, StorageError>(())
            })
            .unwrap();
    }

    #[test]
    fn try_lock_rejects_same_transaction_locking_different_version_with_same_lock_type() {
        use crate::hotstuff::substate_store::LockFailedError;

        let replica = Replica::new();
        let substate_id = component_id(0x20);
        replica.add_substate(&substate_id);
        let v0 = VersionedSubstateId::new(substate_id.clone(), SubstateVersion::ZERO);
        let v1 = VersionedSubstateId::new(substate_id, SubstateVersion::new(1));

        replica
            .store
            .with_read_tx(|tx| {
                let mut store = PendingSubstateStore::init(tx, replica.candidate.as_leaf(), NUM_PRESHARDS)?;
                let tx1 = TransactionId::new([1; 32]);
                let status = store
                    .try_lock_all(
                        tx1,
                        [
                            VersionedSubstateIdLockIntent::read(v0.clone(), true),
                            VersionedSubstateIdLockIntent::read(v0.clone(), true),
                        ],
                        false,
                    )
                    .unwrap();
                assert!(!status.is_any_failed(), "{status:?}");

                let status = store
                    .try_lock_all(tx1, [VersionedSubstateIdLockIntent::read(v1.clone(), true)], false)
                    .unwrap();
                assert!(
                    matches!(
                        status.hard_conflict(),
                        Some(LockFailedError::LockConflict { substate_id, .. }) if substate_id == &v1
                    ),
                    "{status:?}"
                );

                let tx2 = TransactionId::new([2; 32]);
                let status = store
                    .try_lock_all(
                        tx2,
                        [
                            VersionedSubstateIdLockIntent::output(v1.clone()),
                            VersionedSubstateIdLockIntent::output(v0.clone()),
                        ],
                        false,
                    )
                    .unwrap();
                assert!(
                    matches!(
                        status.hard_conflict(),
                        Some(LockFailedError::LockConflict { substate_id, .. }) if substate_id == &v0
                    ),
                    "{status:?}"
                );
                assert!(store.new_locks().is_empty(), "{:?}", store.new_locks());
                Ok::<_, StorageError>(())
            })
            .unwrap();
    }

    #[test]
    fn try_lock_rejects_non_up_input_version_when_another_version_holds_read_or_local_only_output_lock() {
        use crate::{hotstuff::substate_store::LockFailedError, traits::WriteableSubstateStore};

        let replica = Replica::new();
        let substate_id = component_id(0x20);
        replica.add_substate(&substate_id);
        let v0 = VersionedSubstateId::new(substate_id.clone(), SubstateVersion::ZERO);
        let v1 = VersionedSubstateId::new(substate_id.clone(), SubstateVersion::new(1));
        let v2 = VersionedSubstateId::new(substate_id.clone(), SubstateVersion::new(2));

        replica
            .store
            .with_read_tx(|tx| {
                let mut store = PendingSubstateStore::init(tx, replica.candidate.as_leaf(), NUM_PRESHARDS)?;
                let tx1 = TransactionId::new([1; 32]);
                let status = store
                    .try_lock_all(
                        tx1,
                        [
                            VersionedSubstateIdLockIntent::write(v0.clone(), true),
                            VersionedSubstateIdLockIntent::output(v1.clone()),
                        ],
                        true,
                    )
                    .unwrap();
                assert!(!status.is_any_failed(), "{status:?}");
                let mut diff = SubstateDiff::new();
                diff.down(substate_id.clone(), v0.version());
                diff.up(substate_id, component(v1.version()));
                store.put_diff(&diff).unwrap();

                let tx2 = TransactionId::new([2; 32]);
                for bad_vid in [&v0, &v2] {
                    let status = store
                        .try_lock_all(tx2, [VersionedSubstateIdLockIntent::write(bad_vid.clone(), true)], true)
                        .unwrap();
                    assert!(
                        matches!(
                            status.hard_conflict(),
                            Some(LockFailedError::SubstateNotFound { id }) if id == bad_vid
                        ),
                        "{status:?}"
                    );
                }

                let tx3 = TransactionId::new([3; 32]);
                let status = store
                    .try_lock_all(tx3, [VersionedSubstateIdLockIntent::read(v1, true)], true)
                    .unwrap();
                assert!(!status.is_any_failed(), "{status:?}");

                let tx4 = TransactionId::new([4; 32]);
                for bad_vid in [&v0, &v2] {
                    let status = store
                        .try_lock_all(tx4, [VersionedSubstateIdLockIntent::read(bad_vid.clone(), true)], false)
                        .unwrap();
                    assert!(
                        matches!(
                            status.hard_conflict(),
                            Some(LockFailedError::SubstateNotFound { id }) if id == bad_vid
                        ),
                        "{status:?}"
                    );
                }
                Ok::<_, StorageError>(())
            })
            .unwrap();
    }

    #[test]
    fn try_lock_lets_local_only_input_use_a_version_another_local_only_transaction_is_creating() {
        use crate::hotstuff::substate_store::LockFailedError;

        let replica = Replica::new();
        let substate_id = component_id(0x21);
        replica.add_substate(&substate_id);
        let v0 = VersionedSubstateId::new(substate_id.clone(), SubstateVersion::ZERO);
        let v1 = VersionedSubstateId::new(substate_id.clone(), SubstateVersion::new(1));
        let v2 = VersionedSubstateId::new(substate_id, SubstateVersion::new(2));

        replica
            .store
            .with_read_tx(|tx| {
                let mut store = PendingSubstateStore::init(tx, replica.candidate.as_leaf(), NUM_PRESHARDS)?;
                // tx1 is creating v1 under a local-only OUTPUT lock; no diff is applied, so v1 is not UP.
                let tx1 = TransactionId::new([1; 32]);
                let status = store
                    .try_lock_all(
                        tx1,
                        [
                            VersionedSubstateIdLockIntent::write(v0.clone(), true),
                            VersionedSubstateIdLockIntent::output(v1.clone()),
                        ],
                        true,
                    )
                    .unwrap();
                assert!(!status.is_any_failed(), "{status:?}");

                // Any other version is still held to the UP check.
                let tx2 = TransactionId::new([2; 32]);
                let status = store
                    .try_lock_all(tx2, [VersionedSubstateIdLockIntent::read(v2.clone(), true)], true)
                    .unwrap();
                assert!(
                    matches!(
                        status.hard_conflict(),
                        Some(LockFailedError::SubstateNotFound { id }) if id == &v2
                    ),
                    "{status:?}"
                );

                // The version being created may be read by another local-only transaction before it is UP.
                let tx3 = TransactionId::new([3; 32]);
                let status = store
                    .try_lock_all(tx3, [VersionedSubstateIdLockIntent::read(v1, true)], true)
                    .unwrap();
                assert!(!status.is_any_failed(), "{status:?}");
                Ok::<_, StorageError>(())
            })
            .unwrap();
    }
}

/// The atom of a LocalPrepare or LocalAccept command.
fn multishard_atom(command: &Command) -> MultiShardAtom {
    match command {
        Command::LocalPrepare(atom) | Command::LocalAccept(atom) => atom.clone(),
        command => panic!("{command} is not a multi-shard command"),
    }
}

/// A replica of the committee holding the fee resource, with a pooled transaction that writes a local component and
/// creates one in the other committee. It executes here, so it prepares with an execution.
fn executing_cross_shard() -> (Replica, TransactionId) {
    let (local, foreign) = local_and_foreign_halves();
    let replica = Replica::in_committee(local, 2);
    let input = component_id_in(local);
    replica.add_substate(&input);
    let id = replica.pool_transaction(1, &[&input], Script {
        commit: true,
        new_outputs: vec![component_id_in(foreign)],
        ..Default::default()
    });
    (replica, id)
}

/// A replica of the committee holding the fee resource, with a pooled transaction that also writes a component in the
/// other committee. It cannot execute here, so it prepares by pledging its local inputs.
fn pledging_cross_shard() -> (Replica, TransactionId) {
    let (local, foreign) = local_and_foreign_halves();
    let replica = Replica::in_committee(local, 2);
    let input = component_id_in(local);
    replica.add_substate(&input);
    let id = replica.pool_transaction(1, &[&input, &component_id_in(foreign)], commits());
    (replica, id)
}

/// A replica of the committee holding the fee resource, with a pooled transaction whose local input does not exist
/// and that also writes a component in the other committee. It aborts while preparing.
fn aborting_cross_shard() -> (Replica, TransactionId) {
    let (local, foreign) = local_and_foreign_halves();
    let replica = Replica::in_committee(local, 2);
    let id = replica.pool_transaction(1, &[&component_id_in(local), &component_id_in(foreign)], commits());
    (replica, id)
}

/// A replica of the committee without the fee resource, with a pooled transaction whose inputs are all in the other
/// committee and pledged from it. This committee only creates its receipt.
fn output_only() -> (Replica, TransactionId) {
    let (input_group, local) = local_and_foreign_halves();
    let replica = Replica::in_committee(local, 2);
    let input = component_id_in(input_group);
    let id = replica.pool_transaction(1, &[&input], commits());
    replica.receive_input_pledges(&id, input_group, &[&input, &tari_token()]);
    (replica, id)
}

/// Three committees: the one holding the fee resource, another foreign one, and a local one that holds neither.
fn local_and_two_foreign_thirds() -> (ShardGroup, ShardGroup, ShardGroup) {
    let tari_token = VersionedSubstateId::new(tari_token(), SubstateVersion::ZERO).to_shard(NUM_PRESHARDS);
    let (with_token, others): (Vec<_>, Vec<_>) = NUM_PRESHARDS
        .all_shard_groups_iter(3)
        .partition(|group| group.contains(&tari_token));
    (others[0], with_token[0], others[1])
}

/// A replica of a committee that only creates the receipt of a pooled transaction whose inputs are in two other
/// committees. With `pledged_by_both`, both foreign committees have pledged their inputs and the transaction is ready
/// to leave the New stage. Otherwise only the committee holding the fee resource has pledged, and the transaction is
/// still waiting on the other.
fn output_only_with_two_foreign_input_groups(pledged_by_both: bool) -> (Replica, TransactionId) {
    let (local, first, second) = local_and_two_foreign_thirds();
    let replica = Replica::in_committee(local, 3);
    let first_input = component_id_in(first);
    let second_input = component_id_in(second);
    let id = replica.pool_transaction_with_readiness(1, &[&first_input, &second_input], commits(), pledged_by_both);
    replica.receive_input_pledges(&id, first, &[&first_input, &tari_token()]);
    if pledged_by_both {
        replica.receive_input_pledges(&id, second, &[&second_input]);
    }
    (replica, id)
}

/// A replica waiting on foreign input pledges for an output-only transaction, and the LocalAccept a replica holding
/// every pledge derives for it.
fn output_only_waiting_on_pledges() -> (Replica, TransactionId, MultiShardAtom) {
    let (ready, ready_id) = output_only_with_two_foreign_input_groups(true);
    let command = ready.honest_new_multishard_command(&ready_id);
    assert!(
        matches!(&command, Command::LocalAccept(atom) if atom.decision.is_commit()),
        "{command}"
    );
    let (replica, id) = output_only_with_two_foreign_input_groups(false);
    assert_eq!(id, ready_id);
    (replica, id, multishard_atom(&command))
}

fn assert_proposed_before_ready(evaluation: &Evaluation, expected_command: &str) {
    assert!(
        matches!(
            &evaluation.no_vote,
            Some(NoVoteReason::ProposedBeforeShardGroupsReady {
                stage: TransactionPoolStage::New,
                command,
                ..
            }) if *command == expected_command
        ),
        "{:?}",
        evaluation.no_vote
    );
}

fn assert_voted(evaluation: &Evaluation, stage: TransactionPoolStage, executed: bool) {
    assert!(evaluation.no_vote.is_none(), "{:?}", evaluation.no_vote);
    assert_eq!(evaluation.stages, [stage]);
    assert_eq!(evaluation.executed, [executed]);
}

mod local_prepare {
    use super::*;

    #[test]
    fn an_honest_executed_prepare_is_voted_for() {
        let (replica, id) = executing_cross_shard();
        let command = replica.honest_new_multishard_command(&id);
        assert!(matches!(command, Command::LocalPrepare(_)), "{command}");

        let evaluation = replica.evaluate(&[command]);

        assert_voted(&evaluation, TransactionPoolStage::LocalPrepared, true);
    }

    #[test]
    fn an_honest_pledging_prepare_is_voted_for() {
        let (replica, id) = pledging_cross_shard();
        let command = replica.honest_new_multishard_command(&id);
        assert!(matches!(command, Command::LocalPrepare(_)), "{command}");

        let evaluation = replica.evaluate(&[command]);

        assert_voted(&evaluation, TransactionPoolStage::LocalPrepared, false);
    }

    #[test]
    fn a_transaction_missing_from_the_pool_is_refused() {
        let (replica, id) = executing_cross_shard();
        let atom = MultiShardAtom {
            id: TransactionId::new([9; 32]),
            ..multishard_atom(&replica.honest_new_multishard_command(&id))
        };

        let evaluation = replica.evaluate(&[Command::LocalPrepare(atom)]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::TransactionNotInPool)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_transaction_past_the_new_stage_is_refused() {
        let (replica, id) = executing_cross_shard();
        let command = replica.honest_new_multishard_command(&id);
        replica.move_to_stage(&id, TransactionPoolStage::LocalPrepared);

        let evaluation = replica.evaluate(&[command]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::StageDisagreement {
                    stage: TransactionPoolStage::LocalPrepared,
                    expected: TransactionPoolStage::New,
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_local_only_transaction_is_refused() {
        let replica = Replica::new();
        let input = component_id(0x20);
        replica.add_substate(&input);
        let id = replica.pool_transaction(1, &[&input], commits());

        let evaluation = replica.evaluate(&[Command::LocalPrepare(MultiShardAtom {
            id,
            decision: Decision::Commit,
            evidence: Evidence::empty(),
            transaction_fee: FEE,
            leader_fee: None,
            fee_intent_only: false,
            locked_epoch: replica.candidate.to_locked_epoch(),
            outcome_hash: None,
        })]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::MultiShardProposedForLocalOnly)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_abort_proposed_for_a_commit_is_refused() {
        let (replica, id) = executing_cross_shard();
        let atom = MultiShardAtom {
            decision: Decision::Abort(AbortReason::ExecutionFailure),
            ..multishard_atom(&replica.honest_new_multishard_command(&id))
        };

        let evaluation = replica.evaluate(&[Command::LocalPrepare(atom)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    local: Decision::Commit,
                    remote: Decision::Abort(AbortReason::ExecutionFailure),
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_different_transaction_fee_is_refused() {
        let (replica, id) = executing_cross_shard();
        let honest = multishard_atom(&replica.honest_new_multishard_command(&id));
        let atom = MultiShardAtom {
            transaction_fee: honest.transaction_fee + 1,
            ..honest
        };

        let evaluation = replica.evaluate(&[Command::LocalPrepare(atom)]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::FeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_different_outcome_is_refused() {
        let (replica, id) = executing_cross_shard();
        let honest = multishard_atom(&replica.honest_new_multishard_command(&id));
        assert!(honest.outcome_hash.is_some());

        for outcome_hash in [None, Some(Hash32::from_array([9; 32]))] {
            let atom = MultiShardAtom {
                outcome_hash,
                ..honest.clone()
            };
            let evaluation = replica.evaluate(&[Command::LocalPrepare(atom)]);

            assert!(
                matches!(
                    evaluation.no_vote,
                    Some(NoVoteReason::OutcomeDisagreement { local, proposed, .. })
                        if local == honest.outcome_hash && proposed == outcome_hash
                ),
                "{:?}",
                evaluation.no_vote
            );
        }
    }

    #[test]
    fn different_local_evidence_is_refused() {
        let (replica, id) = pledging_cross_shard();
        let atom = MultiShardAtom {
            evidence: Evidence::empty(),
            ..multishard_atom(&replica.honest_new_multishard_command(&id))
        };

        let evaluation = replica.evaluate(&[Command::LocalPrepare(atom)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::InvalidEvidence {
                    reason: InvalidEvidenceReason::MismatchedEvidence
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_transaction_with_a_deferrable_lock_conflict_is_refused() {
        let (local, foreign) = local_and_foreign_halves();
        let replica = Replica::in_committee(local, 2);
        let shared = component_id_in(local);
        replica.add_substate(&shared);
        let first = replica.pool_transaction(1, &[&shared, &component_id_in(foreign)], commits());
        let second = replica.pool_transaction(2, &[&shared, &component_id_in(foreign)], commits());
        let first_cmd = replica.honest_new_multishard_command(&first);
        let second_cmd = replica.honest_new_multishard_command(&second);

        let evaluation = replica.evaluate(&[first_cmd, second_cmd]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::ConflictingTransactionProposed { transaction_id, .. })
                    if transaction_id == second
            ),
            "{:?}",
            evaluation.no_vote
        );
    }
}

mod local_accept_from_new {
    use super::*;

    #[test]
    fn an_honest_abort_is_voted_for() {
        let (replica, id) = aborting_cross_shard();
        let command = replica.honest_new_multishard_command(&id);
        assert!(
            matches!(&command, Command::LocalAccept(atom) if atom.decision.is_abort()),
            "{command}"
        );

        let evaluation = replica.evaluate(&[command]);

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
    }

    #[test]
    fn an_honest_output_only_commit_is_voted_for() {
        let (replica, id) = output_only();
        let command = replica.honest_new_multishard_command(&id);
        assert!(
            matches!(&command, Command::LocalAccept(atom) if atom.decision.is_commit() && atom.leader_fee.is_some()),
            "{command}"
        );

        let evaluation = replica.evaluate(&[command]);

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
    }

    /// An output-only shard group executes after the input shard groups have accepted the transaction. If it reaches
    /// another outcome than they did, it accepts the transaction as an abort, which aborts it everywhere.
    #[test]
    fn an_output_only_execution_that_reaches_another_outcome_than_the_input_group_aborts() {
        let (replica, id) = output_only();
        replica.record_outcome_in_parent(&id, Hash32::from_array([9; 32]));

        let command = replica.honest_new_multishard_command(&id);
        assert!(matches!(command, Command::LocalAccept(_)), "{command}");
        let atom = multishard_atom(&command);
        assert_eq!(atom.decision, Decision::Abort(AbortReason::ExecutionOutcomeMismatch));
        assert_eq!(atom.outcome_hash, None);

        let evaluation = replica.evaluate(&[command]);

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
        assert_eq!(evaluation.reject_reasons, [Some(RejectReason::Abort {
            reason: AbortReason::ExecutionOutcomeMismatch
        })]);
    }

    #[test]
    fn an_output_only_commit_pledged_by_every_foreign_group_is_voted_for() {
        let (replica, id) = output_only_with_two_foreign_input_groups(true);
        let command = replica.honest_new_multishard_command(&id);

        let evaluation = replica.evaluate(&[command]);

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
    }

    #[test]
    fn an_output_only_commit_waiting_on_foreign_pledges_is_refused() {
        let (replica, _, atom) = output_only_waiting_on_pledges();

        let evaluation = replica.evaluate(&[Command::LocalAccept(atom)]);

        assert_proposed_before_ready(&evaluation, "LocalAccept");
    }

    #[test]
    fn a_transaction_that_prepares_is_refused() {
        let (replica, id) = executing_cross_shard();
        let atom = multishard_atom(&replica.honest_new_multishard_command(&id));

        let evaluation = replica.evaluate(&[Command::LocalAccept(atom)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::CommandDisagreement {
                    local: "LocalPrepare",
                    remote: "LocalAccept",
                    ..
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_commit_proposed_for_an_abort_is_refused() {
        let (replica, id) = aborting_cross_shard();
        let atom = MultiShardAtom {
            decision: Decision::Commit,
            ..multishard_atom(&replica.honest_new_multishard_command(&id))
        };

        let evaluation = replica.evaluate(&[Command::LocalAccept(atom)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    remote: Decision::Commit,
                    ..
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_different_transaction_fee_is_refused() {
        let (replica, id) = output_only();
        let honest = multishard_atom(&replica.honest_new_multishard_command(&id));
        let atom = MultiShardAtom {
            transaction_fee: honest.transaction_fee + 1,
            ..honest
        };

        let evaluation = replica.evaluate(&[Command::LocalAccept(atom)]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::FeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_commit_without_a_leader_fee_is_refused() {
        let (replica, id) = output_only();
        let atom = MultiShardAtom {
            leader_fee: None,
            ..multishard_atom(&replica.honest_new_multishard_command(&id))
        };

        let evaluation = replica.evaluate(&[Command::LocalAccept(atom)]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::NoLeaderFee)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_different_leader_fee_is_refused() {
        let (replica, id) = output_only();
        let atom = MultiShardAtom {
            leader_fee: Some(local_leader_fee()),
            ..multishard_atom(&replica.honest_new_multishard_command(&id))
        };

        let evaluation = replica.evaluate(&[Command::LocalAccept(atom)]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::LeaderFeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_abort_with_a_leader_fee_is_refused() {
        let (replica, id) = aborting_cross_shard();
        let atom = MultiShardAtom {
            leader_fee: Some(local_leader_fee()),
            ..multishard_atom(&replica.honest_new_multishard_command(&id))
        };

        let evaluation = replica.evaluate(&[Command::LocalAccept(atom)]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::LeaderFeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn different_evidence_is_refused() {
        let (replica, id) = output_only();
        let atom = MultiShardAtom {
            evidence: Evidence::empty(),
            ..multishard_atom(&replica.honest_new_multishard_command(&id))
        };

        let evaluation = replica.evaluate(&[Command::LocalAccept(atom)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::InvalidEvidence {
                    reason: InvalidEvidenceReason::MismatchedEvidence
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }
}

/// Rules a replica enforces by comparing a proposed command for a New cross-shard transaction with the one it derives.
mod new_multishard_rules {
    use super::*;

    fn assert_command_disagreement(evaluation: &Evaluation, local: &str, remote: &str) {
        assert!(
            matches!(
                &evaluation.no_vote,
                Some(NoVoteReason::CommandDisagreement { local: l, remote: r, .. }) if *l == local && *r == remote
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_prepare_for_an_abort_is_refused() {
        let (replica, id) = aborting_cross_shard();
        let atom = multishard_atom(&replica.honest_new_multishard_command(&id));

        let evaluation = replica.evaluate(&[Command::LocalPrepare(atom)]);

        assert_command_disagreement(&evaluation, "LocalAccept", "LocalPrepare");
    }

    #[test]
    fn a_prepare_for_an_output_only_transaction_is_refused() {
        let (replica, id) = output_only();
        let atom = multishard_atom(&replica.honest_new_multishard_command(&id));

        let evaluation = replica.evaluate(&[Command::LocalPrepare(atom)]);

        assert_command_disagreement(&evaluation, "LocalAccept", "LocalPrepare");
    }

    #[test]
    fn a_prepare_for_a_transaction_waiting_on_foreign_pledges_is_refused() {
        let (replica, _, atom) = output_only_waiting_on_pledges();

        let evaluation = replica.evaluate(&[Command::LocalPrepare(atom)]);

        assert_proposed_before_ready(&evaluation, "LocalPrepare");
    }

    #[test]
    fn a_prepare_with_a_leader_fee_is_refused() {
        let (replica, id) = executing_cross_shard();
        let atom = MultiShardAtom {
            leader_fee: Some(local_leader_fee()),
            ..multishard_atom(&replica.honest_new_multishard_command(&id))
        };

        let evaluation = replica.evaluate(&[Command::LocalPrepare(atom)]);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::LeaderFeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_prepare_with_different_foreign_evidence_is_refused() {
        let (replica, id) = pledging_cross_shard();
        let mut atom = multishard_atom(&replica.honest_new_multishard_command(&id));
        atom.evidence.add_shard_group(ShardGroup::all_shards(NUM_PRESHARDS));

        let evaluation = replica.evaluate(&[Command::LocalPrepare(atom)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::InvalidEvidence {
                    reason: InvalidEvidenceReason::MismatchedEvidence
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_abort_for_a_different_reason_is_refused() {
        let (replica, id) = aborting_cross_shard();
        let honest = multishard_atom(&replica.honest_new_multishard_command(&id));
        assert_eq!(honest.decision, Decision::Abort(AbortReason::OneOrMoreInputsNotFound));
        let atom = MultiShardAtom {
            decision: Decision::Abort(AbortReason::ExecutionFailure),
            ..honest
        };

        let evaluation = replica.evaluate(&[Command::LocalAccept(atom)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    local: Decision::Abort(AbortReason::OneOrMoreInputsNotFound),
                    remote: Decision::Abort(AbortReason::ExecutionFailure),
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_accept_with_a_certificate_in_its_evidence_is_refused() {
        let (replica, id) = output_only();
        let mut atom = multishard_atom(&replica.honest_new_multishard_command(&id));
        let (input_group, _) = local_and_foreign_halves();
        atom.evidence.add_shard_group(input_group).set_prepare_qc(PcId::zero());

        let evaluation = replica.evaluate(&[Command::LocalAccept(atom)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::InvalidEvidence {
                    reason: InvalidEvidenceReason::MismatchedEvidence
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }
}

/// A replica that has prepared and accepted [`executing_cross_shard`]'s transaction, whose execution settles a fee
/// intent, and the output pledge the other shard group sends for the output it creates there.
fn accepted_cross_shard_with_fee_intent_and_output_pledge() -> (Replica, TransactionId, SubstatePledge) {
    let (local, foreign) = local_and_foreign_halves();
    let mut replica = Replica::in_committee(local, 2);
    let input = component_id_in(local);
    replica.add_substate(&input);
    let output = component_id_in(foreign);
    let id = replica.pool_transaction(1, &[&input], Script {
        commit: true,
        new_outputs: vec![output.clone()],
        fee_intent: true,
        ..Default::default()
    });
    let output_pledge = SubstatePledge::Output {
        substate_id: VersionedSubstateId::new(output, SubstateVersion::ZERO),
    };
    let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
    replica.prepare_in_parent(&prepare);
    replica.extend();
    let involved = NonZeroU64::new(prepare.evidence.num_shard_groups() as u64).unwrap();
    replica.accept_in_parent(&MultiShardAtom {
        leader_fee: Some(calculate_leader_fee(FEE, exhaust_burn(), involved)),
        ..prepare
    });
    (replica, id, output_pledge)
}

/// A replica that has prepared and accepted [`executing_cross_shard`]'s transaction, whose execution settles a fee
/// intent, holding the other shard group's pledge of the output it creates there.
fn accepted_cross_shard_with_fee_intent() -> (Replica, TransactionId) {
    let (_, foreign) = local_and_foreign_halves();
    let (replica, id, output_pledge) = accepted_cross_shard_with_fee_intent_and_output_pledge();
    replica
        .store
        .with_write_tx(|tx| tx.foreign_substate_pledges_save(&id, foreign, &vec![output_pledge]))
        .unwrap();
    (replica, id)
}

/// The record of transaction `id` after the other shard group's LocalAccept in the block, which commits only the
/// fee intent, and the fee-intent commit it switches the transaction to.
fn adopt_foreign_fee_intent_accept(
    replica: &Replica,
    id: &TransactionId,
) -> (TransactionPoolRecord, TransactionExecution) {
    let (_, foreign) = local_and_foreign_halves();
    let mut rec = replica.pending_record(id);
    let execution = adopt_fee_intent_commit(id, replica.pending_execution(id)).unwrap();
    rec.set_fee_intent_only(true)
        .set_transaction_fee(execution.transaction_fee())
        .set_exhaust_burn(execution.exhaust_burn());
    let involved = NonZeroU64::new(rec.evidence().num_shard_groups() as u64).unwrap();
    let leader_fee = rec.calculate_leader_fee(involved);
    rec.set_leader_fee(leader_fee);
    rec.evidence_mut()
        .add_shard_group(foreign)
        .set_prepare_qc(PcId::zero())
        .set_accept_qc(PcId::zero());
    (rec, execution)
}

fn all_accept_atom(rec: &TransactionPoolRecord) -> MultiShardAtom {
    MultiShardAtom {
        leader_fee: rec.leader_fee().cloned(),
        ..rec.get_current_multi_shard_atom().unwrap()
    }
}

mod all_accept {
    use super::*;

    /// A foreign LocalAccept earlier in the block that switches the transaction to its fee-intent commit leaves that
    /// commit as the diff the AllAccept applies.
    #[test]
    fn an_accept_after_a_foreign_proposal_in_the_block_switched_it_to_its_fee_intent_applies_the_fee_intent() {
        let (replica, id) = accepted_cross_shard_with_fee_intent();
        let (rec, execution) = adopt_foreign_fee_intent_accept(&replica, &id);
        let receipt = SubstateId::TransactionReceipt(TransactionReceiptAddress::from(id));

        let evaluation = replica.evaluate_after(&[Command::AllAccept(all_accept_atom(&rec))], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
            change_set.add_transaction_execution(id, execution).unwrap();
        });

        assert_voted(&evaluation, TransactionPoolStage::AllAccepted, true);
        assert_eq!(evaluation.ups, [receipt]);
    }

    /// A foreign LocalAccept earlier in the block that pledges the output the transaction creates in that shard group
    /// satisfies the foreign-pledge requirement of an AllAccept in the same block.
    #[test]
    fn an_all_accept_after_a_foreign_proposal_in_the_block_pledged_the_foreign_output_is_voted_for() {
        let (_, foreign) = local_and_foreign_halves();
        let (replica, id) = accepted_cross_shard_with_fee_intent();
        replica
            .store
            .with_write_tx(|tx| tx.foreign_substate_pledges_remove_many([&id]))
            .unwrap();
        let (rec, execution) = adopt_foreign_fee_intent_accept(&replica, &id);
        let output_pledge = SubstatePledge::Output {
            substate_id: VersionedSubstateId::new(component_id_in(foreign), SubstateVersion::ZERO),
        };

        let evaluation = replica.evaluate_after(&[Command::AllAccept(all_accept_atom(&rec))], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
            change_set.add_transaction_execution(id, execution).unwrap();
            change_set.add_foreign_pledges(&id, foreign, vec![output_pledge]);
        });

        assert_voted(&evaluation, TransactionPoolStage::AllAccepted, true);
    }

    #[test]
    fn an_accept_of_a_fee_intent_only_transaction_holding_its_full_execution_is_refused() {
        let (replica, id) = accepted_cross_shard_with_fee_intent();
        let (rec, _) = adopt_foreign_fee_intent_accept(&replica, &id);

        let evaluation = replica.evaluate_after(&[Command::AllAccept(all_accept_atom(&rec))], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
        });

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::FeeIntentExecutionMismatch {
                    fee_intent_only: true,
                    execution_fee_intent_only: false,
                    ..
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    /// The AllAccept applies this shard group's own execution, so it is refused if the shard groups agreed on another
    /// outcome than that execution reached.
    #[test]
    fn an_accept_of_another_outcome_than_the_execution_reached_is_refused() {
        let (replica, id) = accepted_cross_shard_with_fee_intent();
        let (mut rec, execution) = adopt_foreign_fee_intent_accept(&replica, &id);
        let agreed = Hash32::from_array([9; 32]);
        rec.set_outcome_hash(Some(agreed));

        let evaluation = replica.evaluate_after(&[Command::AllAccept(all_accept_atom(&rec))], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
            change_set.add_transaction_execution(id, execution).unwrap();
        });

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::OutcomeExecutionMismatch {
                    transaction_id,
                    agreed: Some(hash),
                    executed: Some(_),
                }) if transaction_id == id && hash == agreed
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_accept_whose_foreign_pledges_were_received_in_the_block_is_voted_for() {
        let (_, foreign) = local_and_foreign_halves();
        let (replica, id, output_pledge) = accepted_cross_shard_with_fee_intent_and_output_pledge();
        let (rec, execution) = adopt_foreign_fee_intent_accept(&replica, &id);

        let evaluation = replica.evaluate_after(&[Command::AllAccept(all_accept_atom(&rec))], |change_set| {
            change_set.add_foreign_pledges(&id, foreign, vec![output_pledge]);
            change_set.set_next_transaction_update(rec).unwrap();
            change_set.add_transaction_execution(id, execution).unwrap();
        });

        assert_voted(&evaluation, TransactionPoolStage::AllAccepted, true);
    }
}

/// A replica that has prepared [`pledging_cross_shard`]'s transaction and holds the other shard group's pledge of its
/// input there, with the record ready for LocalAccept. The transaction's execution also creates a local component
/// that already exists, so locking its outputs at LocalAccept fails. Returns the record and the LocalAccept(ABORT)
/// an honest proposer derives from it.
fn prepared_cross_shard_creating_an_existing_output() -> (Replica, TransactionPoolRecord, MultiShardAtom) {
    let (local, foreign) = local_and_foreign_halves();
    let replica = Replica::in_committee(local, 2);
    let input = component_id_in(local);
    replica.add_substate(&input);
    let existing = (0x20..=u8::MAX)
        .map(component_id)
        .filter(|id| replica.committee.includes_substate_id(id))
        .find(|id| *id != input)
        .expect("a second seed falls in the shard group");
    replica.add_substate(&existing);
    let foreign_input = component_id_in(foreign);
    let id = replica.pool_transaction(1, &[&input, &foreign_input], Script {
        commit: true,
        new_outputs: vec![existing],
        ..Default::default()
    });
    let command = replica.honest_new_multishard_command(&id);
    assert!(command.is_local_prepare(), "{command}");
    replica.prepare_in_parent(&multishard_atom(&command));
    replica.receive_input_pledges(&id, foreign, &[&foreign_input]);

    let mut rec = replica.pending_record(&id);
    rec.evidence_mut().add_shard_group(foreign).set_prepare_qc(PcId::zero());
    rec.set_ready(true);
    let mut honest_abort = rec.clone();
    honest_abort.update_from_execution(
        NUM_PRESHARDS,
        replica.committee.num_committees(),
        &TransactionExecution::abort(&id, RejectReason::FailedToLockOutputs("exists".to_string())),
    );
    let atom = honest_abort.get_current_multi_shard_atom().unwrap();
    assert_eq!(atom.decision, Decision::Abort(AbortReason::LockOutputsFailed));
    (replica, rec, atom)
}

mod local_accept_from_local_prepared {
    use super::*;

    /// What the proposer leaves behind when it sequences a LocalPrepared transaction in the candidate block.
    struct ProposedLocalAccept {
        command: Option<Command>,
        pledge_bytes: usize,
        new_locks: Vec<String>,
    }

    /// The LocalAccept the proposer sequences for `rec` in the candidate block, with a block pledge budget of
    /// `max_pledge_bytes`.
    fn propose_local_accept(
        replica: &Replica,
        rec: TransactionPoolRecord,
        max_pledge_bytes: usize,
    ) -> ProposedLocalAccept {
        replica
            .store
            .with_read_tx(|tx| {
                let mut substate_store = PendingSubstateStore::init(tx, replica.candidate.as_leaf(), NUM_PRESHARDS)?
                    .with_pledge_budget(max_pledge_bytes);
                let mut change_set = ProposedBlockChangeSet::new(replica.candidate.as_leaf());
                let sequencer = CommandSequencer::for_proposal(
                    &replica.manager,
                    &replica.committee,
                    replica.candidate.as_leaf(),
                    replica.candidate.epoch(),
                    replica.candidate.to_locked_epoch(),
                    usize::MAX,
                );
                let transaction_id = *rec.id();
                let command = match sequencer
                    .sequence(rec, false, &mut substate_store, &change_set)
                    .unwrap()
                {
                    Ok(derived) => Some(
                        sequencer
                            .commit(derived, &mut change_set, &mut BlockTotals::default())
                            .unwrap(),
                    ),
                    Err(_) => {
                        substate_store.release_new_locks(&transaction_id);
                        None
                    },
                };
                Ok::<_, StorageError>(ProposedLocalAccept {
                    command,
                    pledge_bytes: substate_store.pledge_bytes(),
                    new_locks: substate_store
                        .new_locks()
                        .iter()
                        .map(|lock| format!("{lock:?}"))
                        .collect(),
                })
            })
            .unwrap()
    }

    fn evaluate_accept(replica: &Replica, rec: TransactionPoolRecord, atom: MultiShardAtom) -> Evaluation {
        replica.evaluate_after(&[Command::LocalAccept(atom)], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
        })
    }

    #[test]
    fn an_honest_abort_after_failing_to_lock_outputs_is_voted_for() {
        let (replica, rec, abort) = prepared_cross_shard_creating_an_existing_output();

        let evaluation = evaluate_accept(&replica, rec, abort);

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
    }

    #[test]
    fn a_commit_after_failing_to_lock_outputs_is_refused() {
        let (replica, rec, abort) = prepared_cross_shard_creating_an_existing_output();
        let commit = MultiShardAtom {
            decision: Decision::Commit,
            ..abort
        };

        let evaluation = evaluate_accept(&replica, rec, commit);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    local: Decision::Abort(AbortReason::LockOutputsFailed),
                    remote: Decision::Commit,
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_abort_with_a_transaction_fee_after_failing_to_lock_outputs_is_refused() {
        let (replica, rec, abort) = prepared_cross_shard_creating_an_existing_output();
        let with_fee = MultiShardAtom {
            transaction_fee: FEE,
            ..abort
        };

        let evaluation = evaluate_accept(&replica, rec, with_fee);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::FeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_abort_with_a_leader_fee_after_failing_to_lock_outputs_is_refused() {
        let (replica, rec, abort) = prepared_cross_shard_creating_an_existing_output();
        let with_leader_fee = MultiShardAtom {
            leader_fee: Some(local_leader_fee()),
            ..abort
        };

        let evaluation = evaluate_accept(&replica, rec, with_leader_fee);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::LeaderFeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_abort_with_different_evidence_after_failing_to_lock_outputs_is_refused() {
        let (replica, rec, abort) = prepared_cross_shard_creating_an_existing_output();
        let (_, foreign) = local_and_foreign_halves();
        let undeclared = (0x20..=u8::MAX)
            .map(component_id)
            .filter(|id| *id != component_id_in(foreign))
            .find(|id| !replica.committee.includes_substate_id(id))
            .expect("a second seed falls in the foreign shard group");
        let mut forged_evidence = abort.evidence.clone();
        forged_evidence.insert_unpledged_from_substate_id(
            NUM_PRESHARDS,
            replica.committee.num_committees(),
            undeclared,
        );
        let forged = MultiShardAtom {
            evidence: forged_evidence,
            ..abort
        };

        let evaluation = evaluate_accept(&replica, rec, forged);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::InvalidEvidence {
                    reason: InvalidEvidenceReason::MismatchedEvidence,
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    /// The execution a foreign proposal in the block left for the transaction, such as the fee-intent commit another
    /// shard group switched it to, is the one the transaction's LocalAccept locks.
    #[test]
    fn an_accept_after_a_foreign_proposal_in_the_block_replaced_the_execution_is_voted_for() {
        let (replica, id) = executing_cross_shard();
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        let execution = replica.pending_execution(&id);
        let involved = NonZeroU64::new(prepare.evidence.num_shard_groups() as u64).unwrap();
        let accept = MultiShardAtom {
            leader_fee: Some(calculate_leader_fee(FEE, exhaust_burn(), involved)),
            ..prepare
        };

        let evaluation = replica.evaluate_after(&[Command::LocalAccept(accept)], |change_set| {
            change_set.add_transaction_execution(id, execution).unwrap();
        });

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
    }

    /// A foreign LocalPrepare earlier in the block that pledges the transaction's foreign input satisfies the
    /// foreign-input-pledge requirement of a LocalAccept in the same block.
    #[test]
    fn an_accept_after_a_foreign_proposal_in_the_block_pledged_the_foreign_input_is_voted_for() {
        let (_, foreign) = local_and_foreign_halves();
        let foreign_input = component_id_in(foreign);
        let (replica, rec, abort) = prepared_cross_shard_creating_an_existing_output();
        let id = *rec.id();
        replica
            .store
            .with_write_tx(|tx| tx.foreign_substate_pledges_remove_many([&id]))
            .unwrap();
        let input_pledge = SubstatePledge::Input {
            substate_id: VersionedSubstateId::new(foreign_input, SubstateVersion::ZERO),
            is_write: true,
            substate: Box::new(component_value()),
        };

        let evaluation = replica.evaluate_after(&[Command::LocalAccept(abort)], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
            change_set.add_foreign_pledges(&id, foreign, vec![input_pledge]);
        });

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
    }

    #[test]
    fn an_accept_whose_foreign_input_pledges_were_received_in_the_block_is_voted_for() {
        let (local, foreign) = local_and_foreign_halves();
        let (replica, id) = pledging_cross_shard();
        let foreign_input = component_id_in(foreign);
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);

        let mut rec = replica.pending_record(&id);
        rec.evidence_mut().add_shard_group(foreign).set_prepare_qc(PcId::zero());
        rec.set_ready(true);

        let input_pledge = SubstatePledge::Input {
            substate_id: VersionedSubstateId::new(foreign_input.clone(), SubstateVersion::ZERO),
            is_write: true,
            substate: Box::new(component_value()),
        };
        let mut expected = rec.clone();
        for lock in [
            VersionedSubstateIdLockIntent::write(
                VersionedSubstateId::new(component_id_in(local), SubstateVersion::ZERO),
                false,
            )
            .with_pledged_value(&component_value()),
            VersionedSubstateIdLockIntent::write(VersionedSubstateId::new(foreign_input, SubstateVersion::ZERO), false)
                .with_pledged_value(&component_value()),
            VersionedSubstateIdLockIntent::output(VersionedSubstateId::new(
                component_id_in(local),
                SubstateVersion::new(1),
            )),
            VersionedSubstateIdLockIntent::output(VersionedSubstateId::new(
                component_id_in(foreign),
                SubstateVersion::new(1),
            )),
            VersionedSubstateIdLockIntent::output(VersionedSubstateId::new(
                SubstateId::TransactionReceipt(TransactionReceiptAddress::from(id)),
                SubstateVersion::ZERO,
            )),
        ] {
            expected
                .evidence_mut()
                .insert_from_lock_intent(NUM_PRESHARDS, replica.committee.num_committees(), lock);
        }
        let transaction = replica
            .store
            .with_read_tx(|tx| TransactionRecord::get(tx, &id))
            .unwrap();
        let receipt_hash = receipt_substate(transaction.transaction()).to_value_hash(NETWORK, Epoch::zero());
        expected
            .set_transaction_fee(FEE)
            .set_exhaust_burn(exhaust_burn())
            .set_outcome_hash(Some(hash_execution_outcome(&receipt_hash, None)));
        let involved = NonZeroU64::new(expected.evidence().num_shard_groups() as u64).unwrap();
        expected.set_leader_fee(expected.calculate_leader_fee(involved));
        let accept = expected.get_current_multi_shard_atom().unwrap();

        let evaluation = replica.evaluate_after(&[Command::LocalAccept(accept)], |change_set| {
            change_set.add_foreign_pledges(&id, foreign, vec![input_pledge]);
            change_set.set_next_transaction_update(rec).unwrap();
        });

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
    }

    /// A foreign LocalAccept may arrive before this shard group executes the transaction. If the execution then reaches
    /// another outcome, this shard group accepts the transaction as an abort, which aborts it everywhere.
    #[test]
    fn an_execution_that_reaches_another_outcome_than_a_foreign_accept_aborts() {
        let (_, foreign) = local_and_foreign_halves();
        let (replica, id) = pledging_cross_shard();
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        replica.receive_input_pledges(&id, foreign, &[&component_id_in(foreign)]);
        let mut rec = replica.pending_record(&id);
        rec.evidence_mut().add_shard_group(foreign).set_prepare_qc(PcId::zero());
        rec.set_outcome_hash(Some(Hash32::from_array([9; 32])));
        rec.set_ready(true);

        let proposed = propose_local_accept(&replica, rec.clone(), usize::MAX);
        assert!(proposed.new_locks.is_empty(), "{:?}", proposed.new_locks);
        let command = proposed.command.expect("the abort is proposed");
        assert!(matches!(command, Command::LocalAccept(_)), "{command}");
        let atom = multishard_atom(&command);
        assert_eq!(atom.decision, Decision::Abort(AbortReason::ExecutionOutcomeMismatch));
        assert_eq!(atom.outcome_hash, None);

        let evaluation = evaluate_accept(&replica, rec, atom);

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
        assert_eq!(evaluation.reject_reasons, [Some(RejectReason::Abort {
            reason: AbortReason::ExecutionOutcomeMismatch
        })]);
    }

    #[test]
    fn a_commit_proposed_for_an_aborted_local_prepared_transaction_is_refused() {
        let (replica, id) = executing_cross_shard();
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        let mut rec = replica.pending_record(&id);
        rec.set_remote_decision(Decision::Abort(AbortReason::ForeignPledgeInputConflict))
            .set_transaction_fee(0);
        let mut aborted_evidence = prepare.evidence.clone();
        aborted_evidence.abort();
        let forged_commit = MultiShardAtom {
            decision: Decision::Commit,
            transaction_fee: 0,
            leader_fee: None,
            evidence: aborted_evidence,
            ..prepare
        };

        let evaluation = replica.evaluate_after(&[Command::LocalAccept(forged_commit)], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
        });

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    local: Decision::Abort(AbortReason::ForeignPledgeInputConflict),
                    remote: Decision::Commit,
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_accept_whose_output_lock_fails_aborts_without_pledging_inputs() {
        let (local, foreign) = local_and_foreign_halves();
        let replica = Replica::in_committee(local, 2);
        let local_input = component_id_in(local);
        let foreign_input = component_id_in(foreign);
        replica.add_substate(&local_input);
        // Pick a second component in the local shard group that already exists so locking it as a new output fails
        let existing_output = (0x20..=u8::MAX)
            .map(component_id)
            .find(|id| {
                *id != local_input &&
                    local.contains(
                        &VersionedSubstateId::new(id.clone(), SubstateVersion::ZERO).to_shard(NUM_PRESHARDS),
                    )
            })
            .unwrap();
        replica.add_substate(&existing_output);

        let id = replica.pool_transaction(1, &[&local_input, &foreign_input], Script {
            commit: true,
            new_outputs: vec![existing_output],
            fee_intent: false,
            ..Default::default()
        });
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        replica.receive_input_pledges(&id, foreign, &[&foreign_input]);

        let mut ready_rec = replica.pending_record(&id);
        ready_rec
            .evidence_mut()
            .add_shard_group(foreign)
            .set_prepare_qc(PcId::zero());
        ready_rec.set_ready(true);

        let proposal = propose_local_accept(&replica, ready_rec.clone(), usize::MAX);
        assert_eq!(proposal.pledge_bytes, 0);
        assert!(proposal.new_locks.is_empty(), "{:?}", proposal.new_locks);
        let proposed = proposal.command.expect("proposes an aborting LocalAccept");

        let evaluation = replica.evaluate_after(&[proposed], |change_set| {
            change_set.set_next_transaction_update(ready_rec).unwrap();
        });

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
        assert_eq!(evaluation.pledge_bytes, 0);
    }

    #[test]
    fn a_proposer_deferring_an_accept_over_the_block_pledge_budget_releases_its_output_locks() {
        let (local, foreign) = local_and_foreign_halves();
        let replica = Replica::in_committee(local, 2);
        let local_input = component_id_in(local);
        let foreign_input = component_id_in(foreign);
        replica.add_substate(&local_input);

        let id = replica.pool_transaction(1, &[&local_input, &foreign_input], commits());
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        replica.receive_input_pledges(&id, foreign, &[&foreign_input]);

        let mut ready_rec = replica.pending_record(&id);
        ready_rec
            .evidence_mut()
            .add_shard_group(foreign)
            .set_prepare_qc(PcId::zero());
        ready_rec.set_ready(true);

        let proposal = propose_local_accept(&replica, ready_rec, 0);
        assert!(
            proposal.command.is_none(),
            "expected deferral, got {:?}",
            proposal.command
        );
        assert_eq!(proposal.pledge_bytes, 0);
        assert!(proposal.new_locks.is_empty(), "{:?}", proposal.new_locks);
    }

    /// A leader fee deposit updates a validator fee pool in place without regard to its locks, so the version a
    /// cross-shard fee claim locked when it prepared may be DOWN by the time the claim is accepted. The accept pledges
    /// the version the claim locked, at its size.
    #[test]
    fn an_accept_whose_locked_fee_pool_was_updated_in_place_is_proposed_and_voted_for() {
        assert_fee_claim_accepted_after(|replica, claim_key| {
            replica.deposit_leader_fee_in_parent(claim_key, 2_000);
        });
    }

    /// A claim can wait for its foreign pledges for longer than downed values are retained. The value of the version
    /// it locked outlives the epoch cleanup that follows the deposit.
    #[test]
    fn an_accept_whose_locked_fee_pool_was_updated_in_place_and_garbage_collected_is_proposed_and_voted_for() {
        assert_fee_claim_accepted_after(|replica, claim_key| {
            replica.commit_leader_fee_deposit(claim_key, 2_000);
            replica
                .store
                .with_write_tx(|tx| {
                    tx.epoch_cleanup_step(Epoch(1_000), EpochCleanupStep::DownedSubstateValues, usize::MAX)
                })
                .unwrap();
        });
    }

    /// Prepares a cross-shard claim on the replica's validator fee pool, has `supersede` replace the version it locked,
    /// then checks a proposer accepts the claim as a commit that pledges the locked version and a validator votes for
    /// it.
    fn assert_fee_claim_accepted_after(supersede: impl FnOnce(&Replica, &RistrettoPublicKeyBytes)) {
        let (local, foreign) = local_and_foreign_halves();
        let replica = Replica::in_committee(local, 2);
        let claim_key = RistrettoPublicKeyBytes::default();
        let pool = replica.add_fee_pool(&claim_key, 1_000);
        let foreign_input = component_id_in(foreign);
        let id = replica.pool_transaction(1, &[&pool, &foreign_input], commits());
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        let locked = VersionedSubstateId::new(pool.clone(), SubstateVersion::ZERO);
        assert!(
            prepare
                .evidence
                .get(&local)
                .unwrap()
                .all_pledged_inputs_iter()
                .any(|(input, lock)| *input == pool && lock.version == locked.version()),
            "the claim locks the pool's first version"
        );
        supersede(&replica, &claim_key);
        replica.receive_input_pledges(&id, foreign, &[&foreign_input]);

        let mut ready_rec = replica.pending_record(&id);
        ready_rec
            .evidence_mut()
            .add_shard_group(foreign)
            .set_prepare_qc(PcId::zero());
        ready_rec.set_ready(true);

        // The pool at the version the claim locked, and the fee resource every transaction reads
        let pledged_bytes = tari_bor::encoded_len(&pool) +
            tari_bor::encoded_len(&Substate::new(
                SubstateVersion::ZERO,
                ValidatorFeePool::new(claim_key, 1_000),
            )) +
            tari_bor::encoded_len(&tari_token()) +
            tari_bor::encoded_len(&component(SubstateVersion::ZERO));
        let proposal = propose_local_accept(&replica, ready_rec.clone(), usize::MAX);
        let proposed = proposal.command.expect("proposes the LocalAccept");
        assert!(
            proposed.local_accept().is_some_and(|atom| atom.decision.is_commit()),
            "{proposed}"
        );
        assert_eq!(proposal.pledge_bytes, pledged_bytes);

        let evaluation = replica.evaluate_after(&[proposed], |change_set| {
            change_set.set_next_transaction_update(ready_rec).unwrap();
        });

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
        assert_eq!(evaluation.decisions, vec![Decision::Commit]);
        assert_eq!(evaluation.pledge_bytes, proposal.pledge_bytes);
    }
}

mod pending_execution_reuse {
    use super::*;

    /// An execution `OnPropose` stored for a proposal that was never inserted is outside the candidate's chain scope
    /// when the proposal sits above the commit position.
    #[test]
    fn an_execution_for_an_unsaved_block_above_the_commit_position_is_not_reused() {
        let (replica, id) = executing_cross_shard();
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        let execution = replica.pending_execution(&id);

        let zero = Block::zero_block(NETWORK, NUM_PRESHARDS);
        let unsaved_commands = BlockCommands::init([Command::LocalPrepare(prepare)]).unwrap();
        let unsaved_block = child(&zero, replica.committee.shard_group(), unsaved_commands);

        let orphan_tx_id = TransactionId::new([0xAA; 32]);
        replica
            .store
            .with_write_tx(|tx| {
                execution
                    .for_block(unsaved_block.as_leaf(), orphan_tx_id)
                    .insert_if_required(tx)?;
                Ok::<_, StorageError>(())
            })
            .unwrap();

        let res = replica.store.with_read_tx(|tx| {
            BlockTransactionExecution::get_pending_for_block(tx, &orphan_tx_id, &replica.candidate.as_leaf())
        });
        assert!(matches!(res, Err(StorageError::NotFound { .. })), "{res:?}");
    }

    /// A proposal at the commit height that was never inserted is absent from the pending-chain index, like the
    /// committed block at that height, so only its absence from the block store keeps its execution from being reused.
    #[test]
    fn an_execution_for_an_unsaved_block_at_the_commit_height_is_not_reused() {
        let (replica, id) = executing_cross_shard();
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        let execution = replica.pending_execution(&id);

        let zero = Block::zero_block(NETWORK, NUM_PRESHARDS);
        let sibling_commands = BlockCommands::init([Command::LocalPrepare(prepare)]).unwrap();
        let unsaved_sibling = child(&zero, replica.committee.shard_group(), sibling_commands);

        let orphan_tx_id = TransactionId::new([0xAB; 32]);
        replica
            .store
            .with_write_tx(|tx| {
                execution
                    .for_block(unsaved_sibling.as_leaf(), orphan_tx_id)
                    .insert_if_required(tx)?;
                tx.blocks_set_qcs(replica.parent.id(), Some(&PcId::zero()), None)
            })
            .unwrap();

        let res = replica.store.with_read_tx(|tx| {
            BlockTransactionExecution::get_pending_for_block(tx, &orphan_tx_id, &replica.candidate.as_leaf())
        });
        assert!(matches!(res, Err(StorageError::NotFound { .. })), "{res:?}");
    }

    /// Proposing drops the executions of this node's previous proposal in the epoch when that proposal was never
    /// inserted, and keeps them when it was.
    #[test]
    fn proposing_drops_only_the_executions_of_an_uninserted_previous_proposal() {
        use tari_ootle_storage::consensus_models::{BookkeepingModel, LockConflict};

        use crate::hotstuff::on_propose::drop_executions_of_uninserted_proposal;

        let (replica, id) = executing_cross_shard();
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        let execution = replica.pending_execution(&id);

        let unsaved_commands = BlockCommands::init([Command::LocalPrepare(prepare)]).unwrap();
        let unsaved = child(&replica.candidate, replica.committee.shard_group(), unsaved_commands);
        let orphan_tx_id = TransactionId::new([0xAC; 32]);
        let conflict = LockConflict {
            transaction_id: orphan_tx_id,
            existing_lock: SubstateLockType::Write,
            requested_lock: SubstateLockType::Write,
            is_local_only: false,
        };

        let num_executions = |block: &Block| {
            replica
                .store
                .with_read_tx(|tx| tx.block_transaction_executions_get_all_for_block(block.id()))
                .unwrap()
                .len()
        };
        let is_lock_conflicted = || {
            !replica
                .store
                .with_read_tx(|tx| tx.transaction_pool_any(true, |rec| *rec.id() == id))
                .unwrap()
        };

        replica
            .store
            .with_write_tx(|tx| {
                execution
                    .clone()
                    .for_block(replica.candidate.as_leaf(), orphan_tx_id)
                    .insert_if_required(tx)?;
                tx.lock_conflicts_insert_all(replica.candidate.id(), [(&id, &vec![conflict])])?;
                replica.candidate.as_last_proposed().set(tx)?;
                drop_executions_of_uninserted_proposal(tx, replica.candidate.epoch())
            })
            .unwrap();
        assert_eq!(num_executions(&replica.candidate), 1);
        assert!(is_lock_conflicted());

        replica
            .store
            .with_write_tx(|tx| {
                tx.lock_conflicts_remove_by_block_id(replica.candidate.id())?;
                execution
                    .for_block(unsaved.as_leaf(), orphan_tx_id)
                    .insert_if_required(tx)?;
                tx.lock_conflicts_insert_all(unsaved.id(), [(&id, &vec![conflict])])?;
                unsaved.as_last_proposed().set(tx)?;
                drop_executions_of_uninserted_proposal(tx, unsaved.epoch())
            })
            .unwrap();
        assert_eq!(num_executions(&unsaved), 0);
        assert!(!is_lock_conflicted());
    }
}

mod locked_epoch {
    use tari_engine_types::fees::ExhaustBurnRate;

    use super::*;

    fn pinned_to(like: &LockedEpoch, epoch: Epoch, rate_bps: u16) -> LockedEpoch {
        LockedEpoch::new(epoch, *like.hash(), ExhaustBurnRate::try_new(rate_bps).unwrap())
    }

    /// A pin naming a higher rate than the replica's own block, for the same epoch.
    fn higher_rate_than(block_pin: &LockedEpoch) -> LockedEpoch {
        pinned_to(
            block_pin,
            block_pin.epoch(),
            block_pin.exhaust_burn_rate().as_bps() + 100,
        )
    }

    fn assert_locked_epoch_disagreement(evaluation: &Evaluation, proposed: &LockedEpoch) {
        assert!(
            matches!(
                &evaluation.no_vote,
                Some(NoVoteReason::LockedEpochDisagreement { proposed: p, .. }) if p == proposed
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_prepare_pinned_elsewhere_than_the_block_is_refused() {
        let (replica, id) = executing_cross_shard();
        let honest = multishard_atom(&replica.honest_new_multishard_command(&id));
        assert_eq!(honest.locked_epoch, replica.candidate.to_locked_epoch());
        let other = higher_rate_than(&honest.locked_epoch);
        let atom = MultiShardAtom {
            locked_epoch: other.clone(),
            ..honest
        };

        let evaluation = replica.evaluate(&[Command::LocalPrepare(atom)]);

        assert_locked_epoch_disagreement(&evaluation, &other);
    }

    #[test]
    fn an_accept_pinned_elsewhere_than_the_prepare_is_refused() {
        let (replica, id) = executing_cross_shard();
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        let involved = NonZeroU64::new(prepare.evidence.num_shard_groups() as u64).unwrap();
        let other = higher_rate_than(&prepare.locked_epoch);
        let accept = MultiShardAtom {
            leader_fee: Some(calculate_leader_fee(FEE, exhaust_burn(), involved)),
            locked_epoch: other.clone(),
            ..prepare
        };

        let evaluation = replica.evaluate(&[Command::LocalAccept(accept)]);

        assert_locked_epoch_disagreement(&evaluation, &other);
    }

    /// An output-only shard group first pins the transaction from a foreign LocalAccept. It executes under that pin
    /// even where its own block's pin would sort earlier.
    #[test]
    fn an_output_only_accept_carries_the_pin_the_input_groups_accepted_with() {
        let (replica, id) = output_only();
        let block_pin = replica.candidate.to_locked_epoch();
        let foreign_pin = higher_rate_than(&block_pin);
        replica.pin_in_parent(&id, foreign_pin.clone());

        let command = replica.honest_new_multishard_command(&id);
        let honest = multishard_atom(&command);
        assert!(matches!(command, Command::LocalAccept(_)), "{command}");
        assert_eq!(honest.locked_epoch, foreign_pin);

        let evaluation = replica.evaluate(&[command]);
        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);

        let repinned = MultiShardAtom {
            locked_epoch: block_pin.clone(),
            ..honest
        };
        let evaluation = replica.evaluate(&[Command::LocalAccept(repinned)]);
        assert_locked_epoch_disagreement(&evaluation, &block_pin);
    }

    /// An output-only shard group still in an earlier epoch than the pin it learnt waits until it reaches that epoch.
    #[test]
    fn an_output_only_accept_in_an_earlier_epoch_than_its_pin_is_refused() {
        let (replica, id) = output_only();
        let honest = multishard_atom(&replica.honest_new_multishard_command(&id));
        let block_epoch = replica.candidate.epoch();
        let later = pinned_to(&honest.locked_epoch, block_epoch + Epoch(1), 0);
        replica.pin_in_parent(&id, later.clone());

        let evaluation = replica.evaluate(&[Command::LocalAccept(MultiShardAtom {
            locked_epoch: later.clone(),
            ..honest
        })]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::LockedEpochAfterBlock { locked_epoch, block_epoch: b, .. })
                    if locked_epoch == later.epoch() && b == block_epoch
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn sequencing_a_new_transaction_before_its_min_epoch_is_refused() {
        let replica = Replica::new();
        let input = component_id(0x20);
        replica.add_substate(&input);
        let block_epoch = replica.candidate.epoch();
        let min_epoch = block_epoch + Epoch(1);

        let transaction = (0u64..)
            .map(|attempt| {
                Transaction::builder_localnet(Epoch(100))
                    .with_min_epoch(Some(min_epoch))
                    .add_input(SubstateRequirement::unversioned(input.clone()))
                    .build_and_seal(&PrivateKey::from(9_000 + attempt))
            })
            .find(|tx| {
                let receipt = SubstateId::TransactionReceipt(TransactionReceiptAddress::from(tx.calculate_id()));
                replica.committee.includes_substate_id(&receipt)
            })
            .unwrap();
        let id = transaction.calculate_id();
        replica.executor.script(id, commits());
        replica
            .store
            .with_write_tx(|tx| {
                TransactionRecord::new(transaction).insert(tx)?;
                tx.transaction_pool_insert_new(id, Decision::Commit, &Evidence::empty(), true, false, Epoch(100), 0)
            })
            .unwrap();

        let rec = replica
            .store
            .with_read_tx(|tx| tx.transaction_pool_get_all(usize::MAX))
            .unwrap()
            .into_iter()
            .find(|r| r.id() == &id)
            .unwrap();
        replica
            .store
            .with_read_tx(|tx| {
                let mut substate_store = PendingSubstateStore::init(tx, replica.candidate.as_leaf(), NUM_PRESHARDS)?;
                let change_set = ProposedBlockChangeSet::new(replica.candidate.as_leaf());
                let sequencer = CommandSequencer::for_proposal(
                    &replica.manager,
                    &replica.committee,
                    replica.candidate.as_leaf(),
                    replica.candidate.epoch(),
                    replica.candidate.to_locked_epoch(),
                    usize::MAX,
                );
                let res = sequencer
                    .sequence(rec, false, &mut substate_store, &change_set)
                    .unwrap();
                assert!(
                    matches!(
                        &res,
                        Err(refusal) if matches!(
                            refusal.reason,
                            NoVoteReason::MinEpochAfterBlock {
                                transaction_id,
                                min_epoch: m,
                                block_epoch: b,
                            } if transaction_id == id && m == min_epoch && b == block_epoch
                        )
                    ),
                    "expected proposer CommandSequencer to refuse with MinEpochAfterBlock, got {res:?}",
                );
                Ok::<_, StorageError>(())
            })
            .unwrap();

        let evaluation = replica.evaluate_local_only(&[committing(id)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::MinEpochAfterBlock {
                    transaction_id,
                    min_epoch: m,
                    block_epoch: b,
                }) if transaction_id == id && m == min_epoch && b == block_epoch
            ),
            "expected MinEpochAfterBlock, got {:?}",
            evaluation.no_vote
        );
    }

    /// Pools a transaction that writes `input` and may not run before `min_epoch`.
    fn pool_with_min_epoch(replica: &Replica, input: &SubstateId, min_epoch: Epoch) -> TransactionId {
        let transaction = (0u64..)
            .map(|attempt| {
                Transaction::builder_localnet(Epoch(100))
                    .with_min_epoch(Some(min_epoch))
                    .add_input(SubstateRequirement::unversioned(input.clone()))
                    .build_and_seal(&PrivateKey::from(9_500 + attempt))
            })
            .find(|tx| {
                let receipt = SubstateId::TransactionReceipt(TransactionReceiptAddress::from(tx.calculate_id()));
                replica.committee.includes_substate_id(&receipt)
            })
            .unwrap();
        let id = transaction.calculate_id();
        replica.executor.script(id, commits());
        replica
            .store
            .with_write_tx(|tx| {
                TransactionRecord::new(transaction).insert(tx)?;
                tx.transaction_pool_insert_new(id, Decision::Commit, &Evidence::empty(), true, false, Epoch(100), 0)
            })
            .unwrap();
        id
    }

    /// Sequences pooled transaction `id` as the proposer of a block pinned to `block_pin`.
    fn sequence_pinned_to(replica: &Replica, id: &TransactionId, block_pin: &LockedEpoch) -> Sequencing {
        replica
            .store
            .with_read_tx(|tx| {
                let rec = tx
                    .transaction_pool_get_all(usize::MAX)?
                    .into_iter()
                    .find(|r| r.id() == id)
                    .unwrap();
                let mut substate_store = PendingSubstateStore::init(tx, replica.candidate.as_leaf(), NUM_PRESHARDS)?;
                let change_set = ProposedBlockChangeSet::new(replica.candidate.as_leaf());
                let sequencer = CommandSequencer::for_proposal(
                    &replica.manager,
                    &replica.committee,
                    replica.candidate.as_leaf(),
                    block_pin.epoch(),
                    block_pin.clone(),
                    usize::MAX,
                );
                Ok::<_, StorageError>(
                    sequencer
                        .sequence(rec, false, &mut substate_store, &change_set)
                        .unwrap(),
                )
            })
            .unwrap()
    }

    #[test]
    fn a_new_transaction_is_sequenced_in_its_min_epoch() {
        let replica = Replica::new();
        let input = component_id(0x21);
        replica.add_substate(&input);
        let block_pin = replica.candidate.to_locked_epoch();
        let id = pool_with_min_epoch(&replica, &input, block_pin.epoch());

        let derived = sequence_pinned_to(&replica, &id, &block_pin).expect("sequenced in its min epoch");
        assert_eq!(derived.pool_record.locked_epoch(), Some(&block_pin));
    }

    #[test]
    fn a_transaction_waiting_for_its_min_epoch_is_sequenced_once_the_epoch_arrives() {
        let replica = Replica::new();
        let input = component_id(0x22);
        replica.add_substate(&input);
        let block_pin = replica.candidate.to_locked_epoch();
        let min_epoch = block_pin.epoch() + Epoch(1);
        let id = pool_with_min_epoch(&replica, &input, min_epoch);

        let refusal = sequence_pinned_to(&replica, &id, &block_pin).expect_err("refused before its min epoch");
        assert!(
            matches!(refusal.reason, NoVoteReason::MinEpochAfterBlock { min_epoch: m, .. } if m == min_epoch),
            "{:?}",
            refusal.reason
        );

        let next_pin = pinned_to(&block_pin, min_epoch, block_pin.exhaust_burn_rate().as_bps());
        let derived = sequence_pinned_to(&replica, &id, &next_pin).expect("sequenced once its min epoch arrives");
        assert_eq!(derived.pool_record.locked_epoch(), Some(&next_pin));
    }
}

mod some_accept {
    use tari_ootle_storage::consensus_models::{
        BlockHeaderMetadata,
        BlockPledge,
        CommandOrHash,
        CommandsCommitProof,
        ForeignProposal,
    };
    use tari_sidechain::{
        CommitProofElement,
        QcSignatures,
        QuorumCertificate,
        SidechainBlockCommitProof,
        SidechainBlockHeader,
        SignerBitmap,
    };

    use super::*;

    fn aborted_after_local_accept() -> (Replica, TransactionPoolRecord) {
        let (replica, id) = accepted_cross_shard_with_fee_intent();
        let (_, foreign) = local_and_foreign_halves();
        let mut rec = replica.pending_record(&id);
        rec.set_remote_decision(Decision::Abort(AbortReason::ExecutionFailure));
        rec.no_leader_fee();
        rec.evidence_mut().add_shard_group(foreign).set_prepare_qc(PcId::zero());
        rec.set_ready(true);
        (replica, rec)
    }

    #[test]
    fn an_honest_some_accept_is_voted_for() {
        let (replica, rec) = aborted_after_local_accept();
        let atom = rec.get_current_multi_shard_atom().unwrap();

        let evaluation = replica.evaluate_after(&[Command::SomeAccept(atom)], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
        });

        assert_voted(&evaluation, TransactionPoolStage::SomeAccepted, false);
    }

    #[test]
    fn an_all_accept_for_an_aborted_transaction_reports_the_local_abort_decision() {
        let (replica, rec) = aborted_after_local_accept();
        let atom = MultiShardAtom {
            decision: Decision::Commit,
            ..rec.get_current_multi_shard_atom().unwrap()
        };

        let evaluation = replica.evaluate_after(&[Command::AllAccept(atom)], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
        });

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    local: Decision::Abort(AbortReason::ExecutionFailure),
                    remote: Decision::Commit,
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_some_accept_with_a_forged_abort_reason_is_refused() {
        let (replica, rec) = aborted_after_local_accept();
        let atom = MultiShardAtom {
            decision: Decision::Abort(AbortReason::LockOutputsFailed),
            ..rec.get_current_multi_shard_atom().unwrap()
        };

        let evaluation = replica.evaluate_after(&[Command::SomeAccept(atom)], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
        });

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    local: Decision::Abort(AbortReason::ExecutionFailure),
                    remote: Decision::Abort(AbortReason::LockOutputsFailed),
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_some_accept_with_a_different_transaction_fee_is_refused() {
        let (replica, rec) = aborted_after_local_accept();
        let atom = MultiShardAtom {
            transaction_fee: rec.transaction_fee() + 1,
            ..rec.get_current_multi_shard_atom().unwrap()
        };

        let evaluation = replica.evaluate_after(&[Command::SomeAccept(atom)], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
        });

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::FeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_some_accept_with_a_leader_fee_is_refused() {
        let (replica, rec) = aborted_after_local_accept();
        let atom = MultiShardAtom {
            leader_fee: Some(calculate_leader_fee(FEE, exhaust_burn(), NonZeroU64::new(2).unwrap())),
            ..rec.get_current_multi_shard_atom().unwrap()
        };

        let evaluation = replica.evaluate_after(&[Command::SomeAccept(atom)], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
        });

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::LeaderFeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_some_accept_with_a_different_fee_intent_only_flag_is_refused() {
        let (replica, rec) = aborted_after_local_accept();
        let id = *rec.id();
        let atom = MultiShardAtom {
            fee_intent_only: true,
            ..rec.get_current_multi_shard_atom().unwrap()
        };

        let evaluation = replica.evaluate_after(&[Command::SomeAccept(atom)], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
        });

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::FeeIntentOnlyDisagreement {
                    transaction_id,
                    local_fee_intent_only: false,
                    proposed_fee_intent_only: true,
                }) if transaction_id == id
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_some_accept_with_different_evidence_is_refused() {
        let (replica, rec) = aborted_after_local_accept();
        let mut evidence = rec.evidence().clone();
        evidence.add_shard_group(ShardGroup::all_shards(NUM_PRESHARDS));
        assert_ne!(evidence, *rec.evidence());
        let atom = MultiShardAtom {
            evidence,
            ..rec.get_current_multi_shard_atom().unwrap()
        };

        let evaluation = replica.evaluate_after(&[Command::SomeAccept(atom)], |change_set| {
            change_set.set_next_transaction_update(rec).unwrap();
        });

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::InvalidEvidence {
                    reason: InvalidEvidenceReason::MismatchedEvidence,
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    /// A foreign proposal from `foreign` whose only command is a LocalAccept of `atom`.
    fn foreign_local_accept_proposal(foreign: ShardGroup, atom: MultiShardAtom) -> ForeignProposal {
        let metadata = BlockHeaderMetadata {
            total_leader_fee: 0,
            timestamp: 0,
            extra_data: ExtraData::new(),
            timeout_certificate_id: None,
            is_dummy: false,
        };
        let header = SidechainBlockHeader {
            network: NETWORK.as_byte(),
            protocol_version: 0,
            parent_id: Default::default(),
            justify_id: Default::default(),
            height: 1,
            epoch: 0,
            epoch_hash: Default::default(),
            shard_group: tari_sidechain::ShardGroup {
                start: foreign.start().as_u32(),
                end_inclusive: foreign.end().as_u32(),
            },
            proposed_by: Default::default(),
            state_merkle_root: Default::default(),
            command_merkle_root: Default::default(),
            transaction_merkle_root: Default::default(),
            signature: Default::default(),
            accumulated_data: Default::default(),
            metadata_hash: metadata.calculate_hash(),
        };
        let proof_elements = vec![CommitProofElement::QuorumCertificate(QuorumCertificate {
            header_hash: header.calculate_hash(),
            parent_id: header.parent_id,
            protocol_version: header.protocol_version,
            epoch: header.epoch,
            height: header.height,
            signatures: QcSignatures::Schnorr {
                signers: SignerBitmap::from_indices(1, [0]).unwrap(),
                signatures: vec![],
            },
            decision: QuorumDecision::Accept,
        })];
        let commit_proof = CommandsCommitProof::new_latest(
            vec![CommandOrHash::Command(Command::LocalAccept(atom))],
            SidechainBlockCommitProof { header, proof_elements },
        );
        ForeignProposal::new(commit_proof, BlockPledge::default(), metadata)
    }

    #[test]
    fn a_some_accept_in_the_block_of_a_foreign_local_accept_commit_is_voted_for() {
        let (mut replica, rec, abort) = prepared_cross_shard_creating_an_existing_output();
        let id = *rec.id();
        let prepared_evidence = rec.evidence().clone();
        let (_, foreign) = local_and_foreign_halves();
        let foreign_input = component_id_in(foreign);

        replica
            .store
            .with_write_tx(|tx| {
                tx.transaction_pool_add_pending_update(
                    &replica.parent.as_leaf(),
                    &TransactionPoolStatusUpdate::new(rec, true),
                )
            })
            .unwrap();
        replica.extend();
        replica.accept_in_parent(&abort);

        let mut foreign_evidence = prepared_evidence;
        let foreign_sg_ev = foreign_evidence.add_shard_group(foreign);
        foreign_sg_ev.insert_from_lock_intent(
            VersionedSubstateIdLockIntent::write(
                VersionedSubstateId::new(foreign_input.clone(), SubstateVersion::ZERO),
                true,
            )
            .with_pledged_value(&component_value()),
        );
        foreign_sg_ev.insert_output(foreign_input, SubstateVersion::from(1));
        let involved = NonZeroU64::new(foreign_evidence.num_shard_groups() as u64).unwrap();
        let foreign_proposal = foreign_local_accept_proposal(foreign, MultiShardAtom {
            id,
            decision: Decision::Commit,
            evidence: foreign_evidence,
            transaction_fee: FEE,
            leader_fee: Some(calculate_leader_fee(FEE, exhaust_burn(), involved)),
            fee_intent_only: false,
            locked_epoch: abort.locked_epoch.clone(),
            outcome_hash: Some(Hash32::from_array([9; 32])),
        });

        let block = &replica.candidate;
        let mut proposer_rec = replica.pending_record(&id);
        let (proposed, replica_rec, no_vote) = replica
            .store
            .with_read_tx(|tx| {
                // The proposer derives its SomeAccept from the stored record with the foreign proposal's update
                // applied.
                let mut substate_store = PendingSubstateStore::init(tx, block.as_leaf(), NUM_PRESHARDS)?;
                let mut change_set = ProposedBlockChangeSet::new(block.as_leaf());
                crate::hotstuff::foreign_proposal_processor::process_foreign_block(
                    tx,
                    &foreign_proposal,
                    &replica.committee,
                    &mut substate_store,
                    &mut change_set,
                )
                .unwrap();
                change_set.apply_transaction_update(&mut proposer_rec);
                let proposed = proposer_rec.get_current_multi_shard_atom().unwrap();

                // A replica reads the record from the change set the same foreign proposal updated.
                let validator = LocalCommandValidator::new(&replica.manager, &replica.public_key);
                let mut substate_store = PendingSubstateStore::init(tx, block.as_leaf(), NUM_PRESHARDS)?;
                let mut change_set = ProposedBlockChangeSet::new(block.as_leaf());
                crate::hotstuff::foreign_proposal_processor::process_foreign_block(
                    tx,
                    &foreign_proposal,
                    &replica.committee,
                    &mut substate_store,
                    &mut change_set,
                )
                .unwrap();
                let replica_rec = change_set
                    .get_transaction_pool_record(tx, substate_store.parent_chain(), &id)
                    .unwrap();
                let no_vote = validator
                    .evaluate_some_accept_command(
                        tx,
                        block,
                        &proposed,
                        &replica.committee,
                        &mut substate_store,
                        &mut change_set,
                        &mut BlockTotals::default(),
                    )
                    .unwrap();
                Ok::<_, StorageError>((proposed, replica_rec, no_vote))
            })
            .unwrap();

        assert_eq!(proposed.decision, Decision::Abort(AbortReason::LockOutputsFailed));
        assert!(no_vote.is_none(), "{no_vote:?}");
        let foreign_ev = replica_rec.evidence().get(&foreign).unwrap();
        assert!(foreign_ev.inputs().values().all(Option::is_none), "{foreign_ev:?}");
        assert!(foreign_ev.outputs().is_empty(), "{foreign_ev:?}");
        assert_eq!(*replica_rec.evidence(), proposed.evidence);
    }
}

/// A replica that has prepared [`pledging_cross_shard`]'s transaction, which fails to lock its local outputs in the
/// candidate block because another transaction has locked its receipt as an output there.
struct LockFailure {
    replica: Replica,
    /// The LocalAccept an honest proposer sends for the transaction.
    accept: MultiShardAtom,
    /// The evidence the transaction was prepared with.
    prepared_evidence: Evidence,
    locked_output: VersionedSubstateId,
}

impl LockFailure {
    fn new() -> Self {
        let (replica, id) = pledging_cross_shard();
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        let (_, foreign) = local_and_foreign_halves();
        replica.receive_input_pledges(&id, foreign, &[&component_id_in(foreign)]);
        let mut rec = replica.pending_record(&id);
        rec.evidence_mut().add_shard_group(foreign).set_prepare_qc(PcId::zero());
        rec.set_ready(true);
        replica
            .store
            .with_write_tx(|tx| {
                tx.transaction_pool_add_pending_update(
                    &replica.parent.as_leaf(),
                    &TransactionPoolStatusUpdate::new(rec.clone(), false),
                )
            })
            .unwrap();
        let prepared_evidence = rec.evidence().clone();
        let mut evidence = prepared_evidence.clone();
        evidence.abort();
        let accept = MultiShardAtom {
            decision: Decision::Abort(AbortReason::LockOutputsFailed),
            evidence,
            transaction_fee: 0,
            leader_fee: None,
            ..prepare
        };
        let locked_output = VersionedSubstateId::new(
            SubstateId::TransactionReceipt(TransactionReceiptAddress::from(id)),
            SubstateVersion::ZERO,
        );
        Self {
            replica,
            accept,
            prepared_evidence,
            locked_output,
        }
    }

    fn evaluate(&self, atom: MultiShardAtom) -> Evaluation {
        self.replica
            .evaluate_with_outputs_locked(&[Command::LocalAccept(atom)], std::slice::from_ref(&self.locked_output))
    }
}

mod local_accept_after_a_lock_failure {
    use super::*;

    #[test]
    fn an_honest_abort_is_voted_for() {
        let failure = LockFailure::new();

        let evaluation = failure.evaluate(failure.accept.clone());

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
    }

    #[test]
    fn an_abort_for_a_different_reason_is_refused() {
        let failure = LockFailure::new();
        let atom = MultiShardAtom {
            decision: Decision::Abort(AbortReason::ExecutionFailure),
            ..failure.accept.clone()
        };

        let evaluation = failure.evaluate(atom);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    local: Decision::Abort(AbortReason::LockOutputsFailed),
                    remote: Decision::Abort(AbortReason::ExecutionFailure),
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_abort_with_a_transaction_fee_is_refused() {
        let failure = LockFailure::new();
        let atom = MultiShardAtom {
            transaction_fee: FEE,
            ..failure.accept.clone()
        };

        let evaluation = failure.evaluate(atom);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::FeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_abort_with_a_leader_fee_is_refused() {
        let failure = LockFailure::new();
        let involved = NonZeroU64::new(failure.accept.evidence.num_shard_groups() as u64).unwrap();
        let atom = MultiShardAtom {
            leader_fee: Some(calculate_leader_fee(FEE, exhaust_burn(), involved)),
            ..failure.accept.clone()
        };

        let evaluation = failure.evaluate(atom);

        assert!(
            matches!(evaluation.no_vote, Some(NoVoteReason::LeaderFeeDisagreement)),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn an_abort_with_the_prepared_evidence_is_refused() {
        let failure = LockFailure::new();
        let atom = MultiShardAtom {
            evidence: failure.prepared_evidence.clone(),
            ..failure.accept.clone()
        };

        let evaluation = failure.evaluate(atom);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::InvalidEvidence {
                    reason: InvalidEvidenceReason::MismatchedEvidence,
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }
}

mod local_accept_before_a_layout_change {
    use super::*;

    /// The LocalAccept a proposer sends for `prepare`'s transaction when its own epoch oracle reports that the next
    /// epoch changes the number of committees.
    fn epoch_end_abort(prepare: MultiShardAtom) -> MultiShardAtom {
        let mut evidence = prepare.evidence.clone();
        evidence.abort();
        MultiShardAtom {
            decision: Decision::Abort(AbortReason::EpochExpired),
            evidence,
            transaction_fee: 0,
            leader_fee: None,
            ..prepare
        }
    }

    /// A replica that has prepared [`pledging_cross_shard`]'s transaction, which is still waiting on the other shard
    /// group to prepare, and the epoch-end abort a proposer sends for it.
    fn waiting_on_a_foreign_shard_group() -> (Replica, MultiShardAtom) {
        let (replica, id) = pledging_cross_shard();
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        let local = replica.committee.shard_group();
        assert!(!replica.pending_record(&id).is_ready_for_pending_stage(local));
        (replica, epoch_end_abort(prepare))
    }

    /// A replica that has prepared [`executing_cross_shard`]'s transaction, whose only input shard group is the local
    /// one, so it is ready for LocalAccept, and the epoch-end abort a proposer sends for it.
    fn ready_for_local_accept() -> (Replica, MultiShardAtom) {
        let (replica, id) = executing_cross_shard();
        let prepare = multishard_atom(&replica.honest_new_multishard_command(&id));
        replica.prepare_in_parent(&prepare);
        let local = replica.committee.shard_group();
        assert!(replica.pending_record(&id).is_ready_for_pending_stage(local));
        (replica, epoch_end_abort(prepare))
    }

    #[test]
    fn a_forced_abort_of_a_transaction_waiting_on_a_foreign_shard_group_is_voted_for() {
        let (replica, accept) = waiting_on_a_foreign_shard_group();

        let evaluation = replica.evaluate_before_layout_change(&[Command::LocalAccept(accept)]);

        assert!(evaluation.no_vote.is_none(), "{:?}", evaluation.no_vote);
        assert_eq!(evaluation.stages, [TransactionPoolStage::LocalAccepted]);
        assert_eq!(evaluation.decisions, [Decision::Abort(AbortReason::EpochExpired)]);
        assert!(
            matches!(evaluation.reject_reasons.as_slice(), [Some(RejectReason::Abort {
                reason: AbortReason::EpochExpired
            })]),
            "{:?}",
            evaluation.reject_reasons
        );
    }

    #[test]
    fn a_forced_abort_for_a_different_reason_is_refused() {
        let (replica, accept) = waiting_on_a_foreign_shard_group();
        let atom = MultiShardAtom {
            decision: Decision::Abort(AbortReason::LockOutputsFailed),
            ..accept
        };

        let evaluation = replica.evaluate_before_layout_change(&[Command::LocalAccept(atom)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    local: Decision::Abort(AbortReason::EpochExpired),
                    remote: Decision::Abort(AbortReason::LockOutputsFailed),
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    #[test]
    fn a_forced_abort_of_a_ready_transaction_is_refused() {
        let (replica, accept) = ready_for_local_accept();

        let evaluation = replica.evaluate_before_layout_change(&[Command::LocalAccept(accept)]);

        assert!(
            matches!(
                evaluation.no_vote,
                Some(NoVoteReason::DecisionDisagreement {
                    local: Decision::Commit,
                    remote: Decision::Abort(AbortReason::EpochExpired),
                })
            ),
            "{:?}",
            evaluation.no_vote
        );
    }

    /// A ready transaction is executed as at any other time, so its failure to lock outputs is what it records.
    #[test]
    fn a_ready_transaction_failing_to_lock_outputs_is_executed_and_recorded() {
        let failure = LockFailure::new();

        let evaluation = failure.replica.evaluate_with_outputs_locked_before_layout_change(
            &[Command::LocalAccept(failure.accept.clone())],
            std::slice::from_ref(&failure.locked_output),
        );

        assert_voted(&evaluation, TransactionPoolStage::LocalAccepted, true);
        assert_eq!(evaluation.decisions, [Decision::Abort(AbortReason::LockOutputsFailed)]);
        assert!(
            matches!(evaluation.reject_reasons.as_slice(), [Some(
                RejectReason::FailedToLockOutputs(_)
            )]),
            "{:?}",
            evaluation.reject_reasons
        );
    }

    #[test]
    fn a_commit_is_refused() {
        let (replica, accept) = waiting_on_a_foreign_shard_group();
        let atom = MultiShardAtom {
            decision: Decision::Commit,
            ..accept
        };

        let evaluation = replica.evaluate_before_layout_change(&[Command::LocalAccept(atom)]);

        assert!(evaluation.no_vote.is_some(), "a commit must not be voted for");
    }
}
