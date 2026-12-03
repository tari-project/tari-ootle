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

pub mod cli;
pub mod config;
mod handlers;
mod server;
mod services;
mod webrtc;

use std::{fs, io::IsTerminal, panic, pin, process, time::Duration};

use log::*;
use tari_common_types::seeds::seed_words::SeedWords;
use tari_crypto::{keys::SecretKey, ristretto::RistrettoSecretKey};
use tari_ootle_address::Network;
use tari_ootle_app_utilities::genesis_resources::{get_public_identity_resource, get_stealth_tari_resource};
use tari_ootle_common_types::{NumPreshards, optional::Optional};
use tari_ootle_wallet_sdk::{
    WalletSdk as Sdk,
    WalletSdkConfig,
    WalletSdkSpec,
    apis::config::{ConfigApi, ConfigKey},
    cipher_seed::CipherSeedRestore,
    local_key_store::LocalKeyStore,
    models::EpochBirthday,
};
use tari_ootle_wallet_sdk_services::{
    account_recovery::AccountRecoveryService,
    indexer_rest_api::IndexerRestApiNetworkInterface,
    notify::Notify,
};
use tari_ootle_wallet_storage_sqlite::SqliteWalletStore;
use tari_shutdown::ShutdownSignal;
use tari_utilities::{SafePassword, hex::Hex};
use url::Url;

use crate::{
    config::{ApplicationConfig, WalletDaemonAuth},
    handlers::{
        HandlerContext,
        auth::{cookie::CookieFileGuard, create_authenticator},
    },
    services::spawn_services,
};

const LOG_TARGET: &str = "tari::ootle::wallet_daemon";

// TODO: must match the global network value. All testnets currently have 256 pre-shards.
const NUM_PRESHARDS: NumPreshards = NumPreshards::current();

pub struct OotleWalletDaemonSpec;

impl WalletSdkSpec for OotleWalletDaemonSpec {
    type KeyStore = LocalKeyStore;
    type NetworkInterface = IndexerRestApiNetworkInterface;
    type Store = SqliteWalletStore;
}

pub type WalletSdk = Sdk<OotleWalletDaemonSpec>;

/// Installs aws-lc-rs as the process-wide rustls `CryptoProvider`.
///
/// reqwest enables rustls/aws-lc-rs and webrtc's dtls enables rustls/ring, so rustls cannot choose a process default
/// by itself and DTLS panics when it builds its certificate verifier. Call this once at startup, before any TLS or DTLS
/// is used. A provider that is already installed stays in place.
pub fn install_default_crypto_provider() {
    if rustls::crypto::aws_lc_rs::default_provider().install_default().is_err() {
        debug!(target: LOG_TARGET, "A rustls CryptoProvider is already installed; keeping it");
    }
}

#[allow(clippy::too_many_lines)]
pub async fn run_tari_ootle_walletd(
    mut config: ApplicationConfig,
    seed_words: Option<&SeedWords>,
    shutdown_signal: ShutdownSignal,
) -> Result<(), anyhow::Error> {
    // Uncomment to enable tokio tracing via tokio-console
    // console_subscriber::init();

    config.ootle_wallet_daemon.validate()?;

    let wallet_store = init_wallet_store(&config)?;
    let mut wallet_sdk: WalletSdk = initialize_wallet_sdk(&config, wallet_store.clone())?;

    info!(
        target: LOG_TARGET,
        "🟢 Starting wallet on {} connected to indexer {} (one of {} configured)",
        wallet_sdk.network(),
        wallet_sdk.get_network_interface().get_endpoint(),
        wallet_sdk.get_network_interface().get_endpoints().len(),
    );

    let needs_seed_recovery =
        wallet_sdk.initialize_cipher_seed(seed_words.map(CipherSeedRestore::FromSeedWords).unwrap_or_default())?;

    // Insert genesis resources
    let (xtr_addr, xtr_resx) = get_stealth_tari_resource(wallet_sdk.network());
    wallet_sdk.resources_api().upsert_resource(&xtr_addr, &xtr_resx)?;
    let (addr, resx) = get_public_identity_resource();
    wallet_sdk.resources_api().upsert_resource(&addr, &resx)?;

    let notify = Notify::new(100);
    let burn_proof_dir = config.ootle_wallet_daemon.get_burn_proof_dir(wallet_sdk.network());
    let services = spawn_services(
        shutdown_signal.clone(),
        notify.clone(),
        wallet_sdk.clone(),
        burn_proof_dir,
        config.ootle_wallet_daemon.auto_claim_burns,
        config.ootle_wallet_daemon.max_fee_limit,
    );

    // trigger account scanning if needed
    if needs_seed_recovery {
        let cipher_seed_birthday = wallet_sdk.key_manager_api().get_cipher_seed_birthday_epoch()?;
        let scanner = AccountRecoveryService::new(
            wallet_sdk.clone(),
            services.account_monitor_handle.clone(),
            services.utxo_scanner_handle.clone(),
            config.ootle_wallet_daemon.recovery_abandon_count,
            cipher_seed_birthday,
        );
        let shutdown_signal = shutdown_signal.clone();
        tokio::spawn(async move {
            let scan_pinned = pin::pin!(scanner.scan());
            shutdown_signal.select(scan_pinned).await;
        });
    }

    let jrpc_listener = bind_json_rpc_listener(&mut config.ootle_wallet_daemon).await?;
    let signaling_server_address = config.ootle_wallet_daemon.signaling_server_address;

    // webauthn

    info!(
        target: LOG_TARGET,
        "🔐 Authentication method set to {}",
        config.ootle_wallet_daemon.authentication
    );
    if config.ootle_wallet_daemon.authentication.is_none() {
        warn!(
            target: LOG_TARGET,
            "⚠️ Setting auth to none is dangerous. Your wallet has no password and any program on this computer, \
             or anyone who can reach it over the network, can spend your funds without your consent. If this is \
             not a temporary local-only test wallet, switch authentication=webauthn before sending any value to it.",
        );
    }
    let authenticator = create_authenticator(&config.ootle_wallet_daemon, wallet_store.clone())?;
    let webauthn_service = authenticator.webauthn_service().cloned();
    if config.ootle_wallet_daemon.enable_webrtc {
        info!(
            target: LOG_TARGET,
            "🔌 WebRTC is enabled: apps can connect through the signaling server at {signaling_server_address}"
        );
    }

    // Generate a new secret each time the daemon starts. This means that all JWT tokens will be invalidated on restart.
    let jwt_secret = create_secret_password();
    let (cookie, _cookie_guard) = if config.ootle_wallet_daemon.cookie_auth {
        let permissions = config.ootle_wallet_daemon.parsed_cookie_scopes()?;
        let (token, guard) = CookieFileGuard::create(&config.common.base_path)?;
        let ceremony_note = match config.ootle_wallet_daemon.authentication {
            WalletDaemonAuth::WebAuthn => " without a WebAuthn ceremony",
            WalletDaemonAuth::None => "",
        };
        warn!(
            target: LOG_TARGET,
            "🍪 Local cookie authentication is enabled ({}, scopes: [{}]). Any process running as this OS user can read \
             the cookie and authenticate{ceremony_note}. Set ootle_wallet_daemon.cookie_auth=false (or pass \
             --cookie-auth=false) to disable it, or narrow ootle_wallet_daemon.cookie_scopes.",
            guard.path().display(),
            config.ootle_wallet_daemon.cookie_scopes.join(", "),
        );
        (Some((token, permissions)), Some(guard))
    } else {
        CookieFileGuard::remove_stale(&config.common.base_path);
        (None, None)
    };
    let handlers = HandlerContext::new(
        wallet_sdk.clone(),
        notify,
        services.transaction_service_handle.clone(),
        services.account_monitor_handle.clone(),
        config.ootle_wallet_daemon.clone(),
        authenticator,
        jwt_secret,
        shutdown_signal.clone(),
    )
    .with_cookie_token(cookie);
    let (_, listen_fut) = server::serve_listener(jrpc_listener, signaling_server_address, handlers)?;

    if let Err(e) = fs::write(config.common.base_path.join("pid"), process::id().to_string()) {
        error!(
            target: LOG_TARGET,
            "Failed to create PID file {}: {}",
            config.common.base_path.join("pid").display(),
            e
        )
    }

    if let Some(webauthn_service) = webauthn_service {
        if !webauthn_service.is_enrolled()? {
            let (setup_token, setup_token_path) =
                webauthn_service.issue_setup_token_to_file(config.common.base_path())?;
            let ui_origin = config.ootle_wallet_daemon.web_ui_origin();
            let register_url = format!("{}/register", ui_origin.as_str().trim_end_matches('/'));
            info!(
                target: LOG_TARGET,
                "🔑 No WebAuthn passkey is enrolled. Register your first passkey at {register_url} using the one-time setup token in {}",
                setup_token_path.display()
            );
            // The tokenised link goes to stdout only: log appenders persist it in files that outlive the token.
            print_banner(
                BANNER_YELLOW,
                "ACTION REQUIRED — Set up your wallet passkey",
                &format!(
                    "Open this link in your browser:\n\n{register_url}?token={}",
                    setup_token.as_str()
                ),
            );
        } else if let Err(err) = services::remove_setup_token_file(config.common.base_path()) {
            warn!(
                target: LOG_TARGET,
                "Failed to remove stale setup token file in {}: {}",
                config.common.base_path().display(),
                err
            );
        } else {
            // Already enrolled and no stale setup token removal error
        }
    }

    if config.ootle_wallet_daemon.authentication.is_none() {
        print_banner(
            BANNER_RED,
            "WARNING — Authentication is disabled (authentication=none)",
            "Any program on this computer, or anyone who can reach this port, can spend\nthis wallet's funds without \
             asking. Use this only for a local test wallet.\nSet ootle_wallet_daemon.authentication=webauthn before \
             holding real value.",
        );
    }

    // Wait for shutdown, or for any service to error
    let result = tokio::select! {
        res = listen_fut => match res {
            Ok(res) => res,
            Err(err) => Err(err.into()),
        },
        res = services.services_fut => {
            match res {
                Ok(_) => {
                    info!(target: LOG_TARGET, "All services have shut down");
                    Ok(())
                },
                Err(err) => {
                    error!(target: LOG_TARGET, "🚨 A service has crashed: {}. Shutting down", err);
                    Err(err)
                },
            }
        },
    };
    close_wallet_store(&wallet_store, shutdown_signal).await;
    result
}

/// How long a shutdown waits for the services to stop before it checkpoints the wallet database regardless.
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Folds the write-ahead log into the wallet database, so that the database file alone holds the wallet once walletd
/// exits. On a shutdown, each service drops its shutdown signal as it stops, so the checkpoint waits for those signals
/// to take in the services' last writes.
async fn close_wallet_store(wallet_store: &SqliteWalletStore, shutdown_signal: ShutdownSignal) {
    if shutdown_signal.is_triggered() &&
        tokio::time::timeout(SHUTDOWN_DRAIN_TIMEOUT, shutdown_signal.drained())
            .await
            .is_err()
    {
        warn!(
            target: LOG_TARGET,
            "⚠️ Services did not stop within {}s. Checkpointing the wallet database without them.",
            SHUTDOWN_DRAIN_TIMEOUT.as_secs()
        );
    }
    match wallet_store.checkpoint() {
        Ok(()) => info!(target: LOG_TARGET, "💾 Wallet database checkpointed"),
        Err(err) => warn!(
            target: LOG_TARGET,
            "⚠️ Failed to checkpoint the wallet database: {err}. The next start applies the write-ahead log."
        ),
    }
}

/// Installs the OS-native credential store that the wallet SDK uses to hold the cipher seed password.
/// Must be called before the SDK touches the keyring. Not needed when `override_keyring_password` is set.
/// If no store can be installed (e.g. no DBus Secret Service on a headless host), a warning is logged and
/// any later keyring access fails with a clear error advising `--override-keyring-password`.
pub fn init_os_keyring_store() {
    let result: keyring_core::Result<std::sync::Arc<keyring_core::CredentialStore>> = {
        #[cfg(target_os = "macos")]
        {
            apple_native_keyring_store::keychain::Store::new().map(|s| s as _)
        }
        #[cfg(target_os = "linux")]
        {
            dbus_secret_service_keyring_store::Store::new().map(|s| s as _)
        }
        #[cfg(target_os = "windows")]
        {
            windows_native_keyring_store::Store::new().map(|s| s as _)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            Err(keyring_core::Error::NotSupportedByStore(
                "no OS keyring store is available on this platform".to_string(),
            ))
        }
    };

    match result {
        Ok(store) => keyring_core::set_default_store(store),
        Err(err) => warn!(
            target: LOG_TARGET,
            "⚠️ OS keyring store is unavailable: {err}. The wallet cannot store or retrieve the cipher seed \
             password; use the `--override-keyring-password` option to provide one.",
        ),
    }
}

pub fn init_wallet_store(config: &ApplicationConfig) -> anyhow::Result<SqliteWalletStore> {
    let store = SqliteWalletStore::try_open(config.to_data_dir().join("wallet.sqlite"))?;
    store.run_migrations()?;
    Ok(store)
}

/// Removes all enrolled WebAuthn passkeys from the wallet database and deletes
/// `<base_path>/setup_token` if present.
///
/// Stop or restart the wallet daemon when running this: restarting the daemon rotates its
/// in-memory JWT signing secret (invalidating any active sessions) and issues a fresh one-time
/// setup token for passkey enrollment.
pub fn reset_wallet_passkeys(config: &ApplicationConfig) -> anyhow::Result<usize> {
    use tari_ootle_wallet_sdk::storage::{CommittableStore, WalletStoreWriter, WriteableWalletStore};
    let store = init_wallet_store(config)?;
    let mut tx = store.create_write_tx()?;
    let deleted = tx.webauthn_reg_clear_all()?;
    tx.commit()?;
    services::remove_setup_token_file(config.common.base_path())?;
    Ok(deleted)
}

pub fn initialize_wallet_sdk(config: &ApplicationConfig, store: SqliteWalletStore) -> anyhow::Result<WalletSdk> {
    let sdk_config = WalletSdkConfig {
        network: config.ootle_wallet_daemon.network,
        override_keyring_password: config.ootle_wallet_daemon.override_keyring_password.clone(),
        indexer_trust: config.ootle_wallet_daemon.indexer_trust,
    };
    let config_api = ConfigApi::new(&store);
    // Indexer URLs saved through `settings.set` take precedence over the config file.
    let indexer_endpoints = config_api
        .get::<Vec<Url>>(ConfigKey::IndexerUrls)
        .optional()?
        .filter(|urls| !urls.is_empty())
        .unwrap_or_else(|| config.ootle_wallet_daemon.indexer_api_urls.clone());
    let indexer = IndexerRestApiNetworkInterface::init(indexer_endpoints)?;
    let birthday = get_epoch_birthday(sdk_config.network);
    let sdk = WalletSdk::initialize_with_local_key_store(store, indexer, sdk_config, birthday)?;
    Ok(sdk)
}

const fn get_epoch_birthday(network: Network) -> EpochBirthday {
    // TODO: set the zero epoch time for each network according to actual zero epoch time
    match network {
        Network::MainNet => EpochBirthday::far_future(),
        Network::StageNet => EpochBirthday::far_future(),
        Network::NextNet => EpochBirthday::far_future(),
        Network::LocalNet => EpochBirthday::far_future(),
        Network::Igor => EpochBirthday::far_future(),
        Network::Esmeralda => EpochBirthday::far_future(),
    }
}

fn create_secret_password() -> SafePassword {
    let secret = RistrettoSecretKey::random(&mut rand::rng());
    // It is safe to use to_hex() since the String's underlying Vec is moved directly into SafePassword
    SafePassword::from(secret.to_hex())
}

const BANNER_YELLOW: &str = "1;33";
const BANNER_RED: &str = "1;31";

/// Prints a boxed notice to stdout, colouring the heading with the given SGR code when stdout is a colour terminal.
fn print_banner(sgr: &str, heading: &str, body: &str) {
    let use_colour = cfg!(not(windows)) &&
        std::io::stdout().is_terminal() &&
        std::env::var_os("NO_COLOR").is_none() &&
        std::env::var("TERM").as_deref() != Ok("dumb");
    let heading = if use_colour {
        format!("\x1b[{sgr}m{heading}\x1b[0m")
    } else {
        heading.to_string()
    };
    let separator = "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━";
    println!("\n{separator}\n{heading}\n{separator}\n\n{body}\n\n{separator}\n");
}

/// Binds the JSON-RPC listener and updates `config.json_rpc_address` to the actual bound address so WebAuthn's
/// relying-party origin and startup UI URLs reflect any port fallback or ephemeral `:0` bind.
async fn bind_json_rpc_listener(config: &mut config::WalletDaemonConfig) -> anyhow::Result<tokio::net::TcpListener> {
    let listener = tari_ootle_app_utilities::tcp::try_bind_with_fallback(config.json_rpc_address).await?;
    config.json_rpc_address = listener.local_addr()?;
    Ok(listener)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use tari_ootle_wallet_sdk::storage::{WalletStoreWriter, WriteableWalletStore};
    use tari_shutdown::Shutdown;
    use tokio::time::{Instant, sleep};

    use super::*;

    fn open_store(dir: &Path) -> SqliteWalletStore {
        let store = SqliteWalletStore::try_open(dir.join("wallet.sqlite")).unwrap();
        store.run_migrations().unwrap();
        store
    }

    fn wal_len(dir: &Path) -> u64 {
        fs::metadata(dir.join("wallet.sqlite-wal")).unwrap().len()
    }

    #[test]
    fn installing_the_crypto_provider_twice_keeps_a_process_default() {
        install_default_crypto_provider();
        install_default_crypto_provider();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn the_checkpoint_takes_in_the_last_write_of_a_service_that_is_stopping() {
        let temp = tempfile::tempdir().unwrap();
        let store = open_store(temp.path());
        let shutdown = Shutdown::new();
        let service_signal = shutdown.to_signal();
        let service_store = store.clone();
        let service = tokio::spawn(async move {
            sleep(Duration::from_secs(1)).await;
            service_store
                .with_write_tx(|tx| tx.config_set("last_write", &1u64, false))
                .unwrap();
            drop(service_signal);
        });
        shutdown.trigger();

        let started = Instant::now();
        close_wallet_store(&store, shutdown.to_signal()).await;

        assert_eq!(started.elapsed(), Duration::from_secs(1));
        assert_eq!(wal_len(temp.path()), 0, "the service's last write is checkpointed");
        service.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_service_that_does_not_stop_delays_the_checkpoint_by_the_drain_timeout() {
        let temp = tempfile::tempdir().unwrap();
        let store = open_store(temp.path());
        let shutdown = Shutdown::new();
        let _stuck_service_signal = shutdown.to_signal();
        shutdown.trigger();

        let started = Instant::now();
        close_wallet_store(&store, shutdown.to_signal()).await;

        assert_eq!(started.elapsed(), SHUTDOWN_DRAIN_TIMEOUT);
        assert_eq!(wal_len(temp.path()), 0);
    }

    #[tokio::test]
    async fn webauthn_origin_uses_bound_port_on_fallback_and_ephemeral_bind() {
        let temp = tempfile::tempdir().unwrap();
        let store = open_store(temp.path());

        // Case 1: preferred port is occupied, forcing fallback to an OS-assigned port.
        let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let occupied_addr = occupied.local_addr().unwrap();
        let mut cfg = config::WalletDaemonConfig {
            authentication: WalletDaemonAuth::WebAuthn,
            json_rpc_address: occupied_addr,
            ..Default::default()
        };
        cfg.webauthn.rp_origin = None;

        let _fallback_listener = bind_json_rpc_listener(&mut cfg).await.unwrap();
        assert_ne!(cfg.json_rpc_address, occupied_addr);
        assert_ne!(cfg.json_rpc_address.port(), 0);

        let expected_origin = url::Url::parse(&format!("http://localhost:{}", cfg.json_rpc_address.port())).unwrap();
        assert_eq!(cfg.web_ui_origin(), expected_origin);
        let auth = create_authenticator(&cfg, store.clone()).unwrap();
        assert_eq!(auth.webauthn().unwrap().get_allowed_origins(), &[expected_origin]);

        // Case 2: ephemeral `:0` bind resolves to the assigned non-zero port.
        let mut ephemeral_cfg = config::WalletDaemonConfig {
            authentication: WalletDaemonAuth::WebAuthn,
            json_rpc_address: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        ephemeral_cfg.webauthn.rp_origin = None;

        let _ephemeral_listener = bind_json_rpc_listener(&mut ephemeral_cfg).await.unwrap();
        assert_ne!(ephemeral_cfg.json_rpc_address.port(), 0);
        let expected_ephemeral =
            url::Url::parse(&format!("http://localhost:{}", ephemeral_cfg.json_rpc_address.port())).unwrap();
        assert_eq!(ephemeral_cfg.web_ui_origin(), expected_ephemeral);
        let auth = create_authenticator(&ephemeral_cfg, store.clone()).unwrap();
        assert_eq!(auth.webauthn().unwrap().get_allowed_origins(), &[expected_ephemeral]);

        // Case 3: an explicit rp_origin is preserved across fallback binding.
        let explicit_origin = url::Url::parse("https://wallet.example.com").unwrap();
        let mut explicit_cfg = config::WalletDaemonConfig {
            authentication: WalletDaemonAuth::WebAuthn,
            json_rpc_address: occupied_addr,
            ..Default::default()
        };
        explicit_cfg.webauthn.rp_id = "wallet.example.com".to_string();
        explicit_cfg.webauthn.rp_origin = Some(explicit_origin.clone());

        let _explicit_listener = bind_json_rpc_listener(&mut explicit_cfg).await.unwrap();
        assert_eq!(explicit_cfg.web_ui_origin(), explicit_origin);
        let auth = create_authenticator(&explicit_cfg, store).unwrap();
        assert_eq!(auth.webauthn().unwrap().get_allowed_origins(), &[explicit_origin]);
    }
}
