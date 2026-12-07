//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    iter,
    ops::Deref,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, anyhow, bail};
use clap::Args as ClapArgs;
use tari_ootle_common_types::{Epoch, ShardGroup, optional::Optional, shard::Shard};
use tari_ootle_p2p::PeerAddress;
use tari_ootle_storage::{
    ShardScopedTreeStoreReader,
    StateStore,
    StateStoreReadTransaction,
    StateStoreWriteTransaction,
    consensus_models::{EpochCheckpoint, RollbackHistoryEntry},
};
use tari_state_store_rocksdb::{
    DatabaseOptions,
    RocksDbStateStore,
    codecs::ByteColumn,
    column_families::bookkeeping::{CURRENT_SCHEMA_VERSION, DatabaseMigrationVersion},
    writer::RocksDbStateStoreWriteTransaction,
};
use tari_state_tree::{
    JellyfishMerkleTree,
    JmtHashScheme,
    NodeKey,
    SPARSE_MERKLE_PLACEHOLDER_HASH,
    TreeHash,
    Version,
    jmt_hash_scheme,
};

use crate::{
    audit::AuditWriter,
    audit_writer::{AuditCounters, write_block_plan, write_footer, write_header, write_substate_plan},
    storage::{
        BlocksAfterEpochRow,
        SubstateRewindPlanRow,
        rollback_delete_after_epoch,
        rollback_history_insert,
        rollback_plan_collect_blocks,
        rollback_plan_collect_substates,
    },
};

#[derive(Debug, ClapArgs)]
pub struct Args {
    /// Path to the validator's RocksDB state-db directory. Must be writable and not
    /// held by a running validator (RocksDB's LOCK file enforces this).
    #[clap(long)]
    state_db: PathBuf,

    /// Epoch to roll back to. The validator must have a local `EpochCheckpoint` at this
    /// epoch — you can only roll back to a checkpoint the node already holds.
    #[clap(long)]
    target_epoch: u64,

    /// Narrow down the checkpoint lookup when a validator participated in multiple shard
    /// groups at `target_epoch`. Format: `start:end_inclusive`, e.g. `0:63`.
    #[clap(long, parse(try_from_str = parse_shard_group))]
    shard_group: Option<ShardGroup>,

    /// Where to write the audit file. Defaults to
    /// `./rollback-audit-<target_epoch>-<unix_secs>.bin` in the current working directory.
    #[clap(long)]
    audit_out: Option<PathBuf>,

    /// Generate the audit file without mutating the state store.
    #[clap(long)]
    dry_run: bool,
}

fn parse_shard_group(s: &str) -> Result<ShardGroup, String> {
    let (start_s, end_s) = s
        .split_once(':')
        .ok_or_else(|| format!("expected `start:end_inclusive`, got {s:?}"))?;
    let start: u32 = start_s.parse().map_err(|_| "invalid shard_group start".to_string())?;
    let end: u32 = end_s.parse().map_err(|_| "invalid shard_group end".to_string())?;
    ShardGroup::new_checked(Shard::from_u32(start), Shard::from_u32(end))
        .ok_or_else(|| format!("invalid shard_group: {start}:{end}"))
}

pub fn run(args: Args) -> anyhow::Result<()> {
    run_with_options(ApplyOptions {
        state_db: args.state_db,
        target_epoch: args.target_epoch,
        shard_group: args.shard_group,
        audit_out: args.audit_out,
        dry_run: args.dry_run,
    })
    .map(|_| ())
}

/// Structured counterpart to [`Args`] for non-CLI callers (integration tests, runbook
/// automation). Prefer this over synthesising [`Args`] by hand.
#[derive(Debug, Clone)]
pub struct ApplyOptions {
    pub state_db: PathBuf,
    pub target_epoch: u64,
    pub shard_group: Option<ShardGroup>,
    pub audit_out: Option<PathBuf>,
    pub dry_run: bool,
}

/// Outcome returned by [`run_with_options`], suitable for assertions in tests.
#[derive(Debug, Clone)]
pub struct ApplyOutcome {
    pub audit_path: PathBuf,
    pub target_epoch: Epoch,
    pub shard_group: ShardGroup,
    pub substates_removed: u64,
    pub substates_rewound: u64,
    pub substate_transitions: u64,
    pub transactions_unfinalised: u64,
    pub blocks_deleted: u64,
    pub dry_run: bool,
}

/// Refuses to operate on a database whose schema version is not the one this build encodes.
///
/// The rollback primitives write through the current key encodings, which match only a database at this version: a
/// cascade through them silently misses rows stored under any other encoding.
fn check_schema_version(store: &RocksDbStateStore<PeerAddress>) -> anyhow::Result<()> {
    let version = store.with_read_tx(|tx| -> anyhow::Result<_> {
        let version = tx
            .db()
            .cf(DatabaseMigrationVersion)?
            .get(&ByteColumn, "check_schema_version")
            .optional()?;
        Ok(version)
    })?;

    let Some(version) = version else {
        bail!(
            "State db has no schema version recorded, so it has never been bootstrapped by a validator. There is \
             nothing to roll back."
        );
    };
    match version.cmp(&CURRENT_SCHEMA_VERSION) {
        std::cmp::Ordering::Equal => Ok(()),
        std::cmp::Ordering::Less => bail!(
            "State db is at schema version {version}, which is older than the {CURRENT_SCHEMA_VERSION} this tool \
             writes. Start a validator from this release on it once to migrate it, then roll back. If the validator \
             refuses it, delete the validator's data directory and resync instead of rolling back."
        ),
        std::cmp::Ordering::Greater => bail!(
            "State db is at schema version {version}, which is newer than the {CURRENT_SCHEMA_VERSION} this tool \
             understands. Use a rollback tool built from the release that wrote it, or if that release is \
             incompatible with this network, delete the validator's data directory and resync."
        ),
    }
}

/// Run the rollback flow with explicit options. Returns a summary of what the audit
/// footer recorded so callers can assert on impact.
pub fn run_with_options(opts: ApplyOptions) -> anyhow::Result<ApplyOutcome> {
    let target_epoch = Epoch(opts.target_epoch);
    let now_unix = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let audit_path = opts
        .audit_out
        .clone()
        .unwrap_or_else(|| PathBuf::from(format!("./rollback-audit-{}-{}.bin", opts.target_epoch, now_unix)));

    // Open exclusive regardless of dry-run. The tool must refuse to run against a live
    // validator either way — a dry-run against a process that then commits a block
    // after we snapshot would produce a stale audit.
    let store: RocksDbStateStore<PeerAddress> = RocksDbStateStore::open(&opts.state_db, DatabaseOptions::default())
        .with_context(|| format!("opening state db at {:?}", opts.state_db))?;

    check_schema_version(&store)?;

    // Resolve the checkpoint for target_epoch.
    let (checkpoint, shard_group) = locate_checkpoint(&store, target_epoch, opts.shard_group)?;
    let pre_rollback_tip = tip_epoch_and_block(&store)?;

    let scheme = jmt_hash_scheme(
        checkpoint
            .protocol_version()
            .with_context(|| format!("invalid protocol version on checkpoint at epoch {}", target_epoch.0))?,
    );

    let shard_targets: Vec<(Shard, Version, TreeHash)> = iter::once(Shard::global())
        .chain(shard_group.shard_iter())
        .map(|shard| {
            (
                shard,
                checkpoint.get_shard_state_version(shard),
                checkpoint.get_shard_root(shard),
            )
        })
        .collect();
    let state_versions: Vec<(Shard, u64)> = shard_targets
        .iter()
        .map(|(shard, version, _)| (*shard, *version))
        .collect();

    // Read-only audit generation.
    let substate_rows = store.with_read_tx(|tx| -> anyhow::Result<_> {
        let mut rows = Vec::new();
        for (shard, version) in &state_versions {
            let mut per_shard = rollback_plan_collect_substates(tx, *shard, *version)?;
            rows.append(&mut per_shard);
        }
        Ok(rows)
    })?;
    let block_rows = store.with_read_tx(|tx| rollback_plan_collect_blocks(tx, target_epoch))?;

    // Applying the rollback is the preflight: `rewind_shard` refuses a target whose restored substates have lost their
    // values, and that must fail before an audit file exists on disk.
    let history = (!opts.dry_run).then(|| RollbackHistoryEntry {
        target_epoch,
        shard_group,
        applied_at_unix_secs: now_unix,
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        audit_file_basename: audit_path
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or("")
            .to_string(),
    });
    let mut tx = store.create_write_tx()?;
    if let Err(err) = stage_rollback(&mut tx, &shard_targets, scheme, target_epoch, history.as_ref()) {
        return Err(rollback_after_error(&mut tx, err));
    }
    if opts.dry_run {
        tx.rollback().context("rolling back dry-run write transaction")?;
    }

    let audit = write_audit_file(
        &audit_path,
        target_epoch,
        shard_group,
        pre_rollback_tip,
        state_versions,
        now_unix,
        opts.dry_run,
        &substate_rows,
        &block_rows,
    );
    let footer_snapshot = match audit {
        Ok(snapshot) => snapshot,
        Err(err) if opts.dry_run => return Err(err),
        Err(err) => return Err(rollback_after_error(&mut tx, err)),
    };

    println!("Audit file written: {}", audit_path.display());
    println!(
        "  substates_removed:        {}\n  substates_rewound:        {}\n  substate_transitions:     {}\n  \
         transactions_unfinalised: {}\n  blocks_deleted:           {}",
        footer_snapshot.substates_removed,
        footer_snapshot.substates_rewound,
        footer_snapshot.substate_transitions,
        footer_snapshot.transactions_unfinalised,
        footer_snapshot.blocks_deleted,
    );

    let outcome = ApplyOutcome {
        audit_path: audit_path.clone(),
        target_epoch,
        shard_group,
        substates_removed: footer_snapshot.substates_removed,
        substates_rewound: footer_snapshot.substates_rewound,
        substate_transitions: footer_snapshot.substate_transitions,
        transactions_unfinalised: footer_snapshot.transactions_unfinalised,
        blocks_deleted: footer_snapshot.blocks_deleted,
        dry_run: opts.dry_run,
    };

    if opts.dry_run {
        println!("Dry-run: state store not modified.");
        return Ok(outcome);
    }

    if let Err(err) = tx.commit().context("committing rollback write transaction") {
        if let Err(remove_err) = std::fs::remove_file(&audit_path) {
            return Err(err.context(format!(
                "failed to remove audit file at {} after commit failure: {remove_err}",
                audit_path.display()
            )));
        }
        return Err(err);
    }

    println!("Rollback applied successfully.");
    Ok(outcome)
}

/// Stages the rollback in `tx`: rewinds every shard in `shard_targets`, then, when `history` is given, deletes the
/// blocks after `target_epoch` and records `history`.
fn stage_rollback(
    tx: &mut RocksDbStateStoreWriteTransaction<'_, PeerAddress>,
    shard_targets: &[(Shard, Version, TreeHash)],
    scheme: JmtHashScheme,
    target_epoch: Epoch,
    history: Option<&RollbackHistoryEntry>,
) -> anyhow::Result<()> {
    for &(shard, version, expected_root) in shard_targets {
        rewind_shard(tx, shard, version, expected_root, scheme)?;
    }
    if let Some(history) = history {
        rollback_delete_after_epoch(tx, target_epoch).context("rollback_delete_after_epoch")?;
        rollback_history_insert(tx, history).context("rollback_history_insert")?;
    }
    Ok(())
}

/// Rolls back `tx` after `err` aborted the rollback, returning `err` with any rollback failure attached.
fn rollback_after_error(
    tx: &mut RocksDbStateStoreWriteTransaction<'_, PeerAddress>,
    err: anyhow::Error,
) -> anyhow::Error {
    match tx.rollback() {
        Ok(()) => err,
        Err(rollback_err) => err.context(format!(
            "rolling back the write transaction also failed: {rollback_err}"
        )),
    }
}

/// Writes the audit file for a rollback plan to `audit_path` and returns the counters its footer records.
fn write_audit_file(
    audit_path: &Path,
    target_epoch: Epoch,
    shard_group: ShardGroup,
    pre_rollback_tip: Option<(Epoch, tari_consensus_types::BlockId)>,
    state_versions: Vec<(Shard, u64)>,
    now_unix: u64,
    dry_run: bool,
    substate_rows: &[SubstateRewindPlanRow],
    block_rows: &[BlocksAfterEpochRow],
) -> anyhow::Result<AuditCounters> {
    let audit_file =
        std::fs::File::create(audit_path).with_context(|| format!("creating audit file at {:?}", audit_path))?;
    let mut writer = AuditWriter::new(std::io::BufWriter::new(audit_file))?;

    write_header(
        &mut writer,
        target_epoch,
        shard_group,
        pre_rollback_tip,
        state_versions,
        env!("CARGO_PKG_VERSION"),
        now_unix,
        dry_run,
    )?;

    let mut counters = AuditCounters::default();
    write_substate_plan(&mut writer, &mut counters, substate_rows)?;
    write_block_plan(&mut writer, &mut counters, block_rows)?;
    let footer_snapshot = clone_counters(&counters);
    write_footer(&mut writer, counters)?;
    writer.finish()?;
    Ok(footer_snapshot)
}

/// Rewinds `shard`'s state tree and substates to `version`.
///
/// A rewind is refused if `StateTreeGc` has pruned JMT nodes required by `version` (so the surviving tree no longer
/// exists, has missing nodes, or does not match `expected_root`) or if epoch GC has pruned a restored substate's value.
fn rewind_shard<TTx>(
    tx: &mut TTx,
    shard: Shard,
    version: Version,
    expected_root: TreeHash,
    scheme: JmtHashScheme,
) -> anyhow::Result<()>
where
    TTx: StateStoreWriteTransaction + Deref,
    TTx::Target: StateStoreReadTransaction,
{
    tx.state_tree_truncate_to_version(shard, version)
        .with_context(|| format!("state_tree_truncate_to_version(shard={shard}, version={version})"))?;
    verify_shard_state_tree(&**tx, shard, version, expected_root, scheme)?;
    tx.substates_rewind_to_state_version(shard, version)
        .with_context(|| format!("substates_rewind_to_state_version(shard={shard}, version={version})"))?;
    if let Some((address, created_at)) = tx
        .state_sync_missing_values_get_earliest(shard, 0)
        .with_context(|| format!("state_sync_missing_values_get_earliest(shard={shard})"))?
    {
        bail!(
            "rolling {shard} back to v{version} leaves the substate at {address} (created at v{created_at}) up \
             without its value, which epoch GC has pruned; roll back to a later epoch"
        );
    }
    Ok(())
}

/// Verifies that `shard`'s truncated state tree at `version` has its root and every referenced node intact and matches
/// `expected_root` from the target checkpoint.
fn verify_shard_state_tree<TTx: StateStoreReadTransaction>(
    tx: &TTx,
    shard: Shard,
    version: Version,
    expected_root: TreeHash,
    scheme: JmtHashScheme,
) -> anyhow::Result<()> {
    let latest_version = tx
        .state_tree_versions_get_latest(shard)
        .with_context(|| format!("state_tree_versions_get_latest(shard={shard})"))?;
    let Some(latest) = latest_version else {
        if expected_root != SPARSE_MERKLE_PLACEHOLDER_HASH {
            bail!(
                "rolling {shard} back to v{version} leaves no surviving state tree (expected root {expected_root}); \
                 its JMT nodes have been pruned by state tree GC; roll back to a later pinned epoch or resync"
            );
        }
        return Ok(());
    };
    if latest != version {
        bail!(
            "rolling {shard} back to v{version} left state tree at v{latest} instead of v{version}; the target \
             version's JMT nodes have been pruned by state tree GC; roll back to a later pinned epoch or resync"
        );
    }
    let scoped_store = ShardScopedTreeStoreReader::new(tx, shard);
    let jmt = JellyfishMerkleTree::new(&scoped_store, scheme);
    let actual_root = jmt.get_root_hash(version).with_context(|| {
        format!(
            "state tree root for {shard} at v{version} is missing or unreadable (pruned by state tree GC); roll back \
             to a later pinned epoch or resync"
        )
    })?;
    if actual_root != expected_root {
        bail!(
            "state tree root mismatch for {shard} at v{version}: got {actual_root}, expected {expected_root} from \
             checkpoint"
        );
    }
    jmt.get_all_nodes_referenced(NodeKey::new_empty_path(version))
        .with_context(|| {
            format!(
                "state tree for {shard} at v{version} has missing or inconsistent nodes (pruned by state tree GC); \
                 roll back to a later pinned epoch or resync"
            )
        })?;
    Ok(())
}

fn locate_checkpoint(
    store: &RocksDbStateStore<PeerAddress>,
    target_epoch: Epoch,
    requested_shard_group: Option<ShardGroup>,
) -> anyhow::Result<(EpochCheckpoint, ShardGroup)> {
    if let Some(sg) = requested_shard_group {
        let ck = store.with_read_tx(|tx| tx.epoch_checkpoint_get_by_shard_group(target_epoch, sg))?;
        let ck_sg = ck
            .checked_shard_group()
            .map_err(|e| anyhow!("checkpoint at epoch {} has an invalid shard group: {e}", target_epoch.0))?;
        if ck_sg != sg {
            bail!(
                "checkpoint at epoch {} has shard group {ck_sg}, expected requested shard group {sg}",
                target_epoch.0
            );
        }
        return Ok((ck, sg));
    }
    // Caller didn't specify. Enumerate up to a small cap and filter to the target epoch.
    // A single validator's DB should hold at most 1–2 checkpoints per epoch (one per shard
    // group it participated in); 32 is a generous upper bound.
    let candidates = store.with_read_tx(|tx| tx.epoch_checkpoint_get_all_from_epoch(target_epoch, 32))?;
    let at_target: Vec<EpochCheckpoint> = candidates.into_iter().filter(|c| c.epoch() == target_epoch).collect();
    match at_target.as_slice() {
        [] => Err(anyhow!(
            "no local checkpoint at epoch {} — cannot roll back to an epoch this validator did not participate in",
            target_epoch.0
        )),
        [only] => {
            let sg = only
                .checked_shard_group()
                .map_err(|e| anyhow!("checkpoint at epoch {} has an invalid shard group: {e}", target_epoch.0))?;
            Ok((only.clone(), sg))
        },
        many => {
            let groups: Vec<String> = many
                .iter()
                .filter_map(|c| c.checked_shard_group().ok())
                .map(|sg| format!("{}:{}", sg.start().as_u32(), sg.end().as_u32()))
                .collect();
            bail!(
                "multiple checkpoints at epoch {} found for shard groups [{}]; pass --shard-group START:END to \
                 disambiguate",
                target_epoch.0,
                groups.join(", ")
            )
        },
    }
}

fn tip_epoch_and_block(
    store: &RocksDbStateStore<PeerAddress>,
) -> anyhow::Result<Option<(Epoch, tari_consensus_types::BlockId)>> {
    // Best-effort: the last stored epoch checkpoint gives us the most recent complete
    // epoch. Block-id fidelity on the tip isn't important for the audit — the trail is
    // what matters — so we use the checkpoint's computed block id.
    let Some(last) = store.with_read_tx(|tx| tx.epoch_checkpoint_get_last()).ok() else {
        return Ok(None);
    };
    let header = last.header();
    let block_id = tari_consensus_types::BlockId::from(header.calculate_block_id());
    Ok(Some((Epoch(header.epoch), block_id)))
}

fn clone_counters(c: &AuditCounters) -> AuditCounters {
    AuditCounters {
        substates_removed: c.substates_removed,
        substates_rewound: c.substates_rewound,
        substate_transitions: c.substate_transitions,
        transactions_unfinalised: c.transactions_unfinalised,
        blocks_deleted: c.blocks_deleted,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    use tari_engine_types::{SubstateVersion, substate::SubstateId};
    use tari_ootle_common_types::VersionedSubstateId;
    use tari_ootle_storage::{
        ShardScopedTreeStoreWriter,
        consensus_models::{
            BlockHeaderMetadata,
            EndOfEpochCommand,
            SubstateCreated,
            SubstateDestroyed,
            SubstateRecord,
            TreeRootSummary,
        },
    };
    use tari_state_store_rocksdb::column_families::{
        state_transition::{
            StateTransitionCf,
            StateTransitionModelDataV1,
            StateTransitionRecordData,
            StateTransitionType,
        },
        state_tree::StateTreeCf,
        substate::SubstateCf,
    };
    use tari_state_tree::{
        SpreadPrefixStateTree,
        SubstateTreeChange,
        TransitionAccumulator,
        compute_proof_for_hashes,
    };
    use tari_template_lib_types::{ComponentAddress, Hash32, ObjectKey};

    use super::*;

    struct TempTestDir(PathBuf);

    impl TempTestDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "tari_validator_rollback_apply_{label}_{}_{id}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            drop(std::fs::remove_dir_all(&self.0));
        }
    }

    fn test_checkpoint(epoch: Epoch, shard: Shard, state_version: Version) -> EpochCheckpoint {
        test_checkpoint_with_root(epoch, shard, state_version, SPARSE_MERKLE_PLACEHOLDER_HASH)
    }

    fn test_checkpoint_with_root(
        epoch: Epoch,
        shard: Shard,
        state_version: Version,
        root_hash: TreeHash,
    ) -> EpochCheckpoint {
        let zeros = "0000000000000000000000000000000000000000000000000000000000000000";
        let key = TreeHash::new([1; 32]);
        let (_, inclusion_proof) = compute_proof_for_hashes([key].into_iter(), key).unwrap();
        let proof = serde_json::from_value(serde_json::json!({
            "V1": {
                "command": EndOfEpochCommand::new(Default::default()),
                "commit_proof": {
                    "header": {
                        "network": 0,
                        "protocol_version": 0,
                        "parent_id": zeros,
                        "justify_id": zeros,
                        "height": 0,
                        "epoch": epoch.as_u64(),
                        "epoch_hash": zeros,
                        "shard_group": {
                            "start": shard.as_u32(),
                            "end_inclusive": shard.as_u32(),
                        },
                        "proposed_by": zeros,
                        "state_merkle_root": zeros,
                        "command_merkle_root": zeros,
                        "transaction_merkle_root": zeros,
                        "signature": {
                            "public_nonce": zeros,
                            "signature": zeros,
                        },
                        "accumulated_data": {
                            "total_exhaust_burn": 0,
                        },
                        "metadata_hash": zeros,
                    },
                    "proof_elements": [],
                },
                "inclusion_proof": inclusion_proof,
            }
        }))
        .unwrap();
        EpochCheckpoint::new(
            proof,
            [(shard, TreeRootSummary {
                root_hash,
                state_version,
                transition_acc: TransitionAccumulator::zero(),
            })]
            .into_iter()
            .collect(),
            BlockHeaderMetadata {
                total_leader_fee: 0,
                timestamp: 0,
                extra_data: Default::default(),
                timeout_certificate_id: None,
                is_dummy: false,
            },
        )
    }

    fn pruned_substate_record(seed: u8, shard: Shard, created_at: Version, destroyed_at: Version) -> SubstateRecord {
        let substate_id =
            SubstateId::Component(ComponentAddress::new(ObjectKey::from_array([seed; ObjectKey::LENGTH])));
        SubstateRecord {
            substate_id,
            version: SubstateVersion::ZERO,
            substate_value: None,
            state_hash: Hash32::from_array([seed; Hash32::LENGTH]),
            created: SubstateCreated {
                at_epoch: Epoch(1),
                in_shard: shard,
                at_state_version: created_at,
            },
            destroyed: Some(SubstateDestroyed {
                at_epoch: Epoch(2),
                at_state_version: destroyed_at,
            }),
        }
    }

    #[test]
    fn parse_shard_group_validates_bounds() {
        let sg = parse_shard_group("1:64").unwrap();
        assert_eq!(sg.start(), Shard::from_u32(1));
        assert_eq!(sg.end(), Shard::from_u32(64));
        assert!(parse_shard_group("1-64").is_err());
        assert!(parse_shard_group("64:1").is_err());
    }

    #[test]
    fn run_with_options_rejects_pruned_substate_before_creating_audit_file() {
        let tmp = TempTestDir::new("pruned_substate");
        let db_path = tmp.0.join("db");
        let shard = Shard::from_u32(1);
        let record = pruned_substate_record(7, shard, 2, 3);
        let address = record.to_substate_address();

        {
            let store: RocksDbStateStore<PeerAddress> =
                RocksDbStateStore::open(&db_path, DatabaseOptions::default()).unwrap();
            store
                .with_write_tx(|tx| -> anyhow::Result<()> {
                    tx.epoch_checkpoint_save(&test_checkpoint(Epoch(0), shard, 1))?;
                    tx.epoch_checkpoint_save(&test_checkpoint(Epoch(1), shard, 2))?;
                    let db = tx.db();
                    let migration_cf = db.cf(DatabaseMigrationVersion)?;
                    migration_cf.put(&ByteColumn, &CURRENT_SCHEMA_VERSION, "test")?;
                    db.cf(SubstateCf)?.put(&address, &record, "test")?;
                    db.cf(StateTransitionCf)?.put(
                        &(shard, 2),
                        &StateTransitionModelDataV1 {
                            epoch: Epoch(1),
                            transitions: vec![StateTransitionRecordData {
                                substate_address: address,
                                transition: StateTransitionType::Up,
                            }],
                            state_version: 2,
                            transition_acc: TransitionAccumulator::zero(),
                        },
                        "test",
                    )?;
                    db.cf(StateTransitionCf)?.put(
                        &(shard, 3),
                        &StateTransitionModelDataV1 {
                            epoch: Epoch(2),
                            transitions: vec![StateTransitionRecordData {
                                substate_address: address,
                                transition: StateTransitionType::Down,
                            }],
                            state_version: 3,
                            transition_acc: TransitionAccumulator::zero(),
                        },
                        "test",
                    )?;
                    Ok(())
                })
                .unwrap();
        }

        for (label, dry_run) in [("dry_run", true), ("live", false)] {
            let audit_out = tmp.0.join(format!("audit_{label}.bin"));
            let err = run_with_options(ApplyOptions {
                state_db: db_path.clone(),
                target_epoch: 1,
                shard_group: None,
                audit_out: Some(audit_out.clone()),
                dry_run,
            })
            .unwrap_err();
            let msg = err.to_string();
            assert!(
                msg.contains("without its value, which epoch GC has pruned"),
                "unexpected error ({label}): {msg}"
            );
            assert!(
                !audit_out.exists(),
                "audit file must not be created when preflight rejects rollback ({label})"
            );
        }

        let ok_audit = tmp.0.join("audit_epoch0.bin");
        let outcome = run_with_options(ApplyOptions {
            state_db: db_path,
            target_epoch: 0,
            shard_group: None,
            audit_out: Some(ok_audit.clone()),
            dry_run: true,
        })
        .unwrap();
        assert_eq!(outcome.substates_removed, 1);
        assert!(ok_audit.exists());
    }

    fn up_change(seed: u8) -> SubstateTreeChange {
        let substate_id =
            SubstateId::Component(ComponentAddress::new(ObjectKey::from_array([seed; ObjectKey::LENGTH])));
        SubstateTreeChange::Up {
            id: VersionedSubstateId::new(substate_id, SubstateVersion::ZERO),
            value_hash: Hash32::from_array([seed; Hash32::LENGTH]),
        }
    }

    fn seed_two_version_state_tree(db_path: &Path, shard: Shard) -> (TreeHash, TreeHash) {
        let store: RocksDbStateStore<PeerAddress> =
            RocksDbStateStore::open(db_path, DatabaseOptions::default()).unwrap();
        store
            .with_write_tx(|tx| -> anyhow::Result<(TreeHash, TreeHash)> {
                tx.db()
                    .cf(DatabaseMigrationVersion)?
                    .put(&ByteColumn, &CURRENT_SCHEMA_VERSION, "test")?;

                let v1_root = {
                    let mut writer = ShardScopedTreeStoreWriter::new(tx, shard);
                    let root = SpreadPrefixStateTree::new(&mut writer)
                        .batch_put_substate_changes(None, 1, [up_change(1), up_change(2)])?;
                    writer.set_state_version(1)?;
                    root
                };
                let v2_root = {
                    let mut writer = ShardScopedTreeStoreWriter::new(tx, shard);
                    let root = SpreadPrefixStateTree::new(&mut writer)
                        .batch_put_substate_changes(Some(1), 2, [up_change(3)])?;
                    writer.set_state_version(2)?;
                    root
                };

                tx.epoch_checkpoint_save(&test_checkpoint_with_root(Epoch(1), shard, 1, v1_root))?;
                tx.epoch_checkpoint_save(&test_checkpoint_with_root(Epoch(2), shard, 2, v2_root))?;
                Ok((v1_root, v2_root))
            })
            .unwrap()
    }

    #[test]
    fn run_with_options_rejects_pruned_state_tree_before_creating_audit_file() {
        let tmp = TempTestDir::new("pruned_state_tree");
        let db_path = tmp.0.join("db");
        let shard = Shard::from_u32(1);
        seed_two_version_state_tree(&db_path, shard);

        // Case 1: target root survives, but a child node referenced by v1 is pruned.
        {
            let store: RocksDbStateStore<PeerAddress> =
                RocksDbStateStore::open(&db_path, DatabaseOptions::default()).unwrap();
            let child_key = store
                .with_read_tx(|tx| -> anyhow::Result<NodeKey> {
                    let reader = ShardScopedTreeStoreReader::new(tx, shard);
                    let jmt = JellyfishMerkleTree::new(&reader, JmtHashScheme::V1);
                    let nodes = jmt.get_all_nodes_referenced(NodeKey::new_empty_path(1))?;
                    let child = nodes
                        .into_iter()
                        .find(|k| !k.nibble_path().is_empty())
                        .expect("2-leaf JMT must contain non-root child nodes");
                    Ok(child)
                })
                .unwrap();
            store
                .with_write_tx(|tx| -> anyhow::Result<()> {
                    tx.db().cf(StateTreeCf)?.delete(&(shard, child_key), "test")?;
                    Ok(())
                })
                .unwrap();
        }

        for (label, dry_run) in [("child_dry_run", true), ("child_live", false)] {
            let audit_out = tmp.0.join(format!("audit_{label}.bin"));
            let err = run_with_options(ApplyOptions {
                state_db: db_path.clone(),
                target_epoch: 1,
                shard_group: None,
                audit_out: Some(audit_out.clone()),
                dry_run,
            })
            .unwrap_err();
            assert!(
                err.to_string().contains("pruned by state tree GC"),
                "unexpected error ({label}): {err}"
            );
            assert!(!audit_out.exists(), "audit file must not be created ({label})");
        }

        // Case 2: target root itself is pruned.
        {
            let store: RocksDbStateStore<PeerAddress> =
                RocksDbStateStore::open(&db_path, DatabaseOptions::default()).unwrap();
            store
                .with_write_tx(|tx| -> anyhow::Result<()> {
                    tx.db()
                        .cf(StateTreeCf)?
                        .delete(&(shard, NodeKey::new_empty_path(1)), "test")?;
                    Ok(())
                })
                .unwrap();
        }

        for (label, dry_run) in [("root_dry_run", true), ("root_live", false)] {
            let audit_out = tmp.0.join(format!("audit_{label}.bin"));
            let err = run_with_options(ApplyOptions {
                state_db: db_path.clone(),
                target_epoch: 1,
                shard_group: None,
                audit_out: Some(audit_out.clone()),
                dry_run,
            })
            .unwrap_err();
            assert!(
                err.to_string().contains("pruned by state tree GC"),
                "unexpected error ({label}): {err}"
            );
            assert!(!audit_out.exists(), "audit file must not be created ({label})");
        }

        // Rejected rollbacks must leave the store untouched at v2.
        let store: RocksDbStateStore<PeerAddress> =
            RocksDbStateStore::open(&db_path, DatabaseOptions::default()).unwrap();
        let latest = store
            .with_read_tx(|tx| tx.state_tree_versions_get_latest(shard))
            .unwrap();
        assert_eq!(latest, Some(2));
    }

    #[test]
    fn run_with_options_succeeds_when_target_state_tree_is_intact() {
        let tmp = TempTestDir::new("intact_state_tree");
        let db_path = tmp.0.join("db");
        let shard = Shard::from_u32(1);
        let (v1_root, _) = seed_two_version_state_tree(&db_path, shard);

        let audit_out = tmp.0.join("audit_intact.bin");
        let outcome = run_with_options(ApplyOptions {
            state_db: db_path.clone(),
            target_epoch: 1,
            shard_group: None,
            audit_out: Some(audit_out.clone()),
            dry_run: false,
        })
        .unwrap();
        assert_eq!(outcome.target_epoch, Epoch(1));
        assert!(audit_out.exists());

        let store: RocksDbStateStore<PeerAddress> =
            RocksDbStateStore::open(&db_path, DatabaseOptions::default()).unwrap();
        store
            .with_read_tx(|tx| -> anyhow::Result<()> {
                assert_eq!(tx.state_tree_versions_get_latest(shard)?, Some(1));
                let reader = ShardScopedTreeStoreReader::new(tx, shard);
                let jmt = JellyfishMerkleTree::new(&reader, JmtHashScheme::V1);
                assert_eq!(jmt.get_root_hash(1)?, v1_root);
                Ok(())
            })
            .unwrap();
    }
}
