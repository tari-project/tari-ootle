//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use ootle_byte_type::ToByteType;
use serde::Deserialize;
use tari_crypto::{
    keys::PublicKey,
    ristretto::{RistrettoPublicKey, RistrettoSecretKey},
};
use tari_ootle_common_types::signature::Sr25519SignatureBytes;
use tari_ootle_transaction::{
    AuthorizationContext,
    SchemaVersion,
    TransactionSealSignature,
    TransactionSignature,
    UnsealedTransactionV1,
    UnsignedTransactionV1,
};

use crate::{
    error::OotleWasmError,
    hash::{authorizer_set_from_bytes, public_key_bytes_from_bytes},
    keys::secret_key_from_bytes,
};

/// An unsigned or unsealed transaction parsed from JSON.
#[derive(Deserialize)]
#[serde(untagged)]
enum TransactionInput {
    Unsealed(UnsealedTransactionV1),
    Unsigned(UnsignedTransactionV1),
}

impl TransactionInput {
    fn into_unsealed(self) -> UnsealedTransactionV1 {
        match self {
            Self::Unsigned(tx) => UnsealedTransactionV1::new(tx, vec![]),
            Self::Unsealed(tx) => tx,
        }
    }
}

fn parse_transaction_json(tx_json: &str) -> Result<TransactionInput, OotleWasmError> {
    serde_json::from_str(tx_json).map_err(Into::into)
}

/// Parse unsigned or unsealed transaction JSON as an unsealed transaction.
pub(crate) fn parse_unsealed_transaction_json(tx_json: &str) -> Result<UnsealedTransactionV1, OotleWasmError> {
    Ok(parse_transaction_json(tx_json)?.into_unsealed())
}

/// Converts a raw 64-byte sr25519 signature into the signature type a transaction carries.
///
/// The signature is a standard sr25519 (schnorrkel) signature under the `substrate` signing context, with the
/// marker bit set in its last byte.
fn signature_from_bytes(bytes: &[u8]) -> Result<Sr25519SignatureBytes, OotleWasmError> {
    Sr25519SignatureBytes::from_bytes(bytes).map_err(|_| OotleWasmError::InvalidByteLength {
        field: "signature",
        expected: Sr25519SignatureBytes::LENGTH,
        got: bytes.len(),
    })
}

fn signing_secret_key_from_bytes(bytes: &[u8]) -> Result<RistrettoSecretKey, OotleWasmError> {
    let secret = secret_key_from_bytes(bytes)?;
    if secret == RistrettoSecretKey::default() {
        return Err(OotleWasmError::InvalidSecretKey(
            "signing secret key must not be zero".to_string(),
        ));
    }
    Ok(secret)
}

/// Seal a transaction (accepts unsigned or unsealed JSON) with the seal signer's secret key.
///
/// Every authorization signature already on the transaction is verified against the derived seal signer.
///
/// Returns the sealed `Transaction` as a JSON string.
pub fn seal_transaction_json(tx_json: &str, seal_signer_secret_key: &[u8]) -> Result<String, OotleWasmError> {
    let unsealed = parse_transaction_json(tx_json)?.into_unsealed();
    let secret = signing_secret_key_from_bytes(seal_signer_secret_key)?;
    let seal_signer = RistrettoPublicKey::from_secret_key(&secret).to_byte_type();
    if !unsealed.verify_all_signatures(SchemaVersion::CURRENT, &seal_signer) {
        return Err(OotleWasmError::AuthorizationSignatureInvalid);
    }
    let sealed = unsealed.seal(&secret);
    Ok(serde_json::to_string(&sealed)?)
}

/// Add a signer to a transaction (accepts unsigned or unsealed JSON).
///
/// `authorizer_public_keys` is every authorizer's raw 32-byte public key, concatenated, the signer's
/// own included. Every authorizer must sign over the same set.
///
/// Returns the unsealed transaction (with the new signature added) as a JSON string.
pub fn add_transaction_signer_json(
    tx_json: &str,
    signer_secret_key: &[u8],
    seal_signer_public_key: &[u8],
    authorizer_public_keys: &[u8],
) -> Result<String, OotleWasmError> {
    let unsealed = parse_transaction_json(tx_json)?.into_unsealed();
    let secret = signing_secret_key_from_bytes(signer_secret_key)?;
    let seal_signer = public_key_bytes_from_bytes(seal_signer_public_key)?;
    let authorizers = authorizer_set_from_bytes(authorizer_public_keys)?;
    let signature = TransactionSignature::sign(
        &secret,
        AuthorizationContext::new(&seal_signer, &authorizers),
        unsealed.unsigned_transaction(),
    );
    if !authorizers.contains(signature.public_key()) {
        return Err(OotleWasmError::SignerNotAnAuthorizer);
    }
    Ok(serde_json::to_string(&with_signature(unsealed, signature))?)
}

/// `unsealed` with `signature` added to its authorization list in canonical order, replacing any
/// prior signature for the same public key.
fn with_signature(unsealed: UnsealedTransactionV1, signature: TransactionSignature) -> UnsealedTransactionV1 {
    let (unsigned, mut signatures) = unsealed.into_parts();
    signatures.retain(|existing| existing.public_key() != signature.public_key());
    signatures.push(signature);
    UnsealedTransactionV1::with_canonical_signatures(unsigned, signatures)
}

/// Seal a transaction (accepts unsigned or unsealed JSON) with a signature produced outside this crate,
/// e.g. by an HSM or MPC signer, over the message from `hash_unsealed_transaction_json`.
///
/// `signature` is the 64-byte sr25519 signature described on `signature_from_bytes`. The seal and every
/// authorization signature already on the transaction are verified, so a mismatch fails at attach time.
///
/// Returns the sealed `Transaction` as a JSON string.
pub fn attach_seal_signature_json(
    tx_json: &str,
    seal_signer_public_key: &[u8],
    signature: &[u8],
) -> Result<String, OotleWasmError> {
    let unsealed = parse_unsealed_transaction_json(tx_json)?;
    let seal_signer = public_key_bytes_from_bytes(seal_signer_public_key)?;
    let seal_signature = TransactionSealSignature::new(seal_signer, signature_from_bytes(signature)?);
    if !seal_signature.verify_message(TransactionSealSignature::create_message(&unsealed)) {
        return Err(OotleWasmError::SealSignatureInvalid);
    }
    if !unsealed.verify_all_signatures(SchemaVersion::CURRENT, &seal_signer) {
        return Err(OotleWasmError::AuthorizationSignatureInvalid);
    }
    Ok(serde_json::to_string(&unsealed.seal_with_signature(seal_signature))?)
}

/// Add an authorization signature produced outside this crate, e.g. by an HSM or MPC signer, over the
/// message from `hash_unsigned_transaction_json` for `seal_signer_public_key` and
/// `authorizer_public_keys`.
///
/// `signature` is the 64-byte sr25519 signature described on `signature_from_bytes`, verified before it
/// is added.
///
/// Returns the unsealed transaction (with the new signature added) as a JSON string.
pub fn attach_transaction_signature_json(
    tx_json: &str,
    signer_public_key: &[u8],
    signature: &[u8],
    seal_signer_public_key: &[u8],
    authorizer_public_keys: &[u8],
) -> Result<String, OotleWasmError> {
    let unsealed = parse_unsealed_transaction_json(tx_json)?;
    let signer = public_key_bytes_from_bytes(signer_public_key)?;
    let seal_signer = public_key_bytes_from_bytes(seal_signer_public_key)?;
    let authorizers = authorizer_set_from_bytes(authorizer_public_keys)?;
    if !authorizers.contains(&signer) {
        return Err(OotleWasmError::SignerNotAnAuthorizer);
    }
    let transaction_signature = TransactionSignature::new(signer, signature_from_bytes(signature)?);
    if !transaction_signature.verify_message(TransactionSignature::create_message(
        AuthorizationContext::new(&seal_signer, &authorizers),
        unsealed.unsigned_transaction(),
    )) {
        return Err(OotleWasmError::TransactionSignatureInvalid);
    }
    Ok(serde_json::to_string(&with_signature(unsealed, transaction_signature))?)
}

#[cfg(test)]
mod tests {
    use ootle_byte_type::ToByteType;
    use tari_crypto::{
        keys::{PublicKey, SecretKey},
        ristretto::{RistrettoPublicKey, RistrettoSecretKey},
        tari_utilities::ByteArray,
    };
    use tari_engine_types::Epoch;
    use tari_ootle_transaction::{Transaction, UnsignedTransactionV1};

    use super::*;
    use crate::hash::{hash_unsealed_transaction_json, hash_unsigned_transaction_json};

    fn make_unsigned_tx() -> UnsignedTransactionV1 {
        UnsignedTransactionV1::new(0u8, vec![], vec![], Default::default(), None, Epoch(1), false)
    }

    fn public_key(secret: &RistrettoSecretKey) -> RistrettoPublicKey {
        RistrettoPublicKey::from_secret_key(secret)
    }

    fn random_keypair() -> (RistrettoSecretKey, RistrettoPublicKey) {
        let secret = RistrettoSecretKey::random(&mut rand::rng());
        let public_key = RistrettoPublicKey::from_secret_key(&secret);
        (secret, public_key)
    }

    /// Signs `message` the way an external sr25519 signer does, returning the 64-byte signature.
    fn external_sign(secret: &RistrettoSecretKey, message: &[u8]) -> Vec<u8> {
        tari_ootle_common_types::signature::SigningContext::new(b"substrate")
            .sign(secret, message)
            .as_bytes()
            .to_vec()
    }

    #[test]
    fn seal_unsigned_transaction() {
        let secret = RistrettoSecretKey::random(&mut rand::rng());
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();

        let sealed_json = seal_transaction_json(&unsigned_json, secret.as_bytes()).unwrap();
        let sealed: Transaction = serde_json::from_str(&sealed_json).unwrap();
        assert!(sealed.verify_all_signatures());
    }

    #[test]
    fn seal_unsealed_transaction() {
        let seal_secret = RistrettoSecretKey::random(&mut rand::rng());
        let signer_secret = RistrettoSecretKey::random(&mut rand::rng());
        let seal_pk = RistrettoPublicKey::from_secret_key(&seal_secret);

        // First add a signer to get an unsealed tx
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();
        let unsealed_json = add_transaction_signer_json(
            &unsigned_json,
            signer_secret.as_bytes(),
            seal_pk.as_bytes(),
            public_key(&signer_secret).as_bytes(),
        )
        .unwrap();

        // Now seal the unsealed tx
        let sealed_json = seal_transaction_json(&unsealed_json, seal_secret.as_bytes()).unwrap();
        let sealed: Transaction = serde_json::from_str(&sealed_json).unwrap();
        assert!(sealed.verify_all_signatures());
    }

    #[test]
    fn add_signer_to_unsigned_transaction() {
        let seal_secret = RistrettoSecretKey::random(&mut rand::rng());
        let seal_pk = RistrettoPublicKey::from_secret_key(&seal_secret);
        let signer_secret = RistrettoSecretKey::random(&mut rand::rng());

        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();
        let unsealed_json = add_transaction_signer_json(
            &unsigned_json,
            signer_secret.as_bytes(),
            seal_pk.as_bytes(),
            public_key(&signer_secret).as_bytes(),
        )
        .unwrap();

        let unsealed: UnsealedTransactionV1 = serde_json::from_str(&unsealed_json).unwrap();
        assert_eq!(unsealed.signatures().len(), 1);
        assert!(unsealed.verify_all_signatures(SchemaVersion::CURRENT, &seal_pk.to_byte_type()));
    }

    #[test]
    fn add_multiple_signers() {
        let seal_secret = RistrettoSecretKey::random(&mut rand::rng());
        let seal_pk = RistrettoPublicKey::from_secret_key(&seal_secret);
        let signer1 = RistrettoSecretKey::random(&mut rand::rng());
        let signer2 = RistrettoSecretKey::random(&mut rand::rng());

        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();
        // Both sign over the set of the two, fixed before either signs.
        let authorizers = [public_key(&signer1).as_bytes(), public_key(&signer2).as_bytes()].concat();

        // Add first signer (unsigned → unsealed)
        let unsealed_json =
            add_transaction_signer_json(&unsigned_json, signer1.as_bytes(), seal_pk.as_bytes(), &authorizers).unwrap();

        // Add second signer (unsealed → unsealed)
        let unsealed_json =
            add_transaction_signer_json(&unsealed_json, signer2.as_bytes(), seal_pk.as_bytes(), &authorizers).unwrap();

        // Seal and verify
        let sealed_json = seal_transaction_json(&unsealed_json, seal_secret.as_bytes()).unwrap();
        let sealed: Transaction = serde_json::from_str(&sealed_json).unwrap();
        assert!(sealed.verify_all_signatures());
        assert_eq!(sealed.signatures().len(), 2);
    }

    #[test]
    fn attach_external_seal_signature_to_unsigned_transaction() {
        let (seal_secret, seal_pk) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();

        let hash = hash_unsealed_transaction_json(&unsigned_json).unwrap();
        let signature = external_sign(&seal_secret, &hash);
        let sealed_json = attach_seal_signature_json(&unsigned_json, seal_pk.as_bytes(), &signature).unwrap();

        let sealed: Transaction = serde_json::from_str(&sealed_json).unwrap();
        assert!(sealed.verify_all_signatures());
    }

    #[test]
    fn external_authorizer_and_external_seal_signer() {
        let (seal_secret, seal_pk) = random_keypair();
        let (signer_secret, signer_pk) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();

        let auth_hash =
            hash_unsigned_transaction_json(&unsigned_json, seal_pk.as_bytes(), signer_pk.as_bytes()).unwrap();
        let auth_signature = external_sign(&signer_secret, &auth_hash);
        let unsealed_json = attach_transaction_signature_json(
            &unsigned_json,
            signer_pk.as_bytes(),
            &auth_signature,
            seal_pk.as_bytes(),
            signer_pk.as_bytes(),
        )
        .unwrap();

        let seal_hash = hash_unsealed_transaction_json(&unsealed_json).unwrap();
        let seal_signature = external_sign(&seal_secret, &seal_hash);
        let sealed_json = attach_seal_signature_json(&unsealed_json, seal_pk.as_bytes(), &seal_signature).unwrap();

        let sealed: Transaction = serde_json::from_str(&sealed_json).unwrap();
        assert!(sealed.verify_all_signatures());
        assert_eq!(sealed.signatures().len(), 1);
    }

    #[test]
    fn two_external_authorizers_in_sequence() {
        let (seal_secret, seal_pk) = random_keypair();
        let mut tx_json = serde_json::to_string(&make_unsigned_tx()).unwrap();
        let signers = [random_keypair(), random_keypair()];
        let authorizers: Vec<u8> = signers.iter().flat_map(|(_, pk)| pk.as_bytes().to_vec()).collect();

        for (signer_secret, signer_pk) in &signers {
            let hash = hash_unsigned_transaction_json(&tx_json, seal_pk.as_bytes(), &authorizers).unwrap();
            let signature = external_sign(signer_secret, &hash);
            tx_json = attach_transaction_signature_json(
                &tx_json,
                signer_pk.as_bytes(),
                &signature,
                seal_pk.as_bytes(),
                &authorizers,
            )
            .unwrap();
        }

        let seal_hash = hash_unsealed_transaction_json(&tx_json).unwrap();
        let seal_signature = external_sign(&seal_secret, &seal_hash);
        let sealed_json = attach_seal_signature_json(&tx_json, seal_pk.as_bytes(), &seal_signature).unwrap();

        let sealed: Transaction = serde_json::from_str(&sealed_json).unwrap();
        assert!(sealed.verify_all_signatures());
        assert_eq!(sealed.signatures().len(), 2);
    }

    #[test]
    fn attach_seal_signature_rejects_wrong_length() {
        let (seal_secret, seal_pk) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();
        let hash = hash_unsealed_transaction_json(&unsigned_json).unwrap();
        let signature = external_sign(&seal_secret, &hash);

        let err = attach_seal_signature_json(&unsigned_json, seal_pk.as_bytes(), &signature[..63]).unwrap_err();
        assert!(matches!(err, OotleWasmError::InvalidByteLength {
            field: "signature",
            expected: 64,
            got: 63
        }));
    }

    #[test]
    fn attach_seal_signature_rejects_wrong_key() {
        let (seal_secret, _) = random_keypair();
        let (_, other_pk) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();
        let hash = hash_unsealed_transaction_json(&unsigned_json).unwrap();
        let signature = external_sign(&seal_secret, &hash);

        let err = attach_seal_signature_json(&unsigned_json, other_pk.as_bytes(), &signature).unwrap_err();
        assert!(matches!(err, OotleWasmError::SealSignatureInvalid));
    }

    #[test]
    fn attach_seal_signature_rejects_signature_over_authorization_message() {
        let (seal_secret, seal_pk) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();
        let auth_hash = hash_unsigned_transaction_json(&unsigned_json, seal_pk.as_bytes(), seal_pk.as_bytes()).unwrap();
        let signature = external_sign(&seal_secret, &auth_hash);

        let err = attach_seal_signature_json(&unsigned_json, seal_pk.as_bytes(), &signature).unwrap_err();
        assert!(matches!(err, OotleWasmError::SealSignatureInvalid));
    }

    #[test]
    fn attach_seal_signature_rejects_hash_taken_before_authorization() {
        let (seal_secret, seal_pk) = random_keypair();
        let (signer_secret, _) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();
        let early_hash = hash_unsealed_transaction_json(&unsigned_json).unwrap();
        let unsealed_json = add_transaction_signer_json(
            &unsigned_json,
            signer_secret.as_bytes(),
            seal_pk.as_bytes(),
            public_key(&signer_secret).as_bytes(),
        )
        .unwrap();

        let signature = external_sign(&seal_secret, &early_hash);
        let err = attach_seal_signature_json(&unsealed_json, seal_pk.as_bytes(), &signature).unwrap_err();
        assert!(matches!(err, OotleWasmError::SealSignatureInvalid));
    }

    #[test]
    fn attach_seal_signature_rejects_authorization_for_other_seal_signer() {
        let (seal_secret, seal_pk) = random_keypair();
        let (_, other_seal_pk) = random_keypair();
        let (signer_secret, _) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();
        let unsealed_json = add_transaction_signer_json(
            &unsigned_json,
            signer_secret.as_bytes(),
            other_seal_pk.as_bytes(),
            public_key(&signer_secret).as_bytes(),
        )
        .unwrap();

        let hash = hash_unsealed_transaction_json(&unsealed_json).unwrap();
        let signature = external_sign(&seal_secret, &hash);
        let err = attach_seal_signature_json(&unsealed_json, seal_pk.as_bytes(), &signature).unwrap_err();
        assert!(matches!(err, OotleWasmError::AuthorizationSignatureInvalid));
    }

    #[test]
    fn attach_transaction_signature_rejects_wrong_key() {
        let (_, seal_pk) = random_keypair();
        let (signer_secret, _) = random_keypair();
        let (_, other_pk) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();
        let hash = hash_unsigned_transaction_json(&unsigned_json, seal_pk.as_bytes(), other_pk.as_bytes()).unwrap();
        let signature = external_sign(&signer_secret, &hash);

        let err = attach_transaction_signature_json(
            &unsigned_json,
            other_pk.as_bytes(),
            &signature,
            seal_pk.as_bytes(),
            other_pk.as_bytes(),
        )
        .unwrap_err();
        assert!(matches!(err, OotleWasmError::TransactionSignatureInvalid));
    }

    #[test]
    fn attach_transaction_signature_rejects_signature_over_seal_message() {
        let (_, seal_pk) = random_keypair();
        let (signer_secret, signer_pk) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();
        let seal_hash = hash_unsealed_transaction_json(&unsigned_json).unwrap();
        let signature = external_sign(&signer_secret, &seal_hash);

        let err = attach_transaction_signature_json(
            &unsigned_json,
            signer_pk.as_bytes(),
            &signature,
            seal_pk.as_bytes(),
            signer_pk.as_bytes(),
        )
        .unwrap_err();
        assert!(matches!(err, OotleWasmError::TransactionSignatureInvalid));
    }

    /// A signature over a set the signer is not in, or over a different set from the one given, is
    /// refused when attached.
    #[test]
    fn attach_transaction_signature_binds_the_authorizer_set() {
        let (_, seal_pk) = random_keypair();
        let (signer_secret, signer_pk) = random_keypair();
        let (_, other_pk) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();
        let both = [signer_pk.as_bytes(), other_pk.as_bytes()].concat();
        let hash = hash_unsigned_transaction_json(&unsigned_json, seal_pk.as_bytes(), signer_pk.as_bytes()).unwrap();
        let signature = external_sign(&signer_secret, &hash);

        let err = attach_transaction_signature_json(
            &unsigned_json,
            signer_pk.as_bytes(),
            &signature,
            seal_pk.as_bytes(),
            other_pk.as_bytes(),
        )
        .unwrap_err();
        assert!(matches!(err, OotleWasmError::SignerNotAnAuthorizer));

        let err = attach_transaction_signature_json(
            &unsigned_json,
            signer_pk.as_bytes(),
            &signature,
            seal_pk.as_bytes(),
            &both,
        )
        .unwrap_err();
        assert!(matches!(err, OotleWasmError::TransactionSignatureInvalid));

        let err = add_transaction_signer_json(
            &unsigned_json,
            signer_secret.as_bytes(),
            seal_pk.as_bytes(),
            other_pk.as_bytes(),
        )
        .unwrap_err();
        assert!(matches!(err, OotleWasmError::SignerNotAnAuthorizer));
    }

    #[test]
    fn attach_transaction_signature_rejects_wrong_length() {
        let (_, seal_pk) = random_keypair();
        let (_, signer_pk) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();

        let err = attach_transaction_signature_json(
            &unsigned_json,
            signer_pk.as_bytes(),
            &[0u8; 65],
            seal_pk.as_bytes(),
            signer_pk.as_bytes(),
        )
        .unwrap_err();
        assert!(matches!(err, OotleWasmError::InvalidByteLength {
            field: "signature",
            expected: 64,
            got: 65
        }));
    }

    #[test]
    fn re_signing_same_authorizer_replaces_stale_signature() {
        let (_, seal_pk_1) = random_keypair();
        let (seal_secret_2, seal_pk_2) = random_keypair();
        let (signer_secret, signer_pk) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();

        let stale_unsealed = add_transaction_signer_json(
            &unsigned_json,
            signer_secret.as_bytes(),
            seal_pk_1.as_bytes(),
            signer_pk.as_bytes(),
        )
        .unwrap();

        let refreshed_local = add_transaction_signer_json(
            &stale_unsealed,
            signer_secret.as_bytes(),
            seal_pk_2.as_bytes(),
            signer_pk.as_bytes(),
        )
        .unwrap();
        let seal_hash = hash_unsealed_transaction_json(&refreshed_local).unwrap();
        let seal_sig = external_sign(&seal_secret_2, &seal_hash);
        let sealed_json = attach_seal_signature_json(&refreshed_local, seal_pk_2.as_bytes(), &seal_sig).unwrap();
        let sealed: Transaction = serde_json::from_str(&sealed_json).unwrap();
        assert!(sealed.verify_all_signatures());

        let auth_hash =
            hash_unsigned_transaction_json(&stale_unsealed, seal_pk_2.as_bytes(), signer_pk.as_bytes()).unwrap();
        let auth_sig = external_sign(&signer_secret, &auth_hash);
        let refreshed_ext = attach_transaction_signature_json(
            &stale_unsealed,
            signer_pk.as_bytes(),
            &auth_sig,
            seal_pk_2.as_bytes(),
            signer_pk.as_bytes(),
        )
        .unwrap();
        let seal_hash = hash_unsealed_transaction_json(&refreshed_ext).unwrap();
        let seal_sig = external_sign(&seal_secret_2, &seal_hash);
        let sealed_json = attach_seal_signature_json(&refreshed_ext, seal_pk_2.as_bytes(), &seal_sig).unwrap();
        let sealed: Transaction = serde_json::from_str(&sealed_json).unwrap();
        assert!(sealed.verify_all_signatures());
    }

    #[test]
    fn seal_transaction_rejects_invalid_authorizations_and_zero_secret_key() {
        let (seal_secret, seal_pk) = random_keypair();
        let (_, other_seal_pk) = random_keypair();
        let (signer_secret, signer_pk) = random_keypair();
        let unsigned_json = serde_json::to_string(&make_unsigned_tx()).unwrap();

        let mismatched_unsealed = add_transaction_signer_json(
            &unsigned_json,
            signer_secret.as_bytes(),
            other_seal_pk.as_bytes(),
            signer_pk.as_bytes(),
        )
        .unwrap();
        let err = seal_transaction_json(&mismatched_unsealed, seal_secret.as_bytes()).unwrap_err();
        assert!(matches!(err, OotleWasmError::AuthorizationSignatureInvalid));

        let err = seal_transaction_json(&unsigned_json, &[0u8; 32]).unwrap_err();
        assert!(matches!(err, OotleWasmError::InvalidSecretKey(_)));

        let err = add_transaction_signer_json(&unsigned_json, &[0u8; 32], seal_pk.as_bytes(), &[0u8; 32]).unwrap_err();
        assert!(matches!(err, OotleWasmError::InvalidSecretKey(_)));
    }
}
