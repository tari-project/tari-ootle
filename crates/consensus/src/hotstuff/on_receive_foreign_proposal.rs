//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    collections::{HashMap, HashSet, VecDeque, hash_map::Entry},
    ops::Deref,
    time::{Duration, Instant},
};

use anyhow::anyhow;
use log::*;
use tari_consensus_types::{BlockId, ProposalCertificate};
use tari_epoch_manager::EpochManagerReader;
use tari_ootle_common_types::{Epoch, NodeAddressable, ShardGroup, committee::CommitteeInfo, optional::Optional};
use tari_ootle_storage::{
    StateStore,
    StateStoreReadTransaction,
    StateStoreWriteTransaction,
    consensus_models::{
        Block,
        CommandOrHash,
        CommandsCommitProof,
        FOREIGN_PROPOSAL_EPOCH_WINDOW,
        ForeignProposal,
        ForeignProposalRecord,
        ForeignProposalStatus,
    },
};

use crate::{
    bounded_spawn::PerKeyBoundedSpawn,
    hotstuff::{
        ProposalValidationError,
        commit_proofs::generate_block_commit_proof,
        error::HotStuffError,
        pacemaker_action::PacemakerActions,
    },
    messages::{
        ForeignProposalMessage,
        ForeignProposalNotificationMessage,
        ForeignProposalRequestMessage,
        HotstuffMessage,
    },
    tracing::TraceTimer,
    traits::{ConsensusSpec, OutboundMessaging},
};

const LOG_TARGET: &str = "tari::ootle::consensus::hotstuff::on_receive_foreign_proposal";

/// Number of foreign proposal requests served concurrently. Each one reads a block and sends it on.
const MAX_CONCURRENT_PROPOSAL_REQUESTS: usize = 20;
/// Two in flight lets a peer pipeline without letting one peer's committee starve the others.
const MAX_PROPOSAL_REQUESTS_PER_PEER: usize = 2;
/// How long we wait for a foreign proposal we asked for before asking again.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Notifications a peer may have awaiting a foreign proposal at once. An honest notifier has one outstanding per
/// recently committed foreign block that involves us, each normally answered well within [`REQUEST_TIMEOUT`].
pub const MAX_PENDING_REQUESTS_PER_NOTIFIER: usize = 32;
/// Requests beyond a notifier's allowance whose replies are still accepted, per notifier.
const MAX_UNRETRIED_REQUESTS_PER_NOTIFIER: usize = 32;
/// The same deadline the requester applies, so a permit is never held for a response its asker has given up on.
const PROPOSAL_RESPONSE_TIMEOUT: Duration = REQUEST_TIMEOUT;

pub struct OnReceiveForeignProposalHandler<TConsensusSpec: ConsensusSpec> {
    store: TConsensusSpec::StateStore,
    epoch_manager: TConsensusSpec::EpochManager,
    outbound_messaging: TConsensusSpec::OutboundMessaging,
    pending_requests: PendingRequests<TConsensusSpec::Addr>,
    bounded_spawner: PerKeyBoundedSpawn<TConsensusSpec::Addr>,
}

impl<TConsensusSpec> OnReceiveForeignProposalHandler<TConsensusSpec>
where TConsensusSpec: ConsensusSpec
{
    pub fn new(
        store: TConsensusSpec::StateStore,
        epoch_manager: TConsensusSpec::EpochManager,
        outbound_messaging: TConsensusSpec::OutboundMessaging,
    ) -> Self {
        Self {
            store,
            epoch_manager,
            outbound_messaging,
            pending_requests: PendingRequests::new(),
            bounded_spawner: PerKeyBoundedSpawn::new(
                MAX_CONCURRENT_PROPOSAL_REQUESTS,
                MAX_PROPOSAL_REQUESTS_PER_PEER,
                PROPOSAL_RESPONSE_TIMEOUT,
            ),
        }
    }

    /// Whether this node asked `from` for the foreign proposal of `block_id` and was still waiting for it. The request
    /// is closed, so only the first reply to it is processed.
    pub fn take_reply(&mut self, block_id: &BlockId, from: &TConsensusSpec::Addr) -> bool {
        self.pending_requests.take_reply(block_id, from)
    }

    pub async fn handle_received(
        &mut self,
        pacemaker_actions: &mut PacemakerActions,
        message: ForeignProposalMessage,
        local_committee_info: &CommitteeInfo,
    ) -> Result<(), HotStuffError> {
        let _timer = TraceTimer::debug(LOG_TARGET, "OnReceiveForeignProposal");
        let mut proposal = ForeignProposalRecord::from(message);

        let block_id = *proposal.block_id();
        if self.store.with_read_tx(|tx| proposal.exists(tx))? {
            // This is expected behaviour, we may receive the same foreign proposal multiple times
            debug!(
                target: LOG_TARGET,
                "FOREIGN PROPOSAL: Already received proposal for block {}",
                block_id
            );
            self.pending_requests.remove(&block_id);
            return Ok(());
        }

        let is_saved = self
            .store
            .with_write_tx(|tx| record_received_foreign_proposal(tx, &mut proposal, local_committee_info))?;
        if !is_saved {
            return Ok(());
        }

        self.pending_requests.remove(&block_id);

        // Foreign proposals to propose
        pacemaker_actions.beat();
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    pub async fn handle_notification_received(
        &mut self,
        from: TConsensusSpec::Addr,
        message: ForeignProposalNotificationMessage,
        local_committee_info: &CommitteeInfo,
    ) -> Result<(), HotStuffError> {
        debug!(
            target: LOG_TARGET,
            "🌐 Receive FOREIGN PROPOSAL NOTIFICATION from {} for block {} of shard group {}",
            from,
            message.block_id,
            message.shard_group,
        );

        // The notification is gossiped on a single network-wide topic, so every validator receives it. Only fetch the
        // foreign proposal if our shard group is in the intended audience.
        if !message.shard_groups.contains(&local_committee_info.shard_group()) {
            debug!(
                target: LOG_TARGET,
                "🌐 FOREIGN PROPOSAL: notification for block {} does not target our shard group {}. Ignoring.",
                message.block_id,
                local_committee_info.shard_group(),
            );
            return Ok(());
        }

        if message.shard_group == local_committee_info.shard_group() {
            warn!(
                target: LOG_TARGET,
                "❓️ FOREIGN PROPOSAL: notification from {} names our own shard group {} as the source of block {}. \
                 Ignoring.",
                from,
                message.shard_group,
                message.block_id,
            );
            return Ok(());
        }

        // A request to one shard group does not stand in for a request to another: a notification naming a different
        // source is followed up even while an earlier one is still awaiting its reply.
        if self.pending_requests.contains(&message.block_id, message.shard_group) {
            info!(
                target: LOG_TARGET,
                "🌐 FOREIGN PROPOSAL: Already requested block {} from shard group {}. Ignoring.",
                message.block_id,
                message.shard_group,
            );
            return Ok(());
        }

        if self
            .store
            .with_read_tx(|tx| ForeignProposalRecord::record_exists(tx, &message.block_id))?
        {
            // This is expected behaviour, we may receive the same foreign proposal notification multiple times
            debug!(
                target: LOG_TARGET,
                "FOREIGN PROPOSAL: Already received proposal for block {}",
                message.block_id,
            );
            return Ok(());
        }

        // The request is charged to the notifier, so only a validator registered in the epoch may cause one. The
        // request goes to the shard group the notification names, whichever committee the notifier sits in.
        if self
            .epoch_manager
            .get_committee_info_by_validator_address(message.epoch, &from)
            .await
            .optional()?
            .is_none()
        {
            warn!(
                target: LOG_TARGET,
                "❌ FOREIGN PROPOSAL: notification for block {} from {} who is not a registered validator for epoch {}. \
                 Ignoring.",
                message.block_id,
                from,
                message.epoch,
            );
            return Ok(());
        }

        // The shard group is from the notification's epoch, whose committee layout may differ from the current one
        let Some(foreign_committee_info) = self
            .epoch_manager
            .get_committee_info(message.epoch, message.shard_group)
            .await
            .optional()?
            .filter(|info| {
                info.num_shard_group_members() > 0 && info.all_shard_groups_iter().any(|sg| sg == message.shard_group)
            })
        else {
            warn!(
                target: LOG_TARGET,
                "❌ FOREIGN PROPOSAL: notification for block {} from {}: no committee for shard group {} in epoch {}. \
                 Ignoring.",
                message.block_id,
                from,
                message.shard_group,
                message.epoch,
            );
            return Ok(());
        };

        let Some(selected) = self
            .epoch_manager
            .get_random_committee_member(message.epoch, Some(message.shard_group), Default::default())
            .await
            .optional()?
        else {
            warn!(
                target: LOG_TARGET,
                "❌ FOREIGN PROPOSAL: notification for block {} from {}: no committee for shard group {} in epoch {}. \
                 Ignoring.",
                message.block_id,
                from,
                message.shard_group,
                message.epoch,
            );
            return Ok(());
        };

        info!(
            target: LOG_TARGET,
            "🌐 REQUEST foreign proposal {} for block {} from {}",
            message.shard_group,
            message.block_id,
            selected,
        );
        self.outbound_messaging
            .send(
                selected.address.clone(),
                HotstuffMessage::ForeignProposalRequest(ForeignProposalRequestMessage::ByBlockId {
                    block_id: message.block_id,
                    for_shard_group: local_committee_info.shard_group(),
                    epoch: message.epoch,
                }),
            )
            .await?;

        if !self.pending_requests.insert(
            from.clone(),
            selected.address.clone(),
            message.block_id,
            foreign_committee_info,
        ) {
            debug!(
                target: LOG_TARGET,
                "🌐 FOREIGN PROPOSAL: {} has {} requests outstanding. Block {} is requested once and not retried.",
                from,
                MAX_PENDING_REQUESTS_PER_NOTIFIER,
                message.block_id,
            );
        }

        Ok(())
    }

    pub async fn handle_requested(
        &mut self,
        from: TConsensusSpec::Addr,
        message: ForeignProposalRequestMessage,
    ) -> Result<(), HotStuffError> {
        let store = self.store.clone();
        let outbound_messaging = self.outbound_messaging.clone();

        // Spawn: Dont block consensus when processing requests.
        if self
            .bounded_spawner
            .try_spawn(from.clone(), {
                let from = from.clone();
                async move {
                    let _timer = TraceTimer::debug(LOG_TARGET, "OnReceiveForeignProposalRequest");
                    if let Err(err) = Self::handle_requested_task(store, outbound_messaging, from, message).await {
                        error!(target: LOG_TARGET, "Error handling requested foreign proposal: {}", err);
                    }
                }
            })
            .is_err()
        {
            warn!(
                target: LOG_TARGET,
                "⚠️ FOREIGN PROPOSAL: no request slot available for {}, dropping the request",
                from
            );
        }

        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    async fn handle_requested_task(
        store: TConsensusSpec::StateStore,
        mut outbound_messaging: TConsensusSpec::OutboundMessaging,
        from: TConsensusSpec::Addr,
        message: ForeignProposalRequestMessage,
    ) -> Result<(), HotStuffError> {
        match message {
            ForeignProposalRequestMessage::ByBlockId {
                block_id,
                for_shard_group,
                ..
            } => {
                info!(
                    target: LOG_TARGET,
                    "🌐 HANDLE foreign proposal request from {} for {}",
                    for_shard_group,
                    block_id,
                );
                let Some(proposal) = store.with_read_tx(|tx| {
                    let Some(block) = Block::get(tx, &block_id).optional()? else {
                        return Ok(None);
                    };
                    if !block.is_committed() || block.is_dummy() || block.is_genesis() {
                        return Ok(None);
                    }
                    let commit_qc = block.get_commit_qc(tx)?;
                    let block_pledge = block.get_block_pledge(tx, for_shard_group)?;

                    let commit_proof = generate_transaction_commands_commit_proof_for_shard_group(
                        tx,
                        &block,
                        &commit_qc,
                        for_shard_group,
                    )?;
                    let proposal = ForeignProposal::new(commit_proof, block_pledge, block.header().metadata());
                    Ok::<_, HotStuffError>(Some(proposal))
                })?
                else {
                    warn!(
                        target: LOG_TARGET,
                        "FOREIGN PROPOSAL[{}]: Requested block {} not found or not committed. Ignoring.",
                        for_shard_group,
                        block_id,
                    );
                    return Ok(());
                };

                info!(
                    target: LOG_TARGET,
                    "🌐 FOREIGN PROPOSAL REPLY to {} foreign proposal {} with {} pledge(s).",
                    for_shard_group,
                    proposal.calculate_block_id(),
                    proposal.block_pledge().len(),
                );

                outbound_messaging
                    .send(from, HotstuffMessage::ForeignProposal(proposal.into()))
                    .await?;
            },
        }

        Ok(())
    }

    pub async fn handle_timed_out_requests(
        &mut self,
        local_committee_info: &CommitteeInfo,
    ) -> Result<(), HotStuffError> {
        let timed_out = self.pending_requests.drain_timed_out(REQUEST_TIMEOUT);
        if !timed_out.is_empty() {
            info!(
                target: LOG_TARGET,
                "🌐 FOREIGN PROPOSAL: {} request(s) timed out",
                timed_out.len(),
            );
        }
        for (block_id, requests) in timed_out {
            info!(
                target: LOG_TARGET,
                "🌐 FOREIGN PROPOSAL: Request for block {} timed out (previously sent to {} unique peers). Retrying...",
                block_id,
                requests.num_unique_peers()
            );

            if self
                .store
                .with_read_tx(|tx| ForeignProposalRecord::record_exists(tx, &block_id))?
            {
                // This is expected behaviour, we may receive the same foreign proposal notification multiple times
                debug!(
                    target: LOG_TARGET,
                    "FOREIGN PROPOSAL: Already received proposal for block {}",
                    block_id,
                );
                continue;
            }

            if requests.num_unique_peers() >= requests.committee_info.num_shard_group_members() as usize {
                warn!(
                    target: LOG_TARGET,
                    "🌐 FOREIGN PROPOSAL: All validators in shard group {} have been requested for block {}. \
                     Aborting further requests.",
                    requests.shard_group(),
                    block_id,
                );
                // A transaction left waiting in LocalPrepared on this proposal aborts in the first epoch after its
                // max_epoch plus `LOCAL_PREPARED_GRACE_EPOCHS` (see
                // `TransactionPoolRecord::is_local_prepared_expired_at`)
                continue;
            }

            let shard_group = requests.shard_group();
            let epoch = requests.epoch();

            let Some(selected) = self
                .epoch_manager
                .get_random_committee_member(epoch, Some(shard_group), requests.peers.clone())
                .await
                .optional()?
            else {
                warn!(
                    target: LOG_TARGET,
                    "🌐 FOREIGN PROPOSAL: No unrequested member of shard group {} in epoch {} for block {}. Aborting \
                     further requests.",
                    shard_group,
                    epoch,
                    block_id,
                );
                continue;
            };

            info!(
                target: LOG_TARGET,
                "🌐 REQUEST foreign proposal {} for block {} from {}",
                shard_group,
                block_id,
                selected,
            );
            self.outbound_messaging
                .send(
                    selected.address.clone(),
                    HotstuffMessage::ForeignProposalRequest(ForeignProposalRequestMessage::ByBlockId {
                        block_id,
                        for_shard_group: local_committee_info.shard_group(),
                        epoch,
                    }),
                )
                .await?;

            self.pending_requests
                .insert_retry(block_id, requests, selected.address.clone());
        }

        Ok(())
    }

    pub fn validate_and_save<TTx>(
        &self,
        tx: &mut TTx,
        proposal: &mut ForeignProposalRecord,
        local_committee_info: &CommitteeInfo,
    ) -> Result<(), HotStuffError>
    where
        TTx: StateStoreWriteTransaction + Deref,
        TTx::Target: StateStoreReadTransaction,
    {
        validate_and_save(tx, proposal, local_committee_info)
    }
}

/// Validates and stores a foreign proposal received in reply to a request, returning whether the block id now has a
/// record. A proposal that fails on its block is recorded as `Invalid`; one whose message is at fault, or that is
/// ahead of the local epoch, leaves no record so that another delivery is evaluated afresh.
fn record_received_foreign_proposal<TTx>(
    tx: &mut TTx,
    proposal: &mut ForeignProposalRecord,
    local_committee_info: &CommitteeInfo,
) -> Result<bool, HotStuffError>
where
    TTx: StateStoreWriteTransaction + Deref,
    TTx::Target: StateStoreReadTransaction,
{
    let Err(err) = validate_and_save(tx, proposal, local_committee_info) else {
        return Ok(true);
    };
    if err
        .validation_error()
        .is_some_and(|err| err.rejects_message_not_block())
    {
        // Nothing is recorded against the block id, so another delivery of the block is still accepted. A pending
        // request for the block is retried with another member of the foreign committee when it times out.
        warn!(target: LOG_TARGET, "⚠️ Discarding foreign proposal: {}", err);
        return Ok(false);
    }
    error!(target: LOG_TARGET, "❌ Error validating and saving foreign proposal: {}", err);
    // Should not cause consensus to crash and should commit the Invalid proposal status
    proposal.save(tx)?;
    proposal.update_status(tx, ForeignProposalStatus::Invalid, None)?;
    // TODO: reattempt from different node? and then abort on persistent failure
    // If we miss a foreign proposal, we want to implement the ability to request it - so we could just rely
    // on that functionality without doing anything extra here
    Ok(true)
}

/// Validates `proposal` and saves it with its commands in the form a proof generated for the local shard group carries
/// them, so the stored copy is the same whichever peer relayed it.
fn validate_and_save<TTx>(
    tx: &mut TTx,
    proposal: &mut ForeignProposalRecord,
    local_committee_info: &CommitteeInfo,
) -> Result<(), HotStuffError>
where
    TTx: StateStoreWriteTransaction + Deref,
    TTx::Target: StateStoreReadTransaction,
{
    proposal
        .prune_for_shard_group(local_committee_info.shard_group())
        .map_err(|e| ProposalValidationError::ForeignProposalInvalid {
            block_id: *proposal.block_id(),
            shard_group: proposal.proposal().shard_group_unchecked(),
            details: e.into(),
        })?;
    if let Err(err) = validate_foreign_proposal(proposal.proposal(), local_committee_info) {
        // TODO: handle this case. Perhaps, by aborting all transactions that are affected by this block (we known
        // the justify QC is valid)
        warn!(
            target: LOG_TARGET,
            "⚠️❌ FOREIGN PROPOSAL: Invalid proposal: {}. Ignoring {}.",
            err,
            proposal,
        );
        return Err(err.into());
    }

    info!(
        target: LOG_TARGET,
        "🧩 Receive FOREIGN PROPOSAL {}",
        proposal
    );

    proposal.save(tx)?;

    Ok(())
}

pub(super) fn validate_foreign_proposal(
    proposal: &ForeignProposal,
    local_committee_info: &CommitteeInfo,
) -> Result<(), ProposalValidationError> {
    // Callers authenticate the proposal against its committee with `check_foreign_proposal` before this runs.
    // TODO: these should be in the validator helper module.
    let epoch = local_committee_info.epoch();
    let window = Epoch(FOREIGN_PROPOSAL_EPOCH_WINDOW);
    let epoch_range = epoch.saturating_sub(window)..=epoch.saturating_add(window);

    if !epoch_range.contains(&proposal.epoch()) {
        warn!(
            target: LOG_TARGET,
            "⚠️ FOREIGN PROPOSAL: Invalid proposal epoch: {}. Current epoch: {}",
            proposal.epoch(),
            local_committee_info.epoch(),
        );
        if proposal.epoch() > *epoch_range.end() {
            return Err(ProposalValidationError::FutureEpoch {
                block_id: proposal.calculate_block_id(),
                current_epoch: epoch,
                block_epoch: proposal.epoch(),
            });
        }
        return Err(ProposalValidationError::ForeignProposalInvalid {
            block_id: proposal.calculate_block_id(),
            shard_group: proposal.shard_group_unchecked(),
            details: anyhow!(
                "Foreign node proposal epoch is not within range of the current epoch. Current epoch: {}, block \
                 epoch: {}",
                local_committee_info.epoch(),
                proposal.epoch(),
            ),
        });
    }

    validate_foreign_proposal_contents(proposal, local_committee_info.shard_group())?;

    Ok(())
}

/// Checks an authenticated foreign proposal for the local shard group: its commit proof carries at least one command,
/// and in what the relayer chose to send, the pledges match the values the evidence commits to and every command the
/// local shard group needs is carried in full.
///
/// Every path that stores a foreign proposal as `New` runs this, and proposers select only `New` proposals, so a rule
/// enforced here holds for the proposer and for the voters' `check_foreign_proposal_record`.
#[allow(clippy::too_many_lines)]
pub(super) fn validate_foreign_proposal_contents(
    proposal: &ForeignProposal,
    local_shard_group: ShardGroup,
) -> Result<(), ProposalValidationError> {
    // The command root in the signed header fixes the commands, so an empty proof is a property of the block
    if proposal.commit_proof().commands().is_empty() {
        return Err(ProposalValidationError::NoTransactionsInCommittee {
            block_id: proposal.calculate_block_id(),
        });
    }
    let foreign_shard_group = proposal.shard_group_checked().ok_or_else(|| {
        warn!(
            target: LOG_TARGET,
            "⚠️ FOREIGN PROPOSAL: Invalid proposal: foreign shard group bounds are invalid. Local Shard Group: {}, Foreign Shard Group: {}",
            local_shard_group,
            proposal.shard_group_unchecked(),
        );
        ProposalValidationError::ForeignProposalInvalid {
            block_id: proposal.calculate_block_id(),
            shard_group: proposal.shard_group_unchecked(),
            details: anyhow!("Invalid shard group bounds"),
        }
    })?;
    if foreign_shard_group == local_shard_group {
        warn!(
            target: LOG_TARGET,
            "⚠️ FOREIGN PROPOSAL: Invalid proposal: foreign shard group {foreign_shard_group} equals the local shard group {local_shard_group}",
        );
        return Err(ProposalValidationError::ForeignProposalFromLocalShardGroup {
            block_id: proposal.calculate_block_id(),
            shard_group: foreign_shard_group,
        });
    }
    let protocol_version =
        proposal
            .protocol_version()
            .map_err(|e| ProposalValidationError::ForeignProposalInvalid {
                block_id: proposal.calculate_block_id(),
                shard_group: foreign_shard_group,
                details: e.into(),
            })?;
    if let Some(withheld) = proposal.commit_proof().withheld_command_for(local_shard_group) {
        return Err(ProposalValidationError::ForeignProposalWithholdsCommand {
            block_id: proposal.calculate_block_id(),
            shard_group: foreign_shard_group,
            local_shard_group,
            command_hash: withheld.hash,
        });
    }
    // A rejected proposal is never applied. A transaction waiting on it in LocalPrepared aborts in the first epoch
    // after its max_epoch plus `LOCAL_PREPARED_GRACE_EPOCHS` (see
    // `TransactionPoolRecord::is_local_prepared_expired_at`); one that has already sent its LocalAccept keeps
    // waiting for the foreign shard group.
    let mut num_applicable = 0usize;
    for (is_local_accept, atom) in proposal.full_commands_iter().filter_map(|cmd| {
        cmd.local_prepare()
            // The foreign committee may have sent us this block for other transactions that are applicable to us
            // not for this output-only LocalPrepare
            .filter(|atom| !atom.evidence.is_committee_output_only(proposal.shard_group_unchecked()))
            .map(|atom| (false, atom))
            .or_else(|| cmd.local_accept().map(|atom| (true, atom)))
    }) {
        if atom.decision.is_abort() || !atom.evidence.has(&local_shard_group) {
            continue;
        }

        num_applicable += 1;

        // If the local node is involved in inputs (i.e not output-only), we already have the input pledges from the
        // prepare phase and so do not need them to be resent.
        let dont_need_input_pledges = is_local_accept &&
            (!atom.evidence.is_committee_output_only(local_shard_group) ||
                atom.evidence.is_committee_output_only(foreign_shard_group));
        if dont_need_input_pledges {
            // CASE: if we're an input shard group, and we're receiving a local accept, we do not require input pledges
            debug!(
                target: LOG_TARGET,
                "FOREIGN PROPOSAL: Input pledges not required for LocalAccept"
            );
            continue;
        }

        debug!(
            target: LOG_TARGET,
            "🧩 FOREIGN PROPOSAL: Check transaction {} pledges from {} - local_shard_group: {}, is_local_accept: {}, local-output-only: {}",
            atom.id,
            foreign_shard_group,
            local_shard_group,
            is_local_accept,
            atom.evidence.is_committee_output_only(local_shard_group),
        );

        let shard_group_evidence =
            atom.evidence
                .get(&foreign_shard_group)
                .ok_or_else(|| ProposalValidationError::ForeignProposalInvalid {
                    block_id: proposal.calculate_block_id(),
                    shard_group: proposal.shard_group_unchecked(),
                    details: anyhow!(
                        "InvalidPledge: Atom({}) evidence from foreign shard group does not contain evidence for that \
                         shard group",
                        atom.id
                    ),
                })?;

        if !proposal
            .block_pledge()
            .has_all_input_substate_values_for(protocol_version, shard_group_evidence)
        {
            warn!(
                target: LOG_TARGET,
                "⚠️ FOREIGN PROPOSAL: Invalid proposal: some input pledges for {}({}) are missing or not the committed value. Local Shard Group: {}, All Pledges: {}",
                if is_local_accept { "LocalAccept" } else { "LocalPrepare" },
                atom.id,
                local_shard_group,
                proposal.block_pledge(),
            );
            return Err(ProposalValidationError::ForeignPledgesNotCommitted {
                block_id: proposal.calculate_block_id(),
                shard_group: foreign_shard_group,
                transaction_id: atom.id,
            });
        }
    }

    info!(
        target: LOG_TARGET,
        "🧩 FOREIGN PROPOSAL: OK - {} of {} command(s) apply in {}",
        num_applicable,
        proposal.full_commands_iter().count(),
        proposal,
    );

    Ok(())
}

fn generate_transaction_commands_commit_proof_for_shard_group<TTx: StateStoreReadTransaction>(
    tx: &TTx,
    committed_block: &Block,
    commit_qc: &ProposalCertificate,
    for_shard_group: ShardGroup,
) -> Result<CommandsCommitProof, HotStuffError> {
    let _timer = TraceTimer::info(LOG_TARGET, "generate_transaction_commands_commit_proof_for_shard_group");
    let protocol_version = committed_block.header().protocol_version();
    let applicable_commands = committed_block
        .commands()
        .iter()
        .map(|cmd| CommandOrHash::for_shard_group(protocol_version, cmd, for_shard_group));

    let proof = generate_block_commit_proof(tx, commit_qc, committed_block)?;
    let command_commit_proof = CommandsCommitProof::new_latest(applicable_commands.collect(), proof);
    Ok(command_commit_proof)
}

/// Requests for foreign proposals we were notified of and have not yet received. Each entry is charged to the peer
/// whose notification created it, so that no single peer can grow the set beyond
/// [`MAX_PENDING_REQUESTS_PER_NOTIFIER`].
///
/// A foreign proposal is only ever sent in reply to a request, so this is also the record of which peers may send us
/// which foreign proposals.
///
/// A block's requests are kept per shard group named as its source, each retried and exhausted on its own, so a
/// notification naming a committee that does not hold the block never holds back the request to the one that does.
struct PendingRequests<TAddr> {
    pending: HashMap<BlockId, HashMap<ShardGroup, ForeignRequests<TAddr>>>,
    num_pending_by_notifier: HashMap<TAddr, usize>,
    unretried: UnretriedRequests<TAddr>,
}

impl<TAddr: NodeAddressable> PendingRequests<TAddr> {
    pub(self) fn new() -> Self {
        Self {
            pending: HashMap::new(),
            num_pending_by_notifier: HashMap::new(),
            unretried: UnretriedRequests::new(),
        }
    }

    pub(self) fn contains(&self, block_id: &BlockId, shard_group: ShardGroup) -> bool {
        self.pending
            .get(block_id)
            .is_some_and(|by_shard_group| by_shard_group.contains_key(&shard_group))
    }

    fn get_mut(&mut self, block_id: &BlockId, shard_group: ShardGroup) -> Option<&mut ForeignRequests<TAddr>> {
        self.pending.get_mut(block_id)?.get_mut(&shard_group)
    }

    /// Closes the open request that asked `peer` for the foreign proposal of `block_id`, returning whether there was
    /// one. Each request admits a single reply, whether or not that reply turns out to be valid.
    pub(self) fn take_reply(&mut self, block_id: &BlockId, peer: &TAddr) -> bool {
        let mut was_pending = false;
        for requests in self.pending.get_mut(block_id).into_iter().flat_map(|r| r.values_mut()) {
            was_pending |= requests.awaiting.remove(peer);
        }
        let was_unretried = self.unretried.take(block_id, peer);
        was_pending || was_unretried
    }

    #[cfg(test)]
    fn is_awaiting_reply(&self, block_id: &BlockId, peer: &TAddr) -> bool {
        self.pending
            .get(block_id)
            .is_some_and(|by_shard_group| by_shard_group.values().any(|requests| requests.awaiting.contains(peer))) ||
            self.unretried.contains(block_id, peer)
    }

    pub(self) fn num_notified_by(&self, notifier: &TAddr) -> usize {
        self.num_pending_by_notifier.get(notifier).copied().unwrap_or(0)
    }

    /// Records a request made in response to a notification from `notified_by` and charges it to that notifier.
    /// Returns `false` when the notifier already has [`MAX_PENDING_REQUESTS_PER_NOTIFIER`] charged requests, in which
    /// case the request is recorded as one that is never retried. Charged requests are never evicted: gossip delivers a
    /// single copy of each notification, so a request recorded as unretried is never made again.
    pub(self) fn insert(
        &mut self,
        notified_by: TAddr,
        requested_from: TAddr,
        block_id: BlockId,
        committee_info: CommitteeInfo,
    ) -> bool {
        if let Some(entry) = self.get_mut(&block_id, committee_info.shard_group()) {
            entry.awaiting.insert(requested_from.clone());
            entry.peers.insert(requested_from);
            entry.at = Instant::now();
            return true;
        }

        if self.num_notified_by(&notified_by) >= MAX_PENDING_REQUESTS_PER_NOTIFIER {
            self.unretried.insert(notified_by, block_id, requested_from);
            return false;
        }

        *self.num_pending_by_notifier.entry(notified_by.clone()).or_default() += 1;
        self.pending
            .entry(block_id)
            .or_default()
            .insert(committee_info.shard_group(), ForeignRequests {
                awaiting: HashSet::from([requested_from.clone()]),
                peers: HashSet::from([requested_from]),
                charged_to: Some(notified_by),
                committee_info,
                at: Instant::now(),
            });
        true
    }

    /// Records the retry of a timed-out request, keeping every peer already asked. A retry is not charged to the
    /// notifier, so a request for a genuine block cannot be crowded out by notifications sent after it. Each entry
    /// leaves once every member of the foreign committee has been asked, which bounds the uncharged entries a
    /// notifier can cause to [`MAX_PENDING_REQUESTS_PER_NOTIFIER`] per committee member.
    pub(self) fn insert_retry(
        &mut self,
        block_id: BlockId,
        mut requests: ForeignRequests<TAddr>,
        requested_from: TAddr,
    ) {
        requests.awaiting.insert(requested_from.clone());
        requests.peers.insert(requested_from);
        requests.charged_to = None;
        requests.at = Instant::now();
        self.pending
            .entry(block_id)
            .or_default()
            .insert(requests.shard_group(), requests);
    }

    /// Closes every request for `block_id`, whichever shard group it was made to.
    pub(self) fn remove(&mut self, block_id: &BlockId) {
        let removed = self.pending.remove(block_id).unwrap_or_default();
        for notifier in removed.values().filter_map(|requests| requests.charged_to.as_ref()) {
            self.release_notifier(notifier);
        }
        self.unretried.remove_block(block_id);
        if self.pending.capacity() >= 1000 {
            self.pending.shrink_to_fit();
        }
    }

    pub(self) fn drain_timed_out(&mut self, timeout: Duration) -> Vec<(BlockId, ForeignRequests<TAddr>)> {
        let mut timed_out = Vec::new();
        self.pending.retain(|block_id, by_shard_group| {
            timed_out.extend(
                by_shard_group
                    .extract_if(|_, reqs| reqs.at.elapsed() >= timeout)
                    .map(|(_, requests)| (*block_id, requests)),
            );
            !by_shard_group.is_empty()
        });
        for notifier in timed_out.iter().filter_map(|(_, requests)| requests.charged_to.clone()) {
            self.release_notifier(&notifier);
        }
        timed_out
    }

    fn release_notifier(&mut self, notifier: &TAddr) {
        if let Entry::Occupied(mut count) = self.num_pending_by_notifier.entry(notifier.clone()) {
            *count.get_mut() -= 1;
            if *count.get() == 0 {
                count.remove();
            }
        }
    }
}

/// Requests made once beyond a notifier's allowance, which are never retried. Each notifier holds at most
/// [`MAX_UNRETRIED_REQUESTS_PER_NOTIFIER`], so one notifier's requests never displace another's. Once a notifier is at
/// that limit its oldest request is forgotten, and a reply to it is no longer accepted.
struct UnretriedRequests<TAddr> {
    by_notifier: HashMap<TAddr, VecDeque<(BlockId, TAddr)>>,
    /// The number of held requests that asked each peer for each block.
    num_by_request: HashMap<(BlockId, TAddr), usize>,
}

impl<TAddr: NodeAddressable> UnretriedRequests<TAddr> {
    fn new() -> Self {
        Self {
            by_notifier: HashMap::new(),
            num_by_request: HashMap::new(),
        }
    }

    #[cfg(test)]
    fn contains(&self, block_id: &BlockId, peer: &TAddr) -> bool {
        self.num_by_request.contains_key(&(*block_id, peer.clone()))
    }

    /// Closes every held request that asked `peer` for `block_id`, returning whether there was one.
    fn take(&mut self, block_id: &BlockId, peer: &TAddr) -> bool {
        if self.num_by_request.remove(&(*block_id, peer.clone())).is_none() {
            return false;
        }
        self.by_notifier.retain(|_, requests| {
            requests.retain(|(id, to)| id != block_id || to != peer);
            !requests.is_empty()
        });
        true
    }

    fn insert(&mut self, notified_by: TAddr, block_id: BlockId, requested_from: TAddr) {
        let requests = self.by_notifier.entry(notified_by).or_default();
        if requests.len() >= MAX_UNRETRIED_REQUESTS_PER_NOTIFIER &&
            let Some(oldest) = requests.pop_front() &&
            let Entry::Occupied(mut count) = self.num_by_request.entry(oldest)
        {
            *count.get_mut() -= 1;
            if *count.get() == 0 {
                count.remove();
            }
        }
        requests.push_back((block_id, requested_from.clone()));
        *self.num_by_request.entry((block_id, requested_from)).or_default() += 1;
    }

    fn remove_block(&mut self, block_id: &BlockId) {
        self.num_by_request.retain(|(id, _), _| id != block_id);
        self.by_notifier.retain(|_, requests| {
            requests.retain(|(id, _)| id != block_id);
            !requests.is_empty()
        });
    }
}

struct ForeignRequests<TAddr> {
    /// Every peer asked for this block, which a retry does not ask again.
    pub peers: HashSet<TAddr>,
    /// The peers asked that have not yet replied.
    pub awaiting: HashSet<TAddr>,
    /// The notifier whose allowance this request counts against, until it first times out.
    pub charged_to: Option<TAddr>,
    pub committee_info: CommitteeInfo,
    pub at: Instant,
}

impl<TAddr> ForeignRequests<TAddr> {
    pub fn epoch(&self) -> Epoch {
        self.committee_info.epoch()
    }

    pub fn shard_group(&self) -> ShardGroup {
        self.committee_info.shard_group()
    }

    pub fn num_unique_peers(&self) -> usize {
        self.peers.len()
    }
}

#[cfg(test)]
mod tests {
    use tari_ootle_common_types::{NumPreshards, VotePower};

    use super::*;

    fn committee_info() -> CommitteeInfo {
        committee_info_for(ShardGroup::new(0, 31))
    }

    fn committee_info_for(shard_group: ShardGroup) -> CommitteeInfo {
        CommitteeInfo::new(NumPreshards::P64, 1, 2, shard_group, Epoch(1), VotePower::of(1))
    }

    fn block_id(seed: usize) -> BlockId {
        let mut bytes = [0u8; 32];
        bytes[..8].copy_from_slice(&seed.to_le_bytes());
        BlockId::from(bytes)
    }

    #[test]
    fn a_request_to_another_shard_group_is_kept_apart_and_outlives_the_first_ones_exhaustion() {
        let mut pending = PendingRequests::<String>::new();
        let (named_first, named_second) = (ShardGroup::new(0, 31), ShardGroup::new(32, 63));
        let (first, second) = ("first".to_string(), "second".to_string());
        assert!(pending.insert(
            first.clone(),
            "foreign1".to_string(),
            block_id(0),
            committee_info_for(named_first)
        ));
        assert!(!pending.contains(&block_id(0), named_second));
        assert!(pending.insert(
            second.clone(),
            "foreign2".to_string(),
            block_id(0),
            committee_info_for(named_second)
        ));
        assert!(pending.contains(&block_id(0), named_first));
        assert!(pending.contains(&block_id(0), named_second));

        // The first shard group's request times out on its own and is dropped as exhausted, as
        // `handle_timed_out_requests` does once every member has been asked
        pending.get_mut(&block_id(0), named_first).unwrap().at = Instant::now() - REQUEST_TIMEOUT;
        let timed_out = pending.drain_timed_out(REQUEST_TIMEOUT);
        assert_eq!(timed_out.len(), 1);
        assert_eq!(timed_out[0].1.shard_group(), named_first);
        assert!(!pending.contains(&block_id(0), named_first));
        assert!(pending.contains(&block_id(0), named_second));
        assert!(pending.is_awaiting_reply(&block_id(0), &"foreign2".to_string()));

        assert!(pending.take_reply(&block_id(0), &"foreign2".to_string()));
        pending.remove(&block_id(0));
        assert!(!pending.contains(&block_id(0), named_second));
        assert!(pending.pending.is_empty());
        assert_eq!(pending.num_notified_by(&first), 0);
        assert_eq!(pending.num_notified_by(&second), 0);
    }

    #[test]
    fn closing_a_block_releases_every_shard_groups_notifier() {
        let mut pending = PendingRequests::<String>::new();
        let (first, second) = ("first".to_string(), "second".to_string());
        pending.insert(
            first.clone(),
            "foreign1".to_string(),
            block_id(0),
            committee_info_for(ShardGroup::new(0, 31)),
        );
        pending.insert(
            second.clone(),
            "foreign2".to_string(),
            block_id(0),
            committee_info_for(ShardGroup::new(32, 63)),
        );
        assert!(pending.take_reply(&block_id(0), &"foreign1".to_string()));
        assert!(pending.is_awaiting_reply(&block_id(0), &"foreign2".to_string()));

        pending.remove(&block_id(0));
        assert!(pending.pending.is_empty());
        assert_eq!(pending.num_notified_by(&first), 0);
        assert_eq!(pending.num_notified_by(&second), 0);
    }

    #[test]
    fn a_notifier_at_its_cap_cannot_displace_its_earlier_requests() {
        let mut pending = PendingRequests::<String>::new();
        let flooder = "flooder".to_string();
        let num_notifications = MAX_PENDING_REQUESTS_PER_NOTIFIER + 20;
        let recorded = (0..num_notifications)
            .filter(|seed| {
                pending.insert(
                    flooder.clone(),
                    "foreign".to_string(),
                    block_id(*seed),
                    committee_info(),
                )
            })
            .count();

        assert_eq!(recorded, MAX_PENDING_REQUESTS_PER_NOTIFIER);
        assert_eq!(pending.num_notified_by(&flooder), MAX_PENDING_REQUESTS_PER_NOTIFIER);
        let shard_group = committee_info().shard_group();
        assert!(pending.contains(&block_id(0), shard_group));
        assert!(!pending.contains(&block_id(num_notifications - 1), shard_group));

        // Another notifier has its own allowance
        let other = "other".to_string();
        assert!(pending.insert(
            other.clone(),
            "foreign".to_string(),
            block_id(usize::MAX),
            committee_info(),
        ));
        assert_eq!(pending.num_notified_by(&other), 1);

        pending.remove(&block_id(usize::MAX));
        assert_eq!(pending.num_notified_by(&other), 0);
    }

    #[test]
    fn a_retried_request_is_not_charged_and_keeps_the_peers_already_asked() {
        let mut pending = PendingRequests::<String>::new();
        let notifier = "notifier".to_string();
        for seed in 0..MAX_PENDING_REQUESTS_PER_NOTIFIER {
            pending.insert(
                notifier.clone(),
                "foreign1".to_string(),
                block_id(seed),
                committee_info(),
            );
        }

        let timed_out = pending.drain_timed_out(Duration::ZERO);
        assert_eq!(timed_out.len(), MAX_PENDING_REQUESTS_PER_NOTIFIER);
        assert_eq!(pending.num_notified_by(&notifier), 0);
        for (block_id, requests) in timed_out {
            pending.insert_retry(block_id, requests, "foreign2".to_string());
        }
        assert_eq!(pending.num_notified_by(&notifier), 0);
        assert!(
            pending
                .pending
                .values()
                .flat_map(|by_shard_group| by_shard_group.values())
                .all(|requests| requests.num_unique_peers() == 2 && requests.charged_to.is_none())
        );

        // The notifier's allowance is free for new notifications
        assert!(pending.insert(
            notifier.clone(),
            "foreign1".to_string(),
            block_id(usize::MAX),
            committee_info(),
        ));
        assert_eq!(pending.num_notified_by(&notifier), 1);

        pending.remove(&block_id(0));
        assert_eq!(pending.num_notified_by(&notifier), 1);
    }

    #[test]
    fn only_a_peer_that_was_asked_is_awaited_until_the_proposal_arrives() {
        let mut pending = PendingRequests::<String>::new();
        let (asked, retried, other) = ("foreign1".to_string(), "foreign2".to_string(), "foreign3".to_string());
        pending.insert("notifier".to_string(), asked.clone(), block_id(0), committee_info());

        assert!(pending.is_awaiting_reply(&block_id(0), &asked));
        assert!(!pending.is_awaiting_reply(&block_id(0), &other));
        assert!(!pending.is_awaiting_reply(&block_id(1), &asked));

        let (id, requests) = pending.drain_timed_out(Duration::ZERO).pop().unwrap();
        pending.insert_retry(id, requests, retried.clone());
        assert!(pending.is_awaiting_reply(&block_id(0), &asked));
        assert!(pending.is_awaiting_reply(&block_id(0), &retried));

        pending.remove(&block_id(0));
        assert!(!pending.is_awaiting_reply(&block_id(0), &asked));
        assert!(!pending.is_awaiting_reply(&block_id(0), &retried));
    }

    #[test]
    fn a_request_admits_one_reply_and_a_retry_does_not_reopen_it() {
        let mut pending = PendingRequests::<String>::new();
        let (asked, retried) = ("foreign1".to_string(), "foreign2".to_string());
        pending.insert("notifier".to_string(), asked.clone(), block_id(0), committee_info());

        assert!(pending.take_reply(&block_id(0), &asked));
        assert!(!pending.take_reply(&block_id(0), &asked));

        let (id, requests) = pending.drain_timed_out(Duration::ZERO).pop().unwrap();
        pending.insert_retry(id, requests, retried.clone());
        assert!(!pending.take_reply(&block_id(0), &asked));
        assert!(pending.take_reply(&block_id(0), &retried));
        assert!(!pending.take_reply(&block_id(0), &retried));
        assert_eq!(
            pending.pending[&block_id(0)][&committee_info().shard_group()].num_unique_peers(),
            2
        );
    }

    #[test]
    fn an_unretried_request_admits_one_reply() {
        let mut pending = PendingRequests::<String>::new();
        let notifier = "notifier".to_string();
        let foreign = "foreign".to_string();
        for seed in 0..MAX_PENDING_REQUESTS_PER_NOTIFIER {
            pending.insert(notifier.clone(), foreign.clone(), block_id(seed), committee_info());
        }
        let over_cap = block_id(MAX_PENDING_REQUESTS_PER_NOTIFIER);
        assert!(!pending.insert(notifier.clone(), foreign.clone(), over_cap, committee_info()));

        assert!(pending.take_reply(&over_cap, &foreign));
        assert!(!pending.take_reply(&over_cap, &foreign));
        assert!(!pending.unretried.by_notifier.contains_key(&notifier));
    }

    #[test]
    fn a_request_beyond_the_notifiers_allowance_is_awaited_but_not_retried() {
        let mut pending = PendingRequests::<String>::new();
        let notifier = "notifier".to_string();
        let foreign = "foreign".to_string();
        for seed in 0..MAX_PENDING_REQUESTS_PER_NOTIFIER {
            pending.insert(notifier.clone(), foreign.clone(), block_id(seed), committee_info());
        }
        let over_cap = block_id(MAX_PENDING_REQUESTS_PER_NOTIFIER);
        assert!(!pending.insert(notifier.clone(), foreign.clone(), over_cap, committee_info()));

        assert!(pending.is_awaiting_reply(&over_cap, &foreign));
        assert!(!pending.is_awaiting_reply(&over_cap, &notifier));
        assert!(
            pending
                .drain_timed_out(Duration::ZERO)
                .iter()
                .all(|(id, _)| *id != over_cap)
        );

        pending.remove(&over_cap);
        assert!(!pending.is_awaiting_reply(&over_cap, &foreign));
    }

    #[test]
    fn a_notifiers_oldest_unretried_request_is_forgotten_once_its_limit_is_reached() {
        let mut pending = PendingRequests::<String>::new();
        let notifier = "notifier".to_string();
        let foreign = "foreign".to_string();
        let num_requests = MAX_PENDING_REQUESTS_PER_NOTIFIER + MAX_UNRETRIED_REQUESTS_PER_NOTIFIER + 1;
        for seed in 0..num_requests {
            pending.insert(notifier.clone(), foreign.clone(), block_id(seed), committee_info());
        }

        assert!(!pending.is_awaiting_reply(&block_id(MAX_PENDING_REQUESTS_PER_NOTIFIER), &foreign));
        assert!(pending.is_awaiting_reply(&block_id(MAX_PENDING_REQUESTS_PER_NOTIFIER + 1), &foreign));
        assert!(pending.is_awaiting_reply(&block_id(num_requests - 1), &foreign));
        assert_eq!(
            pending.unretried.num_by_request.len(),
            MAX_UNRETRIED_REQUESTS_PER_NOTIFIER
        );
    }

    #[test]
    fn a_notifier_beyond_its_allowance_cannot_displace_another_notifiers_unretried_requests() {
        let mut pending = PendingRequests::<String>::new();
        let (honest, flooder) = ("honest".to_string(), "flooder".to_string());
        let foreign = "foreign".to_string();
        for seed in 0..=MAX_PENDING_REQUESTS_PER_NOTIFIER {
            pending.insert(honest.clone(), foreign.clone(), block_id(seed), committee_info());
        }
        let honest_unretried = block_id(MAX_PENDING_REQUESTS_PER_NOTIFIER);
        assert!(pending.is_awaiting_reply(&honest_unretried, &foreign));

        let num_flooded = MAX_PENDING_REQUESTS_PER_NOTIFIER + 10 * MAX_UNRETRIED_REQUESTS_PER_NOTIFIER;
        for seed in 0..num_flooded {
            pending.insert(
                flooder.clone(),
                foreign.clone(),
                block_id(seed + 1000),
                committee_info(),
            );
        }

        assert!(pending.is_awaiting_reply(&honest_unretried, &foreign));
    }

    #[test]
    fn a_request_unretried_for_two_notifiers_is_awaited_until_both_forget_it() {
        let mut pending = PendingRequests::<String>::new();
        let (first, second) = ("first".to_string(), "second".to_string());
        let foreign = "foreign".to_string();
        for (offset, notifier) in [(0, &first), (1000, &second)] {
            for seed in 0..MAX_PENDING_REQUESTS_PER_NOTIFIER {
                pending.insert(
                    notifier.clone(),
                    foreign.clone(),
                    block_id(seed + offset),
                    committee_info(),
                );
            }
        }
        let shared = block_id(usize::MAX);
        assert!(!pending.insert(first.clone(), foreign.clone(), shared, committee_info()));
        assert!(!pending.insert(second.clone(), foreign.clone(), shared, committee_info()));

        for seed in 0..MAX_UNRETRIED_REQUESTS_PER_NOTIFIER {
            pending.insert(first.clone(), foreign.clone(), block_id(seed + 2000), committee_info());
        }
        assert!(pending.is_awaiting_reply(&shared, &foreign));

        pending.remove(&shared);
        assert!(!pending.is_awaiting_reply(&shared, &foreign));
        assert!(!pending.unretried.by_notifier.contains_key(&second));
    }

    #[test]
    fn future_epoch_error_rejects_message_without_poisoning_block_id() {
        let err = ProposalValidationError::FutureEpoch {
            block_id: block_id(1),
            current_epoch: Epoch(1),
            block_epoch: Epoch(10),
        };
        assert!(err.rejects_message_not_block());
    }

    mod received_proposal {
        use tari_common_types::types::CompressedPublicKey;
        use tari_ootle_storage::consensus_models::{BlockHeaderMetadata, BlockPledge, PrunedCommand};
        use tari_sidechain::{FixedHash, SidechainBlockCommitProof, SidechainBlockHeader};
        use tari_state_store_rocksdb::{DatabaseOptions, RocksDbStateStore};

        use super::*;
        use crate::hotstuff::on_ready_to_vote_on_local_block::check_foreign_proposal_record;

        const LOCAL_EPOCH: Epoch = Epoch(5);
        const WINDOW: u64 = FOREIGN_PROPOSAL_EPOCH_WINDOW;

        fn local_committee_info() -> CommitteeInfo {
            CommitteeInfo::new(
                NumPreshards::P64,
                1,
                2,
                ShardGroup::new(0, 31),
                LOCAL_EPOCH,
                VotePower::of(1),
            )
        }

        fn foreign_shard_group() -> ShardGroup {
            ShardGroup::new(32, 63)
        }

        /// One pruned command that no shard group needs in full, so the contents check has nothing to look up.
        fn one_command() -> Vec<CommandOrHash> {
            vec![CommandOrHash::Pruned(PrunedCommand {
                hash: FixedHash::from([1u8; 32]),
                full_command_shard_groups: vec![],
            })]
        }

        fn proposal(epoch: Epoch, commands: Vec<CommandOrHash>) -> ForeignProposalRecord {
            proposal_from(foreign_shard_group(), epoch, commands)
        }

        fn proposal_from(shard_group: ShardGroup, epoch: Epoch, commands: Vec<CommandOrHash>) -> ForeignProposalRecord {
            let metadata = BlockHeaderMetadata {
                total_leader_fee: 0,
                timestamp: 0,
                extra_data: Default::default(),
                timeout_certificate_id: None,
                is_dummy: false,
            };
            let commit_proof = CommandsCommitProof::new_latest(commands, SidechainBlockCommitProof {
                header: SidechainBlockHeader {
                    network: 0,
                    protocol_version: 0,
                    parent_id: Default::default(),
                    justify_id: Default::default(),
                    height: 1,
                    epoch: epoch.as_u64(),
                    epoch_hash: Default::default(),
                    shard_group: tari_sidechain::ShardGroup {
                        start: shard_group.start().as_u32(),
                        end_inclusive: shard_group.end().as_u32(),
                    },
                    proposed_by: CompressedPublicKey::default(),
                    state_merkle_root: Default::default(),
                    command_merkle_root: Default::default(),
                    transaction_merkle_root: Default::default(),
                    signature: Default::default(),
                    accumulated_data: Default::default(),
                    metadata_hash: metadata.calculate_hash(),
                },
                proof_elements: vec![],
            });
            ForeignProposalRecord::new(ForeignProposal::new(commit_proof, BlockPledge::default(), metadata))
        }

        /// Runs the reply path's write transaction for `proposal` and returns whether it reported a record, with the
        /// record stored afterwards.
        fn record(mut proposal: ForeignProposalRecord) -> (bool, Option<ForeignProposalRecord>) {
            let tmp = tempfile::tempdir().unwrap();
            let store = RocksDbStateStore::<String>::open(tmp.path(), DatabaseOptions::default()).unwrap();
            let is_recorded = store
                .with_write_tx(|tx| record_received_foreign_proposal(tx, &mut proposal, &local_committee_info()))
                .unwrap();
            let stored = store
                .with_read_tx(|tx| {
                    let mut found = ForeignProposalRecord::get_any(tx, [proposal.block_id()])?;
                    Ok::<_, HotStuffError>(found.pop())
                })
                .unwrap();
            (is_recorded, stored)
        }

        #[test]
        fn the_epoch_window_turns_away_a_future_proposal_and_condemns_a_past_one() {
            let info = local_committee_info();
            for epoch in [
                LOCAL_EPOCH.saturating_sub(WINDOW),
                LOCAL_EPOCH,
                LOCAL_EPOCH.saturating_add(WINDOW),
            ] {
                validate_foreign_proposal(proposal(epoch, one_command()).proposal(), &info)
                    .unwrap_or_else(|err| panic!("epoch {epoch} is within the window: {err}"));
            }

            let future = validate_foreign_proposal(
                proposal(LOCAL_EPOCH.saturating_add(WINDOW + 1), one_command()).proposal(),
                &info,
            )
            .unwrap_err();
            assert!(
                matches!(future, ProposalValidationError::FutureEpoch { .. }),
                "{future:?}"
            );
            assert!(future.rejects_message_not_block());

            let past = validate_foreign_proposal(
                proposal(LOCAL_EPOCH.saturating_sub(WINDOW + 1), one_command()).proposal(),
                &info,
            )
            .unwrap_err();
            assert!(
                matches!(past, ProposalValidationError::ForeignProposalInvalid { .. }),
                "{past:?}"
            );
            assert!(!past.rejects_message_not_block());
        }

        #[test]
        fn a_future_epoch_proposal_leaves_no_record() {
            let (is_recorded, stored) = record(proposal(LOCAL_EPOCH.saturating_add(WINDOW + 1), one_command()));
            assert!(!is_recorded);
            assert!(stored.is_none(), "{stored:?}");
        }

        #[test]
        fn a_past_epoch_proposal_is_recorded_invalid() {
            let (is_recorded, stored) = record(proposal(LOCAL_EPOCH.saturating_sub(WINDOW + 1), one_command()));
            assert!(is_recorded);
            assert_eq!(stored.unwrap().status(), ForeignProposalStatus::Invalid);
        }

        #[test]
        fn an_empty_commit_proof_is_recorded_invalid() {
            let empty = proposal(LOCAL_EPOCH, vec![]);
            let err =
                validate_foreign_proposal_contents(empty.proposal(), local_committee_info().shard_group()).unwrap_err();
            assert!(
                matches!(err, ProposalValidationError::NoTransactionsInCommittee { .. }),
                "{err:?}"
            );
            assert!(!err.rejects_message_not_block());

            let (is_recorded, stored) = record(empty);
            assert!(is_recorded);
            assert_eq!(stored.unwrap().status(), ForeignProposalStatus::Invalid);
        }

        /// A proposer selects `New` records and puts `to_atom()` in its block, so what is stored as `New` must pass
        /// the voters' check of the record.
        #[test]
        fn a_proposal_stored_as_new_passes_the_voters_record_check() {
            let (is_recorded, stored) = record(proposal(LOCAL_EPOCH, one_command()));
            assert!(is_recorded);
            let stored = stored.unwrap();
            assert_eq!(stored.status(), ForeignProposalStatus::New);
            assert!(check_foreign_proposal_record(&stored.to_atom(), &stored).is_none());
        }

        #[test]
        fn a_proposal_from_the_local_shard_group_is_rejected_and_leaves_no_record() {
            let local_sg = local_committee_info().shard_group();
            let self_proposal = proposal_from(local_sg, LOCAL_EPOCH, one_command());
            let expected_block_id = *self_proposal.block_id();

            let err = validate_foreign_proposal_contents(self_proposal.proposal(), local_sg).unwrap_err();
            assert!(
                matches!(
                    err,
                    ProposalValidationError::ForeignProposalFromLocalShardGroup {
                        block_id,
                        shard_group,
                    } if block_id == expected_block_id && shard_group == local_sg
                ),
                "{err:?}"
            );
            assert!(err.rejects_message_not_block());

            let (is_recorded, stored) = record(self_proposal);
            assert!(!is_recorded);
            assert!(stored.is_none(), "{stored:?}");
        }

        mod request_serving {
            use std::sync::{
                Arc,
                atomic::{AtomicUsize, Ordering},
            };

            use tari_consensus_types::{
                ProposalCertificate,
                ShardGroupAccumulatedData,
                ToSignatureMessage,
                ValidatorSchnorrSignature,
            };
            use tari_crypto::ristretto::RistrettoPublicKey;
            use tari_engine_types::{creation_check::CreationCheck, substate::Substate};
            use tari_epoch_manager::{EpochManagerError, EpochManagerEvent, PendingActivation};
            use tari_ootle_common_types::{
                ExtraData,
                NodeHeight,
                ProtocolVersion,
                SubstateAddress,
                SubstateRequirement,
                ValidatorSetHash,
            };
            use tari_ootle_storage::{
                StorageError,
                consensus_models::{BlockCommands, BlockHeader, LockedEpoch, TransactionExecution},
                global::models::ValidatorNode,
            };
            use tari_ootle_transaction::{Network, Transaction};
            use tari_sidechain::QuorumDecision;
            use tari_state_tree::ValidatorSetCommitteeProof;
            use tari_template_lib_types::crypto::{RistrettoPublicKeyBytes, SchnorrSignatureBytes};
            use tokio::sync::broadcast;

            use super::*;
            use crate::{
                leader_selection::SmoothWeightedRoundRobin,
                traits::{
                    BlockTransactionExecutor,
                    BlockTransactionExecutorError,
                    BlockTransactionValidator,
                    CertificateStore,
                    InboundMessaging,
                    InboundMessagingError,
                    OutboundMessagingError,
                    PresyncStatus,
                    SyncManager,
                    SyncStatus,
                    UncommittedChainTemplates,
                    ValidatorSignatureVerifierService,
                    ValidatorSignerService,
                    hooks::NoopHooks,
                },
            };

            type TestAddr = RistrettoPublicKeyBytes;
            type TestStore = RocksDbStateStore<TestAddr>;

            #[derive(Clone)]
            struct CountingOutbound(Arc<AtomicUsize>);

            impl OutboundMessaging for CountingOutbound {
                type Addr = TestAddr;

                fn encoded_len(&self, _message: &HotstuffMessage) -> usize {
                    0
                }

                async fn send_self<T: Into<HotstuffMessage> + Send>(
                    &mut self,
                    _message: T,
                ) -> Result<(), OutboundMessagingError> {
                    self.0.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }

                async fn send<T: Into<HotstuffMessage> + Send>(
                    &mut self,
                    _to: Self::Addr,
                    _message: T,
                ) -> Result<(), OutboundMessagingError> {
                    self.0.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }

                async fn multicast<T, I>(&mut self, _addresses: I, _message: T) -> Result<(), OutboundMessagingError>
                where
                    I: IntoIterator<Item = Self::Addr> + Send,
                    T: Into<HotstuffMessage> + Send,
                {
                    self.0.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }

                async fn broadcast<T>(&mut self, _message: T) -> Result<(), OutboundMessagingError>
                where T: Into<HotstuffMessage> + Send {
                    self.0.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            }

            #[derive(Clone)]
            struct Stub;

            impl BlockTransactionExecutor<TestStore> for Stub {
                fn execute(
                    &self,
                    _transaction: &Transaction,
                    _locked_epoch: LockedEpoch,
                    _input_fanout: u32,
                    _resolved_inputs: &HashMap<SubstateRequirement, Substate>,
                    _templates: &UncommittedChainTemplates,
                    _creation_check: &dyn CreationCheck,
                ) -> Result<TransactionExecution, BlockTransactionExecutorError> {
                    unimplemented!()
                }
            }
            impl BlockTransactionValidator for Stub {
                type Error = ProposalValidationError;

                fn validate_full(&self, _epoch: Epoch, _tx: &Transaction) -> Result<(), Self::Error> {
                    unimplemented!()
                }

                fn validate_epoch(&self, _epoch: Epoch, _tx: &Transaction) -> Result<(), Self::Error> {
                    unimplemented!()
                }
            }
            impl ValidatorSignatureVerifierService for Stub {}
            impl ValidatorSignerService for Stub {
                fn sign<M: ToSignatureMessage>(&self, _message: &M) -> ValidatorSchnorrSignature {
                    unimplemented!()
                }

                fn public_key(&self) -> &RistrettoPublicKey {
                    unimplemented!()
                }
            }
            impl SyncManager for Stub {
                type Error = HotStuffError;

                async fn check_sync(&self) -> Result<SyncStatus, Self::Error> {
                    unimplemented!()
                }

                async fn sync(&mut self, _target_epoch: Option<Epoch>) -> Result<(), Self::Error> {
                    unimplemented!()
                }

                async fn presync(&mut self, _sg: ShardGroup, _epoch: Epoch) -> Result<PresyncStatus, Self::Error> {
                    unimplemented!()
                }
            }
            impl InboundMessaging for Stub {
                type Addr = TestAddr;

                async fn next_message(
                    &mut self,
                ) -> Option<Result<(Self::Addr, HotstuffMessage), InboundMessagingError>> {
                    unimplemented!()
                }
            }
            impl EpochManagerReader for Stub {
                type Addr = TestAddr;

                fn subscribe(&self) -> broadcast::Receiver<EpochManagerEvent> {
                    unimplemented!()
                }

                async fn wait_for_initial_scanning_to_complete(&self) -> Result<(), EpochManagerError> {
                    unimplemented!()
                }

                async fn get_all_validator_nodes(
                    &self,
                    _epoch: Epoch,
                ) -> Result<Vec<ValidatorNode<Self::Addr>>, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_committee_info_by_validator_address(
                    &self,
                    _epoch: Epoch,
                    _addr: &Self::Addr,
                ) -> Result<CommitteeInfo, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_committee_for_substate(
                    &self,
                    _epoch: Epoch,
                    _sub: SubstateAddress,
                ) -> Result<Arc<tari_ootle_common_types::committee::Committee<Self::Addr>>, EpochManagerError>
                {
                    unimplemented!()
                }

                async fn get_validator_node_by_public_key(
                    &self,
                    _epoch: Epoch,
                    _pk: RistrettoPublicKeyBytes,
                ) -> Result<ValidatorNode<Self::Addr>, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_our_validator_node(
                    &self,
                    _epoch: Epoch,
                ) -> Result<ValidatorNode<Self::Addr>, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_local_committee_info(&self, _epoch: Epoch) -> Result<CommitteeInfo, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_committee_info(
                    &self,
                    _epoch: Epoch,
                    _sg: ShardGroup,
                ) -> Result<CommitteeInfo, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_committee_info_for_substate(
                    &self,
                    _epoch: Epoch,
                    _sub: SubstateAddress,
                ) -> Result<CommitteeInfo, EpochManagerError> {
                    unimplemented!()
                }

                async fn current_epoch(&self) -> Result<Epoch, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_current_epoch_hash(&self) -> Result<FixedHash, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_epoch_hash(&self, _epoch: Epoch) -> Result<FixedHash, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_validator_set_hash(&self, _epoch: Epoch) -> Result<ValidatorSetHash, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_validator_set_committee_proof(
                    &self,
                    _epoch: Epoch,
                    _sg: ShardGroup,
                ) -> Result<ValidatorSetCommitteeProof, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_num_committees(&self, _epoch: Epoch) -> Result<u32, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_committee_by_shard_group(
                    &self,
                    _epoch: Epoch,
                    _sg: ShardGroup,
                ) -> Result<Arc<tari_ootle_common_types::committee::Committee<Self::Addr>>, EpochManagerError>
                {
                    unimplemented!()
                }

                async fn get_committees_overlapping_shard_group(
                    &self,
                    _epoch: Epoch,
                    _sg: ShardGroup,
                ) -> Result<
                    HashMap<ShardGroup, tari_ootle_common_types::committee::Committee<Self::Addr>>,
                    EpochManagerError,
                > {
                    unimplemented!()
                }

                async fn get_random_committee_member(
                    &self,
                    _epoch: Epoch,
                    _sg: Option<ShardGroup>,
                    _excl: HashSet<Self::Addr>,
                ) -> Result<ValidatorNode<Self::Addr>, EpochManagerError> {
                    unimplemented!()
                }

                async fn lock_epoch(&self, _epoch: Epoch) -> Result<(), EpochManagerError> {
                    unimplemented!()
                }

                async fn get_observed_epoch_hash(&self, _epoch: Epoch) -> Result<Option<FixedHash>, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_birthday_epoch(&self) -> Result<Option<Epoch>, EpochManagerError> {
                    unimplemented!()
                }

                async fn get_pending_activation(&self) -> Result<Option<PendingActivation>, EpochManagerError> {
                    unimplemented!()
                }
            }

            #[derive(Clone)]
            struct ReqSpec;

            impl ConsensusSpec for ReqSpec {
                type Addr = TestAddr;
                type EpochManager = Stub;
                type Hooks = NoopHooks;
                type InboundMessaging = Stub;
                type LeaderStrategy = SmoothWeightedRoundRobin;
                type OutboundMessaging = CountingOutbound;
                type SignerService = Stub;
                type StateStore = TestStore;
                type SyncManager = Stub;
                type TransactionExecutor = Stub;
                type TransactionValidator = Stub;
            }

            #[tokio::test]
            async fn handle_requested_task_ignores_uncommitted_stored_block_without_error() {
                let tmp = tempfile::tempdir().unwrap();
                let store = TestStore::open(tmp.path(), DatabaseOptions::default()).unwrap();
                let zero = Block::zero_block(Network::LocalNet, NumPreshards::P64);
                let justify = ProposalCertificate::new(
                    *zero.id().hash(),
                    *zero.id(),
                    zero.height(),
                    zero.epoch(),
                    ShardGroup::new(0, 31),
                    ProposalCertificate::genesis_signatures(),
                    QuorumDecision::Accept,
                );
                let mut header = BlockHeader::create_unsigned(
                    Network::LocalNet,
                    ProtocolVersion::V0,
                    *zero.id(),
                    justify.calculate_id(),
                    None,
                    NodeHeight(1),
                    Epoch::zero(),
                    ShardGroup::new(0, 31),
                    RistrettoPublicKeyBytes::default(),
                    FixedHash::zero(),
                    &BlockCommands::empty(),
                    0,
                    0,
                    FixedHash::zero(),
                    ShardGroupAccumulatedData::default(),
                    ExtraData::new(),
                )
                .unwrap();
                header.set_signature(SchnorrSignatureBytes::zero());
                let uncommitted = Block::new(header, justify, BlockCommands::empty(), None);
                let uncommitted_id = *uncommitted.id();

                store
                    .with_write_tx(|tx| {
                        zero.justify().save(tx)?;
                        zero.insert(tx)?;
                        uncommitted.justify().save(tx)?;
                        uncommitted.insert(tx)?;
                        Ok::<_, StorageError>(())
                    })
                    .unwrap();

                let sent = Arc::new(AtomicUsize::new(0));
                let outbound = CountingOutbound(sent.clone());
                let res = OnReceiveForeignProposalHandler::<ReqSpec>::handle_requested_task(
                    store,
                    outbound,
                    RistrettoPublicKeyBytes::default(),
                    ForeignProposalRequestMessage::ByBlockId {
                        block_id: uncommitted_id,
                        for_shard_group: foreign_shard_group(),
                        epoch: Epoch::zero(),
                    },
                )
                .await;

                assert!(
                    res.is_ok(),
                    "requesting an uncommitted block must be ignored cleanly rather than failing with StorageError: \
                     {res:?}"
                );
                assert_eq!(sent.load(Ordering::SeqCst), 0);
            }
        }
    }
}
