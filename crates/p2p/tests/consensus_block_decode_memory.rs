//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! Heap and work spent converting a peer-supplied block, which happens before the sender is known to be a validator.

mod support;

use std::sync::atomic::Ordering;

use prost::Message;
use support::{OUTSTANDING, PEAK, SERIAL};
use tari_consensus::messages::HotstuffMessage;
use tari_consensus_types::{BlockId, ProposalCertificate, ShardGroupAccumulatedData};
use tari_ootle_common_types::{Epoch, ExtraData, NodeHeight, NumPreshards, ProtocolVersion, ShardGroup};
use tari_ootle_p2p::proto;
use tari_ootle_storage::consensus_models::{Block, BlockCommands, MAX_COMMANDS_PER_BLOCK};
use tari_ootle_transaction::Network;
use tari_sidechain::FixedHash;
use tari_template_lib::types::crypto::SchnorrSignatureBytes;

/// A proposal whose block carries `num_commands` `LocalOnly` commands. Their transaction ids are chosen in pairs that
/// agree on all but the first two and the last bytes, which is the shape that puts the most nodes in a tree keyed by
/// transaction id.
fn proposal_with_shared_prefix_commands(num_commands: usize) -> proto::consensus::HotStuffMessage {
    let shard_group = ShardGroup::all_shards(NumPreshards::P64);
    let block = Block::create(
        Network::LocalNet,
        ProtocolVersion::V0,
        BlockId::zero(),
        ProposalCertificate::genesis(Epoch(1), shard_group),
        None,
        NodeHeight(2),
        Epoch(1),
        shard_group,
        Default::default(),
        BlockCommands::empty(),
        FixedHash::zero(),
        0,
        SchnorrSignatureBytes::zero(),
        1234,
        FixedHash::zero(),
        ShardGroupAccumulatedData::default(),
        ExtraData::new(),
    )
    .unwrap();
    let mut block = proto::consensus::Block::from(&block);
    block.commands = (0..num_commands)
        .map(|i| {
            let mut id = vec![0u8; 32];
            id[..2].copy_from_slice(&u16::try_from(i / 2).unwrap().to_be_bytes());
            id[31] = u8::try_from(i % 2).unwrap();
            proto::consensus::Command {
                command: Some(proto::consensus::command::Command::LocalOnly(
                    proto::consensus::LocalOnlyAtom {
                        id,
                        decision: Some(proto::consensus::Decision {
                            decision: Some(proto::consensus::decision::Decision::Commit(true)),
                        }),
                        fee: 0,
                        leader_fee: None,
                    },
                )),
            }
        })
        .collect();

    proto::consensus::HotStuffMessage {
        message: Some(proto::consensus::hot_stuff_message::Message::Proposal(
            proto::consensus::ProposalMessage {
                block: Some(block),
                foreign_proposals: vec![],
            },
        )),
    }
}

/// Converts the encoded `message` as the validator's decoder does, returning the result and the most heap taken at
/// once beyond the encoded bytes.
fn convert(encoded: &[u8]) -> (Result<HotstuffMessage, anyhow::Error>, usize) {
    let baseline = OUTSTANDING.load(Ordering::Relaxed);
    PEAK.store(baseline, Ordering::Relaxed);
    let result = proto::consensus::HotStuffMessage::decode(encoded)
        .map_err(anyhow::Error::from)
        .and_then(HotstuffMessage::try_from);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(baseline);
    (result, peak)
}

#[test]
fn a_block_over_the_command_limit_is_refused() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let encoded = proposal_with_shared_prefix_commands(MAX_COMMANDS_PER_BLOCK + 1).encode_to_vec();

    let (result, peak) = convert(&encoded);

    let err = result.unwrap_err();
    assert!(err.to_string().contains("at most"), "{err}");
    assert!(
        peak <= 16 * encoded.len(),
        "refusing a {} byte block took {peak} bytes of heap",
        encoded.len()
    );
}

#[test]
fn a_block_at_the_command_limit_converts_within_a_small_multiple_of_its_size() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let encoded = proposal_with_shared_prefix_commands(MAX_COMMANDS_PER_BLOCK).encode_to_vec();

    let (result, peak) = convert(&encoded);

    result.unwrap();
    assert!(
        peak <= 32 * encoded.len(),
        "converting a {} byte block took {peak} bytes of heap",
        encoded.len()
    );
}
