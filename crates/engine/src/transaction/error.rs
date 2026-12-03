//  Copyright 2022. The Tari Project
//
//  Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//  following conditions are met:
//
//  1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//  disclaimer.
//
//  2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//  following disclaimer in the documentation and/or other materials provided with the distribution.
//
//  3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//  products derived from this software without specific prior written permission.
//
//  THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//  INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//  DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//  SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//  SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//  WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//  USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

use std::error::Error;

use log::warn;
use tari_engine_types::{
    commit_result::{ExecutionFailureCode, RejectReason},
    creation_check::CreationCheckError,
    indexed_value::IndexedValueError,
};
use tari_template_lib::types::{ComponentAddress, HashParseError, TemplateAddress};

use crate::{runtime::RuntimeError, template::TemplateLoaderError, wasm::WasmExecutionError};

const LOG_TARGET: &str = "tari::ootle::engine::transaction::error";

#[derive(Debug)]
pub struct TransactionError {
    instruction_idx: Option<usize>,
    kind: Box<TransactionErrorKind>,
}

impl TransactionError {
    pub(crate) fn new(instruction_num: usize, variant: TransactionErrorKind) -> Self {
        Self {
            instruction_idx: Some(instruction_num),
            kind: Box::new(variant),
        }
    }

    pub fn instruction_num(&self) -> Option<usize> {
        self.instruction_idx
    }

    pub fn kind(&self) -> &TransactionErrorKind {
        &self.kind
    }

    /// A fault local to this node. It has no receipt, because a validator that does not share the fault would
    /// reach a different one.
    pub fn is_node_fault(&self) -> bool {
        matches!(
            &*self.kind,
            TransactionErrorKind::RuntimeError(RuntimeError::ClaimProofVerifierFault { .. })
        )
    }

    pub fn to_reject_reason(&self) -> RejectReason {
        self.kind.to_reject_reason(self.instruction_idx)
    }
}

impl std::fmt::Display for TransactionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(idx) = self.instruction_idx {
            write!(f, "At instruction #{}: {}", idx, self.kind)
        } else {
            write!(f, "{}", self.kind)
        }
    }
}

impl Error for TransactionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.kind)
    }
}

impl From<RuntimeError> for TransactionError {
    fn from(variant: RuntimeError) -> Self {
        Self {
            instruction_idx: None,
            kind: Box::new(variant.into()),
        }
    }
}

impl From<TransactionErrorKind> for TransactionError {
    fn from(variant: TransactionErrorKind) -> Self {
        Self {
            instruction_idx: None,
            kind: Box::new(variant),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TransactionErrorKind {
    #[error(transparent)]
    WasmExecutionError(#[from] WasmExecutionError),
    #[error("Template not found at address {address}")]
    TemplateNotFound { address: TemplateAddress },
    #[error(transparent)]
    RuntimeError(#[from] RuntimeError),
    #[error("Failed to load template '{address}': {details}")]
    FailedToLoadTemplate { address: TemplateAddress, details: String },
    #[error("BOR error: {0}")]
    BorError(#[from] tari_bor::BorError),
    #[error("Value visitor error: {0}")]
    ValueVisitorError(#[from] IndexedValueError),
    #[error("Function {name} not found")]
    FunctionNotFound { name: String },
    #[error("Invariant error: {details}")]
    InvariantError { details: String },
    #[error("Load template error: {0}")]
    LoadTemplate(#[from] TemplateLoaderError),
    #[error("WASM binary too big! {size} bytes are greater than allowed maximum {max} bytes.")]
    WasmBinaryTooBig { size: usize, max: usize },
    #[error("Template provider error: {0}")]
    TemplateProvider(String),
    #[error("Converting to hash error: {0}")]
    HashConversion(#[from] HashParseError),
    #[error("Function specified for component update is not marked as a migration function: {name}")]
    NotAMigrationFunction { name: String },
    #[error(
        "Updating a component's template is not supported. Deploy the new template as a new component and move the \
         state across."
    )]
    ComponentTemplateUpdateNotSupported,
    #[error("Migration functions cannot be called directly: {name}")]
    CannotCallMigrationFunctionDirectly { name: String },
    #[error("The account constructor cannot be called directly. Use the CreateAccount instruction.")]
    CannotCallAccountConstructor,
    #[error(
        "'{name}' of template {template_address} takes a component receiver (&self or &mut self), so it can only be \
         called as a method on one of the template's components"
    )]
    MethodCalledAsFunction {
        template_address: TemplateAddress,
        name: String,
    },
    #[error(
        "'{name}' of component {component_address} has no component receiver (&self or &mut self), so it can only be \
         called as a function of the component's template"
    )]
    FunctionCalledAsMethod {
        component_address: ComponentAddress,
        name: String,
    },
    #[error("Invalid CreateAccount operation for component {component_address}: {details}")]
    InvalidCreateAccount {
        component_address: ComponentAddress,
        details: String,
    },
    #[error("Blob index {index} out of bounds (transaction has {count} blob(s))")]
    BlobIndexOutOfBounds { index: u8, count: usize },
    #[error(transparent)]
    CreationCheck(#[from] CreationCheckError),
}

impl TransactionErrorKind {
    pub(crate) fn to_reject_reason(&self, instruction_idx: Option<usize>) -> RejectReason {
        let format_self = || {
            if let Some(idx) = instruction_idx {
                format!("At instruction #{idx}: {self}")
            } else {
                self.to_string()
            }
        };
        match self {
            TransactionErrorKind::RuntimeError(err) => err.to_reject_reason(instruction_idx),
            TransactionErrorKind::WasmExecutionError(WasmExecutionError::RuntimeError(err)) => {
                err.to_reject_reason(instruction_idx)
            },
            // The paid fee did not fund the WASM the transaction ran. Paying more is what fixes it, so it reports
            // as a fee shortfall. `WasmExecutionError::FeeIntentComputeExceeded` is a flat credit that a larger
            // fee does not raise, so it stays an execution failure.
            TransactionErrorKind::WasmExecutionError(WasmExecutionError::InsufficientFeesForCompute { .. }) => {
                RejectReason::InsufficientFeesPaid(format_self())
            },
            _ => {
                let code = self.failure_code();
                if code == ExecutionFailureCode::Unclassified {
                    warn!(
                        target: LOG_TARGET,
                        "Unclassified execution failure — this error needs a failure_code: {}",
                        format_self()
                    );
                }
                RejectReason::ExecutionFailure {
                    code,
                    message: format_self(),
                }
            },
        }
    }

    /// The coarse reason this failure is reported to consumers as. Exhaustive by design — see
    /// `RuntimeError::failure_code`.
    pub fn failure_code(&self) -> ExecutionFailureCode {
        use ExecutionFailureCode as C;
        match self {
            Self::TemplateNotFound { .. } => C::NotFound,
            // The template was found; it could not be loaded, which is a property of the published module.
            Self::FailedToLoadTemplate { .. } => C::TemplateError,
            Self::LoadTemplate(err) => err.failure_code(),

            Self::BorError(_) |
            Self::ValueVisitorError(_) |
            Self::FunctionNotFound { .. } |
            Self::HashConversion(_) |
            Self::NotAMigrationFunction { .. } |
            Self::ComponentTemplateUpdateNotSupported |
            Self::CannotCallMigrationFunctionDirectly { .. } |
            Self::CannotCallAccountConstructor |
            Self::MethodCalledAsFunction { .. } |
            Self::FunctionCalledAsMethod { .. } |
            Self::InvalidCreateAccount { .. } |
            Self::BlobIndexOutOfBounds { .. } => C::InvalidArgument,

            Self::WasmBinaryTooBig { .. } => C::LimitExceeded,
            Self::InvariantError { .. } | Self::TemplateProvider(_) | Self::CreationCheck(_) => C::EngineInvariant,

            Self::WasmExecutionError(err) => err.failure_code(),
            Self::RuntimeError(err) => err.failure_code(),
        }
    }
}

#[cfg(test)]
mod tests {
    use tari_engine_types::substate::SubstateId;

    use super::*;

    fn component() -> ComponentAddress {
        ComponentAddress::from_array([1u8; 32])
    }

    fn template() -> TemplateAddress {
        TemplateAddress::from_array([2u8; 32])
    }

    fn cross_method(inner: TransactionErrorKind) -> TransactionError {
        TransactionError::new(
            1,
            TransactionErrorKind::RuntimeError(RuntimeError::CrossTemplateCallMethodError {
                component_address: component(),
                method: "callee_method".to_string(),
                details: Box::new(inner),
            }),
        )
    }

    #[test]
    fn cross_template_call_propagates_insufficient_fees_for_wasm_and_native_compute() {
        let wasm_err = cross_method(TransactionErrorKind::WasmExecutionError(
            WasmExecutionError::InsufficientFeesForCompute {
                consumed_points: 100_000,
            },
        ));
        let wasm_reason = wasm_err.to_reject_reason();
        assert!(
            matches!(&wasm_reason, RejectReason::InsufficientFeesPaid(msg) if msg.contains("callee_method")),
            "got {wasm_reason:?}"
        );

        let native_err = cross_method(TransactionErrorKind::RuntimeError(
            RuntimeError::InsufficientFeesForNativeExecution {
                required_points: 500,
                consumed_points: 1_000,
                allowance: 1_200,
            },
        ));
        let native_reason = native_err.to_reject_reason();
        assert!(
            matches!(&native_reason, RejectReason::InsufficientFeesPaid(msg) if msg.contains("callee_method")),
            "got {native_reason:?}"
        );
    }

    #[test]
    fn cross_template_call_propagates_fee_payment_in_main_intent_and_substate_not_found() {
        let fee_err = cross_method(TransactionErrorKind::RuntimeError(RuntimeError::FeePaymentInMainIntent));
        assert_eq!(fee_err.to_reject_reason(), RejectReason::FeePaymentInMainIntent);

        let missing_id = SubstateId::Component(component());
        let not_found = cross_method(TransactionErrorKind::RuntimeError(RuntimeError::SubstateNotFound {
            id: missing_id,
        }));
        let not_found_reason = not_found.to_reject_reason();
        assert!(
            matches!(&not_found_reason, RejectReason::SubstateNotFound(msg) if msg.contains("callee_method")),
            "got {not_found_reason:?}"
        );
    }

    #[test]
    fn nested_cross_template_and_spend_script_errors_propagate_reject_reason() {
        let nested_fn = RuntimeError::CrossTemplateCallFunctionError {
            template_address: template(),
            function: "outer_fn".to_string(),
            details: Box::new(TransactionErrorKind::RuntimeError(
                RuntimeError::CrossTemplateCallMethodError {
                    component_address: component(),
                    method: "inner_method".to_string(),
                    details: Box::new(TransactionErrorKind::WasmExecutionError(
                        WasmExecutionError::InsufficientFeesForCompute { consumed_points: 42 },
                    )),
                },
            )),
        };
        let tx_err = TransactionError::new(2, TransactionErrorKind::RuntimeError(nested_fn));
        let nested_reason = tx_err.to_reject_reason();
        assert!(
            matches!(&nested_reason, RejectReason::InsufficientFeesPaid(msg) if msg.contains("outer_fn")),
            "got {nested_reason:?}"
        );

        let spend_err = TransactionError::new(
            3,
            TransactionErrorKind::RuntimeError(RuntimeError::SpendScriptRejected {
                details: Box::new(RuntimeError::CrossTemplateCallFunctionError {
                    template_address: template(),
                    function: "spend_hook".to_string(),
                    details: Box::new(TransactionErrorKind::WasmExecutionError(
                        WasmExecutionError::InsufficientFeesForCompute { consumed_points: 99 },
                    )),
                }),
            }),
        );
        let spend_reason = spend_err.to_reject_reason();
        assert!(
            matches!(&spend_reason, RejectReason::InsufficientFeesPaid(msg) if msg.contains("spend_hook")),
            "got {spend_reason:?}"
        );
    }

    #[test]
    fn cross_template_execution_failure_preserves_inner_code_and_outer_context() {
        let err = cross_method(TransactionErrorKind::RuntimeError(RuntimeError::SubstateOutOfScope {
            id: SubstateId::Component(component()),
        }));
        let reason = err.to_reject_reason();
        assert!(
            matches!(
                &reason,
                RejectReason::ExecutionFailure {
                    code: ExecutionFailureCode::AccessDenied,
                    message,
                } if message.contains("At instruction #1:") && message.contains("callee_method")
            ),
            "got {reason:?}"
        );
    }
}
