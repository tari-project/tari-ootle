// Copyright 2021. The Tari Project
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

mod exit_signals;

use std::{fs, panic, path::Path, process};

use anyhow::Context;
use log::*;
use ootle_byte_type::ToByteType;
use serde_json::json;
use tari_common::initialize_logging;
use tari_crypto::tari_utilities::ByteArray;
use tari_ootle_app_utilities::configuration::load_configuration;
use tari_ootle_wallet_sdk::cipher_seed::CipherSeedRestore;
use tari_ootle_walletd::{
    cli::{Cli, Subcommand},
    config::ApplicationConfig,
    init_os_keyring_store,
    init_wallet_store,
    initialize_wallet_sdk,
    install_default_crypto_provider,
    reset_wallet_passkeys,
    run_tari_ootle_walletd,
};
use tari_shutdown::Shutdown;

use crate::exit_signals::ExitSignals;

const LOG_TARGET: &str = "tari::wallet_daemon";

#[allow(clippy::too_many_lines)]
#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    // Set up a panic hook which prints the default rust panic message but also exits the process. This makes a panic in
    // any thread "crash" the system instead of silently continuing.
    let default_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        default_hook(info);
        process::exit(1);
    }));

    install_default_crypto_provider();

    let mut cli = Cli::init();
    let config_path = cli.common.config_path();
    let cfg = load_configuration(config_path, true, &cli, Some(cli.network()))?;
    let mut config = ApplicationConfig::load_from(&cfg)?;

    config.ootle_wallet_daemon.network = cli.network();
    if let Some(password) = cli.override_keyring_password.take() {
        config.ootle_wallet_daemon.override_keyring_password = Some(password);
    }

    if config.ootle_wallet_daemon.override_keyring_password.is_none() {
        init_os_keyring_store();
    }

    match &cli.command {
        Some(Subcommand::Run) | None => run(cli, config).await?,
        Some(Subcommand::ResetPasskeys) => {
            let deleted = reset_wallet_passkeys(&config)?;
            println!(
                "Removed {deleted} WebAuthn passkey(s). Restart the wallet daemon to invalidate any active sessions \
                 and generate a new setup token."
            );
            return Ok(());
        },
        Some(Subcommand::CreateAccount {
            name,
            key_index,
            set_active: _,
            output_path,
        }) => {
            let wallet_store = init_wallet_store(&config)?;
            let mut sdk = initialize_wallet_sdk(&config, wallet_store)?;
            sdk.initialize_cipher_seed(
                cli.wallet_restore
                    .seed_words
                    .as_ref()
                    .map(CipherSeedRestore::FromSeedWords)
                    .unwrap_or_default(),
            )?;
            let km = sdk.key_manager_api();
            let accounts_api = sdk.accounts_api();
            let is_default = !accounts_api.has_default_account()?;
            let created = match key_index {
                Some(index) => accounts_api.create_account_at_index(name.as_deref(), is_default, *index)?,
                None => accounts_api.create_next_account(name.as_deref(), is_default)?,
            };
            let account = &created.account;

            let view_only_secret = km.get_key(account.view_only_key_id)?;
            let view_only_public_key = view_only_secret.to_public_key().to_byte_type();

            let json = json!({
                "component_address": account.component_address,
                "address": created.address,
                "account_public_key": account.owner_public_key,
                "view_only_public_key": view_only_public_key,
                "view_only_private_key": hex::encode(view_only_secret.secret().as_bytes()),
                "key_index": account.view_only_key_id,
            });
            match output_path {
                Some(path) => {
                    write_private_json(path, &json)?;
                    println!("Key written to {}", path.display());
                },
                None => {
                    println!("{}", json);
                },
            }

            return Ok(());
        },
        Some(Subcommand::NewViewableBalanceKey { key_index, output_path }) => {
            let wallet_store = init_wallet_store(&config)?;
            let mut sdk = initialize_wallet_sdk(&config, wallet_store)?;
            sdk.initialize_cipher_seed(
                cli.wallet_restore
                    .seed_words
                    .as_ref()
                    .map(CipherSeedRestore::FromSeedWords)
                    .unwrap_or_default(),
            )?;
            let km = sdk.key_manager_api();
            let key = km.get_elgamal_encrypted_view_key(*key_index)?;
            let public_key = key.to_public_key().to_byte_type();

            let json = json!({
                "viewable_balance_public_key": public_key,
                "viewable_balance_private_key": hex::encode(key.key.as_bytes()),
                "key_index": key_index,
            });
            match output_path {
                Some(path) => {
                    write_private_json(path, &json)?;
                    println!("Key written to {}", path.display());
                },
                None => {
                    println!("{}", json);
                },
            }

            return Ok(());
        },
        Some(Subcommand::Reset { confirm }) => {
            let network = cli.network();
            if !network.is_testnet() {
                anyhow::bail!("The reset command is not available on mainnet");
            }

            let db_path = config.to_data_dir().join("wallet.sqlite");

            println!(
                "This command is intended for testnet resets only.\nIt will move the wallet database at '{}' to a \
                 .bak file, removing all accounts,\ntransactions, balances and other on-chain state.\nYour seed key \
                 is preserved in the OS keyring and can be used to recover accounts.",
                db_path.display()
            );

            if !confirm {
                use std::io::Write;
                print!("\nAre you sure you want to reset the wallet? Type 'yes' to continue: ");
                std::io::stdout().flush()?;
                let mut input = String::new();
                tokio::io::AsyncBufReadExt::read_line(&mut tokio::io::BufReader::new(tokio::io::stdin()), &mut input)
                    .await?;
                if input.trim() != "yes" {
                    println!("Reset cancelled.");
                    return Ok(());
                }
            }

            let timestamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .context("System time is before the UNIX epoch")?
                .as_secs();
            let bak_path = db_path.with_extension(format!("sqlite.{timestamp}.bak"));
            let moved = tari_ootle_wallet_storage_sqlite::move_database(&db_path, &bak_path)
                .context("Failed to move wallet database")?;
            if moved {
                println!(
                    "Wallet database moved to '{}'.\nThe wallet will be recreated on next startup.",
                    bak_path.display()
                );
            } else {
                println!("No wallet database found at '{}'. Nothing to reset.", db_path.display());
            }

            return Ok(());
        },
        Some(Subcommand::SeedWords) => {
            let wallet_store = init_wallet_store(&config)?;
            let mut sdk = initialize_wallet_sdk(&config, wallet_store)?;
            sdk.initialize_cipher_seed(
                cli.wallet_restore
                    .seed_words
                    .as_ref()
                    .map(CipherSeedRestore::FromSeedWords)
                    .unwrap_or(CipherSeedRestore::CreateNewIfRequired),
            )?;
            let seed_words = sdk
                .load_seed_words()?
                .expect("Bug: seed words were initialized however load_seed_words returned None");
            println!("{}", seed_words.join(" ").reveal())
        },
    }

    Ok(())
}

async fn run(cli: Cli, config: ApplicationConfig) -> Result<(), anyhow::Error> {
    // Remove the file if it was left behind by a previous run
    let _file = fs::remove_file(config.common.base_path.join("pid"));

    let shutdown = Shutdown::new();
    let shutdown_signal = shutdown.to_signal();

    if let Err(e) = initialize_logging(
        &cli.common.log_config_path("ootle_wallet_daemon"),
        config.common.base_path(),
        include_str!("../log4rs_sample.yml"),
    ) {
        eprintln!("{}", e);
        return Err(e.into());
    }

    info!(
        target: LOG_TARGET,
        "📂 Base directory: {}",
        config.common.base_path().display()
    );

    let mut exit_signals = ExitSignals::register().context("Failed to listen for exit signals")?;
    tokio::spawn(async move {
        let signal = exit_signals.recv().await;
        info!(target: LOG_TARGET, "🛑 Received {signal}. Shutting down. Send it again to exit at once.");
        shutdown.trigger();
        let signal = exit_signals.recv().await;
        warn!(target: LOG_TARGET, "🛑 Received {signal} again. Exiting without waiting for the shutdown.");
        process::exit(1);
    });

    run_tari_ootle_walletd(config, cli.wallet_restore.seed_words.as_ref(), shutdown_signal).await
}

/// Writes private key JSON atomically with owner-only (`0o600`) permissions on Unix.
fn write_private_json(path: &Path, json: &serde_json::Value) -> anyhow::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).context("failed to create parent directory for key file")?;

    let mut temp = tempfile::NamedTempFile::new_in(parent).context("failed to create temporary key file")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))
            .context("failed to set owner-only permissions on key file")?;
    }
    serde_json::to_writer_pretty(temp.as_file_mut(), json).context("failed to encode key json to file")?;
    temp.as_file().sync_all().context("failed to flush key file to disk")?;
    temp.persist(path)
        .map_err(|e| e.error)
        .context("failed to persist key file")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log4rs_sample_config_builds_with_enabled_features() {
        let log_dir = tempfile::tempdir().unwrap();
        let yaml = include_str!("../log4rs_sample.yml").replace("{{log_dir}}", log_dir.path().to_str().unwrap());
        let config: log4rs::config::RawConfig = serde_saphyr::from_str(&yaml).unwrap();
        log4rs::config::create_raw_config(config).unwrap();
    }

    #[test]
    fn write_private_json_writes_atomically_with_owner_only_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("keys").join("view_key.json");
        let payload = json!({ "view_only_private_key": "deadbeef" });

        write_private_json(&nested, &payload).unwrap();
        let written: serde_json::Value = serde_json::from_str(&fs::read_to_string(&nested).unwrap()).unwrap();
        assert_eq!(written, payload);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&nested).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);

            // Overwriting a pre-existing world-readable file replaces it atomically with 0o600 permissions.
            fs::set_permissions(&nested, fs::Permissions::from_mode(0o644)).unwrap();
            let updated = json!({ "view_only_private_key": "cafebabe" });
            write_private_json(&nested, &updated).unwrap();
            let updated_mode = fs::metadata(&nested).unwrap().permissions().mode() & 0o777;
            assert_eq!(updated_mode, 0o600);
            let reread: serde_json::Value = serde_json::from_str(&fs::read_to_string(&nested).unwrap()).unwrap();
            assert_eq!(reread, updated);
        }

        let entries: Vec<_> = fs::read_dir(dir.path().join("keys"))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(entries.len(), 1);
    }
}
