//    Copyright 2023 The Tari Project
//    SPDX-License-Identifier: BSD-3-Clause

use log::warn;
use tari_ootle_transaction::{MainSigner, Transaction};

use crate::{TransactionValidationError, Validator};

const LOG_TARGET: &str = "tari::ootle::mempool::validators::signature";

/// Validates the structural properties of a transaction's authorization envelope without verifying cryptographic
/// signatures: at least one authorizer exists, `SchemaVersion::V2` authorization keys are strictly ascending, and
/// any declared `MainSigner::Authorizer` appears in `signatures`.
#[derive(Debug, Clone, Default)]
pub struct TransactionAuthorizerValidator;

impl TransactionAuthorizerValidator {
    pub fn new() -> Self {
        Self
    }
}

impl Validator<Transaction> for TransactionAuthorizerValidator {
    type Context = ();
    type Error = TransactionValidationError;

    fn validate(&self, _context: &(), transaction: &Transaction) -> Result<(), TransactionValidationError> {
        if !transaction.has_authorizer() {
            warn!(target: LOG_TARGET, "TransactionAuthorizerValidator - FAIL: No authorizer");
            return Err(TransactionValidationError::TransactionNotSigned {
                transaction_id: transaction.calculate_id(),
            });
        }

        if !transaction.has_canonical_authorizations() {
            warn!(
                target: LOG_TARGET,
                "TransactionAuthorizerValidator - FAIL: Authorization list is not strictly ascending by public key"
            );
            return Err(TransactionValidationError::AuthorizationsNotCanonical {
                transaction_id: transaction.calculate_id(),
            });
        }

        if let MainSigner::Authorizer(public_key) = transaction.declared_main_signer() &&
            transaction.main_signer().is_none()
        {
            warn!(target: LOG_TARGET, "TransactionAuthorizerValidator - FAIL: Main signer {public_key} did not sign");
            return Err(TransactionValidationError::MainSignerDidNotSign {
                transaction_id: transaction.calculate_id(),
                public_key: *public_key,
            });
        }

        Ok(())
    }
}

#[derive(Debug)]
pub struct TransactionSignatureValidator;

impl Validator<Transaction> for TransactionSignatureValidator {
    type Context = ();
    type Error = TransactionValidationError;

    fn validate(&self, context: &(), transaction: &Transaction) -> Result<(), TransactionValidationError> {
        TransactionAuthorizerValidator.validate(context, transaction)?;

        if !transaction.verify_all_signatures() {
            warn!(target: LOG_TARGET, "TransactionSignatureValidator - FAIL: Invalid signature");
            return Err(TransactionValidationError::InvalidSignature);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tari_common_types::types::PrivateKey;
    use tari_crypto::{keys::PublicKey as _, ristretto::RistrettoPublicKey, tari_utilities::ByteArray};
    use tari_ootle_common_types::Epoch;
    use tari_template_lib::types::crypto::RistrettoPublicKeyBytes;

    use super::*;

    fn public_key(secret: &PrivateKey) -> RistrettoPublicKeyBytes {
        RistrettoPublicKeyBytes::from_bytes(RistrettoPublicKey::from_secret_key(secret).as_bytes()).unwrap()
    }

    /// Seals with `seal_secret`, which the transaction does not authorize, after `signer` signs.
    fn co_signed(main_signer: MainSigner, signer: &PrivateKey) -> Transaction {
        let seal_secret = PrivateKey::from(1u64);
        let unsigned = Transaction::builder_localnet(Epoch(10))
            .with_main_signer(main_signer)
            .build_unsigned();
        unsigned
            .authorize(&public_key(&seal_secret), [signer])
            .seal(&seal_secret)
    }

    #[test]
    fn accepts_a_main_signer_that_signed() {
        let signer = PrivateKey::from(2u64);
        let transaction = co_signed(MainSigner::Authorizer(public_key(&signer)), &signer);

        TransactionSignatureValidator.validate(&(), &transaction).unwrap();
    }

    #[test]
    fn rejects_a_main_signer_that_did_not_sign() {
        let absent = public_key(&PrivateKey::from(3u64));
        let transaction = co_signed(MainSigner::Authorizer(absent), &PrivateKey::from(2u64));
        assert!(transaction.verify_all_signatures());

        let err = TransactionSignatureValidator.validate(&(), &transaction).unwrap_err();
        assert!(matches!(
            err,
            TransactionValidationError::MainSignerDidNotSign { public_key, .. } if public_key == absent
        ));
    }

    #[test]
    fn authorizer_validator_rejects_missing_non_canonical_and_unmatched_main_signer_without_verifying_crypto() {
        use indexmap::IndexSet;
        use tari_ootle_transaction::{
            Network,
            Sr25519SignatureBytes,
            TransactionSealSignature,
            TransactionSignature,
            UnsealedTransaction,
            UnsealedTransactionV1,
            UnsignedTransactionV1,
        };

        let pk_a = public_key(&PrivateKey::from(2u64));
        let pk_b = public_key(&PrivateKey::from(3u64));
        let (low_pk, high_pk) = if pk_a < pk_b { (pk_a, pk_b) } else { (pk_b, pk_a) };

        let build_v2 = |main_signer: MainSigner, sig_keys: &[RistrettoPublicKeyBytes]| -> Transaction {
            let mut unsigned = UnsignedTransactionV1::new(
                Network::LocalNet.as_byte(),
                vec![],
                vec![],
                IndexSet::new(),
                None,
                Epoch(10),
                true,
            );
            unsigned.main_signer = main_signer;
            let sigs = sig_keys
                .iter()
                .map(|pk| TransactionSignature::new(*pk, Sr25519SignatureBytes::zero()))
                .collect();
            Transaction::new(
                UnsealedTransaction::V2(UnsealedTransactionV1::new(unsigned, sigs)),
                TransactionSealSignature::new(low_pk, Sr25519SignatureBytes::zero()),
            )
        };

        // Dummy/unverified signatures with valid authorizer structure must pass.
        let valid_seal = build_v2(MainSigner::SealSigner, &[]);
        assert!(!valid_seal.verify_all_signatures());
        TransactionAuthorizerValidator::new()
            .validate(&(), &valid_seal)
            .unwrap();

        let valid_co_signed = build_v2(MainSigner::Authorizer(low_pk), &[low_pk, high_pk]);
        assert!(!valid_co_signed.verify_all_signatures());
        TransactionAuthorizerValidator::new()
            .validate(&(), &valid_co_signed)
            .unwrap();

        // Missing authorizer (`MainSigner::None` with empty `signatures`) must be rejected.
        let unsigned_none = build_v2(MainSigner::None, &[]);
        assert!(matches!(
            TransactionAuthorizerValidator::new().validate(&(), &unsigned_none),
            Err(TransactionValidationError::TransactionNotSigned { .. })
        ));

        // Non-canonical V2 authorizer order or duplicates must be rejected.
        for bad_keys in [vec![high_pk, low_pk], vec![low_pk, low_pk]] {
            let non_canonical = build_v2(MainSigner::SealSigner, &bad_keys);
            assert!(matches!(
                TransactionAuthorizerValidator::new().validate(&(), &non_canonical),
                Err(TransactionValidationError::AuthorizationsNotCanonical { .. })
            ));
        }

        // Declared `MainSigner::Authorizer` missing from `signatures` must be rejected.
        let unmatched = build_v2(MainSigner::Authorizer(high_pk), &[low_pk]);
        assert!(matches!(
            TransactionAuthorizerValidator::new().validate(&(), &unmatched),
            Err(TransactionValidationError::MainSignerDidNotSign { public_key, .. }) if public_key == high_pk
        ));
    }
}
