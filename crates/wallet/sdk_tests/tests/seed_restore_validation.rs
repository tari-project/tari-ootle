//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use tari_ootle_wallet_sdk::{
    IndexerTrust,
    Network,
    SeedWords,
    WalletSdk,
    WalletSdkConfig,
    apis::config::ConfigKey,
    cipher_seed::CipherSeedRestore,
    models::EpochBirthday,
};
use tari_ootle_wallet_storage_sqlite::SqliteWalletStore;

use crate::support::{PanicNetworkInterface, TestSdkSpec};

mod support;

#[test]
fn invalid_seed_words_fail_before_creating_keyring_entry_or_config() {
    let temp = tempfile::tempdir().unwrap();
    let store = SqliteWalletStore::try_open(temp.path().join("data/wallet.sqlite")).unwrap();
    store.run_migrations().unwrap();

    let mut sdk = WalletSdk::<TestSdkSpec>::initialize_with_local_key_store(
        store,
        PanicNetworkInterface,
        WalletSdkConfig {
            network: Network::LocalNet,
            override_keyring_password: None,
            indexer_trust: IndexerTrust::Trust,
        },
        EpochBirthday::far_future(),
    )
    .unwrap();

    let err = sdk
        .initialize_cipher_seed(CipherSeedRestore::FromSeedWords(&SeedWords::default()))
        .unwrap_err();
    assert!(
        err.to_string().contains("Cipher error:"),
        "expected cipher mnemonic validation error, got: {err}"
    );
    assert!(
        !sdk.config_api().exists(ConfigKey::KeyringPasswordEntryKey).unwrap(),
        "invalid mnemonic must not persist a keyring entry key"
    );
    assert!(!sdk.config_api().exists(ConfigKey::CipherSeed).unwrap());
    assert!(!sdk.config_api().exists(ConfigKey::RecoveryNeeded).unwrap());
}
