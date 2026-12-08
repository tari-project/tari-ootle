//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

mod cli;
mod transaction_writer;

use std::{
    collections::HashMap,
    fs,
    io,
    io::{BufRead, Seek, SeekFrom, Write, stdout},
    path::Path,
};

use anyhow::anyhow;
use bounded_vec::BoundedVec;
use cli::Cli;
use tari_crypto::{keys::SecretKey, ristretto::RistrettoSecretKey, tari_utilities::hex::Hex};
use tari_engine_types::substate::SubstateId;
use tari_indexer_client::{
    rest_api_client::IndexerRestApiClient,
    types::{GetSubstatesRequest, MAX_SUBSTATES_PER_FETCH},
};
use tari_ootle_common_types::{Epoch, InputDeclaration};
use tari_ootle_transaction::{Blob, Network};
use tari_template_lib_types::{TemplateAddress, VaultId};
use tari_transaction_manifest::ManifestValue;
use transaction_generator::{
    BoxedTransactionBuilder,
    read_number_of_transactions,
    read_transactions,
    transaction_builders::{
        accounts::{account_address, account_keypair},
        free_coins,
        manifest,
        transfers,
    },
};
use url::Url;

use crate::{
    cli::{AccountsArgs, Flood, SubCommand, WriteArgs},
    transaction_writer::write_transactions,
};

fn main() -> anyhow::Result<()> {
    let cli = Cli::init();
    match cli.sub_command {
        SubCommand::Write(args) => {
            if !args.overwrite && args.output_file.exists() {
                anyhow::bail!("Output file {} already exists", args.output_file.display());
            }

            let timer = std::time::Instant::now();
            println!("Generating and writing {} transactions", args.num_transactions,);

            let max_epoch = resolve_max_epoch(&args)?;
            println!("Transactions are valid until epoch {max_epoch}");

            let builder = get_transaction_builder(&args, max_epoch)?;
            let mut file = std::fs::File::create(&args.output_file)?;
            write_transactions(
                args.num_transactions,
                builder,
                &|_| {
                    print!(".");
                    stdout().flush().unwrap()
                },
                &mut file,
            )?;
            println!();
            let size = file.metadata()?.len() / 1024 / 1024;
            println!(
                "Wrote {} transactions to {} ({} MiB) in {:.2?}",
                args.num_transactions,
                args.output_file.display(),
                size,
                timer.elapsed()
            );
        },
        SubCommand::Read(args) => {
            let mut file = fs::File::open(args.input_file)?;

            let num_transactions = read_number_of_transactions(&mut file)?;
            println!("Number of transactions: {}", num_transactions);
            file.seek(SeekFrom::Start(0))?;
            let receiver = read_transactions(file, 0)?;

            while let Ok(transaction) = receiver.recv() {
                println!("Read transaction: {}", transaction.calculate_id());
            }
        },
        SubCommand::Accounts(args) => list_accounts(&args)?,
    }

    Ok(())
}

/// The epoch the generated transactions expire in: either the operator's explicit choice, or the
/// indexer's current epoch plus the requested window.
///
/// `max_epoch` is signed over, so it is fixed at generation time and cannot be refreshed when the
/// file is submitted. A file whose window has passed by then is rejected transaction by transaction,
/// which is why this reads the live epoch rather than making the operator supply a number.
fn resolve_max_epoch(args: &WriteArgs) -> anyhow::Result<Epoch> {
    if let Some(max_epoch) = args.max_epoch {
        return Ok(Epoch(max_epoch));
    }

    let client = IndexerRestApiClient::connect(args.indexer_url.clone())?;
    let stats = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(client.get_epoch_manager_stats())
        .map_err(|e| {
            anyhow!(
                "Could not read the current epoch from indexer {}: {e}. Pass --max-epoch to choose the validity \
                 window without an indexer.",
                args.indexer_url
            )
        })?;

    Ok(Epoch(stats.current_epoch.as_u64().saturating_add(args.validity_epochs)))
}

fn get_transaction_builder(args: &WriteArgs, max_epoch: Epoch) -> anyhow::Result<BoxedTransactionBuilder> {
    let network = args.network.unwrap_or(Network::LocalNet);
    match args.manifest.as_ref() {
        Some(manifest) => {
            if args.random_signer && args.signer_secret_key.is_none() {
                anyhow::bail!(
                    "--random-signer requires --signer: a fresh random key seals each transaction, while the --signer \
                     key is added as an additional signer (e.g. it owns the fee-paying account and authorises pay_fee)"
                );
            }
            let signer_key = args
                .signer_secret_key
                .as_ref()
                .map(|s| RistrettoSecretKey::from_hex(s))
                .transpose()
                .map_err(|_| anyhow!("Failed to parse secret"))?
                .unwrap_or_else(|| RistrettoSecretKey::random(&mut rand::rng()));
            let manifest_args = load_manifest_args(&args.manifest_args, args.manifest_args_file.as_deref())?;
            let templates = parse_templates(&args.templates)?;
            let inputs = parse_inputs(&args.inputs)?;
            let blobs = parse_blobs(&args.blobs)?;
            manifest::builder(
                signer_key,
                network,
                manifest,
                manifest_args,
                templates,
                inputs,
                blobs,
                args.random_signer,
                max_epoch,
            )
        },
        None => match args.flood {
            Flood::Faucet => match args.account_seed {
                Some(seed) => Ok(Box::new(free_coins::seeded_builder(network, max_epoch, seed))),
                None => Ok(Box::new(free_coins::builder(network, max_epoch))),
            },
            Flood::Transfers => {
                let seed = args.account_seed.ok_or_else(|| {
                    anyhow!(
                        "--flood transfers spends from the accounts a faucet flood funded: pass the --account-seed \
                         that flood used"
                    )
                })?;
                let vaults = resolve_account_vaults(&args.indexer_url, seed, args.num_transactions)?;
                Ok(Box::new(transfers::builder(network, max_epoch, seed, vaults)))
            },
        },
    }
}

fn list_accounts(args: &AccountsArgs) -> anyhow::Result<()> {
    let seed = args.account_seed;
    let client = IndexerRestApiClient::connect(args.indexer_url.clone())?;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let vaults = fetch_account_vaults(&client, &runtime, &args.indexer_url, seed, args.num_accounts)?;

    let held = vaults.iter().flatten().copied().collect::<Vec<_>>();
    let mut balances = HashMap::with_capacity(held.len());
    for chunk in held.chunks(MAX_SUBSTATES_PER_FETCH) {
        let requests = BoundedVec::<_, 1, 50>::from_vec(chunk.iter().map(|&vault| SubstateId::Vault(vault)).collect())
            .map_err(|e| anyhow!("Could not batch vault lookups: {e}"))?;
        let response = runtime
            .block_on(client.fetch_substates(GetSubstatesRequest {
                requests,
                cached_only: false,
                include_proofs: false,
            }))
            .map_err(|e| {
                anyhow!(
                    "Could not read the vaults of seed {seed} from indexer {}: {e}",
                    args.indexer_url
                )
            })?;
        for &vault in chunk {
            let value = response
                .substates
                .get(&SubstateId::Vault(vault))
                .ok_or_else(|| anyhow!("Indexer {} does not serve vault {vault}", args.indexer_url))?
                .value()
                .decode()
                .map_err(|e| anyhow!("Could not decode vault {vault}: {e}"))?;
            let balance = value
                .vault()
                .ok_or_else(|| anyhow!("Substate {vault} is not a vault"))?
                .balance();
            balances.insert(vault, balance);
        }
    }

    let mut out = stdout().lock();
    for (index, vault) in (0..args.num_accounts).zip(&vaults) {
        let (_, public_key) = account_keypair(seed, index);
        let address = account_address(&public_key);
        let balance = vault.map_or_else(|| "-".to_string(), |vault| balances[&vault].to_string());
        writeln!(out, "{index} {} {address} {balance}", public_key.to_hex())?;
    }
    Ok(())
}

/// The TARI vault of each of the first `count` accounts derived from `seed`, in account order.
fn resolve_account_vaults(indexer_url: &Url, seed: u64, count: u64) -> anyhow::Result<Vec<VaultId>> {
    let client = IndexerRestApiClient::connect(indexer_url.clone())?;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    fetch_account_vaults(&client, &runtime, indexer_url, seed, count)?
        .into_iter()
        .enumerate()
        .map(|(index, vault)| {
            vault.ok_or_else(|| {
                anyhow!(
                    "Account {index} of seed {seed} does not exist. Fund the accounts first, with a faucet flood of \
                     at least {count} transactions and `--account-seed {seed}`, or by depositing to the addresses \
                     `accounts --account-seed {seed}` lists."
                )
            })
        })
        .collect()
}

/// The TARI vault of each of the first `count` accounts derived from `seed`, in account order, or `None` for an
/// account the network does not hold.
///
/// A vault id is allocated from the hash of the transaction that created it, so it is read from the indexer rather
/// than derived. A funded account holds exactly one vault.
fn fetch_account_vaults(
    client: &IndexerRestApiClient,
    runtime: &tokio::runtime::Runtime,
    indexer_url: &Url,
    seed: u64,
    count: u64,
) -> anyhow::Result<Vec<Option<VaultId>>> {
    let indices = (0..count).collect::<Vec<_>>();
    let mut vaults = Vec::with_capacity(indices.len());
    for chunk in indices.chunks(MAX_SUBSTATES_PER_FETCH) {
        let addresses = chunk
            .iter()
            .map(|&index| account_address(&account_keypair(seed, index).1))
            .collect::<Vec<_>>();
        let requests = BoundedVec::<_, 1, 50>::from_vec(
            addresses
                .iter()
                .map(|&address| SubstateId::Component(address))
                .collect(),
        )
        .map_err(|e| anyhow!("Could not batch account lookups: {e}"))?;
        let response = runtime
            .block_on(client.fetch_substates(GetSubstatesRequest {
                requests,
                cached_only: false,
                include_proofs: false,
            }))
            .map_err(|e| anyhow!("Could not read the accounts of seed {seed} from indexer {indexer_url}: {e}"))?;

        for (&index, address) in chunk.iter().zip(&addresses) {
            let value = response
                .substates
                .get(&SubstateId::Component(*address))
                .map(|substate| substate.value().decode())
                .transpose()
                .map_err(|e| anyhow!("Could not decode account {index} of seed {seed} ({address}): {e}"))?;
            let Some(value) = value else {
                vaults.push(None);
                continue;
            };
            let component = value
                .component()
                .ok_or_else(|| anyhow!("Account {index} of seed {seed} ({address}) is not a component"))?;
            let indexed = component
                .body
                .to_indexed_well_known_types()
                .map_err(|e| anyhow!("Could not read the vaults of account {index} ({address}): {e}"))?;
            match indexed.vault_ids() {
                [vault] => vaults.push(Some(*vault)),
                found => anyhow::bail!(
                    "Account {index} of seed {seed} ({address}) holds {} vaults, but a transfers flood spends only \
                     its TARI vault",
                    found.len()
                ),
            }
        }
    }
    Ok(vaults)
}

fn parse_inputs(items: &[String]) -> anyhow::Result<Vec<InputDeclaration>> {
    items
        .iter()
        .map(|s| {
            s.trim()
                .parse::<InputDeclaration>()
                .map_err(|e| anyhow!("Invalid --input '{}': {}", s, e))
        })
        .collect()
}

fn parse_blobs(items: &[String]) -> anyhow::Result<HashMap<String, Blob>> {
    items
        .iter()
        .map(|s| {
            let (name, path) = s
                .split_once('=')
                .ok_or_else(|| anyhow!("Invalid --blob mapping '{}' (expected <name>=<file_path>)", s))?;
            let name = name.trim();
            let path = path.trim();
            if name.is_empty() || path.is_empty() {
                anyhow::bail!("Invalid --blob mapping '{}' (expected <name>=<file_path>)", s);
            }
            let bytes =
                fs::read(path).map_err(|e| anyhow!("Failed to read blob '{}' from file '{}': {}", name, path, e))?;
            Ok((name.to_string(), Blob::from(bytes)))
        })
        .collect()
}

fn parse_templates(items: &[String]) -> anyhow::Result<HashMap<String, TemplateAddress>> {
    items
        .iter()
        .map(|s| {
            let (alias, address) = s
                .split_once('=')
                .ok_or_else(|| anyhow!("Invalid template mapping '{}' (expected <alias>=template_<hex>)", s))?;
            let trimmed = address.trim();
            let hex = trimmed.strip_prefix("template_").unwrap_or(trimmed).trim();
            let address = TemplateAddress::from_hex(hex)
                .map_err(|_| anyhow!("Invalid template address for '{}': {}", alias, trimmed))?;
            Ok((alias.trim().to_string(), address))
        })
        .collect()
}

fn load_manifest_args(
    cli_args: &[String],
    args_file: Option<&Path>,
) -> Result<HashMap<String, ManifestValue>, anyhow::Error> {
    let mut manifest_args = HashMap::new();
    if let Some(args_file) = args_file {
        let file = io::BufReader::new(fs::File::open(args_file)?);
        for ln in file.lines() {
            let ln = ln?;
            let line = ln.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = parse_arg(line)?;
            manifest_args.insert(key, value);
        }
    }
    manifest_args.extend(parse_args(cli_args)?);
    Ok(manifest_args)
}

fn parse_args(globals: &[String]) -> Result<HashMap<String, ManifestValue>, anyhow::Error> {
    globals.iter().map(|s| parse_arg(s)).collect()
}

fn parse_arg(arg: &str) -> Result<(String, ManifestValue), anyhow::Error> {
    let (name, value) = arg.split_once('=').ok_or_else(|| anyhow!("Invalid arg: {}", arg))?;
    let value = value
        .trim()
        .parse()
        .map_err(|err| anyhow!("Failed to parse arg '{}': {}", name, err))?;
    Ok((name.trim().to_string(), value))
}

#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;

    struct TempFile(PathBuf);

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _unused = fs::remove_file(&self.0);
        }
    }

    #[test]
    fn load_manifest_args_propagates_errors_from_args_file() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let temp = TempFile(std::env::temp_dir().join(format!("tx_gen_args_{}_{}.txt", std::process::id(), nanos)));

        fs::write(&temp.0, "# comment\n\ncount = 42\n").unwrap();
        let parsed = load_manifest_args(&[], Some(&temp.0)).unwrap();
        assert!(parsed.contains_key("count"));

        fs::write(&temp.0, "count = 42\nmalformed_line_without_equals\n").unwrap();
        let err = load_manifest_args(&[], Some(&temp.0)).unwrap_err();
        assert!(err.to_string().contains("Invalid arg"));
    }

    #[test]
    fn cli_args_override_args_file_entries() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let temp = TempFile(std::env::temp_dir().join(format!(
            "tx_gen_args_override_{}_{}.txt",
            std::process::id(),
            nanos
        )));

        fs::write(&temp.0, "count = 42\nother = 7\n").unwrap();
        let parsed = load_manifest_args(&["count=99".to_string()], Some(&temp.0)).unwrap();
        assert_eq!(parsed["count"].to_value().unwrap(), tari_bor::Value::Integer(99.into()));
        assert_eq!(parsed["other"].to_value().unwrap(), tari_bor::Value::Integer(7.into()));
    }
}
