//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{fmt::Display, str::FromStr, time::Duration};

use anyhow::anyhow;
use serde::{Deserialize, Serialize};
use tari_consensus_types::ProposalCertificate;
use tari_engine_types::{commit_result::FinalizeResult, substate::SubstateDiff};
use tari_ootle_transaction::{PrunedTransaction, TransactionId};
use tari_ootle_wallet_crypto::memo::Memo;
use tari_template_lib::types::{ResourceAddress, crypto::PedersenCommitmentBytes};
use time::PrimitiveDateTime;

use crate::models::NewAccountData;

/// A memo recorded for an outgoing stealth output created by this wallet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, export_to = "wallet-types/"))]
pub struct OutgoingOutputMemo {
    pub resource_address: ResourceAddress,
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub commitment: PedersenCommitmentBytes,
    pub memo: Memo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct WalletTransaction {
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub id: TransactionId,
    /// The transaction in its pruned (blob-bytes-stripped) form. Blob commitments are retained
    /// so the `TransactionId` and signatures remain verifiable. Wallet daemon storage keeps the
    /// full form on disk for re-submission, but the public API returns this slimmer view.
    pub transaction: PrunedTransaction,
    pub status: TransactionStatus,
    pub finalize: Option<FinalizeResult>,
    pub final_fee: Option<u64>,
    pub qcs: Vec<ProposalCertificate>,
    pub invalid_reason: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "{secs: number, nanos: number} | null"))]
    pub execution_time: Option<Duration>,
    #[cfg_attr(feature = "ts", ts(type = "{secs: number, nanos: number} | null"))]
    pub finalized_time: Option<Duration>,
    pub new_account_info: Option<NewAccountData>,
    pub is_dry_run: bool,
    /// When the wallet's indexer accepted the transaction, or `None` before it did.
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub submitted_at: Option<PrimitiveDateTime>,
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub last_update_time: PrimitiveDateTime,
    /// Memos attached to outgoing stealth outputs created by this wallet in this transaction.
    #[serde(default)]
    pub outgoing_memos: Vec<OutgoingOutputMemo>,
}

impl WalletTransaction {
    pub fn is_accepted(&self) -> bool {
        self.status.is_accepted()
    }

    pub fn finalized_diff(&self) -> Option<&SubstateDiff> {
        self.finalize.as_ref().and_then(|f| f.any_accept())
    }

    pub fn failure_reason_as_string(&self) -> Option<String> {
        if let Some(reason) = &self.invalid_reason {
            return Some(reason.clone());
        }
        self.finalize
            .as_ref()
            .and_then(|finalize| finalize.any_reject())
            .map(|reject| reject.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum TransactionStatus {
    #[default]
    New,
    DryRun,
    Pending,
    Accepted,
    Rejected,
    InvalidTransaction,
    OnlyFeeAccepted,
}

impl TransactionStatus {
    pub fn is_any_accept(&self) -> bool {
        matches!(self, TransactionStatus::Accepted | TransactionStatus::OnlyFeeAccepted)
    }

    pub fn is_accepted(&self) -> bool {
        matches!(self, TransactionStatus::Accepted)
    }

    pub fn as_key_str(&self) -> &'static str {
        match self {
            TransactionStatus::New => "New",
            TransactionStatus::DryRun => "DryRun",
            TransactionStatus::Pending => "Pending",
            TransactionStatus::Accepted => "Accepted",
            TransactionStatus::Rejected => "Rejected",
            TransactionStatus::InvalidTransaction => "InvalidTransaction",
            TransactionStatus::OnlyFeeAccepted => "OnlyFeeAccepted",
        }
    }
}

impl FromStr for TransactionStatus {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "New" => Ok(TransactionStatus::New),
            "DryRun" => Ok(TransactionStatus::DryRun),
            "Pending" => Ok(TransactionStatus::Pending),
            "Accepted" => Ok(TransactionStatus::Accepted),
            "Rejected" => Ok(TransactionStatus::Rejected),
            "InvalidTransaction" => Ok(TransactionStatus::InvalidTransaction),
            "OnlyFeeAccepted" => Ok(TransactionStatus::OnlyFeeAccepted),
            _ => Err(anyhow!("Invalid TransactionStatus: {}", s)),
        }
    }
}

impl Display for TransactionStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_key_str())
    }
}

#[derive(Debug)]
pub struct WalletTransactionUpdate<'a> {
    pub transaction_id: TransactionId,
    pub result: Option<&'a FinalizeResult>,
    pub final_fee: Option<u64>,
    pub qcs: Option<&'a [ProposalCertificate]>,
    pub new_status: TransactionStatus,
    pub invalid_reason: Option<&'a str>,
    pub execution_time: Option<Duration>,
    pub finalized_time: Option<PrimitiveDateTime>,
    /// Recorded once: an update without it leaves the stored submission time as it is.
    pub submitted_at: Option<PrimitiveDateTime>,
}

impl<'a> WalletTransactionUpdate<'a> {
    pub fn new(transaction_id: TransactionId) -> Self {
        Self {
            transaction_id,
            result: None,
            final_fee: None,
            qcs: None,
            new_status: TransactionStatus::default(),
            invalid_reason: None,
            execution_time: None,
            finalized_time: None,
            submitted_at: None,
        }
    }

    pub fn with_result(mut self, result: Option<&'a FinalizeResult>) -> Self {
        self.result = result;
        self
    }

    pub fn with_final_fee(mut self, final_fee: Option<u64>) -> Self {
        self.final_fee = final_fee;
        self
    }

    pub fn with_qcs(mut self, qcs: &'a [ProposalCertificate]) -> Self {
        self.qcs = Some(qcs);
        self
    }

    pub fn with_new_status(mut self, new_status: TransactionStatus) -> Self {
        self.new_status = new_status;
        self
    }

    pub fn with_invalid_reason(mut self, invalid_reason: &'a str) -> Self {
        self.invalid_reason = Some(invalid_reason);
        self
    }

    pub fn with_execution_time(mut self, execution_time: Duration) -> Self {
        self.execution_time = Some(execution_time);
        self
    }

    pub fn with_finalized_time(mut self, finalized_time: PrimitiveDateTime) -> Self {
        self.finalized_time = Some(finalized_time);
        self
    }

    pub fn with_submitted_at(mut self, submitted_at: PrimitiveDateTime) -> Self {
        self.submitted_at = Some(submitted_at);
        self
    }
}
