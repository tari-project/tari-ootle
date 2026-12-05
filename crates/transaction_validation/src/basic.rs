//    Copyright 2024 The Tari Project
//    SPDX-License-Identifier: BSD-3-Clause

use log::*;
use tari_ootle_transaction::{Instruction, Transaction};

use crate::{TransactionValidationError, Validator};

const LOG_TARGET: &str = "tari::ootle::mempool::validators::is_shard_applicable";

/// Basic validations for a transaction:
/// - Has at least one fee instruction
/// - All fee instructions are permitted in the fee intent, and at least one can pay a fee
/// - Main instructions contain no fee payment instruction
/// - No instruction updates a component's template
#[derive(Debug, Clone, Default)]
pub struct BasicValidations;

impl BasicValidations {
    pub fn new() -> Self {
        Self
    }
}

impl Validator<Transaction> for BasicValidations {
    type Context = ();
    type Error = TransactionValidationError;

    fn validate(&self, _context: &(), transaction: &Transaction) -> Result<(), Self::Error> {
        if transaction.fee_instructions().is_empty() {
            warn!(target: LOG_TARGET, "BasicValidations - FAIL: No fee instructions");
            return Err(TransactionValidationError::NoFeeInstructions {
                transaction_id: transaction.calculate_id(),
            });
        }

        if let Some(min_epoch) = transaction.min_epoch() {
            let max_epoch = transaction.max_epoch();
            if min_epoch > max_epoch {
                warn!(
                    target: LOG_TARGET,
                    "BasicValidations - FAIL: min_epoch ({min_epoch}) > max_epoch ({max_epoch})"
                );
                return Err(TransactionValidationError::MinEpochGreaterThanMaxEpoch { min_epoch, max_epoch });
            }
        }

        if let Some(index) = transaction
            .fee_instructions()
            .iter()
            .position(|instr| !instr.is_allowed_in_fee_intent())
        {
            warn!(target: LOG_TARGET, "BasicValidations - FAIL: Fee instruction {index} is not permitted");
            return Err(TransactionValidationError::DisallowedFeeInstruction {
                transaction_id: transaction.calculate_id(),
                index,
            });
        }

        if !transaction.fee_instructions().iter().any(Instruction::may_pay_fee) {
            warn!(target: LOG_TARGET, "BasicValidations - FAIL: Fee instructions cannot pay a fee");
            return Err(TransactionValidationError::NoFeePaymentInFeeInstructions {
                transaction_id: transaction.calculate_id(),
            });
        }

        // Custom account owner or access rules require the target account public key's signer badge; without it, a fee
        // instruction aborts before the fee checkpoint.
        if let Some((index, owner_public_key)) =
            transaction
                .fee_instructions()
                .iter()
                .enumerate()
                .find_map(|(index, instr)| match instr {
                    Instruction::CreateAccount {
                        owner_public_key,
                        owner_rule,
                        access_rules,
                        ..
                    } if (owner_rule.is_some() || access_rules.is_some()) &&
                        !transaction.signers_iter().any(|signer| signer == owner_public_key) =>
                    {
                        Some((index, *owner_public_key))
                    },
                    _ => None,
                })
        {
            warn!(
                target: LOG_TARGET,
                "BasicValidations - FAIL: Fee instruction {index} creates account with custom rules for {owner_public_key} without its signature"
            );
            return Err(TransactionValidationError::FeeCreateAccountRulesNotSignedByOwner {
                transaction_id: transaction.calculate_id(),
                index,
                owner_public_key,
            });
        }

        if transaction.instructions().iter().any(|instr| instr.is_pay_fee()) {
            warn!(target: LOG_TARGET, "BasicValidations - FAIL: Transaction contains pay fee instruction");
            return Err(TransactionValidationError::ContainsPayFeeInstruction {
                transaction_id: transaction.calculate_id(),
            });
        }

        if let Some(index) = transaction
            .instructions()
            .iter()
            .position(|instr| matches!(instr, Instruction::UpdateComponentTemplate { .. }))
        {
            warn!(target: LOG_TARGET, "BasicValidations - FAIL: Instruction {index} updates a component's template");
            return Err(TransactionValidationError::ComponentTemplateUpdateNotSupported {
                transaction_id: transaction.calculate_id(),
                index,
            });
        }

        debug!(target: LOG_TARGET, "BasicValidations - OK");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tari_common_types::types::PrivateKey;
    use tari_ootle_common_types::Epoch;
    use tari_ootle_transaction::{ComponentReference, Instruction, args, args::WorkspaceOffsetId};
    use tari_template_lib::types::{
        Amount,
        ComponentAddress,
        OwnerRule,
        TemplateAddress,
        access_rules::ComponentAccessRules,
    };

    use super::*;

    fn account() -> ComponentAddress {
        ComponentAddress::from_array([1u8; 32])
    }

    #[test]
    fn accepts_valid_fee_payment_instructions() {
        let tx = Transaction::builder_localnet(Epoch(10))
            .pay_fee_from_component(account(), Amount::new(1000))
            .build_and_seal(&PrivateKey::from(1u64));
        BasicValidations::new().validate(&(), &tx).unwrap();
    }

    #[test]
    fn rejects_fee_instructions_that_cannot_pay_a_fee() {
        let tx = Transaction::builder_localnet(Epoch(10))
            .with_fee_instructions([Instruction::DropAllProofsInWorkspace])
            .build_and_seal(&PrivateKey::from(1u64));
        let err = BasicValidations::new().validate(&(), &tx).unwrap_err();
        assert!(matches!(
            err,
            TransactionValidationError::NoFeePaymentInFeeInstructions { .. }
        ));
        assert!(err.is_sender_fault());
    }

    #[test]
    fn rejects_component_template_update_in_fee_instructions() {
        let tx = Transaction::builder_localnet(Epoch(10))
            .with_fee_instructions([
                Instruction::UpdateComponentTemplate {
                    component: ComponentReference::Address(account()),
                    migrate: None,
                    new_template: TemplateAddress::from_array([2u8; 32]),
                },
                Instruction::PayFeeFromBucket {
                    bucket: WorkspaceOffsetId::new(0),
                },
            ])
            .build_and_seal(&PrivateKey::from(1u64));
        let err = BasicValidations::new().validate(&(), &tx).unwrap_err();
        assert!(matches!(err, TransactionValidationError::DisallowedFeeInstruction {
            index: 0,
            ..
        }));
        assert!(err.is_sender_fault());
    }

    #[test]
    fn rejects_component_template_update_in_main_instructions() {
        let tx = Transaction::builder_localnet(Epoch(10))
            .pay_fee_from_component(account(), Amount::new(1000))
            .add_instruction(Instruction::DropAllProofsInWorkspace)
            .add_instruction(Instruction::UpdateComponentTemplate {
                component: ComponentReference::Address(account()),
                migrate: None,
                new_template: TemplateAddress::from_array([2u8; 32]),
            })
            .build_and_seal(&PrivateKey::from(1u64));
        let err = BasicValidations::new().validate(&(), &tx).unwrap_err();
        assert!(matches!(
            err,
            TransactionValidationError::ComponentTemplateUpdateNotSupported { index: 1, .. }
        ));
        assert!(err.is_sender_fault());
    }

    #[test]
    fn rejects_component_rule_changes_in_fee_instructions() {
        for instruction in [
            Instruction::SetComponentAccessRules {
                component: ComponentReference::Address(account()),
                access_rules: ComponentAccessRules::new(),
            },
            Instruction::SetComponentOwnerRule {
                component: ComponentReference::Address(account()),
                owner_rule: OwnerRule::None,
            },
        ] {
            let tx = Transaction::builder_localnet(Epoch(10))
                .with_fee_instructions([instruction, Instruction::PayFeeFromBucket {
                    bucket: WorkspaceOffsetId::new(0),
                }])
                .build_and_seal(&PrivateKey::from(1u64));
            let err = BasicValidations::new().validate(&(), &tx).unwrap_err();
            assert!(matches!(err, TransactionValidationError::DisallowedFeeInstruction {
                index: 0,
                ..
            }));
            assert!(err.is_sender_fault());
        }
    }

    #[test]
    fn rejects_template_publish_in_fee_instructions() {
        let tx = Transaction::builder_localnet(Epoch(10))
            .with_fee_instructions_builder(|builder| {
                builder
                    .pay_fee_from_component(account(), Amount::new(1000))
                    .publish_template(vec![0u8; 8])
            })
            .build_and_seal(&PrivateKey::from(1u64));
        let err = BasicValidations::new().validate(&(), &tx).unwrap_err();
        assert!(matches!(err, TransactionValidationError::DisallowedFeeInstruction {
            index: 1,
            ..
        }));
        assert!(err.is_sender_fault());
    }

    #[test]
    fn rejects_pay_fee_from_bucket_in_main_instructions() {
        let tx = Transaction::builder_localnet(Epoch(10))
            .pay_fee_from_component(account(), Amount::new(1000))
            .add_instruction(Instruction::PayFeeFromBucket {
                bucket: WorkspaceOffsetId::new(0),
            })
            .build_and_seal(&PrivateKey::from(1u64));
        let err = BasicValidations::new().validate(&(), &tx).unwrap_err();
        assert!(matches!(
            err,
            TransactionValidationError::ContainsPayFeeInstruction { .. }
        ));
        assert!(err.is_sender_fault());
    }

    /// Method names belong to the template author, so a main-intent call to a method named `pay_fee` is admitted.
    /// The engine refuses any fee payment made after the fee checkpoint.
    #[test]
    fn accepts_pay_fee_named_method_in_main_instructions() {
        for method in ["pay_fee", "pay_fee_stealth"] {
            let tx = Transaction::builder_localnet(Epoch(10))
                .pay_fee_from_component(account(), Amount::new(1000))
                .call_method(account(), method, args![Amount::new(100)])
                .build_and_seal(&PrivateKey::from(1u64));
            BasicValidations::new().validate(&(), &tx).unwrap();
        }
    }

    #[test]
    fn rejects_min_epoch_greater_than_max_epoch() {
        let tx = Transaction::builder_localnet(Epoch(10))
            .with_min_epoch(Some(Epoch(20)))
            .pay_fee_from_component(account(), Amount::new(1000))
            .build_and_seal(&PrivateKey::from(1u64));
        let err = BasicValidations::new().validate(&(), &tx).unwrap_err();
        assert!(matches!(err, TransactionValidationError::MinEpochGreaterThanMaxEpoch {
            min_epoch: Epoch(20),
            max_epoch: Epoch(10),
        }));
        assert!(err.is_sender_fault());
    }

    #[test]
    fn rejects_custom_rule_create_account_in_fee_instructions_without_owner_signature() {
        use tari_crypto::{keys::PublicKey as _, ristretto::RistrettoPublicKey, tari_utilities::ByteArray as _};
        use tari_ootle_transaction::MainSigner;
        use tari_template_lib::types::crypto::RistrettoPublicKeyBytes;

        let pk = |sk: &PrivateKey| {
            RistrettoPublicKeyBytes::from_bytes(RistrettoPublicKey::from_secret_key(sk).as_bytes()).unwrap()
        };
        let owner_sk = PrivateKey::from(10u64);
        let owner_pk = pk(&owner_sk);
        let other_sk = PrivateKey::from(20u64);
        let other_pk = pk(&other_sk);

        // Default-rule `CreateAccount` in `fee_instructions` remains permissionless.
        let default_rules_tx = Transaction::builder_localnet(Epoch(10))
            .with_fee_instructions([
                Instruction::CreateAccount {
                    owner_public_key: owner_pk,
                    owner_rule: None,
                    access_rules: None,
                    bucket_workspace_id: None,
                },
                Instruction::PayFeeFromBucket {
                    bucket: WorkspaceOffsetId::new(0),
                },
            ])
            .build_and_seal(&other_sk);
        BasicValidations::new().validate(&(), &default_rules_tx).unwrap();

        // Custom-rule `CreateAccount` in `fee_instructions` signed by `owner_pk` is accepted.
        let owner_signed_tx = Transaction::builder_localnet(Epoch(10))
            .with_fee_instructions([
                Instruction::CreateAccount {
                    owner_public_key: owner_pk,
                    owner_rule: Some(OwnerRule::None),
                    access_rules: None,
                    bucket_workspace_id: None,
                },
                Instruction::PayFeeFromBucket {
                    bucket: WorkspaceOffsetId::new(0),
                },
            ])
            .build_and_seal(&owner_sk);
        BasicValidations::new().validate(&(), &owner_signed_tx).unwrap();

        // Custom `owner_rule` or `access_rules` in `fee_instructions` without `owner_pk` signing is rejected.
        for (owner_rule, access_rules) in [(Some(OwnerRule::None), None), (None, Some(ComponentAccessRules::new()))] {
            let unsigned_owner_tx = Transaction::builder_localnet(Epoch(10))
                .with_fee_instructions([
                    Instruction::CreateAccount {
                        owner_public_key: owner_pk,
                        owner_rule: owner_rule.clone(),
                        access_rules: access_rules.clone(),
                        bucket_workspace_id: None,
                    },
                    Instruction::PayFeeFromBucket {
                        bucket: WorkspaceOffsetId::new(0),
                    },
                ])
                .build_and_seal(&other_sk);
            let err = BasicValidations::new().validate(&(), &unsigned_owner_tx).unwrap_err();
            assert!(matches!(
                err,
                TransactionValidationError::FeeCreateAccountRulesNotSignedByOwner {
                    index: 0,
                    owner_public_key,
                    ..
                } if owner_public_key == owner_pk
            ));
            assert!(err.is_sender_fault());

            // An unauthorized seal by `owner_sk` confers no signer badge and must also be rejected.
            let unauthorized_seal_tx = Transaction::builder_localnet(Epoch(10))
                .with_main_signer(MainSigner::Authorizer(other_pk))
                .with_fee_instructions([
                    Instruction::CreateAccount {
                        owner_public_key: owner_pk,
                        owner_rule,
                        access_rules,
                        bucket_workspace_id: None,
                    },
                    Instruction::PayFeeFromBucket {
                        bucket: WorkspaceOffsetId::new(0),
                    },
                ])
                .authorize(&owner_pk, [&other_sk])
                .seal(&owner_sk);
            let err = BasicValidations::new()
                .validate(&(), &unauthorized_seal_tx)
                .unwrap_err();
            assert!(matches!(
                err,
                TransactionValidationError::FeeCreateAccountRulesNotSignedByOwner {
                    index: 0,
                    owner_public_key,
                    ..
                } if owner_public_key == owner_pk
            ));
        }
    }
}
