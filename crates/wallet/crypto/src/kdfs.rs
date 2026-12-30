//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use blake2::Blake2b;
use chacha20poly1305::{Key, aead::generic_array::GenericArray};
use digest::{Digest, consts::U64};
use ootle_network::Network;
use tari_crypto::{
    dhke::DiffieHellmanSharedSecret,
    hashing::DomainSeparation,
    keys::{PublicKey, SecretKey},
    ristretto::{RistrettoPublicKey, RistrettoSecretKey},
};
use tari_ootle_common_types::base_layer_hashing::encrypted_data_hasher;
use tari_template_lib_types::{ResourceAddress, crypto::UtxoTag};
use tari_utilities::{ByteArray, Hidden, hidden_type, safe_array::SafeArray};
use zeroize::Zeroize;

use crate::{
    hashers::{
        KdfHasher,
        OotleWalletHashDomain,
        stealth_output_tag_hasher64,
        stealth_owner_hasher64,
        stealth_spend_auth_hasher64,
    },
    safe_key::SafeAeadKey,
};

pub(crate) const AEAD_KEY_LEN: usize = size_of::<Key>();

// Type for hiding aead key encryption
hidden_type!(EncryptedDataKey, SafeArray<u8, AEAD_KEY_LEN>);
pub type SafeKey64 = SafeAeadKey<64>;

fn dh(
    public_key: &RistrettoPublicKey,
    private_key: &RistrettoSecretKey,
) -> DiffieHellmanSharedSecret<RistrettoPublicKey> {
    DiffieHellmanSharedSecret::<RistrettoPublicKey>::new(private_key, public_key)
}

/// Generate a decryption key from a private key and nonce
pub fn encrypted_data_dh_kdf_aead(
    private_key: &RistrettoSecretKey,
    public_key: &RistrettoPublicKey,
) -> RistrettoSecretKey {
    // Must match base layer burn
    let hasher = encrypted_data_hasher();
    dh_kdf_aead(hasher, private_key, public_key)
}

/// Derives the commitment mask of an output from its `encryption_key` (see [`encrypted_data_dh_kdf_aead`]), `amount`
/// and `resource_address`:
///
/// ```text
/// mask = Blake2b-512( lp("com.tari.ootle.wallet.v1.output_mask_v1.n<network byte>")
///                   || lp(encryption_key) || lp(amount as u64 LE) || lp(resource_address) ) mod l
/// ```
///
/// where `lp(x)` is `x` prefixed with its length as a little-endian u64. The hash ties the commitment to one amount, so
/// the output can still be proven to hold that amount if discrete logarithms become computable.
///
/// Every sender must derive the same bytes. A wrong mask still yields a spendable output, so nothing but the fixed
/// vectors in this module's tests reveals a mistake here.
pub fn derive_output_mask(
    network: Network,
    encryption_key: &RistrettoSecretKey,
    amount: u64,
    resource_address: &ResourceAddress,
) -> RistrettoSecretKey {
    let mut hasher = Blake2b::<U64>::default();
    OotleWalletHashDomain::add_domain_separation_tag(&mut hasher, format!("output_mask_v1.n{}", network.as_byte()));
    for input in [
        encryption_key.as_bytes(),
        amount.to_le_bytes().as_slice(),
        resource_address.as_bytes(),
    ] {
        Digest::update(&mut hasher, (input.len() as u64).to_le_bytes());
        Digest::update(&mut hasher, input);
    }
    let mut hash = SafeKey64::default();
    Digest::finalize_into(hasher, GenericArray::from_mut_slice(hash.as_mut()));
    RistrettoSecretKey::from_uniform_bytes(hash.as_ref())
        .expect("Blake2b<U64> produces 64 bytes which is valid uniform input")
}

/// Generate a Diffie-Hellman secret key `H(DH(s1, s2*G))`
pub fn dh_kdf_aead<H>(
    hasher: H,
    private_key: &RistrettoSecretKey,
    public_key: &RistrettoPublicKey,
) -> RistrettoSecretKey
where
    H: KdfHasher<[u8]>,
    H::HashOutput: AsRef<[u8]>,
{
    let shared_secret = dh(public_key, private_key);
    let hash = hasher.kdf_digest(shared_secret.as_bytes());
    RistrettoSecretKey::from_uniform_bytes(hash.as_ref()).unwrap()
}

/// Derives the one-time spend secret `p = H(v·R) + a` of a stealth output, from the recipient's
/// `account_secret` (`a`), `view_secret` (`v`) and the output's `public_nonce` (`R`).
///
/// The tweak is keyed on the view key so that a view-only wallet can confirm the output's spend key
/// with [`owner_stealth_dh_public_key`]; the account secret is still required to spend.
pub fn owner_stealth_dh_secret(
    network: Network,
    account_secret: &RistrettoSecretKey,
    view_secret: &RistrettoSecretKey,
    public_nonce: &RistrettoPublicKey,
) -> RistrettoSecretKey {
    owner_stealth_dh_tweak(network, view_secret, public_nonce) + account_secret
}

/// Derives the recipient-side stealth owner tweak `c = H(v·R)` from the `view_secret` (`v`) and the
/// output's `public_nonce` (`R`). The one-time spend key is `c·G + A` and its secret is `c + a`.
pub fn owner_stealth_dh_tweak(
    network: Network,
    view_secret: &RistrettoSecretKey,
    public_nonce: &RistrettoPublicKey,
) -> RistrettoSecretKey {
    stealth_owner_dh(network, public_nonce, view_secret)
}

/// Derives the one-time spend public key `P = H(v·R)·G + A` from the recipient's
/// `account_public_key` (`A`), `view_secret` (`v`) and the output's `public_nonce` (`R`). A wallet
/// holding only the view key uses this to confirm that an output is spendable by the account.
pub fn owner_stealth_dh_public_key(
    network: Network,
    account_public_key: &RistrettoPublicKey,
    view_secret: &RistrettoSecretKey,
    public_nonce: &RistrettoPublicKey,
) -> RistrettoPublicKey {
    let c = owner_stealth_dh_tweak(network, view_secret, public_nonce);
    RistrettoPublicKey::from_secret_key(&c) + account_public_key
}

/// L1-compatible derivation of the stealth claim secret `s = H(p·R) + p` for an L1 burn claim.
///
/// `H` mirrors the L1 wallet's `diffie_hellman_stealth_domain_hasher`:
/// `WalletHasher::new_with_label("stealth_address")` over the raw 32-byte compressed DH product.
/// This MUST stay byte-identical to the L1 derivation — see
/// `tari/base_layer/transaction_components/src/transaction_components/one_sided.rs` and
/// `key_manager/manager.rs::compute_stealth_claim_public_key`.
pub fn burn_claim_stealth_secret(
    account_secret: &RistrettoSecretKey,
    sender_offset_public_key: &RistrettoPublicKey,
) -> RistrettoSecretKey {
    let shared_secret = dh(sender_offset_public_key, account_secret);
    let hash = tari_hashing::WalletHasher::new_with_label("stealth_address")
        .chain(shared_secret.as_bytes())
        .finalize();
    let scalar = RistrettoSecretKey::from_uniform_bytes(hash.as_ref())
        .expect("Blake2b<U64> produces 64 bytes which is valid uniform input");
    scalar + account_secret
}

fn stealth_owner_dh(
    network: Network,
    public_key: &RistrettoPublicKey,
    secret_nonce: &RistrettoSecretKey,
) -> RistrettoSecretKey {
    let hasher = stealth_owner_hasher64(network);
    dh_kdf_aead(hasher, secret_nonce, public_key)
}

/// Derives the sender-side one-time spend public key `P = H(r·V)·G + A` that pays the recipient
/// with `account_public_key` (`A`) and `view_public_key` (`V`), using the output's `secret_nonce`
/// (`r`). The recipient recovers the same key with [`owner_stealth_dh_public_key`] (`r·V = v·R`).
pub fn owner_stealth_dh_stealth_address(
    network: Network,
    account_public_key: &RistrettoPublicKey,
    view_public_key: &RistrettoPublicKey,
    secret_nonce: &RistrettoSecretKey,
) -> RistrettoPublicKey {
    let c = stealth_owner_dh(network, view_public_key, secret_nonce);
    RistrettoPublicKey::from_secret_key(&c) + account_public_key
}

fn stealth_spend_auth_dh(
    network: Network,
    public_key: &RistrettoPublicKey,
    secret_nonce: &RistrettoSecretKey,
    index: u32,
) -> RistrettoSecretKey {
    let mut hasher = stealth_spend_auth_hasher64(network);
    hasher.update_consensus_encode(&index);
    dh_kdf_aead(hasher, secret_nonce, public_key)
}

/// Derives the recovering party's one-time spend-authorization secret `p = H(s·R) + s` for co-signer
/// `index`, from the party's `account_secret` and the output's `public_nonce` (`R`). The matching
/// public key ([`spend_auth_dh_public_key`]) is what a funder commits inside a script-path
/// `AccessRule` leaf; only the holder of `account_secret` can recover `p` and authorize the spend.
/// `index` domain-separates co-signers so several independent keys hang off one output nonce (e.g. a
/// 2-of-2 swap). Distinct from [`owner_stealth_dh_secret`] so a spend-authorization key can never
/// collide with the value-owner key.
pub fn spend_auth_dh_secret(
    network: Network,
    account_secret: &RistrettoSecretKey,
    public_nonce: &RistrettoPublicKey,
    index: u32,
) -> RistrettoSecretKey {
    // c = H(s·R)
    let c = stealth_spend_auth_dh(network, public_nonce, account_secret, index);
    // p = c + s
    c + account_secret
}

/// Derives the one-time spend-authorization public key `P = H(r·S)·G + S` for co-signer `index`,
/// which a funder computes from the party's account public key `S` (`public_key`) and the output's
/// secret nonce `r` (`R = r·G`), then commits inside a script-path `AccessRule` leaf. The party later
/// recovers the matching secret with [`spend_auth_dh_secret`].
pub fn spend_auth_dh_public_key(
    network: Network,
    public_key: &RistrettoPublicKey,
    secret_nonce: &RistrettoSecretKey,
    index: u32,
) -> RistrettoPublicKey {
    // c = H(r·S)
    let c = stealth_spend_auth_dh(network, public_key, secret_nonce, index);
    // P = c.G + S
    let c_g = RistrettoPublicKey::from_secret_key(&c);
    c_g + public_key
}

pub fn utxo_tag_stealth_dh(
    network: Network,
    public_key: &RistrettoPublicKey,
    secret_nonce: &RistrettoSecretKey,
    resource_address: &ResourceAddress,
) -> UtxoTag {
    let shared_secret = dh(public_key, secret_nonce);
    let result = stealth_output_tag_hasher64(network)
        .chain(shared_secret.as_bytes())
        .chain(resource_address)
        .finalize();

    let mut buf = [0u8; size_of::<u32>()];
    buf.copy_from_slice(&result[..size_of::<u32>()]);
    let tag = u32::from_le_bytes(buf);
    UtxoTag::new(tag)
}

#[cfg(test)]
mod tests {
    use tari_ootle_common_types::crypto::create_key_pair;

    use super::*;

    #[test]
    fn sender_and_recipient_derive_the_same_spend_key() {
        let network = Network::LocalNet;
        let (account_secret, account_public) = create_key_pair();
        let (view_secret, view_public) = create_key_pair();
        let (secret_nonce, public_nonce) = create_key_pair();

        let sender_side = owner_stealth_dh_stealth_address(network, &account_public, &view_public, &secret_nonce);
        let spend_secret = owner_stealth_dh_secret(network, &account_secret, &view_secret, &public_nonce);
        assert_eq!(sender_side, RistrettoPublicKey::from_secret_key(&spend_secret));

        let view_only = owner_stealth_dh_public_key(network, &account_public, &view_secret, &public_nonce);
        assert_eq!(view_only, sender_side);
    }

    #[test]
    fn view_key_rejects_a_spend_key_for_another_account() {
        let network = Network::LocalNet;
        let (_, account_public) = create_key_pair();
        let (view_secret, view_public) = create_key_pair();
        let (_, attacker_public) = create_key_pair();
        let (secret_nonce, public_nonce) = create_key_pair();

        // Same view key and nonce, so the output decrypts for the victim, but the spend key is bound
        // to a different account key.
        let attacker_spend_key =
            owner_stealth_dh_stealth_address(network, &attacker_public, &view_public, &secret_nonce);
        let expected = owner_stealth_dh_public_key(network, &account_public, &view_secret, &public_nonce);
        assert_ne!(attacker_spend_key, expected);
    }

    #[test]
    fn spend_key_depends_on_the_view_key() {
        let network = Network::LocalNet;
        let (_, account_public) = create_key_pair();
        let (_, view_public) = create_key_pair();
        let (_, other_view_public) = create_key_pair();
        let (secret_nonce, _) = create_key_pair();

        assert_ne!(
            owner_stealth_dh_stealth_address(network, &account_public, &view_public, &secret_nonce),
            owner_stealth_dh_stealth_address(network, &account_public, &other_view_public, &secret_nonce)
        );
    }

    #[test]
    fn spend_auth_public_matches_the_recovered_secret() {
        let network = Network::LocalNet;
        // `S` is the party's account key; `R = r.G` is the output nonce a funder chooses.
        let (account_secret, account_public) = create_key_pair();
        let (secret_nonce, public_nonce) = create_key_pair();

        // Funder commits P; party recovers p; they must agree that P == p.G.
        let public = spend_auth_dh_public_key(network, &account_public, &secret_nonce, 0);
        let secret = spend_auth_dh_secret(network, &account_secret, &public_nonce, 0);
        assert_eq!(public, RistrettoPublicKey::from_secret_key(&secret));
    }

    #[test]
    fn spend_auth_keys_are_independent_per_index() {
        let network = Network::LocalNet;
        let (account_secret, _) = create_key_pair();
        let (_, public_nonce) = create_key_pair();

        let signer_0 = spend_auth_dh_secret(network, &account_secret, &public_nonce, 0);
        let signer_1 = spend_auth_dh_secret(network, &account_secret, &public_nonce, 1);
        assert_ne!(signer_0, signer_1);
    }

    #[test]
    fn spend_auth_is_a_distinct_domain_from_the_owner_key() {
        let network = Network::LocalNet;
        let (account_secret, _) = create_key_pair();
        let (_, public_nonce) = create_key_pair();

        // The account secret doubles as the view secret so both derivations hash the same DH point.
        let owner = owner_stealth_dh_secret(network, &account_secret, &account_secret, &public_nonce);
        let spend_auth = spend_auth_dh_secret(network, &account_secret, &public_nonce, 0);
        assert_ne!(owner, spend_auth);
    }

    fn mask_inputs() -> (RistrettoSecretKey, ResourceAddress) {
        let encryption_key = RistrettoSecretKey::from_uniform_bytes(&[7u8; 64]).unwrap();
        (encryption_key, ResourceAddress::from_array([0xab; 32]))
    }

    /// The masks in this test are computed by an independent implementation of the documented hash.
    #[test]
    fn output_mask_matches_fixed_vectors() {
        let (key, resource) = mask_inputs();
        assert_eq!(
            hex(&key),
            "4f88a4e6ee89448a694f7179f940d53667327ad213e971c918e18c27679f6e05"
        );
        for (network, amount, expected) in [
            (
                Network::MainNet,
                0,
                "818934be6a1538d199eeb127b07d654279b65c204d72c42c93b173756d04a80f",
            ),
            (
                Network::MainNet,
                1_000_000,
                "8765288ba79391e7b302caf44828e9ca90344419ac9755c613eab7beefb44705",
            ),
            (
                Network::Esmeralda,
                1_000_000,
                "4dc504f408b8df6143619c42a8d2fee16ba93bce4e250853984943913bbfcb0a",
            ),
            (
                Network::LocalNet,
                u64::MAX,
                "b1355fe2a16aac97ab5951819aa90d7eed9adf6f5a99e9887a386013fff38604",
            ),
        ] {
            assert_eq!(hex(&derive_output_mask(network, &key, amount, &resource)), expected);
        }
    }

    fn hex(secret: &RistrettoSecretKey) -> String {
        secret.as_bytes().iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn output_mask_binds_every_input() {
        let (key, resource) = mask_inputs();
        let mask = derive_output_mask(Network::LocalNet, &key, 100, &resource);
        let (other_key, _) = create_key_pair();
        let other_resource = ResourceAddress::from_array([0xac; 32]);

        assert_eq!(mask, derive_output_mask(Network::LocalNet, &key, 100, &resource));
        assert_ne!(mask, derive_output_mask(Network::Esmeralda, &key, 100, &resource));
        assert_ne!(mask, derive_output_mask(Network::LocalNet, &other_key, 100, &resource));
        assert_ne!(mask, derive_output_mask(Network::LocalNet, &key, 101, &resource));
        assert_ne!(mask, derive_output_mask(Network::LocalNet, &key, 100, &other_resource));
    }
}
