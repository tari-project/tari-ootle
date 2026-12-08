//    Copyright 2025 The Tari Project
//    SPDX-License-Identifier: BSD-3-Clause

use std::collections::BTreeSet;

use log::warn;
use ootle_byte_type::{ConvertFromByteType, FromByteType, ToByteType};
use tari_crypto::{
    keys::PublicKey,
    ristretto::{RistrettoPublicKey, RistrettoSecretKey, pedersen::PedersenCommitment},
};
use tari_engine_types::{
    crypto::{commit_amount, messages},
    hashing::EngineSchnorrSignature,
};
use tari_template_lib_types::{
    Amount,
    Hash32,
    crypto::{BalanceProofSignature, PedersenCommitmentBytes},
    stealth::{CovenantBalanceClaim, StealthInputsStatement, StealthOutputsStatement},
};
use tari_utilities::ByteArrayError;

const LOG_TARGET: &str = "tari::wallet::crypto::balance_proof";

pub(crate) fn generate_confidential_balance_proof(
    input_mask: &RistrettoSecretKey,
    input_revealed_amount: &Amount,
    output_mask: Option<&RistrettoSecretKey>,
    change_mask: Option<&RistrettoSecretKey>,
    output_reveal_amount: &Amount,
) -> BalanceProofSignature {
    let secret_excess = input_mask -
        output_mask.unwrap_or(&RistrettoSecretKey::default()) -
        change_mask.unwrap_or(&RistrettoSecretKey::default());
    if secret_excess == RistrettoSecretKey::default() {
        // This is a revealed only proof
        return BalanceProofSignature::zero();
    }
    let excess = RistrettoPublicKey::from_secret_key(&secret_excess);
    let (nonce, public_nonce) = RistrettoPublicKey::random_keypair(&mut rand::rng());
    let message =
        messages::confidential_withdraw64(&excess, &public_nonce, input_revealed_amount, output_reveal_amount);

    let sig = EngineSchnorrSignature::sign_raw_uniform(&secret_excess, nonce, &message).unwrap();
    sig.to_byte_type()
}

pub fn generate_stealth_balance_proof_signature(
    agg_input_mask: &RistrettoSecretKey,
    agg_output_mask: &RistrettoSecretKey,
    inputs_statement: &StealthInputsStatement,
    outputs_statement: &StealthOutputsStatement,
    covenant_claims: &[CovenantBalanceClaim],
) -> BalanceProofSignature {
    let secret_excess = agg_input_mask - agg_output_mask;
    if secret_excess == RistrettoSecretKey::default() {
        // This is a revealed only proof
        return BalanceProofSignature::zero();
    }
    let public_excess = RistrettoPublicKey::from_secret_key(&secret_excess);
    let (nonce, public_nonce) = RistrettoPublicKey::random_keypair(&mut rand::rng());
    let message = messages::stealth_balance_proof64(
        &public_excess,
        &public_nonce,
        inputs_statement,
        outputs_statement,
        covenant_claims,
    );

    let sig = EngineSchnorrSignature::sign_raw_uniform(&secret_excess, nonce, &message).unwrap();
    sig.to_byte_type()
}

/// Signs a covenant sub-balance proof (TIP-0006) for one partition: the inputs and outputs sharing `condition_root`.
/// The key is the partition's aggregate mask difference (`agg_input_mask - agg_output_mask`); `revealed_amount` is the
/// exact net cleartext outflow (`Σ input values - Σ output values`) and must be non-negative. The verifier
/// reconstructs the same excess point from the public commitments and `revealed_amount`.
pub fn generate_covenant_balance_proof_signature(
    condition_root: &Hash32,
    agg_input_mask: &RistrettoSecretKey,
    agg_output_mask: &RistrettoSecretKey,
    revealed_amount: Amount,
    input_commitments: &[PedersenCommitmentBytes],
    output_commitments: &[PedersenCommitmentBytes],
) -> BalanceProofSignature {
    // Unlike the global balance proofs, there is no zero-excess sentinel: a covenant partition's aggregate mask
    // difference is non-trivial for distinct output masks, and a degenerate zero excess would yield the identity
    // point, which the verifier rejects — the correct fail-closed outcome.
    let secret_excess = agg_input_mask - agg_output_mask;
    let public_excess = RistrettoPublicKey::from_secret_key(&secret_excess);
    let (nonce, public_nonce) = RistrettoPublicKey::random_keypair(&mut rand::rng());
    let message = messages::covenant_balance_proof64(
        &public_excess,
        &public_nonce,
        condition_root,
        &revealed_amount,
        input_commitments,
        output_commitments,
    );

    let sig = EngineSchnorrSignature::sign_raw_uniform(&secret_excess, nonce, &message).unwrap();
    sig.to_byte_type()
}

#[must_use]
pub fn validate_balance_proof_signature(
    signature: &BalanceProofSignature,
    inputs_statement: &StealthInputsStatement,
    outputs_statement: &StealthOutputsStatement,
    covenant_claims: &[CovenantBalanceClaim],
) -> bool {
    if signature.public_nonce().is_zero() || signature.signature().is_zero() {
        warn!(target: LOG_TARGET, "Balance proof public nonce and signature cannot be zero");
        return false;
    }

    if inputs_statement.inputs.is_empty() && outputs_statement.outputs.is_empty() {
        warn!(target: LOG_TARGET, "Balance proof is not permitted for revealed-only transfers");
        return false;
    }

    let mut seen_inputs = BTreeSet::new();
    for input in &inputs_statement.inputs {
        if !seen_inputs.insert(input.commitment) {
            warn!(target: LOG_TARGET, "Duplicate commitment in transfer inputs");
            return false;
        }
    }

    let mut seen_outputs = BTreeSet::new();
    for output in &outputs_statement.outputs {
        let commitment = *output.commitment();
        if seen_inputs.contains(&commitment) || !seen_outputs.insert(commitment) {
            warn!(target: LOG_TARGET, "Duplicate or colliding commitment in transfer outputs");
            return false;
        }
    }

    if let Some(revealed) = outputs_statement.revealed_output {
        if !revealed.amount.is_positive() {
            warn!(target: LOG_TARGET, "Revealed output amount must be positive");
            return false;
        }
        if RistrettoPublicKey::convert_from_byte_type(&revealed.receiver).is_err() {
            warn!(target: LOG_TARGET, "Malformed revealed output receiver");
            return false;
        }
    }

    let Ok(sig) = EngineSchnorrSignature::convert_from_byte_type(signature) else {
        warn!(target: LOG_TARGET, "Malformed balance proof signature");
        return false;
    };

    let Ok(agg_outputs) = outputs_statement
        .outputs
        .iter()
        .try_fold(RistrettoPublicKey::default(), |acc, o| {
            let commit = PedersenCommitment::convert_from_byte_type(o.commitment())?;
            Ok::<_, ByteArrayError>(acc + commit.as_public_key())
        })
    else {
        warn!(target: LOG_TARGET, "Malformed commitment in transfer outputs");
        return false;
    };

    let Ok(agg_inputs) = inputs_statement
        .inputs
        .iter()
        .try_fold(RistrettoPublicKey::default(), |sum, input| {
            let commit = PedersenCommitment::convert_from_byte_type(&input.commitment)?;
            Ok::<_, ByteArrayError>(sum + commit.as_public_key())
        })
    else {
        warn!(target: LOG_TARGET, "Malformed commitment in transfer inputs");
        return false;
    };

    // We assume that the input amount is available and only check that the maths is correct. The engine is responsible
    // for checking that the input amount is actually available.
    // Revealed amounts are public and carry no range proof, so they are committed at full `Amount` width.
    let revealed_input_commit = commit_amount(&RistrettoSecretKey::default(), inputs_statement.revealed_amount);
    let revealed_output_commit = commit_amount(
        &RistrettoSecretKey::default(),
        outputs_statement.revealed_output_amount(),
    );

    let public_excess =
        agg_inputs + revealed_input_commit.as_public_key() - &agg_outputs - revealed_output_commit.as_public_key();
    if public_excess == RistrettoPublicKey::default() {
        warn!(target: LOG_TARGET, "Balance proof public excess cannot be identity");
        return false;
    }

    let public_nonce = signature.public_nonce();
    let Ok(public_nonce) = public_nonce.try_from_byte_type() else {
        return false;
    };

    let message = messages::stealth_balance_proof64(
        &public_excess,
        &public_nonce,
        inputs_statement,
        outputs_statement,
        covenant_claims,
    );
    sig.verify_raw_uniform(&public_excess, &message)
}

#[cfg(test)]
mod tests {
    use tari_crypto::keys::SecretKey;
    use tari_engine_types::crypto::commit_u64_amount;
    use tari_template_lib_types::{
        EncryptedData,
        crypto::{RangeProofBytes, RistrettoPublicKeyBytes, UtxoTag},
        stealth::{RevealedOutput, SpendAuthorization, SpendWitness, StealthInput, StealthUnspentOutput, UnspentOutput},
    };

    use super::*;

    fn forged_identity_proof() -> BalanceProofSignature {
        let nonce = RistrettoSecretKey::from(7u64);
        let public_nonce = RistrettoPublicKey::from_secret_key(&nonce);
        EngineSchnorrSignature::new(public_nonce, nonce).to_byte_type()
    }

    fn dummy_output(commitment: PedersenCommitmentBytes) -> StealthUnspentOutput {
        StealthUnspentOutput {
            output: UnspentOutput {
                commitment,
                sender_public_nonce: RistrettoPublicKeyBytes::default(),
                encrypted_data: EncryptedData::empty(),
                minimum_value_promise: 0,
                viewable_balance_proof: None,
            },
            auth: SpendAuthorization::Key(RistrettoPublicKeyBytes::default()),
            tag: UtxoTag::new(0),
        }
    }

    #[test]
    fn rejects_forged_proof_on_revealed_only_transfer() {
        let inputs = StealthInputsStatement {
            inputs: vec![],
            revealed_amount: Amount::from(100u64),
        };
        let outputs = StealthOutputsStatement::new_revealed_only(
            Amount::from(100u64),
            RistrettoPublicKeyBytes::default(),
        );
        let forged = forged_identity_proof();

        assert!(!validate_balance_proof_signature(&forged, &inputs, &outputs, &[]));
    }

    #[test]
    fn rejects_forged_proof_on_identity_public_excess() {
        let mask = RistrettoSecretKey::from(11u64);
        let in_commit = commit_u64_amount(&mask, 150).to_byte_type();
        let out_commit = commit_u64_amount(&mask, 100).to_byte_type();
        let inputs = StealthInputsStatement {
            inputs: vec![StealthInput {
                commitment: in_commit,
                witness: SpendWitness::KeyPath,
            }],
            revealed_amount: Amount::zero(),
        };
        let outputs = StealthOutputsStatement {
            outputs: vec![dummy_output(out_commit)],
            revealed_output: Some(RevealedOutput::new(
                Amount::from(50u64),
                RistrettoPublicKeyBytes::default(),
            )),
            agg_range_proof: RangeProofBytes::empty(),
        };
        let forged = forged_identity_proof();

        assert!(!validate_balance_proof_signature(&forged, &inputs, &outputs, &[]));
    }

    #[test]
    fn rejects_duplicate_and_colliding_output_commitments() {
        let in_mask = RistrettoSecretKey::random(&mut rand::rng());
        let out_mask = RistrettoSecretKey::random(&mut rand::rng());
        let in_commit = commit_u64_amount(&in_mask, 200).to_byte_type();
        let out_commit = commit_u64_amount(&out_mask, 100).to_byte_type();

        let inputs = StealthInputsStatement {
            inputs: vec![StealthInput {
                commitment: in_commit,
                witness: SpendWitness::KeyPath,
            }],
            revealed_amount: Amount::zero(),
        };
        let dup_outputs = StealthOutputsStatement {
            outputs: vec![dummy_output(out_commit), dummy_output(out_commit)],
            revealed_output: None,
            agg_range_proof: RangeProofBytes::empty(),
        };
        let agg_out_mask = &out_mask + &out_mask;
        let sig = generate_stealth_balance_proof_signature(&in_mask, &agg_out_mask, &inputs, &dup_outputs, &[]);
        assert!(!validate_balance_proof_signature(&sig, &inputs, &dup_outputs, &[]));

        let colliding_outputs = StealthOutputsStatement {
            outputs: vec![dummy_output(in_commit)],
            revealed_output: None,
            agg_range_proof: RangeProofBytes::empty(),
        };
        let forged = forged_identity_proof();
        assert!(!validate_balance_proof_signature(&forged, &inputs, &colliding_outputs, &[]));
    }

    #[test]
    fn rejects_non_canonical_revealed_receiver() {
        let in_mask = RistrettoSecretKey::random(&mut rand::rng());
        let in_commit = commit_u64_amount(&in_mask, 100).to_byte_type();
        let inputs = StealthInputsStatement {
            inputs: vec![StealthInput {
                commitment: in_commit,
                witness: SpendWitness::KeyPath,
            }],
            revealed_amount: Amount::zero(),
        };
        let bad_receiver = RistrettoPublicKeyBytes::from_array([0xffu8; 32]);
        let outputs = StealthOutputsStatement::new_revealed_only(Amount::from(100u64), bad_receiver);
        let sig = generate_stealth_balance_proof_signature(
            &in_mask,
            &RistrettoSecretKey::default(),
            &inputs,
            &outputs,
            &[],
        );

        assert!(!validate_balance_proof_signature(&sig, &inputs, &outputs, &[]));
    }
}
