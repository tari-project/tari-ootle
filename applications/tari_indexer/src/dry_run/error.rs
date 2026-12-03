// Copyright 2023. The Tari Project
//
// Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
// following conditions are met:
//
// 1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
// disclaimer.
//
// 2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
// following disclaimer in the documentation and/or other materials provided with the distribution.
//
// 3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
// products derived from this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
// INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
// DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
// SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
// SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
// WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
// USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

use tari_engine::state_store::StateStoreError;
use tari_epoch_manager::EpochManagerError;
use tari_indexer_lib::error::IndexerError;
use tari_ootle_app_utilities::transaction_executor::TransactionProcessorError;
use tari_ootle_transaction_validation::TransactionValidationError;
use tari_rpc_framework::RpcStatus;
use thiserror::Error;

use crate::substate_manager::SubstateManagerError;

#[derive(Error, Debug)]
pub enum DryRunTransactionProcessorError {
    #[error("EpochManager error: {0}")]
    EpochManager(#[from] EpochManagerError),
    #[error("Rpc error: {0}")]
    RpcRequestFailed(#[from] RpcStatus),
    #[error("TransactionProcessor error: {0}")]
    PayloadProcessor(#[from] TransactionProcessorError),
    #[error("Indexer error : {0}")]
    IndexerError(#[from] IndexerError),
    #[error("StateStore error: {0}")]
    StateStoreError(#[from] StateStoreError),
    #[error("Not a dry run transaction")]
    NonDryRunTransaction,
    #[error("Failed to spawn blocking task: {0}")]
    SpawnBlockingTaskError(#[from] tokio::task::JoinError),
    #[error("Every dry-run execution slot is in use; retry shortly")]
    Busy,
    #[error("SubstateManager error: {0}")]
    SubstateManagerError(#[from] SubstateManagerError),
    #[error("Invalid transaction: {0}")]
    InvalidTransaction(#[from] TransactionValidationError),
}

impl DryRunTransactionProcessorError {
    /// True when an input's shard group has no committee, its committee disagrees on it and none
    /// can prove it, or every member that answered a versioned read named another version; each
    /// passes as the network settles.
    pub fn is_unavailable(&self) -> bool {
        matches!(
            self,
            Self::IndexerError(
                IndexerError::NoCommitteeMembers { .. } |
                    IndexerError::InvalidSubstateState |
                    IndexerError::VersionMismatch { .. }
            ) | Self::SubstateManagerError(SubstateManagerError::IndexerError(
                IndexerError::NoCommitteeMembers { .. } |
                    IndexerError::InvalidSubstateState |
                    IndexerError::VersionMismatch { .. }
            ))
        )
    }

    /// True when the fault lies with the submitted transaction.
    pub fn is_invalid_transaction(&self) -> bool {
        matches!(
            self,
            Self::NonDryRunTransaction |
                Self::InvalidTransaction(_) |
                Self::SubstateManagerError(
                    SubstateManagerError::InputSubstateIsDown { .. } |
                        SubstateManagerError::InputSubstateDoesNotExist { .. }
                )
        )
    }
}

#[cfg(test)]
mod tests {
    use tari_ootle_common_types::SubstateVersion;

    use super::*;

    #[test]
    fn a_committee_that_cannot_agree_on_an_input_is_unavailable() {
        let mismatch = || IndexerError::VersionMismatch {
            requested: SubstateVersion::new(2),
            answered: SubstateVersion::new(1),
        };
        for e in [
            DryRunTransactionProcessorError::IndexerError(IndexerError::InvalidSubstateState),
            DryRunTransactionProcessorError::IndexerError(mismatch()),
            DryRunTransactionProcessorError::SubstateManagerError(SubstateManagerError::IndexerError(
                IndexerError::InvalidSubstateState,
            )),
            DryRunTransactionProcessorError::SubstateManagerError(SubstateManagerError::IndexerError(mismatch())),
        ] {
            assert!(e.is_unavailable(), "{e}");
            assert!(!e.is_invalid_transaction(), "{e}");
        }
        assert!(!DryRunTransactionProcessorError::Busy.is_unavailable());
    }

    #[test]
    fn a_shard_group_without_a_committee_is_unavailable() {
        let no_committee = || IndexerError::NoCommitteeMembers {
            details: "no validators are assigned to ShardGroup(129-256)".to_string(),
        };
        for e in [
            DryRunTransactionProcessorError::IndexerError(no_committee()),
            DryRunTransactionProcessorError::SubstateManagerError(SubstateManagerError::IndexerError(no_committee())),
        ] {
            assert!(e.is_unavailable(), "{e}");
            assert!(!e.is_invalid_transaction(), "{e}");
        }
    }
}
