//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use tari_ootle_common_types::Epoch;
use tari_ootle_transaction::{Network, Transaction};

use crate::{
    BasicValidations,
    BlobReferenceValidator,
    EpochRangeValidator,
    FeePoolInputSignerValidator,
    InputLimitValidator,
    InputsAreDeclarableValidator,
    InstructionLimitValidator,
    PublishTemplateLimitValidator,
    SignatureLimitValidator,
    StealthTransactionLimitsValidator,
    TransactionAuthorizerValidator,
    TransactionDryRunValidator,
    TransactionNetworkValidator,
    TransactionSignatureValidator,
    TransactionSizeValidator,
    TransactionValidationError,
    TransactionValidityWindowValidator,
    TransactionWeightValidator,
    Validator,
    WithContext,
};

/// Builds the structural (context-free) mempool validations suitable for any transaction entry
/// point: refusal of dry-run transactions, network match, basic well-formedness, the per-transaction byte
/// and weight caps, blob references, input addressability, the claim key signer of any fee pool input, and signature
/// verification.
///
/// These never depend on lagging runtime state (epoch, template existence), so they cannot
/// false-reject and are safe to run at the indexer before forwarding to validator committees.
///
/// The validator node does not compose this chain. It assembles an equivalent one in
/// `create_node_transaction_validator` so that it can split the checks that back block validation from the
/// ingress-only ones — a rejection rule in block validation is a consensus rule. The two must be kept in step
/// by hand: every state-independent sender-fault rejection there must also be made here, or a peer relaying
/// what this chain accepts has the validators' rejection counted against its gossipsub score.
pub fn create_structural_transaction_validator(
    network: Network,
    max_transaction_weight: u64,
    max_transaction_size_bytes: usize,
) -> impl Validator<Transaction, Context = (), Error = TransactionValidationError> {
    TransactionDryRunValidator
        .and_then(create_unsigned_structural_transaction_validator(
            network,
            max_transaction_weight,
            max_transaction_size_bytes,
        ))
        .and_then(FeePoolInputSignerValidator::new())
        .and_then(TransactionSignatureValidator)
}

/// Builds the structural validations of [`create_structural_transaction_validator`] except the dry-run
/// refusal and signature verification. This is the admission chain for dry-run transactions, which are
/// accepted with invalid signatures.
pub fn create_unsigned_structural_transaction_validator(
    network: Network,
    max_transaction_weight: u64,
    max_transaction_size_bytes: usize,
) -> impl Validator<Transaction, Context = (), Error = TransactionValidationError> {
    TransactionNetworkValidator::new(network)
        .and_then(BasicValidations::new())
        // Bytes before weight: the byte cap is what the gossip message limit is derived from, so a
        // transaction failing it could not have been relayed regardless of what it weighs.
        .and_then(TransactionSizeValidator::new(max_transaction_size_bytes))
        .and_then(BlobReferenceValidator::new())
        .and_then(InputLimitValidator::new())
        .and_then(InstructionLimitValidator::new())
        .and_then(InputsAreDeclarableValidator::new())
        .and_then(TransactionWeightValidator::new(max_transaction_weight))
        .and_then(StealthTransactionLimitsValidator::new())
        .and_then(PublishTemplateLimitValidator::new())
        // Bounds the number of signature verifications a submission goes on to perform.
        .and_then(SignatureLimitValidator::new())
        .and_then(TransactionAuthorizerValidator::new())
}

/// Builds the validations an indexer runs against a transaction observed on the gossip topic before
/// storing it and propagating it onward: the structural chain plus the two epoch-window rules.
///
/// [`EpochRangeValidator`] refuses a transaction that can no longer be sequenced, which would
/// otherwise be stored only to sit unprunable until the retention window caught up with a `max_epoch`
/// already in the past. [`TransactionValidityWindowValidator`] is what bounds the other direction and
/// is load-bearing for an indexer specifically: an un-receipted row's retention key *is* its
/// `max_epoch`, so a transaction declaring an arbitrarily distant window would be stored in a row no
/// retention window ever reaches.
///
/// Deliberately excludes the checks that depend on this node's view of runtime state — template
/// existence, output substate conflicts. The indexer's view is not authoritative, and refusing on it
/// would count an honest peer's valid transaction against their gossipsub score.
pub fn create_gossip_transaction_validator(
    network: Network,
    max_transaction_weight: u64,
    max_transaction_size_bytes: usize,
    max_validity_epochs: u64,
) -> impl Validator<Transaction, Context = Epoch, Error = TransactionValidationError> {
    WithContext::<Epoch, Transaction, TransactionValidationError>::new()
        .map_context(
            |_| (),
            create_structural_transaction_validator(network, max_transaction_weight, max_transaction_size_bytes),
        )
        .and_then(TransactionValidityWindowValidator::new(max_validity_epochs))
        .and_then(EpochRangeValidator::new())
}

#[cfg(test)]
mod tests {
    use tari_common_types::types::PrivateKey;
    use tari_ootle_common_types::Epoch;
    use tari_template_lib::types::{Amount, ComponentAddress};

    use super::*;

    const MAX_TRANSACTION_WEIGHT: u64 = 100_000;
    const MAX_TRANSACTION_SIZE_BYTES: usize = 1024 * 1024;
    const MAX_VALIDITY_EPOCHS: u64 = 10;

    fn transaction(max_epoch: Epoch) -> Transaction {
        Transaction::builder_localnet(max_epoch)
            .pay_fee_from_component(ComponentAddress::from_array([1u8; 32]), Amount::new(1000))
            .build_and_seal(&PrivateKey::from(1u64))
    }

    fn transaction_with_min_epoch(min_epoch: Epoch, max_epoch: Epoch) -> Transaction {
        Transaction::builder_localnet(max_epoch)
            .with_min_epoch(Some(min_epoch))
            .pay_fee_from_component(ComponentAddress::from_array([1u8; 32]), Amount::new(1000))
            .build_and_seal(&PrivateKey::from(1u64))
    }

    fn dry_run_transaction(max_epoch: Epoch) -> Transaction {
        Transaction::builder_localnet(max_epoch)
            .pay_fee_from_component(ComponentAddress::from_array([1u8; 32]), Amount::new(1000))
            .with_dry_run(true)
            .build_and_seal(&PrivateKey::from(1u64))
    }

    fn validate(current_epoch: Epoch, transaction: &Transaction) -> Result<(), TransactionValidationError> {
        create_gossip_transaction_validator(
            Network::LocalNet,
            MAX_TRANSACTION_WEIGHT,
            MAX_TRANSACTION_SIZE_BYTES,
            MAX_VALIDITY_EPOCHS,
        )
        .validate(&current_epoch, transaction)
    }

    #[test]
    fn it_accepts_a_transaction_inside_its_window() {
        validate(Epoch(5), &transaction(Epoch(12))).unwrap();
    }

    #[test]
    fn it_refuses_an_expired_transaction() {
        assert!(matches!(
            validate(Epoch(13), &transaction(Epoch(12))),
            Err(TransactionValidationError::CurrentEpochGreaterThanMaximum { .. })
        ));
    }

    /// An un-receipted transaction is retained against its own `max_epoch`, so a distant window
    /// keeps a record alive long past the point the transaction could have been sequenced. The
    /// ceiling is what closes that, and it is only in effect because this composition includes it —
    /// the structural chain and the range rules both admit the transaction.
    ///
    /// A modest overshoot is the case worth pinning. It is well inside every numeric bound, so
    /// nothing else in the stack objects to it.
    #[test]
    fn it_refuses_a_window_beyond_the_admission_ceiling() {
        assert!(matches!(
            validate(Epoch(1), &transaction(Epoch(1_000_000))),
            Err(TransactionValidationError::MaxEpochTooFarAhead { .. })
        ));
    }

    /// Beyond any honest epoch view the sender is at fault, which is what lets a flood of unbounded
    /// windows count against the peer sending it rather than being absorbed silently.
    #[test]
    fn an_unbounded_window_is_the_senders_fault() {
        let err = validate(Epoch(1), &transaction(Epoch(u64::MAX))).unwrap_err();
        assert!(err.is_sender_fault());
    }

    /// Setting `min_epoch` equal to an unbounded `max_epoch` satisfies `min_epoch <= max_epoch` in
    /// `BasicValidations` and must still fail the validity-window ceiling (`is_sender_fault()`)
    /// rather than `CurrentEpochLessThanMinimum`.
    #[test]
    fn an_unbounded_window_with_matching_min_epoch_is_the_senders_fault() {
        let err = validate(Epoch(1), &transaction_with_min_epoch(Epoch(u64::MAX), Epoch(u64::MAX))).unwrap_err();
        assert!(matches!(err, TransactionValidationError::MaxEpochTooFarAhead { .. }));
        assert!(err.is_sender_fault());
    }

    /// Validators refuse a dry-run transaction as the sender's fault, so a relay that forwarded one
    /// would have the refusal counted against its own gossipsub score.
    #[test]
    fn it_refuses_a_dry_run_transaction_as_the_senders_fault() {
        let err = validate(Epoch(5), &dry_run_transaction(Epoch(12))).unwrap_err();
        assert!(matches!(err, TransactionValidationError::DryRunNotAllowed));
        assert!(err.is_sender_fault());
    }

    #[test]
    fn the_structural_chain_refuses_a_dry_run_transaction() {
        let err = create_structural_transaction_validator(
            Network::LocalNet,
            MAX_TRANSACTION_WEIGHT,
            MAX_TRANSACTION_SIZE_BYTES,
        )
        .validate(&(), &dry_run_transaction(Epoch(12)))
        .unwrap_err();
        assert!(matches!(err, TransactionValidationError::DryRunNotAllowed));
    }

    #[test]
    fn the_unsigned_structural_chain_accepts_a_dry_run_transaction() {
        create_unsigned_structural_transaction_validator(
            Network::LocalNet,
            MAX_TRANSACTION_WEIGHT,
            MAX_TRANSACTION_SIZE_BYTES,
        )
        .validate(&(), &dry_run_transaction(Epoch(12)))
        .unwrap();
    }

    #[test]
    fn the_unsigned_structural_chain_accepts_unverified_signatures_but_enforces_authorizer_structure() {
        use tari_crypto::{keys::PublicKey as _, ristretto::RistrettoPublicKey, tari_utilities::ByteArray as _};
        use tari_ootle_transaction::{
            MainSigner,
            Sr25519SignatureBytes,
            TransactionSealSignature,
            TransactionSignature,
            UnsealedTransaction,
            UnsealedTransactionV1,
        };
        use tari_template_lib::types::crypto::RistrettoPublicKeyBytes;

        let pk = |n: u64| {
            let sk = PrivateKey::from(n);
            RistrettoPublicKeyBytes::from_bytes(RistrettoPublicKey::from_secret_key(&sk).as_bytes()).unwrap()
        };
        let (low_pk, high_pk) = {
            let (a, b) = (pk(2), pk(3));
            if a < b { (a, b) } else { (b, a) }
        };

        let build_dry_run = |main_signer: MainSigner, sig_keys: &[RistrettoPublicKeyBytes]| -> Transaction {
            let unsigned = Transaction::builder_localnet(Epoch(12))
                .with_main_signer(main_signer)
                .pay_fee_from_component(ComponentAddress::from_array([1u8; 32]), Amount::new(1000))
                .with_dry_run(true)
                .build_unsigned()
                .into_body();
            let sigs = sig_keys
                .iter()
                .map(|k| TransactionSignature::new(*k, Sr25519SignatureBytes::zero()))
                .collect();
            Transaction::new(
                UnsealedTransaction::V2(UnsealedTransactionV1::new(unsigned, sigs)),
                TransactionSealSignature::new(pk(1), Sr25519SignatureBytes::zero()),
            )
        };

        let validator = create_unsigned_structural_transaction_validator(
            Network::LocalNet,
            MAX_TRANSACTION_WEIGHT,
            MAX_TRANSACTION_SIZE_BYTES,
        );

        // Zeroed dummy signatures with valid authorizer structure are accepted on dry runs.
        let dummy_signed = build_dry_run(MainSigner::Authorizer(low_pk), &[low_pk, high_pk]);
        assert!(!dummy_signed.verify_all_signatures());
        validator.validate(&(), &dummy_signed).unwrap();

        // Missing authorizer (`signers_iter` empty) must be rejected before execution hits `InvariantError`.
        let no_authorizer = build_dry_run(MainSigner::None, &[]);
        assert!(matches!(
            validator.validate(&(), &no_authorizer),
            Err(TransactionValidationError::TransactionNotSigned { .. })
        ));

        // Non-canonical V2 authorizer order must be rejected.
        let non_canonical = build_dry_run(MainSigner::SealSigner, &[high_pk, low_pk]);
        assert!(matches!(
            validator.validate(&(), &non_canonical),
            Err(TransactionValidationError::AuthorizationsNotCanonical { .. })
        ));

        // Unmatched `MainSigner::Authorizer` must be rejected.
        let missing_main = build_dry_run(MainSigner::Authorizer(high_pk), &[low_pk]);
        assert!(matches!(
            validator.validate(&(), &missing_main),
            Err(TransactionValidationError::MainSignerDidNotSign { public_key, .. }) if public_key == high_pk
        ));
    }
}
