//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{borrow::Cow, collections::HashMap, fmt::Display, iter};

use indexmap::IndexMap;
use log::*;
use tari_consensus_types::LeafBlock;
use tari_engine_types::substate::{Substate, SubstateDiff, SubstateId, SubstateValue};
use tari_ootle_common_types::{
    LockIntent,
    NumPreshards,
    SubstateLockType,
    SubstateRequirement,
    SubstateVersion,
    ToSubstateAddress,
    VersionedSubstateIdRef,
    displayable::Displayable,
    optional::Optional,
    shard::Shard,
};
use tari_ootle_storage::{
    PendingChain,
    StateStoreReadTransaction,
    StorageError,
    consensus_models::{BlockDiff, LockConflict, SubstateChange, SubstateLock, SubstateRecord},
};
use tari_ootle_transaction::TransactionId;

use super::{
    SubstateOverlay,
    chain_view::ChainView,
    change_log::{ChangeLog, SubstateLayer},
    error::SubstateStoreError,
};
use crate::{
    hotstuff::substate_store::LockFailedError,
    traits::{ReadableSubstateStore, WriteableSubstateStore},
};

const LOG_TARGET: &str = "tari::ootle::hotstuff::substate_store::pending_store";

/// The substate changes, locks and pledges of the block being built on `parent_block`.
pub struct PendingSubstateStore<'store, TTx: StateStoreReadTransaction> {
    chain: ChainView<'store, TTx>,
    log: ChangeLog,
    /// Encoded bytes of the substates this block puts up and the ids of those it puts down, per shard.
    /// Each shard's total is what the block adds to that shard's next state version.
    shard_output_bytes: HashMap<Shard, usize>,
    /// Input substates this block pledges to foreign shard groups, each at the one version a block pledge can carry.
    /// Every foreign shard group's pledge from this block is a subset of these.
    pledged_inputs: HashMap<SubstateId, SubstateVersion>,
    /// Encoded bytes of `pledged_inputs`, as they travel in a block pledge.
    pledge_bytes: usize,
    /// The most bytes [`Self::pledge_inputs`] lets this block pledge, if it is being proposed.
    max_pledge_bytes: Option<usize>,
    /// Encoded bytes of the input substates loaded for this block's transactions, every load counted.
    input_load: InputLoadTally,
    new_locks: IndexMap<SubstateId, Vec<SubstateLock>>,
}

impl<'a, TTx: StateStoreReadTransaction> PendingSubstateStore<'a, TTx> {
    pub fn init(store: &'a TTx, parent_block: LeafBlock, num_preshards: NumPreshards) -> Result<Self, StorageError> {
        Ok(Self {
            chain: ChainView::init(store, parent_block, num_preshards)?,
            log: ChangeLog::new(),
            shard_output_bytes: HashMap::new(),
            pledged_inputs: HashMap::new(),
            pledge_bytes: 0,
            max_pledge_bytes: None,
            input_load: InputLoadTally::default(),
            new_locks: IndexMap::new(),
        })
    }

    /// Makes [`Self::pledge_inputs`] refuse inputs that would take the block's pledge past `max_bytes`. A proposer
    /// sets this so it defers what does not fit; a validator leaves it unset and checks [`Self::pledge_bytes`] once
    /// the whole block is evaluated.
    pub fn with_pledge_budget(mut self, max_bytes: usize) -> Self {
        self.max_pledge_bytes = Some(max_bytes);
        self
    }

    /// Makes [`Self::load_inputs`] stop at the first input that would take the bytes loaded for this block past
    /// `max_bytes`. A proposer and a validator both set this: the proposer defers the transaction, and the validator
    /// withholds its vote from the block, so neither loads more than the budget for one block.
    pub fn with_input_load_budget(mut self, max_bytes: usize) -> Self {
        self.input_load.max_bytes = Some(max_bytes);
        self
    }

    /// The block this store builds on.
    pub fn parent_block(&self) -> LeafBlock {
        self.chain.parent_block
    }

    /// The pending chain ending at the block this store builds on.
    pub fn parent_chain(&self) -> &PendingChain {
        &self.chain.parent_chain
    }

    pub fn read_transaction(&self) -> &'a TTx {
        self.chain.store
    }

    /// Speculative changes over this store as it stands now.
    pub fn overlay(&self) -> SubstateOverlay<'_, 'a, TTx> {
        SubstateOverlay::new(self)
    }

    pub(crate) fn update_in_place<TErr, FUpdate, FCreate>(
        &mut self,
        substate_id: &SubstateId,
        updater: FUpdate,
        creator: FCreate,
    ) -> Result<(), TErr>
    where
        TErr: From<SubstateStoreError>,
        FUpdate: FnOnce(&mut SubstateValue) -> Result<(), TErr>,
        FCreate: FnOnce(Option<VersionedSubstateIdRef<'_>>) -> Result<SubstateValue, TErr>,
    {
        self.log.update_in_place(&self.chain, substate_id, updater, creator)
    }
}

impl<'store, TTx: StateStoreReadTransaction> ReadableSubstateStore for PendingSubstateStore<'store, TTx> {
    type Error = SubstateStoreError;

    fn get(&self, id: VersionedSubstateIdRef<'_>) -> Result<Substate, Self::Error> {
        self.log.get(&self.chain, id)
    }
}

impl<'a, TTx: StateStoreReadTransaction> WriteableSubstateStore for PendingSubstateStore<'a, TTx> {
    fn put(&mut self, change: SubstateChange) -> Result<(), Self::Error> {
        self.log.put(&self.chain, change)
    }

    fn put_diff(&mut self, diff: &SubstateDiff) -> Result<(), Self::Error> {
        let shard_output_bytes = &mut self.shard_output_bytes;
        self.log.put_diff(&self.chain, diff, |change| {
            let bytes = match change {
                SubstateChange::Up { id, substate, .. } => up_encoded_len(id, substate),
                SubstateChange::Down { id, .. } => tari_bor::encoded_len(id.substate_id()),
            };
            let total = shard_output_bytes.entry(change.shard()).or_default();
            *total = total.saturating_add(bytes);
        })
    }
}

/// Reads through to the chain view beneath this store's changes. An overlay sees these changes as made by the block
/// being built.
impl<TTx: StateStoreReadTransaction> SubstateLayer for PendingSubstateStore<'_, TTx> {
    fn num_preshards(&self) -> NumPreshards {
        self.chain.num_preshards
    }

    fn get_substate(&self, id: VersionedSubstateIdRef<'_>) -> Result<Substate, SubstateStoreError> {
        self.log.get(&self.chain, id)
    }

    fn get_retained_substate(&self, id: VersionedSubstateIdRef<'_>) -> Result<Substate, SubstateStoreError> {
        self.log.get_retained(&self.chain, id)
    }

    fn is_version_up(&self, id: VersionedSubstateIdRef<'_>) -> Result<Option<bool>, SubstateStoreError> {
        self.log.is_version_up(&self.chain, id)
    }

    fn latest_change(&self, id: &SubstateId) -> Result<SubstateChange, SubstateStoreError> {
        self.log.latest_change(&self.chain, id)
    }

    fn latest_version(&self, id: &SubstateId) -> Result<LatestSubstateVersion, SubstateStoreError> {
        self.log.latest_version(&self.chain, id)
    }

    fn block_head_change(&self, id: &SubstateId) -> Option<&SubstateChange> {
        self.log.get_head(id)
    }
}

impl<'store, TTx: StateStoreReadTransaction> PendingSubstateStore<'store, TTx> {
    pub fn get_latest_version(&self, id: &SubstateId) -> Result<LatestSubstateVersion, SubstateStoreError> {
        self.log.latest_version(&self.chain, id)
    }

    pub fn exists(&self, id: &SubstateId) -> Result<bool, SubstateStoreError> {
        let latest = self.get_latest_version(id).optional()?;
        Ok(latest.is_some())
    }

    pub fn get_many<I: IntoIterator<Item = (SubstateRequirement, SubstateVersion)> + ExactSizeIterator>(
        &self,
        ids: I,
    ) -> Result<HashMap<SubstateRequirement, Substate>, SubstateStoreError> {
        self.log.get_many(&self.chain, ids)
    }

    pub fn get_latest_change(&self, id: &SubstateId) -> Result<SubstateChange, SubstateStoreError> {
        self.log.latest_change(&self.chain, id)
    }

    pub fn has_any_conflicting_pledges<'a, I>(
        &self,
        transaction_id: &TransactionId,
        substate_ids: I,
    ) -> Result<bool, SubstateStoreError>
    where
        I: IntoIterator<Item = &'a SubstateId>,
    {
        // TODO(perf): consider optimizing
        let existing = self
            .read_transaction()
            .foreign_substate_pledges_get_write_pledges_to_transaction(transaction_id, substate_ids)?;

        if existing.is_empty() {
            return Ok(false);
        }

        warn!(
            target: LOG_TARGET,
            "🔒️ Conflicting foreign pledges found for transaction {}: {}",
            transaction_id,
            existing.display()
        );

        Ok(true)
    }

    /// Attempts to grant every lock in `id_locks` to `transaction_id`, or none of them: if any lock fails, all
    /// locks granted to `transaction_id` in this block are released before returning.
    pub fn try_lock_all<I, L>(
        &mut self,
        transaction_id: TransactionId,
        id_locks: I,
        is_local_only: bool,
    ) -> Result<LockStatus, SubstateStoreError>
    where
        I: IntoIterator<Item = L>,
        L: LockIntent + Display,
    {
        let mut lock_status = LockStatus::new();
        for lock in id_locks {
            match self.try_lock(transaction_id, &lock, is_local_only) {
                Ok(()) => continue,
                Err(err) => {
                    let error = err.ok_lock_failed()?;
                    match error {
                        err @ LockFailedError::SubstateExists { .. } |
                        err @ LockFailedError::SubstateNotFound { .. } => {
                            // An input with no live version, or an output claiming a version that already exists,
                            // is invalid at every height - no later block can make either succeed
                            let index = lock_status.add_failed(err);
                            lock_status.hard_conflict_idx = Some(index);
                        },
                        LockFailedError::LockConflict {
                            ref substate_id,
                            ref conflict,
                        } => {
                            let is_hard = if lock.lock_type().is_output() {
                                true
                            } else if let Some(req_v) = lock.requested_version() {
                                let (existing_version, existing_is_local_only) =
                                    self.get_latest_lock_by_id(substate_id.substate_id())?.map_or_else(
                                        || (substate_id.version(), conflict.is_local_only),
                                        |existing| (existing.version(), existing.is_local_only()),
                                    );
                                is_versioned_lock_conflict_hard(
                                    conflict.existing_lock,
                                    existing_is_local_only,
                                    existing_version,
                                    req_v,
                                )
                            } else {
                                false
                            };
                            let index = lock_status.add_failed(error);
                            if is_hard {
                                lock_status.hard_conflict_idx = Some(index);
                            }
                        },
                    }
                },
            }

            if lock_status.is_hard_conflict() {
                // If there are hard conflicts, there is no need to continue as this transaction will be ABORTED
                break;
            }
        }
        if lock_status.is_any_failed() {
            self.release_new_locks(&transaction_id);
        }
        Ok(lock_status)
    }

    /// Returns the conflicts that [Self::try_lock_all] must report for `transaction_id`'s input locks, whatever lock
    /// type its execution resolves each input to and whether or not it locks under local-only rules. Nothing is
    /// locked. An existing WRITE lock refuses every input lock from another transaction, as does an OUTPUT lock that
    /// is not local-only. A READ lock admits a READ, so it is never reported.
    pub fn check_input_locks<I, L>(
        &self,
        transaction_id: &TransactionId,
        input_locks: I,
    ) -> Result<LockStatus, SubstateStoreError>
    where
        I: IntoIterator<Item = L>,
        L: LockIntent,
    {
        let mut lock_status = LockStatus::new();
        for lock in input_locks {
            let versioned_substate_id = lock.to_versioned_substate_id_ref();
            let Some(existing) = self.get_latest_lock_by_id(versioned_substate_id.substate_id())? else {
                continue;
            };
            if existing.transaction_id() == transaction_id {
                continue;
            }
            let refuses_input = match existing.lock_type() {
                SubstateLockType::Write => true,
                SubstateLockType::Output => !existing.is_local_only(),
                SubstateLockType::Read => false,
            };
            if !refuses_input {
                continue;
            }

            let conflict = LockConflict {
                existing_lock: existing.lock_type(),
                requested_lock: lock.lock_type(),
                transaction_id: *existing.transaction_id(),
                is_local_only: existing.is_local_only(),
            };
            let is_hard = lock.requested_version().is_some_and(|req_v| {
                is_versioned_lock_conflict_hard(
                    existing.lock_type(),
                    existing.is_local_only(),
                    existing.version(),
                    req_v,
                )
            });
            let index = lock_status.add_failed(LockFailedError::LockConflict {
                substate_id: versioned_substate_id.to_owned(),
                conflict,
            });
            if is_hard {
                lock_status.hard_conflict_idx = Some(index);
            }
        }
        Ok(lock_status)
    }

    #[allow(clippy::too_many_lines)]
    pub fn try_lock<L: LockIntent + Display>(
        &mut self,
        transaction_id: TransactionId,
        requested_lock: &L,
        is_local_only: bool,
    ) -> Result<(), SubstateStoreError> {
        let requested_lock_type = requested_lock.lock_type();
        debug!(
            target: LOG_TARGET,
            "🔒️ Requested substate lock: {}",
            requested_lock
        );

        let versioned_substate_id = requested_lock.to_versioned_substate_id_ref();

        let Some(existing) = self.get_latest_lock_by_id(versioned_substate_id.substate_id())? else {
            if requested_lock_type.is_input() {
                self.lock_assert_is_up(versioned_substate_id)?;
            }

            self.grant_lock(
                transaction_id,
                versioned_substate_id,
                requested_lock_type,
                is_local_only,
            )?;
            return Ok(());
        };

        // Local-Only-Rules apply if: current lock is local-only AND requested lock is local only
        let has_local_only_rules = existing.is_local_only() && is_local_only;
        let same_transaction = *existing.transaction_id() == transaction_id;
        let same_transaction_lock = same_transaction && existing.lock_type() == requested_lock_type;

        debug!(
            target: LOG_TARGET,
            "🔒️ Found existing lock: {} {}",
            versioned_substate_id.substate_id(),
            existing
        );

        // Duplicate lock requests on the same transaction are idempotent
        if same_transaction_lock {
            debug!(
                target: LOG_TARGET,
                "🔒️ Duplicate lock request: {}",
                requested_lock
            );
            return Ok(());
        }

        match existing.lock_type() {
            // If a substate is already locked as READ:
            // - it MAY be locked as READ
            // - if Local-Only-Rules:
            //   - it MAY be locked as READ or OUTPUT.
            SubstateLockType::Read => {
                // Cannot write to or create an output for a substate that is already read locked
                if has_local_only_rules && requested_lock_type.is_write() {
                    warn!(
                        target: LOG_TARGET,
                        "⚠️ Lock conflict(1): [{}] Read lock(local_only={}) is present in {}. Requested lock is {}(local_only={})",
                        versioned_substate_id,
                        existing.is_local_only(),
                        existing.transaction_id(),
                        requested_lock_type,
                        is_local_only
                    );
                    return Err(LockFailedError::LockConflict {
                        substate_id: versioned_substate_id.to_owned(),
                        conflict: LockConflict {
                            existing_lock: existing.lock_type(),
                            requested_lock: requested_lock_type,
                            transaction_id: *existing.transaction_id(),
                            is_local_only: has_local_only_rules,
                        },
                    }
                    .into());
                }

                if !has_local_only_rules && !same_transaction && !requested_lock_type.is_read() {
                    warn!(
                        target: LOG_TARGET,
                        "⚠️ Lock conflict(2): [{}] Read lock(local_only={}) is present in {}. Requested lock is {}(local_only={})",
                        versioned_substate_id,
                        existing.is_local_only(),
                        existing.transaction_id(),
                        requested_lock_type,
                        is_local_only
                    );
                    return Err(LockFailedError::LockConflict {
                        substate_id: versioned_substate_id.to_owned(),
                        conflict: LockConflict {
                            existing_lock: existing.lock_type(),
                            requested_lock: requested_lock_type,
                            transaction_id: *existing.transaction_id(),
                            is_local_only: has_local_only_rules,
                        },
                    }
                    .into());
                }

                if !has_local_only_rules && same_transaction && !requested_lock_type.is_output() {
                    warn!(
                        target: LOG_TARGET,
                        "⚠️ Lock conflict(3): [{}] Read lock(local_only={}) is present in {}. Requested lock is {}(local_only={})",
                        versioned_substate_id,
                        existing.is_local_only(),
                        existing.transaction_id(),
                        requested_lock_type,
                        is_local_only
                    );
                    return Err(LockFailedError::LockConflict {
                        substate_id: versioned_substate_id.to_owned(),
                        conflict: LockConflict {
                            existing_lock: existing.lock_type(),
                            requested_lock: requested_lock_type,
                            transaction_id: *existing.transaction_id(),
                            is_local_only: has_local_only_rules,
                        },
                    }
                    .into());
                }

                self.grant_lock(
                    transaction_id,
                    versioned_substate_id,
                    requested_lock_type,
                    is_local_only,
                )?;
            },

            // If a substate is already locked as WRITE:
            // - it MUST NOT be locked as READ, WRITE
            // - if Same-Transaction OR Local-Only-Rules:
            //   - it MAY be locked as OUTPUT
            SubstateLockType::Write => {
                // Cannot lock a non-local-only WRITE locked substate
                if !same_transaction && !has_local_only_rules {
                    warn!(
                        target: LOG_TARGET,
                        "⚠️ Lock conflict: [{}] Write lock(local_only={}, tx={}) is present. Requested lock is {}(local_only={}, tx={})",
                        versioned_substate_id,
                        existing.is_local_only(),
                        existing.transaction_id(),
                        requested_lock_type,
                        is_local_only,
                        transaction_id,
                    );
                    return Err(LockFailedError::LockConflict {
                        substate_id: versioned_substate_id.to_owned(),
                        conflict: LockConflict {
                            existing_lock: existing.lock_type(),
                            requested_lock: requested_lock_type,
                            transaction_id: *existing.transaction_id(),
                            is_local_only: false,
                        },
                    }
                    .into());
                }

                if !requested_lock_type.is_output() {
                    warn!(
                        target: LOG_TARGET,
                        "⚠️ Lock conflict: [{}] Write lock(local_only={}) is present in {}. Requested lock is {}(local_only={})",
                        versioned_substate_id,
                        existing.is_local_only(),
                        existing.transaction_id(),
                        requested_lock_type,
                        is_local_only
                    );
                    return Err(LockFailedError::LockConflict {
                        substate_id: versioned_substate_id.to_owned(),
                        conflict: LockConflict {
                            existing_lock: existing.lock_type(),
                            requested_lock: requested_lock_type,
                            transaction_id: *existing.transaction_id(),
                            is_local_only: has_local_only_rules,
                        },
                    }
                    .into());
                }

                self.grant_lock(
                    transaction_id,
                    versioned_substate_id,
                    SubstateLockType::Output,
                    is_local_only,
                )?;
            },
            // If a substate is already locked as OUTPUT:
            // - it MUST NOT be locked as READ, WRITE or OUTPUT, unless
            // - if Same-Transaction OR Local-Only-Rules:
            //   - it MAY be locked as WRITE or READ
            //   - it MUST NOT be locked as OUTPUT
            SubstateLockType::Output => {
                if !has_local_only_rules {
                    warn!(
                        target: LOG_TARGET,
                        "⚠️ Lock conflict: [{}, {}] Output lock(local_only={}) is present in {}. Requested lock is {}(local_only={})",
                        transaction_id,
                        versioned_substate_id,
                        existing.is_local_only(),
                        existing.transaction_id(),
                        requested_lock_type,
                        is_local_only
                    );
                    return Err(LockFailedError::LockConflict {
                        substate_id: versioned_substate_id.to_owned(),
                        conflict: LockConflict {
                            existing_lock: existing.lock_type(),
                            requested_lock: requested_lock_type,
                            transaction_id: *existing.transaction_id(),
                            is_local_only: has_local_only_rules,
                        },
                    }
                    .into());
                }

                if requested_lock_type.is_output() {
                    warn!(
                        target: LOG_TARGET,
                        "⚠️ Lock conflict: [{}, {}] Output lock(local_only={}) is present in {}. Requested lock is Output(local_only={})",
                        transaction_id,
                        versioned_substate_id,
                        existing.is_local_only(),
                        existing.transaction_id(),
                        is_local_only
                    );
                    return Err(LockFailedError::LockConflict {
                        substate_id: versioned_substate_id.to_owned(),
                        conflict: LockConflict {
                            existing_lock: existing.lock_type(),
                            requested_lock: requested_lock_type,
                            transaction_id: *existing.transaction_id(),
                            is_local_only: has_local_only_rules,
                        },
                    }
                    .into());
                }

                // WRITE or READ
                self.grant_lock(
                    transaction_id,
                    versioned_substate_id,
                    requested_lock_type,
                    is_local_only,
                )?;
            },
        }

        Ok(())
    }

    pub fn get_latest_lock_by_id(&self, id: &SubstateId) -> Result<Option<Cow<'_, SubstateLock>>, SubstateStoreError> {
        if let Some(lock) = self.new_locks.get(id).and_then(|locks| locks.last()) {
            return Ok(Some(Cow::Borrowed(lock)));
        }

        let maybe_lock = self
            .read_transaction()
            .substate_locks_get_latest_for_substate_in_chain(&self.chain.parent_chain, id)
            .optional()?;
        Ok(maybe_lock.map(Cow::Owned))
    }

    /// Grants `lock_type` over `id` to `transaction_id`.
    ///
    /// An OUTPUT lock claims a version that the transaction will create, so it is only valid while that version does
    /// not exist, unless the lock re-marks a validator fee pool version that this block already put UP and that this
    /// local-only transaction updates in place. A lock already held over the substate says nothing about the requested
    /// version, so the assertion must run wherever an OUTPUT lock is granted.
    fn grant_lock(
        &mut self,
        transaction_id: TransactionId,
        id: VersionedSubstateIdRef<'_>,
        lock_type: SubstateLockType,
        is_local_only: bool,
    ) -> Result<(), SubstateStoreError> {
        if lock_type.is_output() {
            let is_in_place_fee_pool_update = is_local_only &&
                id.substate_id().is_validator_fee_pool() &&
                self.log
                    .get_pending(&id.to_substate_address())
                    .is_some_and(SubstateChange::is_up);
            if !is_in_place_fee_pool_update {
                self.lock_assert_not_exist(id)?;
            }
        }

        self.add_new_lock(
            id.substate_id().clone(),
            SubstateLock::new(transaction_id, id.version(), lock_type, is_local_only),
        );
        Ok(())
    }

    /// Whether `transaction_id` cannot create `id`: a version of it has existed in this chain, or a local-only
    /// transaction this chain commits holds an OUTPUT lock on it.
    pub fn is_creation_taken(
        &self,
        transaction_id: &TransactionId,
        id: &SubstateId,
    ) -> Result<bool, SubstateStoreError> {
        match self.lock_assert_not_exist(VersionedSubstateIdRef::new(id, SubstateVersion::ZERO)) {
            Ok(()) => {},
            Err(SubstateStoreError::LockFailed(LockFailedError::SubstateExists { .. })) => return Ok(true),
            Err(err) => return Err(err),
        }
        let Some(lock) = self.get_latest_lock_by_id(id)? else {
            return Ok(false);
        };
        Ok(lock.is_output() && lock.is_local_only() && lock.transaction_id() != transaction_id)
    }

    /// Drops every lock `transaction_id` was granted while preparing the block, as though it had never requested
    /// them. Locks it holds from earlier blocks are untouched.
    pub fn release_new_locks(&mut self, transaction_id: &TransactionId) {
        self.new_locks.retain(|_, locks| {
            locks.retain(|lock| lock.transaction_id() != transaction_id);
            !locks.is_empty()
        });
    }

    fn add_new_lock(&mut self, substate_id: SubstateId, lock: SubstateLock) {
        debug!(
            target: LOG_TARGET,
            "🔒️ Adding new lock: {} {}",
            substate_id,
            lock
        );
        self.new_locks.entry(substate_id).or_default().push(lock);
    }

    pub fn lock_assert_is_up(&self, id: VersionedSubstateIdRef<'_>) -> Result<(), SubstateStoreError> {
        self.log.lock_assert_is_up(&self.chain, id)
    }

    /// Asserts that the exact version `id` names has never existed in this chain.
    ///
    /// A change recorded against a versioned substate address - UP or DOWN - is proof that the version was created,
    /// and `SubstateRecord`s outlive their destruction, so existence, not liveness, is the test. The three sources are
    /// checked cheapest first: the in-memory diff, then a point lookup, then the branch scan.
    fn lock_assert_not_exist(&self, id: VersionedSubstateIdRef<'_>) -> Result<(), SubstateStoreError> {
        if self.log.get_pending(&id.to_substate_address()).is_some() {
            return Err(LockFailedError::SubstateExists { id: id.to_owned() }.into());
        }

        if SubstateRecord::exists(self.read_transaction(), id)? {
            return Err(LockFailedError::SubstateExists { id: id.to_owned() }.into());
        }

        if BlockDiff::contains_versioned_substate(self.read_transaction(), &self.chain.parent_chain, id)? {
            return Err(LockFailedError::SubstateExists { id: id.to_owned() }.into());
        }

        Ok(())
    }

    pub fn new_locks(&self) -> &IndexMap<SubstateId, Vec<SubstateLock>> {
        &self.new_locks
    }

    /// The most bytes this block writes to any one shard: substates put up and the ids of those put down.
    pub fn max_shard_output_bytes(&self) -> usize {
        self.shard_output_bytes.values().copied().max().unwrap_or(0)
    }

    /// The bytes written to the first shard that putting `diff` would take past `max_bytes` in this block, or `None`
    /// if every shard stays within it.
    pub fn diff_shard_output_bytes_over(&self, diff: &SubstateDiff, max_bytes: usize) -> Option<usize> {
        let downs = diff.down_iter().map(|(id, version)| {
            let shard = VersionedSubstateIdRef::new(id, *version).to_shard(self.chain.num_preshards);
            (shard, tari_bor::encoded_len(id))
        });
        let ups = diff.up_iter().map(|(id, substate)| {
            let shard = VersionedSubstateIdRef::new(id, substate.version()).to_shard(self.chain.num_preshards);
            (shard, up_encoded_len(id, substate))
        });
        let mut totals = HashMap::<Shard, usize>::new();
        downs.chain(ups).find_map(|(shard, bytes)| {
            let total = totals
                .entry(shard)
                .or_insert_with(|| self.shard_output_bytes.get(&shard).copied().unwrap_or(0));
            *total = total.saturating_add(bytes);
            (*total > max_bytes).then_some(*total)
        })
    }

    /// Adds a transaction's local inputs to the substates this block pledges to foreign shard groups. Every input
    /// must be UP.
    ///
    /// Nothing is added if the inputs alone come to more than `max_transaction_bytes`, if the block already pledges
    /// one of them at another version, or if they would take the block past its pledge budget (see
    /// [`Self::with_pledge_budget`]). An input another command of the block already pledges is counted once, because a
    /// block pledge carries each substate once, at one version.
    pub fn pledge_inputs<'i, I>(
        &mut self,
        inputs: I,
        max_transaction_bytes: usize,
    ) -> Result<InputPledge, SubstateStoreError>
    where
        I: IntoIterator<Item = VersionedSubstateIdRef<'i>>,
    {
        self.pledge_inputs_with(inputs, max_transaction_bytes, <Self as SubstateLayer>::get_substate)
    }

    /// Adds the inputs a transaction locked when it prepared to the substates this block pledges, as
    /// [`Self::pledge_inputs`] does. An input may have been put DOWN since it was locked, because an in-place update
    /// such as a leader fee deposit into a validator fee pool supersedes the locked version regardless of its locks.
    /// The version locked is the one pledged, so its value is the one counted.
    pub fn pledge_locked_inputs<'i, I>(
        &mut self,
        inputs: I,
        max_transaction_bytes: usize,
    ) -> Result<InputPledge, SubstateStoreError>
    where
        I: IntoIterator<Item = VersionedSubstateIdRef<'i>>,
    {
        self.pledge_inputs_with(
            inputs,
            max_transaction_bytes,
            <Self as SubstateLayer>::get_retained_substate,
        )
    }

    fn pledge_inputs_with<'i, I, F>(
        &mut self,
        inputs: I,
        max_transaction_bytes: usize,
        get: F,
    ) -> Result<InputPledge, SubstateStoreError>
    where
        I: IntoIterator<Item = VersionedSubstateIdRef<'i>>,
        F: Fn(&Self, VersionedSubstateIdRef<'i>) -> Result<Substate, SubstateStoreError>,
    {
        let mut transaction_bytes = 0usize;
        let mut new_inputs = HashMap::new();
        let mut new_bytes = 0usize;
        let mut conflict = None;
        for id in inputs {
            let substate = get(self, id)?;
            let bytes = up_encoded_len(id.substate_id(), &substate);
            transaction_bytes = transaction_bytes.saturating_add(bytes);
            let pledged = self
                .pledged_inputs
                .get(id.substate_id())
                .or_else(|| new_inputs.get(id.substate_id()))
                .copied();
            match pledged {
                Some(pledged) if pledged != id.version() => {
                    conflict.get_or_insert_with(|| InputPledge::ConflictingVersion {
                        substate_id: id.substate_id().clone(),
                        pledged,
                        requested: id.version(),
                    });
                },
                Some(_) => {},
                None => {
                    new_inputs.insert(id.substate_id().clone(), id.version());
                    new_bytes = new_bytes.saturating_add(bytes);
                },
            }
        }

        // The size of the transaction's inputs is judged first because no later block can clear it
        if transaction_bytes > max_transaction_bytes {
            return Ok(InputPledge::TransactionTooLarge {
                bytes: transaction_bytes,
            });
        }
        if let Some(conflict) = conflict {
            return Ok(conflict);
        }
        let total_bytes = self.pledge_bytes.saturating_add(new_bytes);
        if let Some(max_bytes) = self.max_pledge_bytes &&
            total_bytes > max_bytes
        {
            return Ok(InputPledge::BlockBudgetReached { total_bytes, max_bytes });
        }

        self.pledged_inputs.extend(new_inputs);
        self.pledge_bytes = total_bytes;
        Ok(InputPledge::Pledged)
    }

    /// The encoded bytes of the input substates this block pledges to foreign shard groups.
    pub fn pledge_bytes(&self) -> usize {
        self.pledge_bytes
    }

    /// Loads a transaction's local inputs, counting their encoded bytes toward what this block loads.
    ///
    /// The inputs are loaded in order and measured as they load. Loading stops at the first input that takes the
    /// transaction's own total past `max_transaction_bytes`, or that would take the block past its budget (see
    /// [`Self::with_input_load_budget`]), and the rest are never read. The bytes loaded for a transaction that is too
    /// large still count toward the block, since the block's validators load them again to reach the same verdict.
    /// Every transaction's inputs count, however many of the block's commands load the same substate, because each
    /// execution decodes and copies its inputs anew.
    pub fn load_inputs<I>(&mut self, ids: I, max_transaction_bytes: usize) -> Result<InputLoad, SubstateStoreError>
    where I: IntoIterator<Item = (SubstateRequirement, SubstateVersion)> {
        let mut substates = HashMap::new();
        let mut transaction_bytes = 0usize;
        for (req, version) in ids {
            let substate = self
                .log
                .get(&self.chain, VersionedSubstateIdRef::new(req.substate_id(), version))?;
            let bytes = up_encoded_len(req.substate_id(), &substate);
            transaction_bytes = transaction_bytes.saturating_add(bytes);
            let total_bytes = self.input_load.bytes.saturating_add(transaction_bytes);
            if transaction_bytes > max_transaction_bytes {
                self.input_load.bytes = total_bytes;
                return Ok(InputLoad::TransactionTooLarge {
                    bytes: transaction_bytes,
                });
            }
            if let Some(max_bytes) = self.input_load.max_bytes &&
                total_bytes > max_bytes
            {
                return Ok(InputLoad::BlockBudgetReached { total_bytes, max_bytes });
            }
            substates.insert(req, substate);
        }

        self.input_load.bytes = self.input_load.bytes.saturating_add(transaction_bytes);
        Ok(InputLoad::Loaded(substates))
    }

    /// The encoded bytes of the input substates loaded for this block's transactions so far.
    pub fn input_load_bytes(&self) -> usize {
        self.input_load.bytes
    }

    pub fn changes(&self) -> &Vec<SubstateChange> {
        self.log.changes()
    }

    /// The latest change to `id` made by the block being built.
    pub fn block_change(&self, id: &SubstateId) -> Option<&SubstateChange> {
        self.log.get_head(id)
    }

    pub fn generate_shard_state_change_bitmap(&self) -> Vec<bool> {
        let shard_group = self.chain.parent_block.shard_group();
        let mut bitmap = iter::repeat_n(false, shard_group.len() + 1).collect::<Vec<_>>();
        debug!(
            target: LOG_TARGET,
            "Generating shard state change bitmap (len:{})for shard group {}",
            bitmap.len(),
            shard_group,
        );
        for ch in self.log.changes() {
            let shard = ch.shard();
            if !shard_group.contains_or_global(&shard) {
                continue;
            }
            if shard.is_global() {
                bitmap[0] = true;
                continue;
            }

            let index = shard
                .as_u32()
                .checked_sub(shard_group.start().as_u32())
                // All values are previously validated
                .expect("BUG(to_partial_shard_state_versions): Shard less than shard group start")
                as usize +
                1;
            assert!(
                index < bitmap.len(),
                "BUG(to_partial_shard_state_versions): (index: {index}, shard: {shard}, shard group: {shard_group})"
            );
            bitmap[index] = true;
        }
        bitmap
    }

    pub fn into_parts(self) -> (Vec<SubstateChange>, IndexMap<SubstateId, Vec<SubstateLock>>) {
        (self.log.into_changes(), self.new_locks)
    }
}

/// The outcome of [`PendingSubstateStore::pledge_inputs`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputPledge {
    Pledged,
    /// The transaction's inputs alone are more than one block may pledge.
    TransactionTooLarge {
        bytes: usize,
    },
    /// The block already pledges one of the inputs at another version. An in-place update, such as a leader fee
    /// deposit into a validator fee pool, supersedes a version that a transaction has locked, so transactions that
    /// prepared either side of it hold different versions. They can be pledged in separate blocks.
    ConflictingVersion {
        substate_id: SubstateId,
        pledged: SubstateVersion,
        requested: SubstateVersion,
    },
    /// The inputs fit an empty block but not alongside what this block already pledges.
    BlockBudgetReached {
        total_bytes: usize,
        max_bytes: usize,
    },
}

/// The input bytes loaded for a block's transactions and, if the block is budgeted, the most it may load.
#[derive(Debug, Default)]
struct InputLoadTally {
    bytes: usize,
    max_bytes: Option<usize>,
}

/// The outcome of [`PendingSubstateStore::load_inputs`].
#[derive(Debug)]
pub enum InputLoad {
    /// Every input, keyed by the requirement it was loaded for.
    Loaded(HashMap<SubstateRequirement, Substate>),
    /// The transaction's inputs alone are more than any transaction may have loaded. `bytes` is what was loaded
    /// before loading stopped.
    TransactionTooLarge { bytes: usize },
    /// The inputs fit a transaction but not alongside what this block has already loaded.
    BlockBudgetReached { total_bytes: usize, max_bytes: usize },
}

#[derive(Debug, Default)]
pub struct LockStatus {
    lock_failures: Vec<LockFailedError>,
    hard_conflict_idx: Option<usize>,
    conflicts: Vec<LockConflict>,
}

impl LockStatus {
    pub const fn new() -> Self {
        Self {
            lock_failures: Vec::new(),
            hard_conflict_idx: None,
            conflicts: Vec::new(),
        }
    }

    fn add_conflict(&mut self, lock_conflict: LockConflict) {
        self.conflicts.push(lock_conflict);
    }

    pub(self) fn add_failed(&mut self, err: LockFailedError) -> usize {
        if let Some(conflict) = err.lock_conflict() {
            self.add_conflict(*conflict);
        }

        let index = self.lock_failures.len();
        self.lock_failures.push(err);
        index
    }

    pub fn conflicts(&self) -> &[LockConflict] {
        &self.conflicts
    }

    pub fn into_lock_conflicts(self) -> Vec<LockConflict> {
        self.conflicts
    }

    /// Returns true if any of the lock requests failed. If not a hard conflict (see [LockStatus::hard_conflict]), the
    /// transaction may be proposed later once the lock is released.
    pub fn is_any_failed(&self) -> bool {
        !self.lock_failures.is_empty()
    }

    /// Returns the error message if there is a hard conflict. A hard conflict occurs when a VERSIONED substate lock is
    /// requested and fails leading to the transaction to be ABORTED.
    pub fn hard_conflict(&self) -> Option<&LockFailedError> {
        self.hard_conflict_idx.map(|idx| {
            self.lock_failures
                .get(idx)
                .expect("hard conflict index is out of bounds")
        })
    }

    pub fn failures(&self) -> &[LockFailedError] {
        &self.lock_failures
    }

    pub fn is_hard_conflict(&self) -> bool {
        self.hard_conflict_idx.is_some()
    }

    /// Returns true if locking failed only in ways that may succeed once the conflicting locks are released. The
    /// proposer defers such a transaction to a later block rather than aborting it.
    pub fn is_deferrable_conflict(&self) -> bool {
        self.is_any_failed() && !self.is_hard_conflict()
    }
}

#[derive(Debug, Clone)]
pub struct LatestSubstateVersion {
    version: SubstateVersion,
    is_up: bool,
}

impl LatestSubstateVersion {
    pub(super) fn new(version: SubstateVersion, is_up: bool) -> Self {
        Self { version, is_up }
    }

    pub fn is_down(&self) -> bool {
        !self.is_up
    }

    pub fn is_up(&self) -> bool {
        self.is_up
    }

    pub fn version(&self) -> SubstateVersion {
        self.version
    }
}

fn up_encoded_len(id: &SubstateId, substate: &Substate) -> usize {
    tari_bor::encoded_len(id).saturating_add(tari_bor::encoded_len(substate))
}

/// Whether a `LockConflict` on a versioned input requesting `requested_version` against an existing lock at
/// `existing_version` is a permanent hard conflict or a transient deferrable conflict.
///
/// Every versioned input conflict is hard (`requested_version != existing_version` included) except the two cases
/// where the existing lock at `existing_version == requested_version` leaves that version UP once its holder commits:
/// - `SubstateLockType::Read` at `existing_version == requested_version`: a read lock does not down the substate, so a
///   write at that same version can proceed once the read lock is released;
/// - a local-only `SubstateLockType::Output` at `existing_version == requested_version`: the local-only transaction is
///   creating `requested_version` on this chain, so a multishard transaction requesting that version can proceed once
///   the block creating it commits.
fn is_versioned_lock_conflict_hard(
    existing_lock: SubstateLockType,
    existing_is_local_only: bool,
    existing_version: SubstateVersion,
    requested_version: SubstateVersion,
) -> bool {
    if requested_version != existing_version {
        return true;
    }
    match existing_lock {
        SubstateLockType::Write => true,
        SubstateLockType::Output => !existing_is_local_only,
        SubstateLockType::Read => false,
    }
}
