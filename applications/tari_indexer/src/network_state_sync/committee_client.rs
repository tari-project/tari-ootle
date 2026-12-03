//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    collections::HashSet,
    fmt::Display,
    future::Future,
    ops::{Deref, DerefMut},
};

use log::*;
use tari_epoch_manager::{EpochManagerError, EpochManagerReader, service::EpochManagerHandle};
use tari_networking::NetworkingHandle;
use tari_ootle_common_types::{Epoch, ShardGroup, optional::Optional};
use tari_ootle_p2p::{PeerAddress, TariMessagingSpec, ToPeerId};
use tari_validator_node_rpc::{ValidatorNodeRpcClientError, client::RpcMultiPool, rpc_service};

const LOG_TARGET: &str = "tari::indexer::network_state_sync::committee_client";

#[derive(Debug, Clone)]
pub struct ValidatorCommitteeRpcPool {
    shard_group: ShardGroup,
    pool: RpcMultiPool<TariMessagingSpec>,
    epoch_manager: EpochManagerHandle<PeerAddress>,
    failed_peers: FailedPeers,
}

impl ValidatorCommitteeRpcPool {
    pub fn new(
        shard_group: ShardGroup,
        networking: NetworkingHandle<TariMessagingSpec>,
        epoch_manager: EpochManagerHandle<PeerAddress>,
    ) -> Self {
        Self {
            shard_group,
            pool: RpcMultiPool::new(networking),
            epoch_manager,
            failed_peers: FailedPeers::default(),
        }
    }

    /// A session with a random committee member, shared with every other caller of this pool that reaches the same
    /// member. A session serves one request at a time, so a stream that stays open belongs on
    /// [`Self::new_stream_session`].
    pub async fn new_session(&mut self) -> Result<ValidatorRpcSession, ValidatorCommitteeClientError> {
        self.random_member_session(SessionKind::Pooled).await
    }

    /// A session with a random committee member that nothing else uses, for a stream that stays open for as long as
    /// the member has more to send. Dropping it closes it, which ends the stream on the member's side.
    pub async fn new_stream_session(&mut self) -> Result<ValidatorRpcSession, ValidatorCommitteeClientError> {
        self.random_member_session(SessionKind::Dedicated).await
    }

    /// Excludes `peer` from the members this pool opens sessions with for the rest of the epoch.
    pub fn mark_failed(&mut self, peer: PeerAddress) {
        let epoch = self.epoch_manager.get_current_epoch();
        self.failed_peers.at(epoch).insert(peer);
    }

    /// The number of members in this pool's shard group at the current epoch.
    pub async fn committee_size(&self) -> Result<usize, ValidatorCommitteeClientError> {
        let epoch = self.epoch_manager.get_current_epoch();
        Ok(self
            .epoch_manager
            .get_committee_by_shard_group(epoch, self.shard_group)
            .await?
            .len())
    }

    async fn random_member_session(
        &mut self,
        kind: SessionKind,
    ) -> Result<ValidatorRpcSession, ValidatorCommitteeClientError> {
        let epoch = self.epoch_manager.get_current_epoch();
        let mut last_error = None::<ValidatorCommitteeClientError>;
        loop {
            let member = self
                .epoch_manager
                .get_random_committee_member(epoch, Some(self.shard_group), self.failed_peers.at(epoch).clone())
                .await
                .optional()?;

            let Some(member) = member else {
                // All validators have been attempted and failed - no real choice but to clear the past failed nodes and
                // try again if this is called again
                let committee_size = self.failed_peers.at(epoch).len();
                self.failed_peers.clear();
                return Err(ValidatorCommitteeClientError::AllValidatorsFailed {
                    committee_size,
                    last_error: last_error.as_ref().map(|e| e.to_string()),
                });
            };
            let result = Self::session_for_peer(&self.pool, member.address, kind).await;
            match result {
                Ok(session) => return Ok(session),
                Err(err) => {
                    warn!(
                        target: LOG_TARGET,
                        "Failed to create new session for validator '{}': {}", member, err
                    );
                    last_error = Some(err);
                    self.failed_peers.at(epoch).insert(member.address);
                },
            }
        }
    }

    async fn session_for_peer(
        pool: &RpcMultiPool<TariMessagingSpec>,
        address: PeerAddress,
        kind: SessionKind,
    ) -> Result<ValidatorRpcSession, ValidatorCommitteeClientError> {
        let peer_id = address.to_peer_id();
        let client = match kind {
            SessionKind::Pooled => pool.get_or_connect(&peer_id).await?,
            SessionKind::Dedicated => pool.connect_unpooled(&peer_id).await?,
        };
        Ok(ValidatorRpcSession {
            peer_address: address,
            client,
        })
    }

    /// Executes `callback` against random committee members until one succeeds or the committee is
    /// exhausted. Members already recorded in `failed_peers` for the current epoch are skipped,
    /// connection and callback failures are recorded for the rest of the epoch, and the failed-peer
    /// set is cleared once every member has failed so a later retry round can start fresh.
    pub async fn try_with_random_members<F, T, E, TFut>(
        &mut self,
        callback: F,
    ) -> Result<T, ValidatorCommitteeClientError>
    where
        F: Fn(ValidatorRpcSession) -> TFut,
        TFut: Future<Output = Result<T, E>>,
        T: 'static,
        E: Display + 'static,
    {
        let epoch = self.epoch_manager.get_current_epoch();
        let shard_group = self.shard_group;
        let epoch_manager = &self.epoch_manager;
        let pool = &self.pool;
        try_with_random_members_using(
            &mut self.failed_peers,
            epoch,
            |excluded| async move {
                epoch_manager
                    .get_random_committee_member(epoch, Some(shard_group), excluded)
                    .await
                    .optional()
                    .map_err(ValidatorCommitteeClientError::from)
                    .map(|maybe_vn| maybe_vn.map(|vn| vn.address))
            },
            |address| Self::session_for_peer(pool, address, SessionKind::Pooled),
            callback,
        )
        .await
    }
}

/// Core retry loop for [`ValidatorCommitteeRpcPool::try_with_random_members`], parameterized over
/// member selection and session opening for unit testing.
async fn try_with_random_members_using<TSession, TSelect, TSelectFut, TOpen, TOpenFut, F, T, E, TFut>(
    failed_peers: &mut FailedPeers,
    epoch: Epoch,
    mut select_member: TSelect,
    mut open_session: TOpen,
    callback: F,
) -> Result<T, ValidatorCommitteeClientError>
where
    TSelect: FnMut(HashSet<PeerAddress>) -> TSelectFut,
    TSelectFut: Future<Output = Result<Option<PeerAddress>, ValidatorCommitteeClientError>>,
    TOpen: FnMut(PeerAddress) -> TOpenFut,
    TOpenFut: Future<Output = Result<TSession, ValidatorCommitteeClientError>>,
    F: Fn(TSession) -> TFut,
    TFut: Future<Output = Result<T, E>>,
    E: Display,
{
    let mut last_error = None;
    loop {
        let Some(address) = select_member(failed_peers.at(epoch).clone()).await? else {
            let committee_size = failed_peers.at(epoch).len();
            warn!(
                target: LOG_TARGET,
                "All {} committee members have been attempted and failed.", committee_size
            );
            failed_peers.clear();
            return Err(ValidatorCommitteeClientError::AllValidatorsFailed {
                committee_size,
                last_error,
            });
        };

        let session = match open_session(address).await {
            Ok(session) => session,
            Err(err) => {
                warn!(
                    target: LOG_TARGET,
                    "Failed to create session for validator '{}': {}", address, err
                );
                last_error = Some(err.to_string());
                failed_peers.at(epoch).insert(address);
                continue;
            },
        };

        match callback(session).await {
            Ok(ret) => {
                return Ok(ret);
            },
            Err(err) => {
                warn!(
                    target: LOG_TARGET,
                    "Request failed for validator '{}': {}", address, err
                );
                last_error = Some(err.to_string());
                failed_peers.at(epoch).insert(address);
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum SessionKind {
    Pooled,
    Dedicated,
}

/// Committee members that failed to connect or returned a request error (including transient RPC
/// errors), excluded from selection for the rest of the epoch they failed in unless every member
/// fails and the set is cleared. Scoping the exclusion to an epoch lets a validator that was
/// briefly unreachable (e.g. restarting or catching up) back into selection once the epoch moves on.
#[derive(Debug, Clone, Default)]
struct FailedPeers {
    epoch: Epoch,
    peers: HashSet<PeerAddress>,
}

impl FailedPeers {
    /// The peers that have failed during `epoch`, forgetting any that failed in an earlier epoch.
    fn at(&mut self, epoch: Epoch) -> &mut HashSet<PeerAddress> {
        if self.epoch != epoch {
            self.epoch = epoch;
            self.clear();
        }
        &mut self.peers
    }

    fn clear(&mut self) {
        self.peers.clear();
        // Clamp max mem usage to 7300 bytes (Multihash size x 100) - this is likely to always be a no-op
        self.peers.shrink_to(100);
    }
}

#[derive(Clone)]
pub struct ValidatorRpcSession {
    peer_address: PeerAddress,
    client: rpc_service::ValidatorNodeRpcClient,
}

impl ValidatorRpcSession {
    pub fn peer_address(&self) -> &PeerAddress {
        &self.peer_address
    }

    pub fn client(&self) -> &rpc_service::ValidatorNodeRpcClient {
        &self.client
    }

    pub fn client_mut(&mut self) -> &mut rpc_service::ValidatorNodeRpcClient {
        &mut self.client
    }
}

impl Deref for ValidatorRpcSession {
    type Target = rpc_service::ValidatorNodeRpcClient;

    fn deref(&self) -> &Self::Target {
        self.client()
    }
}

impl DerefMut for ValidatorRpcSession {
    fn deref_mut(&mut self) -> &mut rpc_service::ValidatorNodeRpcClient {
        self.client_mut()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ValidatorCommitteeClientError {
    #[error("Epoch manager error: {0}")]
    EpochManagerError(#[from] EpochManagerError),
    #[error("Validator node RPC client error: {0}")]
    ValidatorNodeRpcClientError(#[from] ValidatorNodeRpcClientError),
    #[error("Rpc call failed for all ({committee_size}) validators: {}", .last_error.as_deref().unwrap_or("unknown"))]
    AllValidatorsFailed {
        committee_size: usize,
        last_error: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use tari_crypto::{
        keys::PublicKey,
        ristretto::{RistrettoPublicKey, RistrettoSecretKey},
    };

    use super::*;

    fn peer(n: u64) -> PeerAddress {
        RistrettoPublicKey::from_secret_key(&RistrettoSecretKey::from(n)).into()
    }

    #[test]
    fn failed_peers_are_excluded_for_the_rest_of_the_epoch() {
        let mut failed = FailedPeers::default();
        failed.at(Epoch(5)).insert(peer(1));
        failed.at(Epoch(5)).insert(peer(2));

        assert_eq!(*failed.at(Epoch(5)), HashSet::from([peer(1), peer(2)]));
    }

    #[test]
    fn failed_peers_are_forgotten_when_the_epoch_moves() {
        let mut failed = FailedPeers::default();
        failed.at(Epoch(5)).insert(peer(1));

        assert!(failed.at(Epoch(6)).is_empty());
        failed.at(Epoch(6)).insert(peer(2));
        assert_eq!(*failed.at(Epoch(6)), HashSet::from([peer(2)]));
    }

    #[tokio::test]
    async fn try_with_random_members_skips_previously_failed_peers() {
        let committee = [peer(1), peer(2)];
        let mut failed = FailedPeers::default();
        failed.at(Epoch(5)).insert(peer(1));

        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_cb = seen.clone();
        let res = try_with_random_members_using(
            &mut failed,
            Epoch(5),
            |excluded| async move { Ok(committee.into_iter().find(|p| !excluded.contains(p))) },
            |addr| async move { Ok(addr) },
            move |addr| {
                let seen_cb = seen_cb.clone();
                async move {
                    seen_cb.lock().unwrap().push(addr);
                    Ok::<_, &'static str>(addr)
                }
            },
        )
        .await
        .unwrap();

        assert_eq!(res, peer(2));
        assert_eq!(*seen.lock().unwrap(), vec![peer(2)]);
        assert_eq!(*failed.at(Epoch(5)), HashSet::from([peer(1)]));
    }

    #[tokio::test]
    async fn try_with_random_members_excludes_peers_whose_callback_failed() {
        let committee = [peer(1), peer(2)];
        let mut failed = FailedPeers::default();

        let first = try_with_random_members_using(
            &mut failed,
            Epoch(5),
            |excluded| async move { Ok(committee.into_iter().find(|p| !excluded.contains(p))) },
            |addr| async move { Ok(addr) },
            |addr| async move {
                if addr == peer(1) {
                    Err("forged proof")
                } else {
                    Ok(addr)
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(first, peer(2));
        assert!(failed.at(Epoch(5)).contains(&peer(1)));

        // Subsequent round in the same epoch does not re-select peer(1).
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_cb = seen.clone();
        let second = try_with_random_members_using(
            &mut failed,
            Epoch(5),
            |excluded| async move { Ok(committee.into_iter().find(|p| !excluded.contains(p))) },
            |addr| async move { Ok(addr) },
            move |addr| {
                let seen_cb = seen_cb.clone();
                async move {
                    seen_cb.lock().unwrap().push(addr);
                    Ok::<_, &'static str>(addr)
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(second, peer(2));
        assert_eq!(*seen.lock().unwrap(), vec![peer(2)]);
    }

    #[tokio::test]
    async fn try_with_random_members_clears_failed_peers_when_all_members_fail() {
        let committee = [peer(1), peer(2)];
        let mut failed = FailedPeers::default();

        let err = try_with_random_members_using(
            &mut failed,
            Epoch(5),
            |excluded| async move { Ok(committee.into_iter().find(|p| !excluded.contains(p))) },
            |addr| async move { Ok(addr) },
            |_| async move { Err::<(), _>("rpc failed") },
        )
        .await
        .unwrap_err();

        assert!(matches!(
            err,
            ValidatorCommitteeClientError::AllValidatorsFailed {
                committee_size: 2,
                last_error: Some(ref msg),
            } if msg == "rpc failed"
        ));
        assert!(failed.at(Epoch(5)).is_empty());
    }
}
