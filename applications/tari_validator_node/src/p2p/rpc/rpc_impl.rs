//  Copyright 2021, The Tari Project
//
//  Redistribution and use in source and binary forms, with or without modification, are permitted provided that
// the  following conditions are met:
//
//  1. Redistributions of source code must retain the above copyright notice, this list of conditions and the
// following  disclaimer.
//
//  2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//  following disclaimer in the documentation and/or other materials provided with the distribution.
//
//  3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//  products derived from this software without specific prior written permission.
//
//  THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED
// WARRANTIES,  INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A
// PARTICULAR PURPOSE ARE  DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY
// DIRECT, INDIRECT, INCIDENTAL,  SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO,
// PROCUREMENT OF SUBSTITUTE GOODS OR  SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
// CAUSED AND ON ANY THEORY OF LIABILITY,  WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR
// OTHERWISE) ARISING IN ANY WAY OUT OF THE  USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH
// DAMAGE.
use std::{
    collections::{BTreeSet, HashSet},
    convert::{TryFrom, TryInto},
    num::NonZeroUsize,
    sync::{Arc, Mutex, PoisonError},
};

use log::*;
use tari_bor::encode;
use tari_consensus::hotstuff::commit_proofs::generate_block_commit_proof;
use tari_consensus_types::{HighPc, ProposalCertificate};
use tari_engine_types::substate::SubstateId;
use tari_epoch_manager::{EpochManagerReader, service::EpochManagerHandle};
use tari_ootle_common_types::{
    Epoch,
    NumPreshards,
    ShardGroup,
    SubstateRequirement,
    displayable::Displayable,
    optional::Optional,
    shard::Shard,
};
use tari_ootle_p2p::{
    PeerAddress,
    decode_transaction_with_max_size,
    proto,
    proto::rpc::{
        ConsensusState as ProtoConsensusState,
        GetCheckpointsRequest,
        GetCheckpointsResponse,
        GetCommittedBlockProofRequest,
        GetCommittedBlockProofResponse,
        GetConsensusStateRequest,
        GetConsensusStateResponse,
        GetEpochOracleConfigRequest,
        GetEpochOracleConfigResponse,
        GetHighQcRequest,
        GetHighQcResponse,
        GetShardSnapshotRequest,
        GetShardSnapshotResponse,
        GetSubstateRequest,
        GetSubstateResponse,
        GetSubstatesBatchRequest,
        GetSubstatesBatchResponse,
        GetTransactionResultRequest,
        GetTransactionResultResponse,
        PayloadResultStatus,
        SubstateStatus,
        SyncStateRequest,
        SyncStateResponse,
        get_substates_batch_response as batch_response,
    },
};
use tari_ootle_storage::{
    CommittedShardGroupState,
    StateStore,
    StateStoreReadTransaction,
    StorageError,
    SubstateProofGenerator,
    consensus_models::{
        Block,
        BookkeepingEpochAgnosticRead,
        CommittedBlockProof,
        EpochCheckpoint,
        ShardStateLeaf,
        SubstateRecord,
        SubstateValueFilterFlags,
        TransactionRecord,
        resolve_substate_down_proof,
    },
};
use tari_ootle_transaction::TransactionId;
use tari_rpc_framework::{Request, Response, RpcStatus, Streaming};
use tari_sidechain::FixedHash;
use tari_state_tree::{LeafKey, SubstateValueProof, TreeHash};
use tari_validator_node_rpc::{STATE_SYNC_MAX_BATCH_SIZE, rpc_service::ValidatorNodeRpcService};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc},
    task,
};

use crate::{
    consensus::ConsensusHandle,
    p2p::{
        rpc::{
            CONSENSUS_NOT_RUNNING,
            shard_snapshot::{MAX_SNAPSHOT_PAGE_SUBSTATES, ShardSnapshotPage, read_shard_snapshot},
            state_sync_task::{
                HeldHistory,
                ShardCursor,
                StateSyncTask,
                TipAuthority,
                TransferPermit,
                ensure_epoch_reached,
                ensure_history_values_held,
            },
        },
        services::mempool::MempoolHandle,
    },
};

const LOG_TARGET: &str = "tari::ootle::p2p::rpc";

/// The most state version reads `sync_state` streams run at once. A read is synchronous and occupies a runtime worker,
/// one per core, so state sync reads take at most half of them and leave the rest to consensus.
fn max_concurrent_state_sync_reads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |cores| cores.get() / 2)
        .max(1)
}

pub struct ValidatorNodeRpcServiceImpl<TStateStore> {
    epoch_manager: EpochManagerHandle<PeerAddress>,
    state_store: TStateStore,
    mempool: MempoolHandle,
    consensus: ConsensusHandle,
    max_transaction_size_bytes: usize,
    /// The epochs of history the state store keeps before epoch GC prunes it, destroyed substates' values included.
    epoch_history_length: u64,
    /// Permits for the batch responses held in memory at once; see [`MAX_BUFFERED_BATCH_RESPONSES`].
    batch_responses: Arc<Semaphore>,
    /// Permits for the snapshot pages and state sync streams served at once; see [`MAX_STATE_TRANSFER_STREAMS`].
    state_transfer_streams: Arc<Semaphore>,
    /// Permits for the bytes of large unary responses held at once; see [`MAX_BUFFERED_RESPONSE_BYTES`].
    response_bytes: Arc<Semaphore>,
    state_sync_reads: Arc<Semaphore>,
    root_mismatch_log: Arc<RootMismatchLog>,
    /// The JSON of the configured epoch oracle's config, served to indexers that follow it.
    epoch_oracle_config_json: Option<Arc<str>>,
}

impl<TStateStore: StateStore> ValidatorNodeRpcServiceImpl<TStateStore> {
    pub fn new(
        epoch_manager: EpochManagerHandle<PeerAddress>,
        state_store: TStateStore,
        mempool: MempoolHandle,
        consensus: ConsensusHandle,
        max_transaction_size_bytes: usize,
        epoch_history_length: u64,
    ) -> Self {
        Self {
            epoch_manager,
            state_store,
            mempool,
            consensus,
            max_transaction_size_bytes,
            epoch_history_length,
            batch_responses: Arc::new(Semaphore::new(MAX_BUFFERED_BATCH_RESPONSES)),
            state_transfer_streams: Arc::new(Semaphore::new(MAX_STATE_TRANSFER_STREAMS)),
            response_bytes: Arc::new(Semaphore::new(MAX_BUFFERED_RESPONSE_BYTES / RESPONSE_BUDGET_UNIT_BYTES)),
            state_sync_reads: Arc::new(Semaphore::new(max_concurrent_state_sync_reads())),
            root_mismatch_log: Arc::default(),
            epoch_oracle_config_json: None,
        }
    }

    /// Serves `config_json`, the configured epoch oracle's config this node runs, to peers that ask for it.
    pub fn with_epoch_oracle_config_json(mut self, config_json: Option<Arc<str>>) -> Self {
        self.epoch_oracle_config_json = config_json;
        self
    }

    /// Resolves which shards' committed history through `epoch` this node holds.
    async fn held_history(&self, epoch: Epoch) -> Result<HeldHistory, RpcStatus> {
        let checkpoint_shard_groups = self
            .state_store
            .with_read_tx(|tx| EpochCheckpoint::get_all_for_epoch(tx, epoch))
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?
            .into_iter()
            .map(|checkpoint| checkpoint.checked_shard_group())
            .collect::<Result<Vec<_>, _>>()
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
        let next_epoch = epoch
            .checked_add(Epoch(1))
            .ok_or_else(|| RpcStatus::bad_request(format!("No epoch follows {epoch}")))?;
        let committed_as = self.local_shard_group_at(epoch).await?;
        let synced_as = self.local_shard_group_at(next_epoch).await?;
        Ok(HeldHistory {
            checkpoint_shard_groups,
            committed_as,
            synced_as,
        })
    }

    async fn local_shard_group_at(&self, epoch: Epoch) -> Result<Option<ShardGroup>, RpcStatus> {
        Ok(self
            .epoch_manager
            .get_local_committee_info(epoch)
            .await
            .optional()
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?
            .map(|info| info.shard_group()))
    }

    /// Attaches a commit proof and a substate value proof for `substate` to `resp`, anchored to the
    /// block [`read_anchor`] picks. Generated within the caller's read tx (the same one used for the
    /// substate lookup) so the value proof's group root matches the commit proof's block header. With
    /// no anchor, no proof is attached and the caller treats the result as unverified.
    ///
    /// A down substate is proven with a [`SubstateDownProof`](tari_state_tree::SubstateDownProof) while this node holds
    /// its record, and otherwise with its exclusion proof alone. The exclusion is also satisfied by a version that
    /// never existed, so it shows the version gone only to a reader that has proven the version up at a block of an
    /// earlier epoch.
    fn attach_substate_proof<TTx: StateStoreReadTransaction>(
        tx: &TTx,
        num_preshards: NumPreshards,
        anchor_at: ReadAnchorAt,
        substate: &SubstateRecord,
        resp: &mut GetSubstateResponse,
    ) -> Result<(), RpcStatus> {
        let Some(commit_proof) = read_anchor(tx, anchor_at).map_err(RpcStatus::log_internal_error(LOG_TARGET))? else {
            return Ok(());
        };
        attach_substate_proof_at(tx, num_preshards, &commit_proof, substate, resp)
    }

    /// Where reads are anchored: consensus's epoch, and the shard group this node is a member of in it.
    async fn read_anchor_at(&self) -> Result<ReadAnchorAt, RpcStatus> {
        let epoch = self.consensus.current_epoch();
        Ok(ReadAnchorAt {
            epoch,
            shard_group: self.local_shard_group_at(epoch).await?,
        })
    }

    /// A permit to serve one state transfer response. A peer that does not read its response holds the permit, so a
    /// node already serving [`MAX_STATE_TRANSFER_STREAMS`] refuses rather than queueing, and the caller asks another
    /// member.
    fn try_acquire_state_transfer(&self, what: &str) -> Result<OwnedSemaphorePermit, RpcStatus> {
        self.state_transfer_streams.clone().try_acquire_owned().map_err(|_| {
            debug!(
                target: LOG_TARGET,
                "Refusing a {what} request: {MAX_STATE_TRANSFER_STREAMS} state transfers are already being served",
            );
            RpcStatus::unavailable(STATE_TRANSFER_BUSY)
        })
    }

    /// `message` as a response holding its share of the response byte budget until it is sent. A node whose budget is
    /// spent refuses rather than queueing, and the caller retries or asks another member.
    fn budgeted_response<T: prost::Message>(&self, message: T) -> Result<Response<T>, RpcStatus> {
        let units = message.encoded_len().div_ceil(RESPONSE_BUDGET_UNIT_BYTES).max(1);
        let permit = u32::try_from(units)
            .ok()
            .and_then(|units| self.response_bytes.clone().try_acquire_many_owned(units).ok())
            .ok_or_else(|| {
                debug!(
                    target: LOG_TARGET,
                    "Refusing a {}-byte response: {MAX_BUFFERED_RESPONSE_BYTES} bytes of responses are already held",
                    message.encoded_len(),
                );
                RpcStatus::unavailable("This node is holding too many responses; retry later or ask another member")
            })?;
        Ok(Response::new(message).with_guard(permit))
    }
}

impl<TStateStore: StateStore + Clone + Send + Sync + 'static> ValidatorNodeRpcServiceImpl<TStateStore> {
    async fn shard_snapshot(
        &self,
        req: GetShardSnapshotRequest,
    ) -> Result<Response<GetShardSnapshotResponse>, RpcStatus> {
        let shard = Shard::from_u32(req.shard);
        if shard > NumPreshards::MAX_SHARD {
            return Err(RpcStatus::bad_request(format!(
                "Shard {shard} out of range. Maximum shard is {}",
                NumPreshards::MAX_SHARD
            )));
        }
        let after = if req.after_leaf_key.is_empty() {
            None
        } else {
            let key = TreeHash::try_from_bytes(&req.after_leaf_key)
                .map_err(|_| RpcStatus::bad_request("after_leaf_key must be empty or 32 bytes"))?;
            Some(LeafKey::new(key))
        };
        let value_filters = SubstateValueFilterFlags::from_bits_truncate(req.value_filters);
        if value_filters.is_empty() {
            return Err(RpcStatus::bad_request(
                "At least one SubstateValueFilterFlag must be set",
            ));
        }
        let limit = usize::try_from(req.limit)
            .unwrap_or(usize::MAX)
            .clamp(1, MAX_SNAPSHOT_PAGE_SUBSTATES);

        let response_permit = self.try_acquire_state_transfer("shard snapshot")?;
        // A page is a synchronous read like a state sync version's, so it takes the same permits. Any node holding the
        // tree at the version serves it: the caller checks the leaves against a quorum-signed root.
        let _permit = self
            .state_sync_reads
            .clone()
            .acquire_owned()
            .await
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
        let store = self.state_store.clone();
        let state_version = req.state_version;
        let page = task::spawn_blocking(move || {
            store
                .with_read_tx(|tx| read_shard_snapshot(tx, shard, state_version, after.as_ref(), limit, value_filters))
                .map_err(RpcStatus::log_internal_error(LOG_TARGET))
        })
        .await
        .map_err(RpcStatus::log_internal_error(LOG_TARGET))??;

        let response = match page {
            ShardSnapshotPage::Unavailable => GetShardSnapshotResponse {
                version_unavailable: true,
                ..Default::default()
            },
            ShardSnapshotPage::Page {
                substates,
                is_last,
                last_leaf_proof,
            } => GetShardSnapshotResponse {
                substates,
                is_last,
                version_unavailable: false,
                last_leaf_proof: last_leaf_proof
                    .map(|proof| tari_bor::serde_codec::to_vec(&proof))
                    .transpose()
                    .map_err(RpcStatus::log_internal_error(LOG_TARGET))?
                    .unwrap_or_default(),
            },
        };
        Ok(Response::new(response).with_guard(response_permit))
    }
}

/// Attaches the proof of `substate` anchored at `commit_proof` to `resp`, or leaves every proof field empty when the
/// anchor cannot speak for the substate. A down substate without a recorded down proof is answered with its exclusion
/// proof and no down proof.
fn attach_substate_proof_at<TTx: StateStoreReadTransaction>(
    tx: &TTx,
    num_preshards: NumPreshards,
    commit_proof: &CommittedBlockProof,
    substate: &SubstateRecord,
    resp: &mut GetSubstateResponse,
) -> Result<(), RpcStatus> {
    let shard_group = proof_shard_group(commit_proof).map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
    // The anchor cannot speak for this substate - its shard is outside the group the anchor
    // commits, or has nothing committed. Answer unproven rather than not at all.
    let Some(value_proof) = SubstateProofGenerator::new(
        tx,
        shard_group,
        num_preshards,
        commit_proof
            .protocol_version()
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?,
    )
    .and_then(|mut generator| generator.generate(&substate.to_versioned_substate_id()))
    .map_err(RpcStatus::log_internal_error(LOG_TARGET))?
    else {
        return Ok(());
    };

    let down_proof = encode_down_proof(tx, num_preshards, substate, &value_proof)
        .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;

    resp.commit_proof = commit_proof.to_bytes();
    resp.substate_value_proof =
        tari_bor::serde_codec::to_vec(&value_proof).map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
    resp.proof_epoch = substate.created().at_epoch.as_u64();
    resp.substate_down_proof = down_proof.unwrap_or_default();
    Ok(())
}

/// The encoded down proof of `substate`, completed with `exclusion`, its exclusion proof under the root the response
/// is anchored to. `None` for a live substate, and for a down one this node recorded no proof of having been up, or
/// for which it no longer holds the commit proof of the version the record proves it up at.
fn encode_down_proof<TTx: StateStoreReadTransaction>(
    tx: &TTx,
    num_preshards: NumPreshards,
    substate: &SubstateRecord,
    exclusion: &SubstateValueProof,
) -> Result<Option<Vec<u8>>, StorageError> {
    if !substate.is_destroyed() {
        return Ok(None);
    }
    let id = substate.to_versioned_substate_id();
    let shard = id.to_shard(num_preshards);
    let Some(record) = tx.substate_down_proofs_get(shard, &id)? else {
        return Ok(None);
    };
    let state_version = record.state_version;
    let Some(proof) = resolve_substate_down_proof(tx, shard, record, exclusion.clone())? else {
        warn!(
            target: LOG_TARGET,
            "The down proof of {id} relies on the commit proof of {shard} v{state_version}, which is not held",
        );
        return Ok(None);
    };
    let bytes = tari_bor::serde_codec::to_vec(&proof).map_err(|e| StorageError::QueryError {
        reason: format!("encode substate down proof: {e}"),
    })?;
    Ok(Some(bytes))
}

/// The shard group a commit proof's block header commits the state merkle root of.
///
/// Value proofs must be built against this group rather than one read from an epoch lookup: the two
/// disagree across an epoch boundary at which the committee count changed, and level-2 proofs shaped
/// by the wrong group verify against a root the anchor does not commit. Taking it from the anchor
/// makes the pair consistent by construction.
fn proof_shard_group(commit_proof: &CommittedBlockProof) -> Result<ShardGroup, StorageError> {
    commit_proof.shard_group().map_err(|e| StorageError::QueryError {
        reason: format!("commit proof has an invalid shard group: {e}"),
    })
}

/// What the responder needs to prove a batch of substates against its own committed state.
struct BatchProofContext {
    /// Where the batch's proofs are anchored. `None` when no proofs were asked for.
    anchor_at: Option<ReadAnchorAt>,
    num_preshards: NumPreshards,
    /// The most encoded bytes the anchor and substate frames of one response may take. The missing list
    /// is bounded by the request's id count instead.
    max_response_bytes: usize,
}

/// A batch response is read whole before any of it is streamed, and stays in memory until the peer
/// has read it, so it is bounded in bytes as well as in substates. A single substate of up to the
/// engine's size limit always fits.
const MAX_BATCH_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

/// How many batch responses the node holds at once, from the store read until the peer's stream is
/// dropped. Together with [`MAX_BATCH_RESPONSE_BYTES`] this bounds the memory batch responses can
/// take, however many sessions peers open.
const MAX_BUFFERED_BATCH_RESPONSES: usize = 32;

/// How many shard snapshot pages and `sync_state` streams with messages to send the node serves at once. A snapshot
/// page holds its permit until the server has finished sending it, and a stream holds one while it has messages in
/// flight (see [`TransferPermit`]). A page holds up to `MAX_SNAPSHOT_PAGE_BYTES`, and a stream a few state sync
/// batches (one queued, one being sent, and the version being split into them), so this bounds the memory state
/// transfer responses take however many sessions peers open. A followed stream waiting at the tip holds none.
const MAX_STATE_TRANSFER_STREAMS: usize = 32;

const STATE_TRANSFER_BUSY: &str = "This node is serving too many state transfers; retry later or ask another member";

/// The most encoded bytes of large unary responses (substates, transaction results, checkpoints, committed block
/// proofs) the node holds at once, from the read until the server has finished sending them. A peer that does not read
/// its response holds its share, so this bounds the memory those responses take however many sessions peers open.
const MAX_BUFFERED_RESPONSE_BYTES: usize = 128 * 1024 * 1024;

/// The bytes one permit of [`MAX_BUFFERED_RESPONSE_BYTES`] stands for. A response takes one permit per unit of its
/// encoded size, at least one.
const RESPONSE_BUDGET_UNIT_BYTES: usize = 64 * 1024;

/// Streams `responses` to the peer. The stream holds `permit` until the server has finished sending
/// the response and drops it.
fn stream_batch_response(
    responses: Vec<batch_response::Response>,
    permit: OwnedSemaphorePermit,
) -> Streaming<GetSubstatesBatchResponse> {
    let (sender, receiver) = mpsc::channel(responses.len().max(1));
    task::spawn(async move {
        for resp in responses {
            if sender
                .send(Ok(GetSubstatesBatchResponse { response: Some(resp) }))
                .await
                .is_err()
            {
                warn!(target: LOG_TARGET, "Receiver dropped the stream, stopping substate batch response stream");
                return;
            }
        }
    });
    Streaming::new(receiver).with_guard(permit)
}

/// Reads the head version of each of `ids` and, when proofs were asked for, a single anchor followed
/// by a value proof per substate.
///
/// Everything is read in one transaction, so every value proof verifies against the anchor's
/// shard-group root. The anchor comes first so a client can establish that root before it has to
/// verify anything against it; `missing` comes last, once the ids that were found are known.
///
/// Substates are answered in request order until the next one would take the response past
/// `ctx.max_response_bytes`; that one and every id after it are reported as missing without being
/// read. The first substate is always answered, so every substate can be served by some batch.
///
/// A substate whose shard has no committed state cannot be proved against the anchor. It is reported
/// as missing rather than failing the batch, so the ids that can be answered still are; the client
/// refetches whatever it did not get.
fn read_substate_batch<TTx: StateStoreReadTransaction>(
    tx: &TTx,
    ids: &[SubstateId],
    ctx: BatchProofContext,
) -> Result<Vec<batch_response::Response>, StorageError> {
    let mut missing = Vec::new();
    let mut generator = None;
    let mut messages = Vec::with_capacity(ids.len() + 2);
    let mut response_bytes = 0usize;
    if let Some(anchor_at) = ctx.anchor_at &&
        let Some(commit_proof) = read_anchor(tx, anchor_at)?
    {
        let shard_group = proof_shard_group(&commit_proof)?;
        generator = Some(SubstateProofGenerator::new(
            tx,
            shard_group,
            ctx.num_preshards,
            commit_proof.protocol_version().map_err(|e| StorageError::QueryError {
                reason: format!("commit proof: {e}"),
            })?,
        )?);
        let frame = batch_response::Response::CommitProof(commit_proof.to_bytes());
        response_bytes = frame.encoded_len();
        messages.push(frame);
    }

    let mut seen = HashSet::with_capacity(ids.len());
    let mut answered_any = false;
    let mut is_full = false;
    for id in ids {
        if !seen.insert(id) {
            continue;
        }
        if is_full {
            missing.push(id.to_bytes());
            continue;
        }
        let Some(substate) = tx.substates_get_any_max_version([id])?.pop() else {
            missing.push(id.to_bytes());
            continue;
        };

        let mut value_proof = Vec::new();
        if let Some(generator) = generator.as_mut() {
            let Some(proof) = generator.generate(&substate.to_versioned_substate_id())? else {
                warn!(
                    target: LOG_TARGET,
                    "{} is stored but cannot be proved against the anchor; reporting it as missing",
                    substate.substate_id()
                );
                missing.push(substate.substate_id().to_bytes());
                continue;
            };
            value_proof = tari_bor::serde_codec::to_vec(&proof).map_err(|e| StorageError::QueryError {
                reason: format!("encode substate value proof: {e}"),
            })?;
        }

        let frame = batch_response::Response::Substate(proven_substate(&substate, value_proof));
        let frame_bytes = frame.encoded_len();
        if answered_any && response_bytes.saturating_add(frame_bytes) > ctx.max_response_bytes {
            is_full = true;
            missing.push(id.to_bytes());
            continue;
        }
        response_bytes = response_bytes.saturating_add(frame_bytes);
        answered_any = true;
        messages.push(frame);
    }

    if !missing.is_empty() {
        debug!(target: LOG_TARGET, "{} requested substate(s) not answered", missing.len());
        messages.push(batch_response::Response::Missing(proto::rpc::MissingSubstates {
            substate_ids: missing,
        }));
    }

    Ok(messages)
}

/// A batch entry for `substate` with its value proof.
///
/// A batch answers with each substate's head, which a down proof cannot settle (it says nothing of later versions).
/// A down proof is served by GetSubstate for a read of the version it names.
fn proven_substate(substate: &SubstateRecord, value_proof: Vec<u8>) -> proto::rpc::ProvenSubstate {
    proto::rpc::ProvenSubstate {
        proof_epoch: substate.created().at_epoch.as_u64(),
        substate_value_proof: value_proof,
        substate: Some(proto::consensus::Substate {
            substate_id: substate.substate_id().to_bytes(),
            version: substate.version().as_u64(),
            substate: substate.substate_value().map(|v| v.to_bytes()).unwrap_or_default(),
            created: Some(substate.created().into()),
            destroyed: substate.destroyed().map(Into::into),
        }),
    }
}

/// The CBOR-encoded proof of the decision this node finalized for `tx_id` and the CBOR-encoded commit proof of the
/// block it is against, or two empty buffers when the node holds no inclusion for it.
fn finalized_transaction_proof<TTx: StateStoreReadTransaction>(
    tx: &TTx,
    tx_id: &TransactionId,
) -> Result<(Vec<u8>, Vec<u8>), StorageError> {
    let Some(inclusion) = tx.finalized_transaction_inclusion_get(tx_id)? else {
        return Ok((Vec::new(), Vec::new()));
    };
    // A stored inclusion cites its block, which keeps the block's commit proof stored by every binary that honours the
    // citation. One that does not may have deleted it, and the result is then served unproven.
    let Some(commit_proof) = tx.block_commit_proofs_get(&inclusion.block_id).optional()? else {
        warn!(
            target: LOG_TARGET,
            "No commit proof is stored for block {}, which finalized transaction {tx_id}, so its result is served \
             without a proof",
            inclusion.block_id
        );
        return Ok((Vec::new(), Vec::new()));
    };
    let transaction_proof = tari_bor::serde_codec::to_vec(&inclusion.proof).map_err(|e| StorageError::QueryError {
        reason: format!("encode the inclusion proof of transaction {tx_id}: {e}"),
    })?;
    Ok((transaction_proof, commit_proof))
}

/// The commit proof for the latest committed block: the quorum-signed anchor for the shard-group
/// state merkle root that substate value proofs generated in the same read transaction verify
/// against. `None` when nothing is committed beyond the epoch genesis yet, in which case results go
/// out unproven and the caller treats them as unverified.
fn latest_commit_proof<TTx: StateStoreReadTransaction>(
    tx: &TTx,
    epoch: Epoch,
) -> Result<Option<CommittedBlockProof>, StorageError> {
    // `last_executed_get` reports both "nothing committed here" cases as `NotFound`: a node that has
    // never committed anything has no row, and one whose row belongs to another epoch is either in
    // the window after an epoch change or has not started consensus since restarting. Neither is a
    // failure to read; both mean there is nothing to anchor to.
    let Some(last_executed) = tx.last_executed_get(epoch).optional()? else {
        return Ok(None);
    };
    if last_executed.height.is_zero() {
        return Ok(None);
    }

    let block = Block::get(tx, &last_executed.block_id)?;
    let commit_qc = block.get_commit_qc(tx)?;
    let proof = generate_block_commit_proof(tx, &commit_qc, &block).map_err(|e| StorageError::QueryError {
        reason: format!("generate_block_commit_proof: {e}"),
    })?;
    Ok(Some(CommittedBlockProof::new(proof)))
}

/// The most shard leaves a `GetCommittedBlockProof` request may name: every shard and the global shard.
const MAX_LEAF_SHARDS: usize = NumPreshards::MAX.num_shards() + 1;

/// The leaf of each of `leaf_shards` in the state merkle root of `commit_proof`'s block, in ascending shard order.
/// Shards outside the block's shard group, other than the global shard, have no leaf there and are skipped.
///
/// `commit_proof` must be the proof of the node's latest committed block, read in `tx`: the committed shard states are
/// then the ones that block's root commits. If they build another root, the node cannot prove its committed state, so
/// it serves no leaves, and reports the mismatch through `root_mismatch_log`.
fn prove_shard_leaves<TTx: StateStoreReadTransaction>(
    tx: &TTx,
    commit_proof: &CommittedBlockProof,
    leaf_shards: &BTreeSet<Shard>,
    root_mismatch_log: &RootMismatchLog,
) -> Result<Vec<ShardStateLeaf>, StorageError> {
    if leaf_shards.is_empty() {
        return Ok(vec![]);
    }
    let shard_group = proof_shard_group(commit_proof)?;
    let protocol_version = commit_proof.protocol_version().map_err(|e| StorageError::QueryError {
        reason: format!("commit proof: {e}"),
    })?;
    let state = CommittedShardGroupState::read(tx, shard_group, protocol_version)?;
    let root = state.root();
    if root.as_slice() != commit_proof.state_merkle_root().as_slice() {
        let level = if root_mismatch_log.is_first_for(commit_proof.block_id()) {
            Level::Error
        } else {
            Level::Debug
        };
        log!(
            target: LOG_TARGET,
            level,
            "BUG: committed state of {shard_group} has root {root}, but its latest committed block {} (epoch {}, \
             height {}) commits {}. Serving the commit proof without shard leaves.",
            commit_proof.block_id(),
            commit_proof.epoch(),
            commit_proof.height(),
            commit_proof.state_merkle_root()
        );
        return Ok(vec![]);
    }
    let mut leaves = Vec::with_capacity(leaf_shards.len());
    for shard in leaf_shards {
        if let Some(leaf) = state.prove_leaf(*shard)? {
            leaves.push(leaf);
        }
    }
    Ok(leaves)
}

/// The block whose root mismatch was last logged as an error. A peer polling the tip repeats the mismatch on every
/// request until the next block commits, so it is an error once per block and a debug line after that.
#[derive(Default)]
struct RootMismatchLog {
    last_block: Mutex<Option<FixedHash>>,
}

impl RootMismatchLog {
    /// True the first time it is called for `block_id` since it was last called for another block.
    fn is_first_for(&self, block_id: FixedHash) -> bool {
        let mut last_block = self.last_block.lock().unwrap_or_else(PoisonError::into_inner);
        last_block.replace(block_id) != Some(block_id)
    }
}

/// The epoch and shard group a read is anchored in.
#[derive(Debug, Clone, Copy)]
struct ReadAnchorAt {
    /// Consensus's current epoch. Before consensus starts this is zero, which finds nothing to anchor to.
    epoch: Epoch,
    /// The shard group this node is a member of in `epoch`, if any.
    shard_group: Option<ShardGroup>,
}

/// The commit proof a read is proven against: the latest committed block of `anchor_at.epoch`, or, while nothing past
/// that epoch's genesis has committed, the end-of-epoch block that closed the epoch before it.
///
/// Nothing has committed since that end-of-epoch block, so the node's committed state is the state its header's root
/// commits, and every epoch commits its end block, so a shard group with no traffic still has an anchor. The indexer
/// and the wallet accept an anchor from the epoch before the current one.
///
/// The end block's proof is read from that epoch's checkpoint, which epoch GC keeps after it prunes the block itself.
/// The checkpoint is looked up by the node's shard group in the current epoch. A node saves the checkpoint of a group
/// only once its state for that group is the state the checkpoint's root commits, from committing the end block or
/// from syncing to the checkpoint, so the lookup finds an anchor exactly when the node's state matches one. `None` when
/// there is no anchor.
fn read_anchor<TTx: StateStoreReadTransaction>(
    tx: &TTx,
    anchor_at: ReadAnchorAt,
) -> Result<Option<CommittedBlockProof>, StorageError> {
    if let Some(proof) = latest_commit_proof(tx, anchor_at.epoch)? {
        return Ok(Some(proof));
    }
    let (Some(shard_group), Some(previous_epoch)) = (anchor_at.shard_group, anchor_at.epoch.checked_sub(1u64)) else {
        return Ok(None);
    };
    Ok(tx
        .epoch_checkpoint_get_by_shard_group(previous_epoch, shard_group)
        .optional()?
        .map(|checkpoint| checkpoint.block_commit_proof()))
}

#[tari_rpc_framework::async_trait]
impl<TStateStore: StateStore + Clone + Send + Sync + 'static> ValidatorNodeRpcService
    for ValidatorNodeRpcServiceImpl<TStateStore>
{
    async fn submit_transaction(
        &self,
        request: Request<proto::rpc::SubmitTransactionRequest>,
    ) -> Result<Response<proto::rpc::SubmitTransactionResponse>, RpcStatus> {
        let request = request.into_message();
        let transaction = request
            .transaction
            .ok_or_else(|| RpcStatus::bad_request("Missing transaction"))?;
        let transaction = decode_transaction_with_max_size(&transaction, self.max_transaction_size_bytes)
            .map_err(|e| RpcStatus::bad_request(format!("Malformed transaction: {}", e)))?;

        let transaction_id = transaction.calculate_id();
        info!(target: LOG_TARGET, "🌐 Received transaction {transaction_id} from peer");

        self.mempool
            .submit_transaction(transaction)
            .await
            .map_err(|e| RpcStatus::bad_request(format!("Invalid transaction: {}", e)))?;

        debug!(target: LOG_TARGET, "Accepted transaction {transaction_id} into mempool");

        Ok(Response::new(proto::rpc::SubmitTransactionResponse {
            transaction_id: transaction_id.as_bytes().to_vec(),
        }))
    }

    async fn get_substate(&self, req: Request<GetSubstateRequest>) -> Result<Response<GetSubstateResponse>, RpcStatus> {
        let req = req.into_message();

        let substate_requirement = req
            .substate_requirement
            .map(SubstateRequirement::try_from)
            .transpose()
            .map_err(|e| RpcStatus::bad_request(format!("Invalid substate requirement: {e}")))?
            .ok_or_else(|| RpcStatus::bad_request("Missing substate requirement"))?;

        // We need our local committee info to (a) confirm we store a non-global substate and (b) know
        // the preshard count when generating a proof. The shard group a proof is built against comes
        // from the anchor rather than from here, so this is only ever a question about the node.
        let local_committee_info = if !substate_requirement.substate_id().is_global() || req.include_proof {
            let current_epoch = self
                .epoch_manager
                .current_epoch()
                .await
                .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
            let info = self
                .epoch_manager
                .get_local_committee_info(current_epoch)
                .await
                .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
            if !substate_requirement.substate_id().is_global() &&
                !info.includes_substate_id(substate_requirement.substate_id())
            {
                return Err(RpcStatus::bad_request(format!(
                    "This node in {} does not store {}",
                    info.shard_group(),
                    substate_requirement
                )));
            }
            Some(info)
        } else {
            None
        };
        let anchor_at = if req.include_proof {
            Some(self.read_anchor_at().await?)
        } else {
            None
        };

        debug!(
            target: LOG_TARGET,
            "Querying substate {substate_requirement} from the state store"
        );
        let tx = self
            .state_store
            .create_read_tx()
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;

        let maybe_substate = substate_requirement
            .to_substate_address()
            .map(|address| SubstateRecord::get(&tx, &address))
            // Just fetch the latest if no version is supplied as a requirement
            .unwrap_or_else(|| SubstateRecord::get_latest(&tx, substate_requirement.substate_id()))
            .optional()
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;

        let Some(substate) = maybe_substate else {
            return Ok(Response::new(GetSubstateResponse {
                status: SubstateStatus::DoesNotExist as i32,
                ..Default::default()
            }));
        };

        let mut resp = if let Some(destroyed) = substate.destroyed() {
            GetSubstateResponse {
                status: SubstateStatus::Down as i32,
                address: substate.substate_id().to_bytes(),
                substate: vec![],
                version: substate.version().as_u64(),
                created_at_state_version: substate.created().at_state_version,
                destroyed_at_state_version: destroyed.at_state_version,
                ..Default::default()
            }
        } else {
            GetSubstateResponse {
                status: SubstateStatus::Up as i32,
                address: substate.substate_id().to_bytes(),
                version: substate.version().as_u64(),
                substate: substate
                    .substate_value()
                    .map(|v| v.to_bytes())
                    .ok_or_else(|| RpcStatus::general("NEVER HAPPEN: UP substate has no value"))?,
                created_at_state_version: substate.created().at_state_version,
                ..Default::default()
            }
        };

        if let Some(anchor_at) = anchor_at {
            let info = local_committee_info
                .as_ref()
                .expect("committee info is fetched whenever include_proof is set");
            Self::attach_substate_proof(&tx, info.num_preshards(), anchor_at, &substate, &mut resp)?;
        }

        self.budgeted_response(resp)
    }

    async fn get_transaction_result(
        &self,
        req: Request<GetTransactionResultRequest>,
    ) -> Result<Response<GetTransactionResultResponse>, RpcStatus> {
        let req = req.into_message();
        let tx = self
            .state_store
            .create_read_tx()
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
        let tx_id = TransactionId::try_from(req.transaction_id)
            .map_err(|_| RpcStatus::bad_request("Invalid transaction id"))?;
        let transaction = TransactionRecord::get(&tx, &tx_id)
            .optional()
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?
            .ok_or_else(|| RpcStatus::not_found("Transaction not found"))?;

        let Some(execution) = transaction
            .get_finalized_execution(&tx)
            .optional()
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?
        else {
            return Ok(Response::new(GetTransactionResultResponse {
                status: PayloadResultStatus::Pending.into(),
                ..Default::default()
            }));
        };

        let finalized_time = transaction
            .get_finalized_time(&tx)
            .optional()
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;

        let (transaction_proof, commit_proof) =
            finalized_transaction_proof(&tx, &tx_id).map_err(RpcStatus::log_internal_error(LOG_TARGET))?;

        self.budgeted_response(GetTransactionResultResponse {
            status: PayloadResultStatus::Finalized.into(),

            final_decision: Some(proto::consensus::Decision::from(execution.decision())),
            execution_time_us: u64::try_from(execution.execution_time().as_micros()).unwrap_or(u64::MAX),
            finalized_timestamp: finalized_time
                .map(|t| t.assume_utc().unix_timestamp())
                .unwrap_or_default(),
            abort_details: execution.abort_reason().map(|r| r.to_string()).unwrap_or_default(),
            // For simplicity, we simply encode the whole result as a CBOR blob.
            execution_result: encode(execution.result()).map_err(RpcStatus::log_internal_error(LOG_TARGET))?,
            transaction_proof,
            commit_proof,
        })
    }

    async fn get_checkpoints(
        &self,
        request: Request<GetCheckpointsRequest>,
    ) -> Result<Response<GetCheckpointsResponse>, RpcStatus> {
        let msg = request.into_message();
        if !self
            .epoch_manager
            .is_initial_scanning_complete()
            .await
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?
        {
            return Err(RpcStatus::unavailable("Node is still catching up to the epoch"));
        }
        let current_epoch = self
            .epoch_manager
            .current_epoch()
            .await
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
        let consensus_epoch = self.consensus.current_epoch();
        if consensus_epoch != current_epoch {
            return Err(RpcStatus::unavailable(format!(
                "Node is not in sync with the consensus epoch. Current epoch: {}, Consensus epoch: {}",
                current_epoch, consensus_epoch
            )));
        }
        let from_epoch = msg
            .from_epoch
            .ok_or_else(|| RpcStatus::bad_request("from_epoch is required"))?
            .into();

        if from_epoch >= consensus_epoch {
            // This may occur if one of the nodes has not fully scanned the base layer
            return Err(RpcStatus::unavailable(format!(
                "Peer requested checkpoint with epoch {} but the current epoch is {}",
                from_epoch, consensus_epoch
            )));
        }

        if let Some(shard_group) = msg.shard_group {
            let shard_group = ShardGroup::decode_from_u32(shard_group)
                .ok_or_else(|| RpcStatus::bad_request(format!("Invalid shard group {shard_group}")))?;
            let checkpoint = self
                .state_store
                .with_read_tx(|tx| EpochCheckpoint::get_by_shard_group(tx, from_epoch, shard_group))
                .optional()
                .map_err(RpcStatus::log_internal_error(LOG_TARGET))?
                .ok_or_else(|| {
                    RpcStatus::not_found(format!(
                        "No checkpoint for epoch {from_epoch} shard group {shard_group}"
                    ))
                })?;
            return self.budgeted_response(GetCheckpointsResponse {
                checkpoints: vec![checkpoint.into()],
            });
        }

        if msg.num_to_return > 100 {
            return Err(RpcStatus::bad_request("num_to_return must be less than 100"));
        }

        let limit = NonZeroUsize::new(msg.num_to_return as usize).ok_or_else(|| {
            RpcStatus::bad_request(format!(
                "Invalid number of checkpoints requested: {}. Must be a integer.",
                msg.num_to_return
            ))
        })?;

        let checkpoints = self
            .state_store
            .with_read_tx(|tx| EpochCheckpoint::get_all_from_epoch(tx, from_epoch, limit.get()))
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;

        self.budgeted_response(GetCheckpointsResponse {
            checkpoints: checkpoints.into_iter().map(Into::into).collect(),
        })
    }

    async fn sync_state(&self, request: Request<SyncStateRequest>) -> Result<Streaming<SyncStateResponse>, RpcStatus> {
        let req = request.into_message();

        let cursors = ShardCursor::validate_all(req.cursors)?;

        let end_epoch = req.until_epoch.map(Epoch::from);

        // A bounded stream is answered out of history, which has no tip to follow.
        if req.follow && end_epoch.is_some() {
            return Err(RpcStatus::bad_request(
                "A bounded (until_epoch) request cannot follow the tip",
            ));
        }

        // An unbounded request asks for this node's tip, which only a member of the committee that
        // currently stores those shards can answer: a non-member receives no further transitions for
        // them and streams silence, which the caller cannot tell apart from being caught up. A bounded
        // request is answered out of history and the caller checks it against a quorum-signed
        // checkpoint, so any node still holding that history may serve it.
        //
        // Membership is resolved at the epoch consensus is in, which is what governs the transitions
        // this node receives, and can lag the epoch reached by scanning the base layer. The completion
        // marker names the epoch its claim is made as of, so the claim and the marker must be anchored
        // to the same one.
        let tip_authority = if let Some(end_epoch) = end_epoch {
            let current_epoch = self
                .epoch_manager
                .current_epoch()
                .await
                .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
            ensure_epoch_reached(end_epoch, current_epoch)?;
            // Epoch GC prunes by the epoch the store records, which can differ from the epoch manager's.
            let store_epoch = self
                .state_store
                .with_read_tx(|tx| tx.current_epoch())
                .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
            ensure_history_values_held(end_epoch, store_epoch, self.epoch_history_length)?;
            self.held_history(end_epoch)
                .await?
                .ensure_holds_all(&cursors, end_epoch)?;
            None
        } else {
            // Only a node participating in consensus is receiving the transitions it would claim to be
            // level on.
            if !self.consensus.is_running() {
                return Err(RpcStatus::unavailable(CONSENSUS_NOT_RUNNING));
            }
            let epoch = self.consensus.current_epoch();
            // A node that has not entered a view has no committee to answer for.
            if epoch.is_zero() {
                return Err(RpcStatus::unavailable("Consensus has not started on this node"));
            }
            let local_committee_info = self
                .epoch_manager
                .get_local_committee_info(epoch)
                .await
                .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
            ShardCursor::ensure_all_stored(&cursors, &local_committee_info)?;
            Some(TipAuthority::new(epoch, local_committee_info))
        };

        if req.include_version_proofs && end_epoch.is_none() {
            return Err(RpcStatus::bad_request(
                "State version proofs are only streamed for a request bounded by until_epoch",
            ));
        }

        let value_filter_flags = SubstateValueFilterFlags::from_bits_truncate(req.value_filters);
        if value_filter_flags.is_empty() {
            return Err(RpcStatus::bad_request(
                "At least one SubstateValueFilterFlag must be set",
            ));
        }

        debug!(
            target: LOG_TARGET,
            "🌍 peer initiated sync with this node for {} shard(s) ({} to {}) to {} (values: {:?}, follow: {})",
            cursors.len(),
            cursors.first().map(|c| c.shard).display(),
            cursors.last().map(|c| c.shard).display(),
            end_epoch.display(),
            value_filter_flags,
            req.follow,
        );

        let response_permit = self.try_acquire_state_transfer("state sync")?;
        // The task builds the next message only once the last has been taken, so a stream holds one message in the
        // channel and one being sent.
        let (sender, receiver) = mpsc::channel(1);
        task::spawn(
            StateSyncTask::new(
                self.state_store.clone(),
                sender,
                cursors,
                end_epoch,
                self.consensus.clone(),
                self.epoch_manager.clone(),
                tip_authority,
                req.follow,
                STATE_SYNC_MAX_BATCH_SIZE
                    .try_into()
                    .expect("STATE_SYNC_MAX_BATCH_SIZE is not zero"),
                value_filter_flags,
                req.include_version_proofs,
                self.state_sync_reads.clone(),
                TransferPermit::held(self.state_transfer_streams.clone(), response_permit),
            )
            .run(),
        );

        Ok(Streaming::new(receiver))
    }

    async fn get_consensus_state(
        &self,
        _req: Request<GetConsensusStateRequest>,
    ) -> Result<Response<GetConsensusStateResponse>, RpcStatus> {
        let view = self.consensus.current_view();
        let epoch = self.consensus.current_epoch();
        let state: ProtoConsensusState = self.consensus.get_current_state().into();

        Ok(Response::new(GetConsensusStateResponse {
            epoch: Some(epoch.into()),
            height: view.get_height().as_u64(),
            state: state as i32,
        }))
    }

    async fn get_high_qc(&self, req: Request<GetHighQcRequest>) -> Result<Response<GetHighQcResponse>, RpcStatus> {
        let req = req.into_message();
        let from_epoch = req.from_epoch.map(Epoch::from).unwrap_or(Epoch::zero());

        let store = self.state_store.clone();
        let (high_pc, qc): (HighPc, ProposalCertificate) = task::spawn_blocking(move || {
            store
                .with_read_tx(|tx| {
                    let high_pc = HighPc::get_any(tx)?;
                    let qc = tx.proposal_certificates_get(high_pc.epoch(), high_pc.id())?;
                    Ok::<_, tari_ootle_storage::StorageError>((high_pc, qc))
                })
                .map_err(RpcStatus::log_internal_error(LOG_TARGET))
        })
        .await
        .map_err(RpcStatus::log_internal_error(LOG_TARGET))??;

        // Reject if caller is genuinely ahead of us — no useful answer to give.
        if from_epoch > high_pc.epoch() {
            return Err(RpcStatus::not_found(format!(
                "Our high QC epoch {} is behind caller's leaf epoch {}",
                high_pc.epoch(),
                from_epoch
            )));
        }

        Ok(Response::new(GetHighQcResponse {
            high_qc: Some((&qc).into()),
        }))
    }

    async fn get_committed_block_proof(
        &self,
        req: Request<GetCommittedBlockProofRequest>,
    ) -> Result<Response<GetCommittedBlockProofResponse>, RpcStatus> {
        let req = req.into_message();
        if req.leaf_shards.len() > MAX_LEAF_SHARDS {
            return Err(RpcStatus::bad_request(format!(
                "Cannot request more than {MAX_LEAF_SHARDS} shard leaves at once"
            )));
        }
        let leaf_shards = req.leaf_shards.into_iter().map(Shard::from).collect::<BTreeSet<_>>();

        let epoch = self.consensus.current_epoch();
        let _permit = self
            .state_sync_reads
            .clone()
            .acquire_owned()
            .await
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
        let store = self.state_store.clone();
        let root_mismatch_log = self.root_mismatch_log.clone();

        let maybe_proof = task::spawn_blocking(move || {
            store
                .with_read_tx(|tx| {
                    let Some(proof) = latest_commit_proof(tx, epoch)? else {
                        return Ok(None);
                    };
                    let leaves = prove_shard_leaves(tx, &proof, &leaf_shards, &root_mismatch_log)?
                        .iter()
                        .map(TryInto::try_into)
                        .collect::<Result<Vec<_>, anyhow::Error>>()
                        .map_err(|e| StorageError::QueryError {
                            reason: format!("encode shard leaves: {e}"),
                        })?;
                    Ok::<_, StorageError>(Some((proof, leaves)))
                })
                .map_err(RpcStatus::log_internal_error(LOG_TARGET))
        })
        .await
        .map_err(RpcStatus::log_internal_error(LOG_TARGET))??;

        let (proof, leaves) =
            maybe_proof.ok_or_else(|| RpcStatus::not_found("No committed block beyond genesis yet"))?;

        self.budgeted_response(GetCommittedBlockProofResponse {
            commit_proof: proof.to_bytes(),
            shard_leaves: leaves,
        })
    }

    async fn get_shard_snapshot(
        &self,
        req: Request<GetShardSnapshotRequest>,
    ) -> Result<Response<GetShardSnapshotResponse>, RpcStatus> {
        self.shard_snapshot(req.into_message()).await
    }

    async fn get_epoch_oracle_config(
        &self,
        _req: Request<GetEpochOracleConfigRequest>,
    ) -> Result<Response<GetEpochOracleConfigResponse>, RpcStatus> {
        Ok(Response::new(GetEpochOracleConfigResponse {
            config_json: self.epoch_oracle_config_json.as_deref().unwrap_or_default().to_string(),
        }))
    }

    async fn get_substate_batch(
        &self,
        req: Request<GetSubstatesBatchRequest>,
    ) -> Result<Streaming<GetSubstatesBatchResponse>, RpcStatus> {
        // Proving a batch costs a fixed amount per request - reading every shard root in the group and
        // building the tree over them - plus a leaf traversal per substate. Measured on a 256-shard
        // group (see the `proof_cost` test), that is ~220us fixed against ~4us per substate, so a
        // request answering 50 costs ~450us where 50 single-substate requests cost ~11ms. A lower cap
        // would therefore make a flood *more* expensive to serve, not less. `MAX_BATCH_RESPONSE_BYTES`
        // bounds the response's size.
        const MAX_REQUESTS: usize = 50;
        let req = req.into_message();

        if req.substate_ids.len() > MAX_REQUESTS {
            return Err(RpcStatus::bad_request("Cannot request more than 50 substates at once"));
        }
        if req.substate_ids.is_empty() {
            return Err(RpcStatus::bad_request("No substate ids requested"));
        }

        debug!(
            target: LOG_TARGET,
            "Querying {} substate(s) from the state store", req.substate_ids.len()
        );
        let ids = req
            .substate_ids
            .iter()
            .map(|x| SubstateId::from_bytes(x))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| RpcStatus::bad_request(format!("Invalid substate ID: {e}")))?;

        // Which of the requested ids we are responsible for. This is a membership question about the
        // node, not about the state being proved - the shard group a proof is built against comes
        // from the anchor - so it is asked at the epoch manager's epoch, which is set before
        // consensus starts.
        let current_epoch = self
            .epoch_manager
            .current_epoch()
            .await
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
        let local_committee_info = self
            .epoch_manager
            .get_local_committee_info(current_epoch)
            .await
            .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;
        if let Some(id) = ids.iter().find(|id| !local_committee_info.includes_substate_id(id)) {
            return Err(RpcStatus::bad_request(format!(
                "This node in {} does not store {}",
                local_committee_info.shard_group(),
                id
            )));
        }

        // A peer that does not read its response holds the permit, so a full node refuses rather than
        // queueing; the client asks another member of the committee.
        let Ok(permit) = self.batch_responses.clone().try_acquire_owned() else {
            debug!(
                target: LOG_TARGET,
                "Refusing a substate batch request: {MAX_BUFFERED_BATCH_RESPONSES} batch responses are already held",
            );
            return Err(RpcStatus::unavailable(
                "This node is serving too many substate batches; retry later or ask another member",
            ));
        };

        let store = self.state_store.clone();
        let anchor_at = if req.include_proofs {
            Some(self.read_anchor_at().await?)
        } else {
            None
        };
        let num_preshards = local_committee_info.num_preshards();
        let responses = task::spawn_blocking(move || {
            // TODO: we should use a snapshot - will need to refactor the state store to support this, by abstracting
            // the .cf(X) call and implementing read only transaction for all implementors of this trait
            store.with_read_tx(|tx| {
                read_substate_batch(tx, &ids, BatchProofContext {
                    anchor_at,
                    num_preshards,
                    max_response_bytes: MAX_BATCH_RESPONSE_BYTES,
                })
            })
        })
        .await
        .map_err(RpcStatus::log_internal_error(LOG_TARGET))?
        .map_err(RpcStatus::log_internal_error(LOG_TARGET))?;

        Ok(stream_batch_response(responses, permit))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures::StreamExt;
    use prost::Message;
    use tari_consensus_types::{BlockId, LastExecuted};
    use tari_engine_types::{
        non_fungible::NonFungibleContainer,
        published_template::{PublishedTemplate, PublishedTemplateAddress},
        substate::{SubstateId, SubstateValue, hash_substate},
    };
    use tari_ootle_common_types::{NodeHeight, SubstateVersion, VersionedSubstateId, shard::Shard};
    use tari_ootle_storage::{
        StateStoreWriteTransaction,
        consensus_models::{
            BlockHeaderMetadata,
            EndOfEpochCommand,
            EpochCheckpoint,
            SubstateCreated,
            SubstateDestroyed,
            SubstateDownProofRecord,
            SubstateTransition,
            SubstateUpdateBatch,
            SubstateValueOrHash,
        },
    };
    use tari_ootle_transaction::Network;
    use tari_state_store_rocksdb::{DatabaseOptions, RocksDbStateStore};
    use tari_state_tree::{KeyedProofTree, LeafKey, SubstateDownProof, TreeHash};
    use tari_template_lib_types::{ComponentAddress, Hash32, ObjectKey, crypto::RistrettoPublicKeyBytes};

    use super::*;

    const NUM_PRESHARDS: NumPreshards = NumPreshards::P256;

    fn proof_ext(seed: u8) -> tari_state_tree::SparseMerkleProofExt {
        let key = LeafKey::new(TreeHash::new([seed; 32]));
        let tree = KeyedProofTree::build([(key, TreeHash::new([seed; 32]))]).unwrap();
        tree.get_proof(&key).unwrap().1
    }

    fn substate(destroyed: bool) -> SubstateRecord {
        let substate_id = SubstateId::Component(ComponentAddress::new(ObjectKey::from_array([3; ObjectKey::LENGTH])));
        let version = SubstateVersion::ZERO;
        let value = SubstateValue::NonFungible(NonFungibleContainer::no_data());
        SubstateRecord {
            state_hash: hash_substate(Network::LocalNet, &value, version, Epoch(1)),
            created: SubstateCreated {
                at_epoch: Epoch(1),
                in_shard: VersionedSubstateId::new(substate_id.clone(), version).to_shard(NUM_PRESHARDS),
                at_state_version: 1,
            },
            destroyed: destroyed.then_some(SubstateDestroyed {
                at_epoch: Epoch(1),
                at_state_version: 2,
            }),
            substate_id,
            version,
            substate_value: Some(value),
        }
    }

    /// The block that committed the state version a test record proves its substate up at.
    const COMMITTING_BLOCK: BlockId = BlockId::zero();

    /// A proof that `shard` was at `state_version` in [`COMMITTING_BLOCK`].
    fn committed_version_proof<TTx: StateStoreWriteTransaction>(
        tx: &mut TTx,
        shard: tari_ootle_common_types::shard::Shard,
        state_version: u64,
    ) -> Result<(), StorageError> {
        tx.state_version_proofs_insert(&tari_ootle_storage::consensus_models::StateVersionProof {
            shard,
            state_version,
            source: tari_ootle_storage::consensus_models::StateVersionProofSource::Committed {
                block_id: COMMITTING_BLOCK,
            },
            shard_root_proof: proof_ext(3),
        })
    }

    fn exclusion() -> SubstateValueProof {
        SubstateValueProof::new(
            TreeHash::new([5; 32]),
            2,
            tari_state_tree::TransitionAccumulator::zero(),
            proof_ext(5),
            proof_ext(6),
        )
    }

    /// An anchor for `shard`'s group of one. The responder serves its own state under the anchor it is given, so the
    /// root the header names does not matter here.
    fn anchor_of(shard: tari_ootle_common_types::shard::Shard) -> CommittedBlockProof {
        CommittedBlockProof::new(block_commit_proof(1, ShardGroup::new(shard, shard)))
    }

    /// The commit proof of a block of `shard_group` at `epoch`.
    fn block_commit_proof(epoch: u64, shard_group: ShardGroup) -> tari_sidechain::SidechainBlockCommitProof {
        let protocol_version = tari_engine_types::ProtocolVersion::at(Network::LocalNet, Epoch(epoch));
        tari_sidechain::SidechainBlockCommitProof {
            header: tari_sidechain::SidechainBlockHeader {
                network: Network::LocalNet.as_byte(),
                protocol_version: protocol_version.as_u32(),
                parent_id: Default::default(),
                justify_id: Default::default(),
                height: 4,
                epoch,
                epoch_hash: Default::default(),
                shard_group: tari_sidechain::ShardGroup {
                    start: shard_group.start().as_u32(),
                    end_inclusive: shard_group.end().as_u32(),
                },
                proposed_by: Default::default(),
                state_merkle_root: Default::default(),
                command_merkle_root: Default::default(),
                transaction_merkle_root: Default::default(),
                signature: Default::default(),
                accumulated_data: Default::default(),
                metadata_hash: Default::default(),
            },
            proof_elements: vec![],
        }
    }

    /// A down substate with no recorded down proof is answered with its exclusion proof alone, while one with a record
    /// also carries the down proof.
    #[test]
    fn a_down_substate_without_a_recorded_down_proof_is_served_its_exclusion() {
        use tari_ootle_storage::ShardScopedTreeStoreWriter;
        use tari_state_tree::{SpreadPrefixStateTree, SubstateTreeChange};

        let dir = tempfile::tempdir().unwrap();
        let store = RocksDbStateStore::<String>::open(dir.path().join("db"), DatabaseOptions::default()).unwrap();
        let down = substate(true);
        let id = down.to_versioned_substate_id();
        let shard = id.to_shard(NUM_PRESHARDS);
        store
            .with_write_tx(|tx| {
                let mut tree_store = ShardScopedTreeStoreWriter::new(tx, shard);
                SpreadPrefixStateTree::new(&mut tree_store)
                    .batch_put_substate_changes(None, 1, vec![SubstateTreeChange::Up {
                        id: id.clone(),
                        value_hash: *down.state_hash(),
                    }])
                    .unwrap();
                SpreadPrefixStateTree::new(&mut tree_store)
                    .batch_put_substate_changes(Some(1), 2, vec![SubstateTreeChange::Down { id: id.clone() }])
                    .unwrap();
                tx.state_tree_shard_versions_set(shard, 2)
            })
            .unwrap();

        {
            let tx = store.create_read_tx().unwrap();
            let mut resp = GetSubstateResponse::default();
            attach_substate_proof_at(&tx, NUM_PRESHARDS, &anchor_of(shard), &down, &mut resp).unwrap();
            assert!(!resp.commit_proof.is_empty());
            assert!(!resp.substate_value_proof.is_empty());
            assert!(resp.substate_down_proof.is_empty());
        }

        let record = SubstateDownProofRecord {
            state_version: 1,
            value_hash: TreeHash::new([1; 32]),
            leaf_proof: proof_ext(1),
            shard_root: TreeHash::new([2; 32]),
            transition_acc: tari_state_tree::TransitionAccumulator::zero(),
            shard_root_proof: proof_ext(2),
        };
        store
            .with_write_tx(|tx| {
                committed_version_proof(tx, shard, 1)?;
                tx.block_commit_proofs_insert(&COMMITTING_BLOCK, &[9, 9, 9])?;
                tx.substate_down_proofs_insert(Epoch(1), shard, &id, &record)
            })
            .unwrap();
        let tx = store.create_read_tx().unwrap();
        let mut resp = GetSubstateResponse::default();
        attach_substate_proof_at(&tx, NUM_PRESHARDS, &anchor_of(shard), &down, &mut resp).unwrap();
        assert!(!resp.commit_proof.is_empty());
        assert!(!resp.substate_value_proof.is_empty());
        assert!(!resp.substate_down_proof.is_empty());
    }

    fn template_record(seed: u8, binary_len: usize) -> SubstateRecord {
        let id = SubstateId::Template(PublishedTemplateAddress::from(Hash32::from_array([seed; 32])));
        let template = PublishedTemplate {
            template_name: "batch".try_into().unwrap(),
            author: RistrettoPublicKeyBytes::default(),
            binary: vec![seed; binary_len].try_into().unwrap(),
            at_epoch: 0,
            metadata_hash: None,
        };
        SubstateRecord::new(
            Network::LocalNet,
            id,
            SubstateVersion::ZERO,
            SubstateValue::Template(template),
            SubstateCreated {
                at_epoch: Epoch::zero(),
                in_shard: Shard::global(),
                at_state_version: 1,
            },
        )
    }

    /// A batch of large substates is answered only up to the response byte budget; the rest are named as missing so
    /// the client refetches them, and every requested id is accounted for exactly once.
    #[test]
    fn a_batch_response_is_bounded_by_its_byte_budget() {
        const NUM_IDS: u8 = 50;
        const VALUE_BYTES: usize = 512 * 1024;

        let dir = tempfile::tempdir().unwrap();
        let store = RocksDbStateStore::<String>::open(dir.path().join("db"), DatabaseOptions::default()).unwrap();
        let records = (0..NUM_IDS)
            .map(|seed| template_record(seed, VALUE_BYTES))
            .collect::<Vec<_>>();
        let mut batch = SubstateUpdateBatch::new(Network::LocalNet, Epoch::zero());
        let transitions = batch.with_transition(Shard::global(), 1);
        for record in &records {
            transitions.push(SubstateTransition::Up {
                id: record.substate_id().clone(),
                version: SubstateVersion::ZERO,
                substate_or_hash: SubstateValueOrHash::Value(Box::new(record.substate_value().unwrap().clone())),
            });
        }
        store.with_write_tx(|tx| tx.substates_commit_batch(batch)).unwrap();

        // Repeating an id does not repeat its answer.
        let ids = records
            .iter()
            .chain(records.iter())
            .map(|record| record.substate_id().clone())
            .collect::<Vec<_>>();
        let tx = store.create_read_tx().unwrap();
        let messages = read_substate_batch(&tx, &ids, BatchProofContext {
            anchor_at: None,
            num_preshards: NUM_PRESHARDS,
            max_response_bytes: MAX_BATCH_RESPONSE_BYTES,
        })
        .unwrap();

        let response_bytes = messages
            .iter()
            .filter(|response| !matches!(response, batch_response::Response::Missing(_)))
            .map(|response| {
                GetSubstatesBatchResponse {
                    response: Some(response.clone()),
                }
                .encoded_len()
            })
            .sum::<usize>();
        assert!(
            response_bytes <= MAX_BATCH_RESPONSE_BYTES,
            "the response is {response_bytes} bytes, over the {MAX_BATCH_RESPONSE_BYTES} byte budget"
        );

        let mut accounted = Vec::new();
        let mut answered = 0;
        for message in messages {
            match message {
                batch_response::Response::Substate(proven) => {
                    answered += 1;
                    accounted.push(proven.substate.unwrap().substate_id);
                },
                batch_response::Response::Missing(missing) => accounted.extend(missing.substate_ids),
                batch_response::Response::CommitProof(_) => panic!("no proofs were asked for"),
            }
        }
        assert!(answered > 0, "a batch answers as much as fits");
        assert!(answered < usize::from(NUM_IDS), "the batch does not fit the budget");
        accounted.sort();
        let mut expected = records
            .iter()
            .map(|record| record.substate_id().to_bytes())
            .collect::<Vec<_>>();
        expected.sort();
        assert_eq!(accounted, expected);
    }

    /// A substate larger than the budget is still served when it is the first in the batch, so no substate is
    /// unservable through the batch path.
    #[test]
    fn a_batch_always_answers_its_first_substate() {
        let dir = tempfile::tempdir().unwrap();
        let store = RocksDbStateStore::<String>::open(dir.path().join("db"), DatabaseOptions::default()).unwrap();
        let records = [template_record(1, 1024), template_record(2, 1024)];
        let mut batch = SubstateUpdateBatch::new(Network::LocalNet, Epoch::zero());
        let transitions = batch.with_transition(Shard::global(), 1);
        for record in &records {
            transitions.push(SubstateTransition::Up {
                id: record.substate_id().clone(),
                version: SubstateVersion::ZERO,
                substate_or_hash: SubstateValueOrHash::Value(Box::new(record.substate_value().unwrap().clone())),
            });
        }
        store.with_write_tx(|tx| tx.substates_commit_batch(batch)).unwrap();

        let ids = records
            .iter()
            .map(|record| record.substate_id().clone())
            .collect::<Vec<_>>();
        let tx = store.create_read_tx().unwrap();
        let messages = read_substate_batch(&tx, &ids, BatchProofContext {
            anchor_at: None,
            num_preshards: NUM_PRESHARDS,
            max_response_bytes: 1,
        })
        .unwrap();
        assert_eq!(messages.len(), 2);
        let batch_response::Response::Substate(first) = &messages[0] else {
            panic!("the first substate is answered");
        };
        assert_eq!(first.substate.as_ref().unwrap().substate_id, ids[0].to_bytes());
        let batch_response::Response::Missing(missing) = &messages[1] else {
            panic!("the rest are named as missing");
        };
        assert_eq!(missing.substate_ids, vec![ids[1].to_bytes()]);
    }

    /// A batch response stream ends after its last response, and holds its permit until the stream is dropped, so the
    /// limit counts every response still buffered for a peer.
    #[tokio::test]
    async fn a_batch_response_ends_and_holds_its_permit_until_the_stream_is_dropped() {
        let permits = Arc::new(Semaphore::new(1));
        let permit = permits.clone().try_acquire_owned().unwrap();
        let responses = vec![batch_response::Response::CommitProof(vec![1]); 3];
        let mut stream = stream_batch_response(responses, permit);

        let frames = tokio::time::timeout(Duration::from_secs(5), async {
            let mut frames = 0;
            while let Some(frame) = stream.next().await {
                frame.unwrap();
                frames += 1;
            }
            frames
        })
        .await
        .expect("the stream ends once every response is sent");
        assert_eq!(frames, 3);
        assert_eq!(permits.available_permits(), 0);
        drop(stream);
        assert_eq!(permits.available_permits(), 1);
    }

    #[test]
    fn a_recorded_down_substate_is_served_with_its_down_proof() {
        let dir = tempfile::tempdir().unwrap();
        let store = RocksDbStateStore::<String>::open(dir.path().join("db"), DatabaseOptions::default()).unwrap();
        let down = substate(true);
        let id = down.to_versioned_substate_id();
        let record = SubstateDownProofRecord {
            state_version: 1,
            value_hash: TreeHash::new([1; 32]),
            leaf_proof: proof_ext(1),
            shard_root: TreeHash::new([2; 32]),
            transition_acc: tari_state_tree::TransitionAccumulator::zero(),
            shard_root_proof: proof_ext(2),
        };

        {
            let tx = store.create_read_tx().unwrap();
            assert!(
                encode_down_proof(&tx, NUM_PRESHARDS, &down, &exclusion())
                    .unwrap()
                    .is_none()
            );
        }
        store
            .with_write_tx(|tx| tx.substate_down_proofs_insert(Epoch(1), id.to_shard(NUM_PRESHARDS), &id, &record))
            .unwrap();
        // A record whose version's commit proof is not held cannot be served: first no state version proof, then one
        // citing a committed block whose commit proof is not stored.
        for setup in [false, true] {
            if setup {
                store
                    .with_write_tx(|tx| committed_version_proof(tx, id.to_shard(NUM_PRESHARDS), 1))
                    .unwrap();
            }
            let tx = store.create_read_tx().unwrap();
            assert!(
                encode_down_proof(&tx, NUM_PRESHARDS, &down, &exclusion())
                    .unwrap()
                    .is_none()
            );
        }
        store
            .with_write_tx(|tx| tx.block_commit_proofs_insert(&COMMITTING_BLOCK, &[9, 9, 9]))
            .unwrap();

        let tx = store.create_read_tx().unwrap();
        let bytes = encode_down_proof(&tx, NUM_PRESHARDS, &down, &exclusion())
            .unwrap()
            .unwrap();
        let proof: SubstateDownProof = tari_bor::serde_codec::from_slice(&bytes).unwrap();
        assert_eq!(proof.up_commit_proof, vec![9, 9, 9]);
        assert_eq!(proof.up_value_hash, TreeHash::new([1; 32]));
        assert_eq!(proof.up.shard_state_version, 1);
        assert_eq!(proof.down.shard_root, TreeHash::new([5; 32]));
        assert_eq!(proof.down.shard_state_version, 2);

        // A live substate is never served with a down proof.
        assert!(
            encode_down_proof(&tx, NUM_PRESHARDS, &substate(false), &exclusion())
                .unwrap()
                .is_none()
        );
    }

    /// A store holding one substate in each of shards 1 and 2 of `group`, committed at state versions 1 and 2.
    fn store_with_shard_state(group: ShardGroup) -> (tempfile::TempDir, RocksDbStateStore<String>) {
        use tari_ootle_storage::ShardScopedTreeStoreWriter;
        use tari_state_tree::{SpreadPrefixStateTree, SubstateTreeChange};

        let dir = tempfile::tempdir().unwrap();
        let store = RocksDbStateStore::<String>::open(dir.path().join("db"), DatabaseOptions::default()).unwrap();
        let up = substate(false);
        let id = up.to_versioned_substate_id();
        store
            .with_write_tx(|tx| {
                for (shard, version) in [(Shard::from(1u32), 1), (Shard::from(2u32), 2)] {
                    assert!(group.contains(&shard));
                    let mut tree_store = ShardScopedTreeStoreWriter::new(tx, shard);
                    SpreadPrefixStateTree::new(&mut tree_store)
                        .batch_put_substate_changes(None, version, vec![SubstateTreeChange::Up {
                            id: id.clone(),
                            value_hash: *up.state_hash(),
                        }])
                        .unwrap();
                    tx.state_tree_shard_versions_set(shard, version)?;
                }
                Ok::<_, StorageError>(())
            })
            .unwrap();
        (dir, store)
    }

    /// The commit proof of a block of `group` whose state merkle root is `root`.
    fn commit_proof_with_root(group: ShardGroup, root: TreeHash) -> CommittedBlockProof {
        let mut proof = block_commit_proof(1, group);
        proof.header.state_merkle_root = tari_sidechain::FixedHash::new(root.into_array());
        CommittedBlockProof::new(proof)
    }

    /// Every leaf served verifies against the commit proof served with it, after the wire round trip, whether the
    /// shard holds state, holds none, or is the global shard. A shard outside the block's group has no leaf to serve.
    #[test]
    fn served_shard_leaves_verify_against_the_commit_proof() {
        let group = ShardGroup::new(1, 4);
        let (_dir, store) = store_with_shard_state(group);
        let tx = store.create_read_tx().unwrap();
        let protocol_version = tari_engine_types::ProtocolVersion::at(Network::LocalNet, Epoch(1));
        let root = CommittedShardGroupState::read(&tx, group, protocol_version)
            .unwrap()
            .root();
        let commit_proof = commit_proof_with_root(group, root);

        let requested = [2u32, 1, 3, 200, 2]
            .into_iter()
            .map(Shard::from)
            .chain([Shard::global()])
            .collect::<BTreeSet<_>>();
        let leaves = prove_shard_leaves(&tx, &commit_proof, &requested, &RootMismatchLog::default()).unwrap();

        let served = leaves.iter().map(|l| (l.shard, l.state_version)).collect::<Vec<_>>();
        assert_eq!(served, vec![
            (Shard::global(), 0),
            (Shard::from(1u32), 1),
            (Shard::from(2u32), 2),
            (Shard::from(3u32), 0),
        ]);
        for leaf in &leaves {
            let wire = proto::rpc::ShardStateLeaf::try_from(leaf).unwrap();
            let leaf = ShardStateLeaf::try_from(wire).unwrap();
            leaf.verify(Network::LocalNet, &commit_proof)
                .unwrap_or_else(|e| panic!("leaf of {} does not verify: {e}", leaf.shard));
        }

        assert!(
            prove_shard_leaves(&tx, &commit_proof, &BTreeSet::new(), &RootMismatchLog::default())
                .unwrap()
                .is_empty()
        );
    }

    /// A node whose committed state builds another root than its latest committed block's cannot prove that state, so
    /// it serves no leaves.
    #[test]
    fn no_shard_leaves_are_served_when_the_committed_state_builds_another_root() {
        let group = ShardGroup::new(1, 4);
        let (_dir, store) = store_with_shard_state(group);
        let tx = store.create_read_tx().unwrap();
        let commit_proof = commit_proof_with_root(group, TreeHash::new([1; 32]));

        let requested = BTreeSet::from([Shard::from(1u32)]);
        let root_mismatch_log = RootMismatchLog::default();
        assert!(
            prove_shard_leaves(&tx, &commit_proof, &requested, &root_mismatch_log)
                .unwrap()
                .is_empty()
        );
        assert!(
            !root_mismatch_log.is_first_for(commit_proof.block_id()),
            "the mismatch was not reported for the block"
        );
    }

    /// A root mismatch is logged as an error once per block, however often peers ask for the block's leaves.
    #[test]
    fn a_root_mismatch_is_first_reported_once_per_block() {
        let log = RootMismatchLog::default();
        let (a, b) = (FixedHash::new([1; 32]), FixedHash::new([2; 32]));
        assert!(log.is_first_for(a));
        assert!(!log.is_first_for(a));
        assert!(log.is_first_for(b));
        assert!(!log.is_first_for(b));
        assert!(log.is_first_for(a));
    }

    fn node_group() -> ShardGroup {
        ShardGroup::new(0, 255)
    }

    /// A store holding only the checkpoint of an end-of-epoch block of `shard_group` at `epoch`: the block itself is
    /// absent, as it is once epoch GC has pruned it.
    fn store_with_checkpoint(epoch: u64, shard_group: ShardGroup) -> (tempfile::TempDir, RocksDbStateStore<String>) {
        let dir = tempfile::tempdir().unwrap();
        let store = RocksDbStateStore::<String>::open(dir.path().join("db"), DatabaseOptions::default()).unwrap();
        let checkpoint = EpochCheckpoint::new(
            tari_sidechain::CommandCommitProof::new(
                EndOfEpochCommand::new(Default::default()),
                block_commit_proof(epoch, shard_group),
                proof_ext(7),
            ),
            Default::default(),
            BlockHeaderMetadata {
                total_leader_fee: 0,
                timestamp: 0,
                extra_data: Default::default(),
                timeout_certificate_id: None,
                is_dummy: false,
            },
        );
        store.with_write_tx(|tx| tx.epoch_checkpoint_save(&checkpoint)).unwrap();
        (dir, store)
    }

    fn anchor_for(
        store: &RocksDbStateStore<String>,
        epoch: u64,
        shard_group: Option<ShardGroup>,
    ) -> Option<CommittedBlockProof> {
        let tx = store.create_read_tx().unwrap();
        read_anchor(&tx, ReadAnchorAt {
            epoch: Epoch(epoch),
            shard_group,
        })
        .unwrap()
    }

    /// A shard group with no traffic commits nothing in an epoch but its end block, so until something commits in the
    /// new epoch a read is proven against the end block of the previous one, after that block is pruned too.
    #[test]
    fn with_nothing_executed_this_epoch_a_read_is_anchored_to_the_previous_epochs_end_block() {
        let (_dir, store) = store_with_checkpoint(4, node_group());
        let anchor = anchor_for(&store, 5, Some(node_group())).expect("no record of an executed block");
        assert_eq!(anchor.epoch(), Epoch(4));
        assert_eq!(anchor.shard_group().unwrap(), node_group());

        store
            .with_write_tx(|tx| {
                tx.last_executed_set(&LastExecuted {
                    height: NodeHeight::zero(),
                    block_id: BlockId::zero(),
                    epoch: Epoch(5),
                })
            })
            .unwrap();
        let anchor = anchor_for(&store, 5, Some(node_group())).expect("the new epoch's genesis");
        assert_eq!(anchor.epoch(), Epoch(4));
    }

    #[test]
    fn an_end_block_from_before_the_previous_epoch_anchors_nothing() {
        let (_dir, store) = store_with_checkpoint(3, node_group());
        assert!(anchor_for(&store, 5, Some(node_group())).is_none());
    }

    /// A node whose shard group changed at the epoch boundary holds the state of other shards than the end block's
    /// root commits.
    #[test]
    fn an_end_block_of_another_shard_group_anchors_nothing() {
        let (_dir, store) = store_with_checkpoint(4, ShardGroup::new(0, 127));
        assert!(anchor_for(&store, 5, Some(node_group())).is_none());
        assert!(
            anchor_for(&store, 5, None).is_none(),
            "a node outside every shard group"
        );
    }

    fn rpc_service(store: RocksDbStateStore<String>) -> ValidatorNodeRpcServiceImpl<RocksDbStateStore<String>> {
        let (tx_request, _) = mpsc::channel(1);
        let (tx_events, _) = tokio::sync::broadcast::channel(1);
        let epoch_manager = EpochManagerHandle::new(
            tx_request,
            tx_events.downgrade(),
            Arc::new(std::sync::atomic::AtomicU64::new(0)),
            tari_epoch_manager::service::CommitteeCache::new(),
        );
        let (consensus_events, _) = tokio::sync::broadcast::channel(1);
        ValidatorNodeRpcServiceImpl::new(
            epoch_manager,
            store,
            MempoolHandle::for_test(),
            ConsensusHandle::for_test(&consensus_events),
            1024,
            10,
        )
    }

    #[tokio::test]
    async fn the_epoch_oracle_config_is_served_as_it_was_given() {
        let dir = tempfile::tempdir().unwrap();
        let store = RocksDbStateStore::<String>::open(dir.path().join("db"), DatabaseOptions::default()).unwrap();
        let request = || Request::new(1.into(), GetEpochOracleConfigRequest {});

        let service = rpc_service(store);
        let unserved = service.get_epoch_oracle_config(request()).await.unwrap().into_message();
        assert!(unserved.config_json.is_empty());

        let service = service.with_epoch_oracle_config_json(Some(Arc::from(r#"{"validators":[]}"#)));
        let served = service.get_epoch_oracle_config(request()).await.unwrap().into_message();
        assert_eq!(served.config_json, r#"{"validators":[]}"#);
    }

    /// Substate responses hold their share of the response byte budget until they are dropped, which the server does
    /// once the peer has taken them, so the bytes of unsent responses a node holds stay within
    /// [`MAX_BUFFERED_RESPONSE_BYTES`] however many sessions its peers open.
    #[tokio::test]
    async fn a_node_holding_its_response_budget_refuses_another_response_until_one_is_sent() {
        let dir = tempfile::tempdir().unwrap();
        let store = RocksDbStateStore::<String>::open(dir.path().join("db"), DatabaseOptions::default()).unwrap();
        let record = template_record(1, 512 * 1024);
        let mut batch = SubstateUpdateBatch::new(Network::LocalNet, Epoch::zero());
        batch.with_transition(Shard::global(), 1).push(SubstateTransition::Up {
            id: record.substate_id().clone(),
            version: SubstateVersion::ZERO,
            substate_or_hash: SubstateValueOrHash::Value(Box::new(record.substate_value().unwrap().clone())),
        });
        store.with_write_tx(|tx| tx.substates_commit_batch(batch)).unwrap();
        let service = rpc_service(store);
        let request = || {
            Request::new(2.into(), GetSubstateRequest {
                substate_requirement: Some(SubstateRequirement::unversioned(record.substate_id().clone()).into()),
                include_proof: false,
            })
        };

        let mut held = Vec::new();
        let refused = loop {
            match service.get_substate(request()).await {
                Ok(response) => held.push(response),
                Err(status) => break status,
            }
            assert!(
                held.len() <= MAX_BUFFERED_RESPONSE_BYTES / (512 * 1024),
                "the budget was never spent"
            );
        };
        assert_eq!(refused.as_status_code(), tari_rpc_framework::RpcStatusCode::Unavailable);
        let held_bytes = held
            .iter()
            .map(|response| response.payload.encoded_len())
            .sum::<usize>();
        assert!(
            held_bytes <= MAX_BUFFERED_RESPONSE_BYTES,
            "{held_bytes} bytes of responses held"
        );

        held.pop();
        service
            .get_substate(request())
            .await
            .expect("a sent response frees its share");
    }

    fn snapshot_request() -> GetShardSnapshotRequest {
        GetShardSnapshotRequest {
            shard: 0,
            state_version: 1,
            after_leaf_key: Vec::new(),
            limit: 1000,
            value_filters: SubstateValueFilterFlags::all().bits(),
        }
    }

    /// A snapshot response holds its permit until it is dropped, which the server does once the peer has taken it, so
    /// a node holds at most [`MAX_STATE_TRANSFER_STREAMS`] unsent pages however many sessions its peers open.
    #[tokio::test]
    async fn a_node_holding_its_most_snapshot_responses_refuses_another_until_one_is_sent() {
        let dir = tempfile::tempdir().unwrap();
        let store = RocksDbStateStore::<String>::open(dir.path().join("db"), DatabaseOptions::default()).unwrap();
        let service = rpc_service(store);

        let mut held = Vec::new();
        for _ in 0..MAX_STATE_TRANSFER_STREAMS {
            held.push(service.shard_snapshot(snapshot_request()).await.unwrap());
        }

        let refused = service
            .shard_snapshot(snapshot_request())
            .await
            .expect_err("a node holding its most snapshot responses served another");
        assert_eq!(refused.as_status_code(), tari_rpc_framework::RpcStatusCode::Unavailable);

        held.pop();
        service
            .shard_snapshot(snapshot_request())
            .await
            .expect("a sent response frees its permit");
    }

    #[tokio::test]
    async fn a_committed_block_proof_response_holds_its_response_budget_until_sent() {
        use tari_consensus_types::ShardGroupAccumulatedData;
        use tari_ootle_common_types::{ExtraData, ProtocolVersion};
        use tari_sidechain::QuorumDecision;
        use tari_template_lib_types::crypto::SchnorrSignatureBytes;

        let dir = tempfile::tempdir().unwrap();
        let store = RocksDbStateStore::<String>::open(dir.path().join("db"), DatabaseOptions::default()).unwrap();
        let zero = Block::zero_block(Network::LocalNet, NUM_PRESHARDS);
        let committed = Block::create(
            Network::LocalNet,
            ProtocolVersion::V0,
            *zero.id(),
            zero.justify().clone(),
            None,
            NodeHeight(1),
            Epoch::zero(),
            zero.shard_group(),
            Default::default(),
            Default::default(),
            Default::default(),
            0,
            SchnorrSignatureBytes::zero(),
            0,
            FixedHash::zero(),
            ShardGroupAccumulatedData::default(),
            ExtraData::new(),
        )
        .unwrap();
        let commit_qc = ProposalCertificate::new(
            committed.header().calculate_hash(),
            *committed.parent(),
            committed.height(),
            committed.epoch(),
            committed.shard_group(),
            ProposalCertificate::genesis_signatures(),
            QuorumDecision::Accept,
        );
        let commit_qc_id = commit_qc.calculate_id();
        store
            .with_write_tx(|tx| {
                zero.insert(tx)?;
                committed.insert(tx)?;
                tx.proposal_certificates_save(zero.justify())?;
                tx.proposal_certificates_save(&commit_qc)?;
                tx.blocks_set_qcs(committed.id(), Some(&commit_qc_id), None)?;
                tx.last_executed_set(&LastExecuted {
                    height: committed.height(),
                    block_id: *committed.id(),
                    epoch: committed.epoch(),
                })
            })
            .unwrap();

        let service = rpc_service(store);
        let total_units = u32::try_from(MAX_BUFFERED_RESPONSE_BYTES / RESPONSE_BUDGET_UNIT_BYTES).unwrap();
        let _most_of_budget = service
            .response_bytes
            .clone()
            .try_acquire_many_owned(total_units - 1)
            .unwrap();
        let request = || {
            Request::new(1.into(), GetCommittedBlockProofRequest {
                leaf_shards: Vec::new(),
            })
        };

        let held = service.get_committed_block_proof(request()).await.unwrap();
        assert_eq!(service.response_bytes.available_permits(), 0);

        let refused = service
            .get_committed_block_proof(request())
            .await
            .expect_err("a node with no remaining response budget served a committed block proof");
        assert_eq!(refused.as_status_code(), tari_rpc_framework::RpcStatusCode::Unavailable);

        drop(held);
        service
            .get_committed_block_proof(request())
            .await
            .expect("dropping the response frees its share of the response budget");
    }

    #[tokio::test]
    async fn get_checkpoints_returns_unavailable_when_consensus_lags_epoch_manager() {
        use tari_epoch_manager::service::EpochManagerRequest;

        let dir = tempfile::tempdir().unwrap();
        let store = RocksDbStateStore::<String>::open(dir.path().join("db"), DatabaseOptions::default()).unwrap();
        let (tx_request, mut rx_request) = mpsc::channel(4);
        let (tx_events, _) = tokio::sync::broadcast::channel(1);
        let epoch_manager = EpochManagerHandle::new(
            tx_request,
            tx_events.downgrade(),
            Arc::new(std::sync::atomic::AtomicU64::new(5)),
            tari_epoch_manager::service::CommitteeCache::new(),
        );
        let responder = tokio::spawn(async move {
            while let Some(req) = rx_request.recv().await {
                if let EpochManagerRequest::IsInitialScanningComplete { reply } = req {
                    let _ = reply.send(Ok(true));
                }
            }
        });

        let (consensus_events, _) = tokio::sync::broadcast::channel(1);
        let service = ValidatorNodeRpcServiceImpl::new(
            epoch_manager,
            store,
            MempoolHandle::for_test(),
            ConsensusHandle::for_test(&consensus_events),
            1024,
            10,
        );

        let err = service
            .get_checkpoints(Request::new(1.into(), GetCheckpointsRequest {
                from_epoch: Some(Epoch(4).into()),
                num_to_return: 10,
                shard_group: None,
            }))
            .await
            .expect_err("lagging consensus must return Unavailable instead of empty checkpoints");
        assert_eq!(err.as_status_code(), tari_rpc_framework::RpcStatusCode::Unavailable);
        responder.abort();
    }
}
