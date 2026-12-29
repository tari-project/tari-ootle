//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! A real epoch manager for tests, whose epochs' validator sets the test scripts.

use std::{num::NonZeroU32, sync::Arc};

use diesel::{Connection, SqliteConnection};
use ootle_network::Network;
use tari_epoch_manager::{
    EpochManagerReader,
    epoch_event_oracle::{EpochEvent, EpochEventOracle, ValidatorNodeChange},
    service::{EpochManagerConfig, EpochManagerHandle, spawn_service},
    traits::EpochManagerSpec,
};
use tari_ootle_common_types::{
    Epoch,
    NumPreshards,
    SubstateAddress,
    ValidatorSetHash,
    VotePower,
    diagnostics::NoopSink,
};
use tari_ootle_p2p::PeerAddress;
use tari_ootle_storage::global::GlobalDb;
use tari_ootle_storage_sqlite::global::SqliteGlobalDbAdapter;
use tari_shutdown::Shutdown;
use tari_sidechain::FixedHash;
use tari_template_lib_types::crypto::RistrettoPublicKeyBytes;
use tokio::sync::mpsc;

struct ScriptedOracle(mpsc::UnboundedReceiver<EpochEvent>);

impl EpochEventOracle for ScriptedOracle {
    async fn next_epoch_event(&mut self) -> Option<EpochEvent> {
        self.0.recv().await
    }
}

struct TestSpec;

impl EpochManagerSpec for TestSpec {
    type Addr = PeerAddress;
    type EpochEventOracle = ScriptedOracle;
}

/// A validator of a scripted set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptedValidator {
    pub public_key: RistrettoPublicKeyBytes,
    /// Every byte of its shard key. Of two shard groups, those below 128 are in the lower.
    pub shard_key: u8,
}

pub struct ScriptedEpochs {
    pub epoch_manager: EpochManagerHandle<PeerAddress>,
    events: mpsc::UnboundedSender<EpochEvent>,
    epoch: Epoch,
    validators: Vec<ScriptedValidator>,
    _shutdown: Shutdown,
}

impl ScriptedEpochs {
    pub fn new(network: Network, num_preshards: NumPreshards, committee_size: u32) -> Self {
        let shutdown = Shutdown::new();
        let global_db = GlobalDb::new(SqliteGlobalDbAdapter::new(
            SqliteConnection::establish(":memory:").unwrap(),
        ));
        global_db.adapter().migrate().unwrap();
        let (events, rx) = mpsc::unbounded_channel();
        let (epoch_manager, _) = spawn_service::<TestSpec>(
            EpochManagerConfig {
                network,
                base_layer_confirmations: 0,
                committee_size: NonZeroU32::new(committee_size).unwrap(),
                validator_node_sidechain_id: None,
                num_preshards,
                fee_claim_public_key: RistrettoPublicKeyBytes::zero(),
            },
            global_db,
            RistrettoPublicKeyBytes::zero(),
            ScriptedOracle(rx),
            Arc::new(NoopSink),
            shutdown.to_signal(),
        );
        Self {
            epoch_manager,
            events,
            epoch: Epoch(0),
            validators: vec![],
            _shutdown: shutdown,
        }
    }

    /// Moves to the next epoch with `validators` as its set.
    pub async fn next(&mut self, validators: &[ScriptedValidator]) -> Epoch {
        self.epoch += Epoch(1);
        let epoch = self.epoch;
        let joins = validators
            .iter()
            .filter(|validator| !self.validators.contains(validator))
            .map(|validator| ValidatorNodeChange::Add {
                claim_public_key: validator.public_key,
                validator_node_public_key: validator.public_key,
                activation_epoch: epoch,
                minimum_value_promise: 0,
                vote_power: VotePower::of(1),
                shard_key: SubstateAddress::from_array([validator.shard_key; SubstateAddress::LENGTH]),
            });
        let exits = self
            .validators
            .iter()
            .filter(|validator| !validators.contains(validator))
            .map(|validator| ValidatorNodeChange::Remove {
                public_key: validator.public_key,
            });
        let node_changes = joins.chain(exits).collect::<Vec<_>>();
        self.validators = validators.to_vec();
        if !node_changes.is_empty() {
            self.events
                .send(EpochEvent::ActiveValidatorNodeSetChanged { epoch, node_changes })
                .unwrap();
        }
        let epoch_hash = FixedHash::zero();
        self.events
            .send(EpochEvent::EpochChanged { epoch, epoch_hash })
            .unwrap();
        while self.epoch_manager.get_current_epoch() != epoch {
            tokio::task::yield_now().await;
        }
        epoch
    }

    /// The hash the epoch manager committed `epoch`'s set to, which the checkpoint of the epoch before names.
    pub async fn set_hash(&self, epoch: Epoch) -> ValidatorSetHash {
        self.epoch_manager.get_validator_set_hash(epoch).await.unwrap()
    }
}
