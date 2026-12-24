//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use ootle_byte_type::ToByteType;
use tari_crypto::{
    keys::{PublicKey as _, SecretKey as _},
    ristretto::{RistrettoPublicKey, RistrettoSecretKey},
    tari_utilities::hex::Hex,
};
use tari_ootle_address::OotleAddress;
use tari_ootle_wallet_sdk::{
    WalletSdk,
    models::{EpochBirthday, KeyId, KeyType},
    storage::{WalletStoreWriter, WriteableWalletStore},
};

use crate::support::{PanicNetworkInterface, Test, TestSdkSpec};

mod support;

#[test]
fn it_generates_new_account_addresses() {
    let test = Test::new();
    let account_addr = test.sdk().key_manager_api().derive_account_address(0).unwrap();
    let addr = account_addr.address.to_byte_type().to_bech32_string();

    let decoded = OotleAddress::decode_bech32(&addr).unwrap();

    assert_eq!(decoded.network(), test.sdk().network());
    assert_eq!(
        *decoded.account_public_key(),
        account_addr.address.account_key.to_byte_type()
    );
    assert_eq!(
        *decoded.view_only_key(),
        account_addr.address.view_only_key().to_byte_type()
    );

    let account_addr2 = test.sdk().key_manager_api().derive_account_address(1).unwrap();
    assert_ne!(account_addr.address, account_addr2.address);
}

#[test]
fn imported_keys_are_decrypted_once_and_updated_on_import() {
    let test = Test::new();
    let key_manager = test.sdk().key_manager_api();
    let first = RistrettoSecretKey::random(&mut rand::rng());
    let first_public = RistrettoPublicKey::from_secret_key(&first);
    let KeyId::Imported { local_key_id: first_id } =
        key_manager.import_key("first", &first, KeyType::ViewOnly).unwrap()
    else {
        panic!("import_key returns an imported key id");
    };

    // Replace the stored ciphertext so that only a cached key can be returned
    test.store()
        .with_write_tx(|tx| {
            tx.key_manager_insert_imported_key("first", &first_public.to_hex(), b"not a ciphertext", KeyType::ViewOnly)
        })
        .unwrap();
    for _ in 0..2 {
        let key = test.sdk().key_manager_api().get_imported_key(first_id).unwrap();
        assert_eq!(key.key, first);
    }
    let uncached = WalletSdk::<TestSdkSpec>::initialize_with_local_key_store(
        test.store().clone(),
        PanicNetworkInterface,
        test.sdk().sdk_config().clone(),
        EpochBirthday::far_future(),
    )
    .unwrap();
    assert!(uncached.key_manager_api().get_imported_key(first_id).is_err());

    // Importing the key again stores and caches it under the same id
    let reimported = test
        .sdk()
        .key_manager_api()
        .import_key("first", &first, KeyType::ViewOnly)
        .unwrap();
    assert_eq!(reimported, KeyId::imported(first_id));
    assert_eq!(
        uncached.key_manager_api().get_imported_key(first_id).unwrap().key,
        first
    );

    let second = RistrettoSecretKey::random(&mut rand::rng());
    let second_id = test
        .sdk()
        .key_manager_api()
        .import_key("second", &second, KeyType::ViewOnly)
        .unwrap();
    assert_ne!(second_id, KeyId::imported(first_id));
    assert_eq!(test.sdk().key_manager_api().get_key(second_id).unwrap().secret, second);
}

#[test]
fn imported_key_ids_above_the_stored_range_are_not_found() {
    let test = Test::new();
    let key_manager = test.sdk().key_manager_api();
    let secret = RistrettoSecretKey::random(&mut rand::rng());
    let KeyId::Imported { local_key_id } = key_manager.import_key("view", &secret, KeyType::ViewOnly).unwrap() else {
        panic!("import_key returns an imported key id");
    };

    let alias = KeyId::imported(local_key_id + (1 << 32));
    assert!(key_manager.get_key(alias).is_err());
    // A key cached under the alias would be returned here
    assert!(test.sdk().key_manager_api().get_key(alias).is_err());
    assert_eq!(
        key_manager.get_key(KeyId::imported(local_key_id)).unwrap().secret,
        secret
    );
}

#[test]
fn mask_branch_public_keys_never_leave_key_manager() {
    use tari_ootle_wallet_sdk::{apis::key_manager::KeyManagerApiError, models::KeyBranch};

    let test = Test::new();
    let key_manager = test.sdk().key_manager_api();

    for branch in [KeyBranch::StealthMask, KeyBranch::ConfidentialMask] {
        let err = match key_manager.get_public_key(KeyId::derived(branch, 0)) {
            Ok(_) => panic!("expected mask branch {branch} get_public_key to fail"),
            Err(err) => err,
        };
        assert!(
            matches!(err, KeyManagerApiError::InvalidKeyId { .. }),
            "expected InvalidKeyId for {branch}, got {err:?}"
        );

        let err = match key_manager.next_public_key(branch) {
            Ok(_) => panic!("expected mask branch {branch} next_public_key to fail"),
            Err(err) => err,
        };
        assert!(
            matches!(err, KeyManagerApiError::InvalidKeyId { .. }),
            "expected InvalidKeyId for {branch} next_public_key, got {err:?}"
        );
        assert!(
            key_manager.get_all_derived_keys(branch).unwrap().is_empty(),
            "rejected next_public_key must not advance {branch} key state"
        );
    }

    for branch in [
        KeyBranch::Account,
        KeyBranch::Transaction,
        KeyBranch::Nonce,
        KeyBranch::ViewOnlyKey,
        KeyBranch::ElgamalEncryptionViewKey,
    ] {
        assert!(
            key_manager.get_public_key(KeyId::derived(branch, 0)).is_ok(),
            "{branch} public key should resolve"
        );
    }
}

#[test]
fn stealth_signing_rejects_non_signing_account_keys() {
    use tari_ootle_common_types::Epoch;
    use tari_ootle_transaction::UnsignedTransaction;
    use tari_ootle_wallet_sdk::{
        apis::{key_manager::KeyManagerApiError, signer::SignerApiError},
        models::{KeyBranch, StealthUtxoSpendKeyId},
    };

    let test = Test::new();
    let sdk = test.sdk();
    let key_manager = sdk.key_manager_api();

    let (_, nonce_pk) = RistrettoPublicKey::random_keypair(&mut rand::rng());
    let public_nonce = nonce_pk.to_byte_type();
    let seal_key = KeyId::derived(KeyBranch::Account, 0);
    let seal_pk = key_manager.get_public_key(seal_key).unwrap().public_key.to_byte_type();
    let view_key_id = KeyId::derived(KeyBranch::ViewOnlyKey, 0);

    let view_secret = RistrettoSecretKey::random(&mut rand::rng());
    let imported_view_only = key_manager
        .import_key("imported-view", &view_secret, KeyType::ViewOnly)
        .unwrap();

    for bad_account_key in [
        KeyId::derived(KeyBranch::StealthMask, 0),
        KeyId::derived(KeyBranch::ConfidentialMask, 0),
        KeyId::derived(KeyBranch::ViewOnlyKey, 0),
        KeyId::derived(KeyBranch::ElgamalEncryptionViewKey, 0),
        imported_view_only,
    ] {
        let stealth_id = StealthUtxoSpendKeyId {
            account_key_id: bad_account_key,
            view_key_id,
            public_nonce,
        };
        let unsigned = UnsignedTransaction::new(sdk.network().as_byte(), Epoch(10));
        let err = sdk
            .signer_api()
            .authorize(&seal_pk, &[], &[stealth_id], unsigned.clone().finish())
            .unwrap_err();
        assert!(
            matches!(
                err,
                SignerApiError::KeyManagerError(KeyManagerApiError::NotASigningKey { key_id })
                    if key_id == bad_account_key
            ),
            "expected NotASigningKey for {bad_account_key}, got {err:?}"
        );

        let err = sdk
            .signer_api()
            .sign_with_stealth_key(&stealth_id, unsigned.finish())
            .unwrap_err();
        assert!(
            matches!(
                err,
                SignerApiError::KeyManagerError(KeyManagerApiError::NotASigningKey { key_id })
                    if key_id == bad_account_key
            ),
            "expected NotASigningKey on sign_with_stealth_key for {bad_account_key}, got {err:?}"
        );
    }

    let missing_imported = StealthUtxoSpendKeyId {
        account_key_id: KeyId::imported(999_999),
        view_key_id,
        public_nonce,
    };
    let unsigned = UnsignedTransaction::new(sdk.network().as_byte(), Epoch(10));
    let err = sdk
        .signer_api()
        .authorize(&seal_pk, &[], &[missing_imported], unsigned.finish())
        .unwrap_err();
    assert!(
        matches!(
            err,
            SignerApiError::KeyManagerError(KeyManagerApiError::KeyNotFound { .. })
        ),
        "expected KeyNotFound for missing imported account_key_id, got {err:?}"
    );
}

#[test]
fn stealth_signing_rejects_mask_view_keys_and_accepts_valid_stealth_signers() {
    use tari_ootle_common_types::Epoch;
    use tari_ootle_transaction::UnsignedTransaction;
    use tari_ootle_wallet_sdk::{
        apis::{key_manager::KeyManagerApiError, signer::SignerApiError},
        models::{KeyBranch, StealthUtxoSpendKeyId},
    };

    let test = Test::new();
    let sdk = test.sdk();
    let key_manager = sdk.key_manager_api();

    let (_, nonce_pk) = RistrettoPublicKey::random_keypair(&mut rand::rng());
    let public_nonce = nonce_pk.to_byte_type();
    let seal_key = KeyId::derived(KeyBranch::Account, 0);
    let seal_pk = key_manager.get_public_key(seal_key).unwrap().public_key.to_byte_type();

    for mask_branch in [KeyBranch::StealthMask, KeyBranch::ConfidentialMask] {
        let stealth_id = StealthUtxoSpendKeyId {
            account_key_id: seal_key,
            view_key_id: KeyId::derived(mask_branch, 0),
            public_nonce,
        };
        let unsigned = UnsignedTransaction::new(sdk.network().as_byte(), Epoch(10));
        let err = sdk
            .signer_api()
            .authorize(&seal_pk, &[], &[stealth_id], unsigned.finish())
            .unwrap_err();
        assert!(
            matches!(
                err,
                SignerApiError::KeyManagerError(KeyManagerApiError::InvalidKeyId { .. })
            ),
            "expected InvalidKeyId for mask view_key_id {mask_branch}, got {err:?}"
        );
    }

    let view_secret = RistrettoSecretKey::random(&mut rand::rng());
    let imported_view_only = key_manager
        .import_key("imported-view", &view_secret, KeyType::ViewOnly)
        .unwrap();
    let valid_stealth = StealthUtxoSpendKeyId {
        account_key_id: KeyId::derived(KeyBranch::Account, 1),
        view_key_id: imported_view_only,
        public_nonce,
    };
    let unsigned = UnsignedTransaction::new(sdk.network().as_byte(), Epoch(10));
    let unsealed = sdk
        .signer_api()
        .authorize(&seal_pk, &[], &[valid_stealth], unsigned.finish())
        .unwrap();
    let sealed = sdk.signer_api().sign(seal_key, unsealed).unwrap();
    assert!(sealed.verify_all_signatures());
}

#[test]
fn signer_authorize_replaces_stale_preexisting_signatures() {
    use tari_ootle_common_types::Epoch;
    use tari_ootle_transaction::UnsignedTransaction;
    use tari_ootle_wallet_sdk::models::KeyBranch;

    let test = Test::new();
    let sdk = test.sdk();
    let seal_key = KeyId::derived(KeyBranch::Account, 0);
    let key_1 = KeyId::derived(KeyBranch::Account, 1);
    let key_2 = KeyId::derived(KeyBranch::Account, 2);
    let seal_pk = sdk
        .key_manager_api()
        .get_public_key(seal_key)
        .unwrap()
        .public_key
        .to_byte_type();

    let unsigned = UnsignedTransaction::new(sdk.network().as_byte(), Epoch(10));
    let single_authorized = sdk
        .signer_api()
        .authorize(&seal_pk, &[key_1], &[], unsigned.finish())
        .unwrap();
    let reauthorized = sdk
        .signer_api()
        .authorize(&seal_pk, &[key_1, key_2], &[], single_authorized)
        .unwrap();
    let sealed = sdk.signer_api().sign(seal_key, reauthorized).unwrap();
    assert!(
        sealed.verify_all_signatures(),
        "re-authorizing with an expanded signer set must replace stale pre-existing signatures"
    );
}

#[derive(Clone)]
struct CountingKeyStore {
    seed: tari_ootle_wallet_sdk::CipherSeed,
    sign_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl tari_ootle_wallet_sdk::key_managers::WalletKeyStore for CountingKeyStore {
    type Error = std::convert::Infallible;

    fn derive_secret(
        &self,
        branch: &str,
        key_index: tari_ootle_wallet_sdk::models::DerivedKeyIndex,
    ) -> Result<RistrettoSecretKey, Self::Error> {
        self.seed.derive_secret(branch, key_index)
    }

    fn sign<M: tari_ootle_transaction::Signable<C>, C>(
        &self,
        key_branch: &str,
        index: tari_ootle_wallet_sdk::models::DerivedKeyIndex,
        context: C,
        message: &M,
    ) -> Result<tari_ootle_common_types::signature::SignatureOutput, Self::Error> {
        self.sign_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        <tari_ootle_wallet_sdk::CipherSeed as tari_ootle_wallet_sdk::key_managers::WalletKeyStore>::sign(
            &self.seed, key_branch, index, context, message,
        )
    }

    fn key_birthday(&self) -> Result<Option<u16>, Self::Error> {
        self.seed.key_birthday()
    }
}

struct CountingSpec;
impl tari_ootle_wallet_sdk::WalletSdkSpec for CountingSpec {
    type KeyStore = CountingKeyStore;
    type NetworkInterface = PanicNetworkInterface;
    type Store = tari_ootle_wallet_storage_sqlite::SqliteWalletStore;
}

#[test]
fn signer_authorize_validates_upfront_and_deduplicates_keystore_signing() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use tari_ootle_common_types::Epoch;
    use tari_ootle_transaction::UnsignedTransaction;
    use tari_ootle_wallet_sdk::{
        CipherSeed,
        apis::{key_manager::KeyManagerApiError, signer::SignerApiError},
        key_managers::WalletKeyStore,
        models::{KeyBranch, StealthUtxoSpendKeyId},
    };

    let test = Test::new();
    let sign_calls = Arc::new(AtomicUsize::new(0));
    let key_store = CountingKeyStore {
        seed: CipherSeed::random(),
        sign_calls: sign_calls.clone(),
    };
    let sdk = WalletSdk::<CountingSpec>::initialize(
        test.store().clone(),
        PanicNetworkInterface,
        key_store.clone(),
        test.sdk().sdk_config().clone(),
        EpochBirthday::far_future(),
    )
    .unwrap();

    let seal_key = KeyId::derived(KeyBranch::Account, 0);
    let key_1 = KeyId::derived(KeyBranch::Account, 1);
    let key_2 = KeyId::derived(KeyBranch::Account, 2);
    let seal_pk = sdk
        .key_manager_api()
        .get_public_key(seal_key)
        .unwrap()
        .public_key
        .to_byte_type();

    let unsigned = UnsignedTransaction::new(sdk.network().as_byte(), Epoch(10));
    let err = sdk
        .signer_api()
        .authorize(
            &seal_pk,
            &[key_1, KeyId::derived(KeyBranch::ViewOnlyKey, 0)],
            &[],
            unsigned.finish(),
        )
        .unwrap_err();
    assert!(matches!(
        err,
        SignerApiError::KeyManagerError(KeyManagerApiError::NotASigningKey { .. })
    ));
    assert_eq!(sign_calls.load(Ordering::SeqCst), 0);

    let key_1_secret = key_store.derive_secret(KeyBranch::Account.as_str(), 1).unwrap();
    let imported_alias = sdk
        .key_manager_api()
        .import_key("alias-1", &key_1_secret, KeyType::Owner)
        .unwrap();
    let (_, nonce_pk) = RistrettoPublicKey::random_keypair(&mut rand::rng());
    let stealth_key = StealthUtxoSpendKeyId {
        account_key_id: key_2,
        view_key_id: KeyId::derived(KeyBranch::ViewOnlyKey, 2),
        public_nonce: nonce_pk.to_byte_type(),
    };

    let unsigned = UnsignedTransaction::new(sdk.network().as_byte(), Epoch(10));
    let unsealed = sdk
        .signer_api()
        .authorize(
            &seal_pk,
            &[key_1, key_1, imported_alias],
            &[stealth_key, stealth_key],
            unsigned.finish(),
        )
        .unwrap();
    assert_eq!(sign_calls.load(Ordering::SeqCst), 1);
    let sealed = sdk.signer_api().sign(seal_key, unsealed).unwrap();
    assert_eq!(sealed.signatures().len(), 2);
    assert!(sealed.verify_all_signatures());
}
