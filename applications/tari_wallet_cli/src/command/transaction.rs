//   Copyright 2022. The Tari Project
//
//   Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//   following conditions are met:
//
//   1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//   disclaimer.
//
//   2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//   following disclaimer in the documentation and/or other materials provided with the distribution.
//
//   3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//   products derived from this software without specific prior written permission.
//
//   THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//   INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//   DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//   SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//   SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//   WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//   USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    str::FromStr,
    time::{Duration, Instant},
};

use anyhow::anyhow;
use clap::{Args, Subcommand};
use tari_bor::decode_exact;
use tari_engine_types::{
    commit_result::{FinalizeResult, RejectReason, TransactionResult},
    parse_template_address,
    substate::{SubstateDiff, SubstateId, SubstateValue},
};
use tari_ootle_address::OotleAddress;
use tari_ootle_common_types::{Epoch, InputDeclaration, SubstateAddress};
use tari_ootle_transaction::{
    Blob,
    Instruction,
    Transaction,
    TransactionId,
    UnsignedTransaction,
    args,
    args::InstructionArg,
    call_arg,
};
use tari_ootle_wallet_sdk::{apis::confidential_transfer::UtxoInputSelection, crypto::memo::Memo};
use tari_ootle_walletd_client::{
    ComponentAddressOrName,
    WalletDaemonClient,
    types::{
        AccountGetResponse,
        AccountsTransferRequest,
        ConfidentialTransferRequest,
        SettingsGetResponse,
        TransactionGetResultRequest,
        TransactionSubmitDryRunRequest,
        TransactionSubmitRequest,
        TransactionWaitResultRequest,
        TransactionWaitResultResponse,
    },
};
use tari_template_lib::types::{
    ComponentAddress,
    NonFungibleAddress,
    NonFungibleId,
    ResourceAddress,
    TemplateAddress,
    constants::STEALTH_TARI_RESOURCE_ADDRESS,
    crypto::RistrettoPublicKeyBytes,
};
use tari_transaction_manifest::{ManifestInstructions, ManifestValue, parse_manifest};

use crate::from_hex::FromHex;

#[derive(Debug, Subcommand, Clone)]
pub enum TransactionSubcommand {
    Get(GetArgs),
    Submit(SubmitArgs),
    SubmitManifest(SubmitManifestArgs),
    Send(SendArgs),
    ConfidentialTransfer(ConfidentialTransferArgs),
}

#[derive(Debug, Args, Clone)]
pub struct GetArgs {
    transaction_id: FromHex<TransactionId>,
}

#[derive(Debug, Args, Clone)]
pub struct SubmitArgs {
    #[clap(subcommand)]
    pub instruction: CliInstruction,
    #[clap(flatten)]
    pub common: CommonSubmitArgs,
}

#[derive(Debug, Args, Clone)]
pub struct CommonSubmitArgs {
    /// Timeout in seconds
    #[clap(long, short = 't', alias = "wait-timeout")]
    pub wait_for_result_timeout_secs: Option<u64>,
    /// Substates to declare as transaction inputs (`<id>[:<version>|:?][:read|:write]`). May be
    /// repeated. Suffixes are parsed from the right (`write` by default), so a string NFT id
    /// containing `:` requires an explicit `:?` or `:<version>` (e.g. `nft_<res>_str_a:7:?`).
    #[clap(long, short = 'i')]
    pub inputs: Vec<InputDeclaration>,
    #[clap(long, alias = "autofill")]
    pub detect_inputs: Option<bool>,
    #[clap(long, short = 'v')]
    pub version: Option<u8>,
    #[clap(long, short = 'd')]
    pub dump_outputs_into: Option<ComponentAddressOrName>,
    #[clap(long)]
    pub dry_run: bool,
    #[clap(long)]
    pub max_fee: u64,
    #[clap(long, short = 'f', alias = "fee-account")]
    pub fee_account: Option<ComponentAddressOrName>,
    #[clap(long)]
    pub min_epoch: Option<u64>,
    /// The last epoch this transaction may be sequenced in. Defaults to the wallet daemon's
    /// configured window past the current epoch.
    #[clap(long)]
    pub max_epoch: Option<u64>,
}

impl CommonSubmitArgs {
    /// The caller's explicit `max_epoch`, or the daemon's default window past the current epoch.
    /// Without either — the daemon could not reach its indexer and no `--max-epoch` was given —
    /// there is no window the network is known to accept, so fail rather than guess.
    fn resolve_max_epoch(&self, current_epoch: Option<Epoch>, default_validity_epochs: u64) -> anyhow::Result<Epoch> {
        if let Some(max_epoch) = self.max_epoch {
            return Ok(Epoch(max_epoch));
        }
        let current_epoch = current_epoch.ok_or_else(|| {
            anyhow!(
                "The wallet daemon could not reach its indexer, so the current epoch is unknown. Pass --max-epoch to \
                 choose the transaction's validity window explicitly."
            )
        })?;
        Ok(Epoch(current_epoch.as_u64().saturating_add(default_validity_epochs)))
    }
}

#[derive(Debug, Args, Clone)]
pub struct SubmitManifestArgs {
    manifest: PathBuf,
    #[clap(long, short = 'g')]
    input_variables: Vec<String>,
    /// Named blob inputs referenced by `blob!(name)` or `publish_template!(name)` (`<name>=<path>`).
    #[clap(long = "blob", short = 'b')]
    blobs: Vec<String>,
    #[clap(flatten)]
    common: CommonSubmitArgs,
}

#[derive(Debug, Args, Clone)]
pub struct SendArgs {
    amount: u64,
    resource_address: ResourceAddress,
    destination_public_key: FromHex<Vec<u8>>,
    #[clap(flatten)]
    common: CommonSubmitArgs,
    #[clap(long, short = 'a', alias = "account")]
    source_account_name: Option<ComponentAddressOrName>,
}

#[derive(Debug, Args, Clone)]
pub struct ConfidentialTransferArgs {
    amount: u64,
    destination_address: OotleAddress,
    #[clap(flatten)]
    common: CommonSubmitArgs,
    #[clap(long, short = 'a', alias = "account")]
    source_account: Option<ComponentAddressOrName>,
    /// The address of the resource to send. If not provided, use the default Tari confidential resource
    #[clap(long)]
    resource_address: Option<ResourceAddress>,
    /// An optional memo to include in the confidential output
    #[clap(long, short = 'm')]
    memo_message: Option<String>,
}

#[derive(Debug, Subcommand, Clone)]
pub enum CliInstruction {
    CallFunction {
        template_address: FromHex<TemplateAddress>,
        function_name: String,
        #[clap(long, short = 'a')]
        args: Vec<CliArg>,
    },
    CallMethod {
        component_address: SubstateId,
        method_name: String,
        #[clap(long, short = 'a')]
        args: Vec<CliArg>,
    },
}

impl TransactionSubcommand {
    pub async fn handle(self, mut client: WalletDaemonClient) -> Result<(), anyhow::Error> {
        match self {
            TransactionSubcommand::Submit(args) => {
                handle_submit(args, &mut client).await?;
            },
            TransactionSubcommand::SubmitManifest(args) => {
                handle_submit_manifest(args, &mut client).await?;
            },
            TransactionSubcommand::Get(args) => handle_get(args, &mut client).await?,
            TransactionSubcommand::Send(args) => {
                handle_send(args, &mut client).await?;
            },
            TransactionSubcommand::ConfidentialTransfer(args) => {
                handle_confidential_transfer(args, &mut client).await?;
            },
        }
        Ok(())
    }
}

async fn handle_get(args: GetArgs, client: &mut WalletDaemonClient) -> Result<(), anyhow::Error> {
    let request = TransactionGetResultRequest {
        transaction_id: args.transaction_id.into_inner(),
    };
    let resp = client.get_transaction_result(request).await?;

    if let Some(result) = resp.result {
        println!("Transaction {}", args.transaction_id);
        println!();

        summarize_finalize_result(&result);
    } else {
        println!("Transaction not finalized",);
    }

    Ok(())
}

struct TxBuildContext<'a> {
    fee_account_address: ComponentAddress,
    network_byte: u8,
    max_epoch: Epoch,
    dump_account_address: Option<ComponentAddress>,
    common: &'a CommonSubmitArgs,
}

struct PreparedSubmission<'a> {
    transaction: UnsignedTransaction,
    owner_key_id: tari_ootle_wallet_sdk::models::KeyId,
    common: &'a CommonSubmitArgs,
}

async fn resolve_submit_context<'a>(
    common: &'a CommonSubmitArgs,
    client: &mut WalletDaemonClient,
) -> Result<(TxBuildContext<'a>, tari_ootle_wallet_sdk::models::KeyId), anyhow::Error> {
    let fee_account = if let Some(fee_account_name) = common.fee_account.clone() {
        client.accounts_get(fee_account_name).await?.account
    } else {
        client.accounts_get_default().await?.account
    };
    let owner_key_id = fee_account
        .owner_key_id
        .ok_or_else(|| anyhow!("Fee account does not have an owner key ID"))?;

    let SettingsGetResponse {
        network,
        current_epoch,
        default_transaction_validity_epochs,
        ..
    } = client.get_settings().await?;
    let max_epoch = common.resolve_max_epoch(current_epoch, default_transaction_validity_epochs)?;

    let dump_account_address = if let Some(dump_account) = common.dump_outputs_into.clone() {
        let AccountGetResponse { account, .. } = client.accounts_get(dump_account).await?;
        Some(account.component_address)
    } else {
        None
    };

    Ok((
        TxBuildContext {
            fee_account_address: fee_account.component_address,
            network_byte: network.byte,
            max_epoch,
            dump_account_address,
            common,
        },
        owner_key_id,
    ))
}

fn cli_instruction_to_instruction(instruction: CliInstruction) -> Result<Instruction, anyhow::Error> {
    match instruction {
        CliInstruction::CallFunction {
            template_address,
            function_name,
            args,
        } => Ok(Instruction::CallFunction {
            address: template_address.into_inner(),
            function: function_name.try_into()?,
            args: args.into_iter().map(|s| s.into_arg()).collect(),
        }),
        CliInstruction::CallMethod {
            component_address,
            method_name,
            args,
        } => Ok(Instruction::CallMethod {
            call: component_address
                .as_component_address()
                .ok_or_else(|| anyhow!("Invalid component address: {}", component_address))?
                .into(),
            method: method_name.try_into()?,
            args: args.into_iter().map(|s| s.into_arg()).collect(),
        }),
    }
}

/// Builds an unsigned single-instruction transaction that pays fees from the fee account via `pay_fee` in the fee
/// phase, and deposits the instruction's output into the dump account when one is set.
fn build_submit_transaction(ctx: &TxBuildContext<'_>, instruction: Instruction) -> UnsignedTransaction {
    let mut builder = Transaction::builder(ctx.network_byte, ctx.max_epoch)
        .pay_fee_from_component(ctx.fee_account_address, ctx.common.max_fee)
        .add_instruction(instruction)
        .with_inputs(ctx.common.inputs.clone())
        .with_min_epoch(ctx.common.min_epoch.map(Epoch));

    if let Some(dump_account) = ctx.dump_account_address {
        builder =
            builder
                .put_last_instruction_output_on_workspace("bucket")
                .call_method(dump_account, "deposit", args![Workspace("bucket")]);
    }

    builder.build_unsigned()
}

/// Builds an unsigned manifest transaction that falls back to `fee_account.pay_fee(max_fee)` only when
/// the manifest has no fee instructions, routes outputs to `dump_account_address` when requested, and
/// attaches all referenced manifest blobs in declaration order.
fn build_manifest_transaction(
    ctx: &TxBuildContext<'_>,
    instructions: ManifestInstructions,
) -> Result<UnsignedTransaction, anyhow::Error> {
    let fee_account = ctx.fee_account_address;
    let max_fee = ctx.common.max_fee;
    let mut builder = Transaction::builder(ctx.network_byte, ctx.max_epoch)
        .with_fee_instructions_builder(|builder| {
            if instructions.fee_instructions.is_empty() {
                builder.call_method(fee_account, "pay_fee", args![max_fee])
            } else {
                builder.with_instructions(instructions.fee_instructions)
            }
        })
        .with_instructions(instructions.instructions)
        .with_inputs(ctx.common.inputs.clone())
        .with_min_epoch(ctx.common.min_epoch.map(Epoch));

    if let Some(dump_account) = ctx.dump_account_address {
        builder =
            builder
                .put_last_instruction_output_on_workspace("bucket")
                .call_method(dump_account, "deposit", args![Workspace("bucket")]);
    }

    let mut transaction = builder.build_unsigned();
    for blob in instructions.blobs.iter().cloned() {
        transaction.add_blob(blob)?;
    }
    Ok(transaction)
}

async fn submit_or_dry_run_transaction(
    submission: PreparedSubmission<'_>,
    client: &mut WalletDaemonClient,
) -> Result<(), anyhow::Error> {
    let PreparedSubmission {
        transaction,
        owner_key_id,
        common,
    } = submission;
    summarize_transaction(&transaction);

    if common.dry_run {
        println!("NOTE: Dry run is enabled. This transaction will not be processed by the network.");
        println!();
        let timer = Instant::now();
        let resp = client
            .submit_transaction_dry_run(TransactionSubmitDryRunRequest {
                transaction,
                seal_signer: owner_key_id,
                other_signers: vec![],
                signatures: vec![],
                detect_inputs: common.detect_inputs.unwrap_or(true),
                detect_inputs_use_unversioned: true,
                lock_ids: vec![],
            })
            .await?;
        summarize(&resp.result.finalize, timer.elapsed());
        return Ok(());
    }

    let request = TransactionSubmitRequest {
        transaction,
        seal_signer: owner_key_id,
        other_signers: vec![],
        signatures: vec![],
        detect_inputs: common.detect_inputs.unwrap_or(true),
        detect_inputs_use_unversioned: true,
        lock_ids: vec![],
    };
    let resp = client.submit_transaction(&request).await?;
    wait_transaction_result(resp.transaction_id, common.wait_for_result_timeout_secs, client).await?;
    Ok(())
}

pub async fn handle_submit(args: SubmitArgs, client: &mut WalletDaemonClient) -> Result<(), anyhow::Error> {
    let SubmitArgs { instruction, common } = args;
    let instruction = cli_instruction_to_instruction(instruction)?;
    let (ctx, owner_key_id) = resolve_submit_context(&common, client).await?;
    let transaction = build_submit_transaction(&ctx, instruction);
    submit_or_dry_run_transaction(
        PreparedSubmission {
            transaction,
            owner_key_id,
            common: &common,
        },
        client,
    )
    .await
}

async fn handle_submit_manifest(
    args: SubmitManifestArgs,
    client: &mut WalletDaemonClient,
) -> Result<(), anyhow::Error> {
    let contents = fs::read_to_string(&args.manifest).map_err(|e| anyhow!("Failed to read manifest: {}", e))?;
    let instructions = parse_manifest(
        &contents,
        parse_globals(args.input_variables)?,
        Default::default(),
        parse_blobs(args.blobs)?,
    )?;
    let common = args.common;
    let (ctx, owner_key_id) = resolve_submit_context(&common, client).await?;
    let transaction = build_manifest_transaction(&ctx, instructions)?;
    submit_or_dry_run_transaction(
        PreparedSubmission {
            transaction,
            owner_key_id,
            common: &common,
        },
        client,
    )
    .await
}

pub async fn handle_send(args: SendArgs, client: &mut WalletDaemonClient) -> Result<(), anyhow::Error> {
    let SendArgs {
        source_account_name,
        amount,
        resource_address,
        destination_public_key,
        common,
    } = args;

    let destination_public_key =
        RistrettoPublicKeyBytes::from_bytes(&destination_public_key.into_inner()).map_err(anyhow::Error::msg)?;

    if common.dry_run {
        println!("NOTE: Dry run is enabled. This transaction will not be processed by the network.");
        println!();
    }
    let timer = Instant::now();
    let fee = common.max_fee;
    let resp = client
        .accounts_transfer(AccountsTransferRequest {
            account: source_account_name,
            amount: amount.into(),
            resource_address,
            destination_public_key,
            max_fee: fee,
            proof_from_badge_resource: None,
            dry_run: common.dry_run,
        })
        .await?;
    if common.dry_run {
        let result = resp
            .dry_run_result
            .ok_or_else(|| anyhow!("Wallet daemon did not return a dry-run result"))?;
        summarize(&result.finalize, timer.elapsed());
        return Ok(());
    }
    let resp = client
        .wait_transaction_result(TransactionWaitResultRequest {
            transaction_id: resp.transaction_id,
            timeout_secs: common.wait_for_result_timeout_secs,
        })
        .await?;
    if resp.timed_out {
        println!("❌ Transaction {} result timed out.", resp.transaction_id);
        println!();
        return Ok(());
    }
    let Some(ref result) = resp.result else {
        println!("⚠️ Transaction not finalized");
        return Ok(());
    };

    println!("Transaction: {}", resp.transaction_id);
    println!(
        "Fee: {} ({} refunded)",
        resp.final_fee,
        result.fee_receipt.total_refunded()
    );
    println!();
    summarize_finalize_result(result);

    Ok(())
}

pub async fn handle_confidential_transfer(
    args: ConfidentialTransferArgs,
    client: &mut WalletDaemonClient,
) -> Result<(), anyhow::Error> {
    let ConfidentialTransferArgs {
        source_account,
        resource_address,
        amount,
        destination_address,
        common,
        memo_message,
    } = args;

    if common.dry_run {
        println!("NOTE: Dry run is enabled. This transaction will not be processed by the network.");
        println!();
    }
    let timer = Instant::now();
    // let AccountByNameResponse { account, .. } = client.accounts_get_by_name(&source_account_name).await?;
    let resp = client
        .accounts_confidential_transfer(ConfidentialTransferRequest {
            account: source_account,
            input_selection: UtxoInputSelection::PreferConfidential,
            amount: amount.into(),
            resource_address: resource_address.unwrap_or(STEALTH_TARI_RESOURCE_ADDRESS),
            destination_address,
            max_fee: common.max_fee,
            output_to_revealed: false,
            proof_from_badge_resource: None,
            output_memo: memo_message
                .map(|s| Memo::new_message(s).ok_or_else(|| anyhow!("Invalid memo length")))
                .transpose()?,
            dry_run: common.dry_run,
        })
        .await?;
    if common.dry_run {
        let result = resp
            .dry_run_result
            .ok_or_else(|| anyhow!("Wallet daemon did not return a dry-run result"))?;
        summarize(&result.finalize, timer.elapsed());
        return Ok(());
    }
    let resp = client
        .wait_transaction_result(TransactionWaitResultRequest {
            transaction_id: resp.transaction_id,
            timeout_secs: common.wait_for_result_timeout_secs,
        })
        .await?;
    if resp.timed_out {
        println!("❌ Transaction result timed out.",);
        println!();
        return Ok(());
    }
    let Some(ref result) = resp.result else {
        println!("⚠️ Transaction not finalized");
        return Ok(());
    };

    println!("Transaction: {}", resp.transaction_id);
    println!("Fee: {}", resp.final_fee);
    println!();
    summarize_finalize_result(result);

    Ok(())
}

pub async fn wait_transaction_result(
    transaction_id: TransactionId,
    timeout_secs: Option<u64>,
    client: &mut WalletDaemonClient,
) -> Result<TransactionWaitResultResponse, anyhow::Error> {
    let timer = Instant::now();

    println!();
    println!("✅ Transaction {} submitted.", transaction_id);
    println!();

    println!();
    println!("⏳️ Waiting for transaction result...");
    println!();
    let wait_resp = client
        .wait_transaction_result(TransactionWaitResultRequest {
            transaction_id,
            timeout_secs,
        })
        .await?;
    if wait_resp.timed_out {
        println!("⏳️ Transaction result timed out.",);
        println!();
    } else if let Some(ref result) = wait_resp.result {
        summarize(result, timer.elapsed());
    } else {
        println!("⚠️ Transaction not finalized");
    }

    Ok(wait_resp)
}

fn summarize_transaction(transaction: &UnsignedTransaction) {
    println!("Inputs:");
    if transaction.inputs().is_empty() {
        println!("  None");
    } else {
        for req in transaction.inputs() {
            println!("- {}", req);
        }
    }
    println!();
    println!("🌟 Submitting fee instructions:");
    for instruction in transaction.fee_instructions() {
        println!("- {}", instruction);
    }
    println!();
    println!("🌟 Submitting instructions:");
    for instruction in transaction.instructions() {
        println!("- {}", instruction);
    }
    println!();
}

fn summarize(result: &FinalizeResult, time_taken: Duration) {
    println!("✅️ Transaction complete");
    println!();
    // if let Some(qc) = resp.qcs.first() {
    //     println!("Epoch: {}", qc.epoch());
    //     println!("Payload height: {}", qc.payload_height());
    //     println!("Signed by: {} validator nodes", qc.validators_metadata().len());
    // } else {
    //     println!("No QC");
    // }
    // println!();

    summarize_finalize_result(result);

    println!();
    println!("Fee: {}", result.fee_receipt.total_fees_charged());
    println!("Time taken: {:?}", time_taken);
    println!();
    println!("OVERALL DECISION: {}", result.result);
}

pub fn print_substate_diff(diff: &SubstateDiff) {
    for (id, substate) in diff.up_iter() {
        println!("️🌲 UP substate {} (v{})", id, substate.version(),);
        println!(
            "      🧩 Substate address: {}",
            SubstateAddress::from_substate_id(id, substate.version())
        );
        match substate.substate_value() {
            SubstateValue::Component(_) => {
                println!("      ▶ component: {}", id);
            },
            SubstateValue::Resource(_) => {
                println!("      ▶ resource: {}", id);
            },
            SubstateValue::TransactionReceipt(_) => {
                println!("      ▶ transaction_receipt: {}", id);
            },
            SubstateValue::Vault(vault) => {
                println!("      ▶ vault: {} {}", id, vault.resource_address());
            },
            SubstateValue::NonFungible(_) => {
                println!("      ▶ NFT: {}", id);
            },
            SubstateValue::ClaimedOutputTombstone(_) => {
                println!("      ▶ Layer 1 commitment: {}", id);
            },
            SubstateValue::Template(_) => {
                println!("      ▶ Template: {}", id);
            },
            SubstateValue::ValidatorFeePool(pool) => {
                println!("      ▶ Validator Fee Pool: {}", id);
                println!("        ▶ Total fees: {}", pool.amount());
            },
            SubstateValue::Utxo(_) => {
                println!("      ▶ UTXO:");
                let utxo_address = id.as_utxo_address().unwrap();
                println!("        ▶ Resource: {}", utxo_address.resource_address());
                println!("        ▶ id: {}", utxo_address.id());
            },
            SubstateValue::ConfidentialOutput(_) => {
                println!("      ▶ Confidential output:");
                let output_address = id.as_confidential_output_address().unwrap();
                println!("        ▶ Resource: {}", output_address.resource_address());
                println!("        ▶ commitment: {}", output_address.commitment());
            },
        }
        println!();
    }
    for (address, version) in diff.down_iter() {
        println!("🗑️ DOWN substate {} v{}", address, version,);
        println!(
            "      🧩 Substate address: {}",
            SubstateAddress::from_substate_id(address, *version)
        );
        println!();
    }
}

fn print_reject_reason(reason: &RejectReason) {
    println!("❌️ Transaction rejected: {}", reason);
}

pub fn summarize_finalize_result(finalize: &FinalizeResult) {
    println!("========= Substates =========");
    match finalize.result {
        TransactionResult::Accept(ref diff) => print_substate_diff(diff),
        TransactionResult::AcceptFeeRejectRest(ref diff, ref reason) => {
            print_substate_diff(diff);
            print_reject_reason(reason);
        },
        TransactionResult::Reject(ref reason) => print_reject_reason(reason),
    }

    println!();
    println!("========= LOGS =========");
    for log in &finalize.logs {
        println!("{}", log);
    }
}

#[derive(Debug, Clone)]
pub enum CliArg {
    String(String),
    U64(u64),
    U32(u32),
    U16(u16),
    U8(u8),
    I64(i64),
    I32(i32),
    I16(i16),
    I8(i8),
    Bool(bool),
    Blob(tari_bor::Value),
    NonFungibleId(NonFungibleId),
    SubstateId(SubstateId),
    TemplateAddress(TemplateAddress),
}

impl FromStr for CliArg {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if let Some(file) = s.strip_prefix('@') {
            let base64_data = fs::read_to_string(file).map_err(|e| anyhow!("Failed to read file {}: {}", file, e))?;
            return Ok(CliArg::Blob(decode_exact(&base64_decode(base64_data.trim())?)?));
        }

        if let Ok(v) = s.parse::<u64>() {
            return Ok(CliArg::U64(v));
        }
        if let Ok(v) = s.parse::<u32>() {
            return Ok(CliArg::U32(v));
        }
        if let Ok(v) = s.parse::<u16>() {
            return Ok(CliArg::U16(v));
        }
        if let Ok(v) = s.parse::<u8>() {
            return Ok(CliArg::U8(v));
        }
        if let Ok(v) = s.parse::<i64>() {
            return Ok(CliArg::I64(v));
        }
        if let Ok(v) = s.parse::<i32>() {
            return Ok(CliArg::I32(v));
        }
        if let Ok(v) = s.parse::<i16>() {
            return Ok(CliArg::I16(v));
        }
        if let Ok(v) = s.parse::<i8>() {
            return Ok(CliArg::I8(v));
        }
        if let Ok(v) = s.parse::<bool>() {
            return Ok(CliArg::Bool(v));
        }

        if let Some(v) = parse_template_address(s) {
            return Ok(CliArg::TemplateAddress(v));
        }

        if let Ok(v) = s.parse::<SubstateId>() {
            return Ok(CliArg::SubstateId(v));
        }

        if let Some(("nft", nft_id)) = s.split_once('_') {
            match NonFungibleId::try_from_canonical_string(nft_id) {
                Ok(v) => {
                    return Ok(CliArg::NonFungibleId(v));
                },
                Err(e) => {
                    eprintln!(
                        "WARN: '{}' is not a valid NonFungibleId ({:?}) and will be interpreted as a string",
                        s, e
                    );
                },
            }
        }
        Ok(CliArg::String(s.to_string()))
    }
}

impl CliArg {
    pub fn into_arg(self) -> InstructionArg {
        match self {
            CliArg::String(s) => call_arg!(s),
            CliArg::U64(v) => call_arg!(v),
            CliArg::U32(v) => call_arg!(v),
            CliArg::U16(v) => call_arg!(v),
            CliArg::U8(v) => call_arg!(v),
            CliArg::I64(v) => call_arg!(v),
            CliArg::I32(v) => call_arg!(v),
            CliArg::I16(v) => call_arg!(v),
            CliArg::I8(v) => call_arg!(v),
            CliArg::Bool(v) => call_arg!(v),
            CliArg::Blob(v) => InstructionArg::literal(v).unwrap(),
            CliArg::SubstateId(v) => match v {
                SubstateId::Component(v) => call_arg!(v),
                SubstateId::Resource(v) => call_arg!(v),
                SubstateId::Vault(v) => call_arg!(v),
                SubstateId::ClaimedOutputTombstone(v) => call_arg!(v),
                SubstateId::NonFungible(v) => call_arg!(v),
                SubstateId::TransactionReceipt(v) => call_arg!(v),
                SubstateId::Template(v) => call_arg!(v.as_template_address()),
                SubstateId::ValidatorFeePool(v) => call_arg!(v),
                SubstateId::Utxo(v) => call_arg!(v),
                SubstateId::ConfidentialOutput(v) => call_arg!(v),
            },
            CliArg::TemplateAddress(v) => call_arg!(v),
            CliArg::NonFungibleId(v) => call_arg!(v),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewResourceOutput {
    pub template_address: TemplateAddress,
    pub token_symbol: String,
}

impl FromStr for NewResourceOutput {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (template_address, token_symbol) = s
            .split_once(':')
            .ok_or_else(|| anyhow!("Expected template address and token symbol"))?;
        let template_address =
            parse_template_address(template_address).map_or_else(|| TemplateAddress::from_hex(template_address), Ok)?;
        Ok(NewResourceOutput {
            template_address,
            token_symbol: token_symbol.to_string(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct SpecificNonFungibleMintOutput {
    pub resource_address: ResourceAddress,
    pub non_fungible_id: NonFungibleId,
}

impl SpecificNonFungibleMintOutput {
    pub fn to_substate_address(&self) -> SubstateId {
        SubstateId::NonFungible(NonFungibleAddress::new(
            self.resource_address,
            self.non_fungible_id.clone(),
        ))
    }
}

impl FromStr for SpecificNonFungibleMintOutput {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (resource_address, non_fungible_id) = s
            .split_once(',')
            .ok_or_else(|| anyhow!("Expected resource address and non-fungible id"))?;
        let resource_address = SubstateId::from_str(resource_address)?;
        let resource_address = resource_address
            .as_resource_address()
            .ok_or_else(|| anyhow!("Expected resource address but got {}", resource_address))?;
        let non_fungible_id = non_fungible_id.strip_prefix("nft_").unwrap_or(non_fungible_id);
        let non_fungible_id =
            NonFungibleId::try_from_canonical_string(non_fungible_id).map_err(|e| anyhow!("{:?}", e))?;
        Ok(SpecificNonFungibleMintOutput {
            resource_address,
            non_fungible_id,
        })
    }
}

#[derive(Debug, Clone)]
pub struct NewNonFungibleMintOutput {
    pub resource_address: ResourceAddress,
    pub count: u8,
}

impl FromStr for NewNonFungibleMintOutput {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (resource_address, count_str) = s.split_once(',').unwrap_or((s, "1"));
        let resource_address = SubstateId::from_str(resource_address)?;
        let resource_address = resource_address
            .as_resource_address()
            .ok_or_else(|| anyhow!("Expected resource address but got {}", resource_address))?;
        Ok(NewNonFungibleMintOutput {
            resource_address,
            count: count_str.parse()?,
        })
    }
}

fn parse_globals(globals: Vec<String>) -> Result<HashMap<String, ManifestValue>, anyhow::Error> {
    let mut result = HashMap::with_capacity(globals.len());
    for global in globals {
        let (name, value) = global
            .split_once('=')
            .ok_or_else(|| anyhow!("Invalid global: {}", global))?;
        if let Ok(url) = url::Url::parse(value) {
            let blob = match url.scheme() {
                "file" => {
                    let contents = fs::read_to_string(url.path())
                        .map_err(|err| anyhow!("Failed to read file '{}': {}", url, err))?;

                    base64_decode(contents.trim())
                        .map_err(|err| anyhow!("Failed to decode base64 file '{}': {}", url, err))?
                },
                "data" => {
                    base64_decode(url.path()).map_err(|err| anyhow!("Failed to decode base64 '{}': {}", url, err))?
                },
                scheme => anyhow::bail!("Unsupported scheme '{}'", scheme),
            };
            result.insert(name.to_string(), ManifestValue::Value(decode_exact(&blob)?));
        } else {
            let value = value
                .parse()
                .map_err(|err| anyhow!("Failed to parse global '{}': {}", name, err))?;
            result.insert(name.to_string(), value);
        }
    }
    Ok(result)
}

fn parse_blobs(blobs: Vec<String>) -> Result<HashMap<String, Blob>, anyhow::Error> {
    let mut result = HashMap::with_capacity(blobs.len());
    for entry in blobs {
        let (name, path) = entry
            .split_once('=')
            .ok_or_else(|| anyhow!("Invalid blob argument '{}' (expected <name>=<path>)", entry))?;
        let bytes = fs::read(path).map_err(|err| anyhow!("Failed to read blob file '{}': {}", path, err))?;
        result.insert(name.to_string(), Blob::from(bytes));
    }
    Ok(result)
}

fn base64_decode<T: AsRef<[u8]>>(s: T) -> Result<Vec<u8>, base64::DecodeError> {
    use base64::Engine;
    base64::prelude::BASE64_STANDARD.decode(s)
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use base64::Engine;
    use tari_ootle_transaction::{Blobs, ComponentReference, args::WorkspaceOffsetId};
    use tari_template_lib::types::Amount;

    use super::*;

    #[test]
    fn cli_arg_parses_template_address_and_trimmed_base64_file() {
        let hex = "0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20";
        let canonical = format!("template_{hex}");
        let arg = CliArg::from_str(&canonical).unwrap();
        assert!(matches!(arg, CliArg::TemplateAddress(addr) if addr == TemplateAddress::from_hex(hex).unwrap()));

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let file_path = std::env::temp_dir().join(format!("tari_wallet_cli_arg_{}_{}.b64", std::process::id(), nanos));
        let cbor_bytes = tari_bor::encode(&42u64).unwrap();
        let encoded = format!("{}\n", base64::prelude::BASE64_STANDARD.encode(&cbor_bytes));
        fs::write(&file_path, encoded).unwrap();

        let file_arg = format!("@{}", file_path.display());
        let parsed = CliArg::from_str(&file_arg).unwrap();
        let _unused = fs::remove_file(&file_path);
        assert!(matches!(parsed, CliArg::Blob(tari_bor::Value::Integer(42))));
    }

    #[test]
    fn specific_non_fungible_mint_output_parses_canonical_and_prefixed_ids() {
        let res_str = "resource_0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20";
        let out_u32 = SpecificNonFungibleMintOutput::from_str(&format!("{res_str},u32_42")).unwrap();
        assert_eq!(out_u32.non_fungible_id, NonFungibleId::from_u32(42));

        let out_prefixed = SpecificNonFungibleMintOutput::from_str(&format!("{res_str},nft_str_my_token")).unwrap();
        assert_eq!(
            out_prefixed.non_fungible_id,
            NonFungibleId::try_from_string("my_token").unwrap()
        );
    }

    #[test]
    fn new_resource_output_accepts_canonical_and_hex_template_address() {
        let hex = "0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20";
        let from_hex = NewResourceOutput::from_str(&format!("{hex}:TKN")).unwrap();
        let from_canonical = NewResourceOutput::from_str(&format!("template_{hex}:TKN")).unwrap();
        assert_eq!(from_hex.template_address, from_canonical.template_address);
        assert_eq!(from_canonical.token_symbol, "TKN");
    }

    #[test]
    fn send_accepts_source_account_flag_spellings() {
        use clap::Parser;

        use crate::{cli::Cli, command::Command};

        let resource = "resource_0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20";
        let destination = "0a0b0c0d";
        for flag in ["--source-account-name", "--account", "-a"] {
            let cli = Cli::try_parse_from([
                "tari_ootle_wallet_cli",
                "transactions",
                "send",
                "100",
                resource,
                destination,
                "--max-fee",
                "1000",
                flag,
                "my_account",
            ])
            .unwrap();
            let Command::Transactions(TransactionSubcommand::Send(args)) = cli.command else {
                panic!("expected transactions send");
            };
            assert!(
                matches!(&args.source_account_name, Some(ComponentAddressOrName::Name(name)) if name == "my_account"),
                "{flag} should set the source account"
            );
        }
    }

    fn sample_common_args(max_fee: u64) -> CommonSubmitArgs {
        CommonSubmitArgs {
            wait_for_result_timeout_secs: None,
            inputs: vec![],
            detect_inputs: None,
            version: None,
            dump_outputs_into: None,
            dry_run: false,
            max_fee,
            fee_account: None,
            min_epoch: Some(3),
            max_epoch: Some(15),
        }
    }

    #[test]
    fn build_submit_transaction_pays_fee_in_fee_phase_and_routes_dump_output() {
        let fee_account = ComponentAddress::from_array([0x11; 32]);
        let dump_account = ComponentAddress::from_array([0x22; 32]);
        let target_template = TemplateAddress::from_array([0x33; 32]);
        let common = sample_common_args(1_500);
        let ctx = TxBuildContext {
            fee_account_address: fee_account,
            network_byte: 0x10,
            max_epoch: Epoch(15),
            dump_account_address: Some(dump_account),
            common: &common,
        };
        let instruction = Instruction::CallFunction {
            address: target_template,
            function: "mint".try_into().unwrap(),
            args: vec![],
        };

        let tx = build_submit_transaction(&ctx, instruction.clone());

        assert_eq!(tx.min_epoch(), Some(Epoch(3)));
        assert_eq!(tx.max_epoch(), Epoch(15));
        assert_eq!(tx.fee_instructions(), &[Instruction::CallMethod {
            call: ComponentReference::Address(fee_account),
            method: "pay_fee".try_into().unwrap(),
            args: vec![call_arg!(Amount::from(1_500u64))],
        }]);
        assert_eq!(tx.instructions(), &[
            instruction,
            Instruction::PutLastInstructionOutputOnWorkspace { key: 0 },
            Instruction::CallMethod {
                call: ComponentReference::Address(dump_account),
                method: "deposit".try_into().unwrap(),
                args: vec![InstructionArg::Workspace(WorkspaceOffsetId::new(0))],
            },
        ]);
    }

    #[test]
    fn build_manifest_transaction_uses_default_pay_fee_when_manifest_fee_is_empty() {
        let fee_account = ComponentAddress::from_array([0x44; 32]);
        let common = sample_common_args(2_000);
        let ctx = TxBuildContext {
            fee_account_address: fee_account,
            network_byte: 0x10,
            max_epoch: Epoch(15),
            dump_account_address: None,
            common: &common,
        };
        let manifest_instructions = ManifestInstructions {
            instructions: vec![Instruction::DropAllProofsInWorkspace],
            fee_instructions: vec![],
            blobs: Blobs::empty(),
        };

        let tx = build_manifest_transaction(&ctx, manifest_instructions).unwrap();

        assert_eq!(tx.fee_instructions(), &[Instruction::CallMethod {
            call: ComponentReference::Address(fee_account),
            method: "pay_fee".try_into().unwrap(),
            args: vec![call_arg!(2_000u64)],
        }]);
        assert_eq!(tx.instructions(), &[Instruction::DropAllProofsInWorkspace]);
        assert!(tx.blobs().is_empty());
    }

    #[test]
    fn build_manifest_transaction_preserves_custom_fee_blobs_and_dump_account() {
        let fee_account = ComponentAddress::from_array([0x55; 32]);
        let custom_fee_component = ComponentAddress::from_array([0x66; 32]);
        let dump_account = ComponentAddress::from_array([0x77; 32]);
        let common = sample_common_args(2_500);
        let ctx = TxBuildContext {
            fee_account_address: fee_account,
            network_byte: 0x10,
            max_epoch: Epoch(15),
            dump_account_address: Some(dump_account),
            common: &common,
        };
        let custom_fee = Instruction::CallMethod {
            call: ComponentReference::Address(custom_fee_component),
            method: "pay_custom_fee".try_into().unwrap(),
            args: vec![call_arg!(900u64)],
        };
        let blob = Blob::from(vec![0xde, 0xad, 0xbe, 0xef]);
        let manifest_instructions = ManifestInstructions {
            instructions: vec![
                Instruction::PublishTemplate {
                    binary: 0,
                    metadata_hash: None,
                },
                Instruction::PutLastInstructionOutputOnWorkspace { key: 0 },
            ],
            fee_instructions: vec![custom_fee.clone()],
            blobs: Blobs::from_vec(vec![blob.clone()]),
        };

        let tx = build_manifest_transaction(&ctx, manifest_instructions).unwrap();

        assert_eq!(tx.fee_instructions(), &[custom_fee]);
        assert_eq!(tx.blobs().as_slice(), &[blob]);
        assert!(tx.validate_blob_references().is_ok());
        assert_eq!(tx.instructions(), &[
            Instruction::PublishTemplate {
                binary: 0,
                metadata_hash: None,
            },
            Instruction::PutLastInstructionOutputOnWorkspace { key: 0 },
            Instruction::PutLastInstructionOutputOnWorkspace { key: 1 },
            Instruction::CallMethod {
                call: ComponentReference::Address(dump_account),
                method: "deposit".try_into().unwrap(),
                args: vec![InstructionArg::Workspace(WorkspaceOffsetId::new(1))],
            },
        ]);
    }
}
