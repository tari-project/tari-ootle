//   Copyright 2022 The Tari Project
//   SPDX-License-Identifier: BSD-3-clause

use std::collections::{HashMap, HashSet};

use proc_macro2::Ident;
use syn::ext::IdentExt;
use tari_engine_types::substate::SubstateId;
use tari_ootle_transaction::{
    Blob,
    BlobIndex,
    Blobs,
    ComponentReference,
    Instruction,
    args::{InstructionArg, WorkspaceId, WorkspaceOffsetId},
    call_arg,
};
use tari_template_builtin::ACCOUNT_TEMPLATE_ADDRESS;
use tari_template_lib_types::{ComponentAddress, TemplateAddress, crypto::RistrettoPublicKeyBytes};

use crate::{
    ManifestInstructions,
    ManifestValue,
    ast::ManifestAst,
    error::ManifestError,
    parser::{
        ComponentRulesChangeExpr,
        InvokeIntent,
        ManifestIntent,
        ManifestLiteral,
        OrVar,
        OutputBinding,
        SetComponentRulesIntent,
        SpecialLiteral,
    },
    rules::RuleVariables,
    value::{MAX_LIST_DEPTH, address_value, arg_to_value, lit_to_arg},
};

const MAX_CALL_DEPTH: usize = 16;
/// Caps the intents a manifest may visit through local function calls. Local functions may call each other, so
/// the call depth alone bounds only nesting, not fan-out.
const MAX_GENERATED_INSTRUCTIONS: usize = 10_000;

/// A name the manifest itself binds with `let`.
enum Binding {
    /// `let x = var!["name"]`: the caller-supplied input value.
    Input(ManifestValue),
    /// A value the transaction places on the workspace when it runs.
    Workspace(WorkspaceOffsetId),
    /// `let x = blob!("name")`: the name of a caller-supplied blob.
    Blob(String),
}

/// What a bare identifier refers to.
enum Resolved<'a> {
    Value(&'a ManifestValue),
    Workspace(WorkspaceOffsetId),
    Blob,
}

/// The logical name `ident` refers to, without any leading `r#` raw-identifier prefix.
fn ident_name(ident: &Ident) -> String {
    ident.unraw().to_string()
}

pub struct ManifestInstructionGenerator {
    imported_templates: HashMap<String, TemplateAddress>,
    /// Names bound by the manifest. A later `let` replaces an earlier binding of the same name.
    bindings: HashMap<String, Binding>,
    /// Caller-supplied inputs. A bare identifier resolves to one only when the manifest does not bind that name.
    globals: HashMap<String, ManifestValue>,
    current_workspace_id: WorkspaceId,
    generated_instructions: usize,
    templates: HashMap<String, TemplateAddress>,
    /// Caller-supplied blob payloads keyed by name. Used to resolve `blob!(name)` references.
    blob_inputs: HashMap<String, Blob>,
    /// Output blob list — populated lazily as `blob!(name)` is encountered. The order matches
    /// the order of first reference, so emitted `BlobIndex`es match the returned `Blobs`.
    blob_indices: HashMap<String, BlobIndex>,
    output_blobs: Blobs,
    functions: HashMap<String, Vec<ManifestIntent>>,
    call_depth: usize,
}

impl ManifestInstructionGenerator {
    pub fn new(
        globals: HashMap<String, ManifestValue>,
        templates: HashMap<String, TemplateAddress>,
        blob_inputs: HashMap<String, Blob>,
    ) -> Self {
        Self {
            imported_templates: HashMap::new(),
            bindings: HashMap::new(),
            globals,
            current_workspace_id: WorkspaceId::default(),
            generated_instructions: 0,
            templates,
            blob_inputs,
            blob_indices: HashMap::new(),
            output_blobs: Blobs::empty(),
            functions: HashMap::new(),
            call_depth: 0,
        }
    }

    fn reset_state(&mut self) {
        self.imported_templates.clear();
        self.bindings.clear();
        self.current_workspace_id = WorkspaceId::default();
        self.generated_instructions = 0;
        self.blob_indices.clear();
        self.output_blobs = Blobs::empty();
        self.functions.clear();
        self.call_depth = 0;
    }

    pub fn generate_instructions(&mut self, ast: ManifestAst) -> Result<ManifestInstructions, ManifestError> {
        self.reset_state();

        for import in ast.parsed.defines {
            let alias = ident_name(&import.alias);
            let address = match import.template_address {
                Some(addr) => addr,
                None => self
                    .templates
                    .get(&alias)
                    .copied()
                    .ok_or_else(|| ManifestError::TemplateAliasNotDefined { alias: alias.clone() })?,
            };
            match self.imported_templates.get(&alias) {
                Some(existing) if *existing != address => {
                    return Err(ManifestError::TemplateAliasRedefined { alias });
                },
                Some(_) => {},
                None => {
                    self.imported_templates.insert(alias, address);
                },
            }
        }

        for (raw_name, body) in ast.parsed.functions {
            let name = raw_name.strip_prefix("r#").unwrap_or(&raw_name).to_string();
            if self.functions.insert(name.clone(), body).is_some() {
                return Err(ManifestError::InvalidInstruction {
                    reason: format!("duplicate function `{name}`"),
                });
            }
        }

        let mut instructions = Vec::with_capacity(ast.parsed.instruction_intents.len());
        for intent in ast.parsed.instruction_intents {
            instructions.extend(self.translate_intent(intent)?);
        }

        // `fee_main()` runs in its own phase before `main()` and the runtime clears the workspace at the fee
        // checkpoint, so bindings and workspace IDs from `main()` must not bleed into `fee_main()`.
        self.bindings.clear();
        self.current_workspace_id = WorkspaceId::default();

        let mut fee_instructions = Vec::with_capacity(ast.parsed.fee_instruction_intents.len());
        for intent in ast.parsed.fee_instruction_intents {
            for instruction in self.translate_intent(intent)? {
                if !instruction.is_allowed_in_fee_intent() {
                    return Err(ManifestError::InvalidInstruction {
                        reason: format!("Instruction {instruction} is not permitted in fee_main()"),
                    });
                }
                fee_instructions.push(instruction);
            }
        }

        Ok(ManifestInstructions {
            instructions,
            fee_instructions,
            blobs: std::mem::take(&mut self.output_blobs),
        })
    }

    #[expect(clippy::too_many_lines)]
    fn translate_intent(&mut self, intent: ManifestIntent) -> Result<Vec<Instruction>, ManifestError> {
        // Every visited intent is charged, whether or not it emits anything, so a call tree of empty
        // bodies cannot expand without bound.
        self.generated_instructions = self.generated_instructions.saturating_add(1);
        if self.generated_instructions > MAX_GENERATED_INSTRUCTIONS {
            return Err(ManifestError::TooManyInstructions {
                max: MAX_GENERATED_INSTRUCTIONS,
            });
        }

        match intent {
            ManifestIntent::InvokeTemplate(InvokeIntent {
                output_variable,
                template_variable,
                function_name,
                arguments,
                ..
            }) => {
                let template_ident = template_variable
                    .as_ref()
                    .expect("AST parse should have failed: no template ident for TemplateInvoke statement");
                let address = self.get_imported_template(template_ident)?;
                let function_str = ident_name(&function_name);
                // `TransactionProcessor::call_function` forbids invoking `Account::create` as a `CallFunction`;
                // `CreateAccount` is the sole entry point that enforces signer rules on derived account addresses.
                if address == ACCOUNT_TEMPLATE_ADDRESS && function_str == "create" {
                    return Err(ManifestError::InvalidInstruction {
                        reason: "`Account::create` cannot be called directly; use `create_account!(..)` instead"
                            .to_string(),
                    });
                }
                let mut instructions = vec![Instruction::CallFunction {
                    address,
                    function: function_str.try_into().map_err(|e| ManifestError::InvalidInstruction {
                        reason: format!("Function name is too long: {}", e),
                    })?,
                    args: self.process_args(arguments)?,
                }];
                if let Some(binding) = output_variable {
                    let key = self.next_workspace_id_raw()?;
                    instructions.push(Instruction::PutLastInstructionOutputOnWorkspace { key });
                    self.register_output_binding(binding, key)?;
                }
                Ok(instructions)
            },
            ManifestIntent::InvokeComponent(InvokeIntent {
                output_variable,
                component_variable,
                function_name,
                arguments,
                ..
            }) => {
                let component_ident = ident_name(
                    component_variable
                        .as_ref()
                        .expect("AST parse should have failed: no component ident for ComponentInvoke statement"),
                );
                let call = self.resolve_component(&component_ident)?;
                let mut instructions = vec![Instruction::CallMethod {
                    call,
                    method: ident_name(&function_name)
                        .try_into()
                        .map_err(|e| ManifestError::InvalidInstruction {
                            reason: format!("Method name is too long: {}", e),
                        })?,
                    args: self.process_args(arguments)?,
                }];
                if let Some(binding) = output_variable {
                    let key = self.next_workspace_id_raw()?;
                    instructions.push(Instruction::PutLastInstructionOutputOnWorkspace { key });
                    self.register_output_binding(binding, key)?;
                }
                Ok(instructions)
            },
            ManifestIntent::AllocateAddress(alloc) => {
                let workspace_id = self.next_workspace_id(ident_name(&alloc.output_variable))?;
                Ok(vec![Instruction::AllocateAddress {
                    allocatable_type: alloc.allocatable_type,
                    workspace_id,
                }])
            },
            ManifestIntent::CreateAccount(create_account) => {
                let owner_public_key = self.extract_public_key(&ident_name(&create_account.owner_public_key))?;

                let owner_rule = create_account
                    .owner_rule
                    .map(|ident| self.extract_from_global(&ident_name(&ident)))
                    .transpose()?;

                let access_rules = create_account
                    .access_rules
                    .map(|ident| self.extract_from_global(&ident_name(&ident)))
                    .transpose()?;

                let bucket_workspace_id = create_account
                    .bucket
                    .map(|ident| self.get_workspace_id(&ident_name(&ident)))
                    .transpose()?;

                let mut instructions = vec![Instruction::CreateAccount {
                    owner_public_key,
                    owner_rule,
                    access_rules,
                    bucket_workspace_id,
                }];
                if let Some(var_name) = create_account.output_variable {
                    let key = self.next_workspace_id(ident_name(&var_name))?;
                    instructions.push(Instruction::PutLastInstructionOutputOnWorkspace { key });
                }
                Ok(instructions)
            },
            ManifestIntent::AssignInput(assign) => {
                let value = self.get_global(&assign.global_variable_name.value())?.clone();
                self.bindings
                    .insert(ident_name(&assign.variable_name), Binding::Input(value));
                Ok(vec![])
            },
            ManifestIntent::AssignBlob(assign) => {
                let blob_name = ident_name(&assign.blob_name);
                if !self.blob_inputs.contains_key(&blob_name) {
                    return Err(ManifestError::BlobNotProvided { name: blob_name });
                }
                self.bindings
                    .insert(ident_name(&assign.variable_name), Binding::Blob(blob_name));
                Ok(vec![])
            },
            ManifestIntent::DropAllProofs => Ok(vec![Instruction::DropAllProofsInWorkspace]),
            ManifestIntent::AuthorizeProof(proof) => {
                let proof = self.get_workspace_id(&ident_name(&proof))?;
                Ok(vec![Instruction::AuthorizeProof { proof }])
            },
            ManifestIntent::DropProofAuthorization(proof) => {
                let proof = self.get_workspace_id(&ident_name(&proof))?;
                Ok(vec![Instruction::DropProofAuthorization { proof }])
            },
            ManifestIntent::PutIntoBucket(p) => {
                let src = self.get_workspace_id(&ident_name(&p.src))?;
                let dest = self.get_workspace_id(&ident_name(&p.dest))?;
                Ok(vec![Instruction::PutIntoBucket { src, dest }])
            },
            ManifestIntent::PublishTemplate(pt) => {
                // `pt.blob_name` is either a blob variable bound with `let x = blob!("name")` or a
                // blob name directly; resolve a variable to its blob name, then reuse the same
                // blob-resolution path as `blob!(name)` — the binary is registered in the output
                // Blobs on first reference and assigned the next BlobIndex.
                let ident = ident_name(&pt.blob_name);
                let blob_name = match self.bindings.get(&ident) {
                    Some(Binding::Blob(blob_name)) => blob_name.clone(),
                    Some(_) => {
                        return Err(ManifestError::InvalidVariableType(format!(
                            "publish_template!({ident}) requires a blob, but '{ident}' is bound to a value that is \
                             not a blob"
                        )));
                    },
                    None if self.globals.contains_key(&ident) => {
                        return Err(ManifestError::InvalidVariableType(format!(
                            "publish_template!({ident}) requires a blob, but '{ident}' is bound to a value that is \
                             not a blob"
                        )));
                    },
                    None => ident,
                };
                let arg = self.resolve_blob_arg(&blob_name)?;
                let binary = arg.as_blob_index().ok_or_else(|| ManifestError::InvalidInstruction {
                    reason: "publish_template! resolved to a non-Blob arg".to_string(),
                })?;
                let metadata_hash = pt
                    .metadata_hash_hex
                    .map(|hex| {
                        let hex = hex
                            .strip_prefix("0x")
                            .or_else(|| hex.strip_prefix("0X"))
                            .unwrap_or(&hex);
                        tari_ootle_template_metadata::MetadataHash::from_hex(hex).map(Into::into)
                    })
                    .transpose()
                    .map_err(|e| ManifestError::InvalidInstruction {
                        reason: format!("Invalid metadata hash hex: {}", e),
                    })?;
                Ok(vec![Instruction::PublishTemplate { binary, metadata_hash }])
            },
            ManifestIntent::SetComponentRules(SetComponentRulesIntent { component, change }) => {
                let component = self.resolve_component(&ident_name(&component))?;
                Ok(vec![match change {
                    ComponentRulesChangeExpr::AccessRules(rules) => Instruction::SetComponentAccessRules {
                        component,
                        access_rules: rules.build(self)?,
                    },
                    ComponentRulesChangeExpr::OwnerRule(rule) => Instruction::SetComponentOwnerRule {
                        component,
                        owner_rule: rule.build(self)?,
                    },
                }])
            },
            ManifestIntent::CallLocalFunction(ident) => {
                if self.call_depth >= MAX_CALL_DEPTH {
                    return Err(ManifestError::MaxCallDepthExceeded { max: MAX_CALL_DEPTH });
                }
                let name = ident_name(&ident);
                let body = self
                    .functions
                    .get(&name)
                    .ok_or_else(|| ManifestError::UndefinedFunction { name: name.clone() })?
                    .clone();
                self.call_depth += 1;
                let result = body
                    .into_iter()
                    .try_fold(Vec::with_capacity(1), |mut instructions, intent| {
                        instructions.extend(self.translate_intent(intent)?);
                        Ok(instructions)
                    });
                self.call_depth -= 1;
                result
            },
        }
    }

    fn next_workspace_id_raw(&mut self) -> Result<WorkspaceId, ManifestError> {
        let id = self.current_workspace_id;
        self.current_workspace_id = id
            .checked_add(1)
            .ok_or(ManifestError::WorkspaceIdOverflow { max: WorkspaceId::MAX })?;
        Ok(id)
    }

    fn next_workspace_id(&mut self, name: String) -> Result<WorkspaceId, ManifestError> {
        let id = self.next_workspace_id_raw()?;
        self.bindings
            .insert(name, Binding::Workspace(WorkspaceOffsetId::new(id)));
        Ok(id)
    }

    fn register_output_binding(
        &mut self,
        binding: OutputBinding,
        workspace_id: WorkspaceId,
    ) -> Result<(), ManifestError> {
        match binding {
            OutputBinding::Single(ident) => {
                self.bindings.insert(
                    ident_name(&ident),
                    Binding::Workspace(WorkspaceOffsetId::new(workspace_id)),
                );
            },
            OutputBinding::Tuple(idents) => {
                let mut seen = HashSet::with_capacity(idents.len());
                for (i, ident) in idents.into_iter().enumerate() {
                    let name = ident_name(&ident);
                    if !seen.insert(name.clone()) {
                        return Err(ManifestError::InvalidInstruction {
                            reason: format!("identifier `{name}` is bound more than once in the same pattern"),
                        });
                    }
                    self.bindings.insert(
                        name,
                        Binding::Workspace(WorkspaceOffsetId::new(workspace_id).with_offset(i)),
                    );
                }
            },
        }
        Ok(())
    }

    fn process_args(&mut self, args: Vec<ManifestLiteral>) -> Result<Vec<InstructionArg>, ManifestError> {
        args.into_iter().map(|arg| self.process_arg(arg)).collect()
    }

    fn process_arg(&mut self, arg: ManifestLiteral) -> Result<InstructionArg, ManifestError> {
        match arg {
            ManifestLiteral::Lit(lit) => lit_to_arg(&lit),
            ManifestLiteral::Workspace(ident) => self.get_ident(&ident_name(&ident)),
            ManifestLiteral::Blob(ident) => self.resolve_blob_arg(&ident_name(&ident)),
            ManifestLiteral::Global(name) => self.get_global(&name.value())?.to_arg(),
            ManifestLiteral::Array(items) => {
                let items = items
                    .into_iter()
                    .map(|item| self.list_element_value(item))
                    .collect::<Result<_, _>>()?;
                let bytes = tari_bor::encode(&tari_bor::Value::Array(items))?;
                // An element can be a `cbor!` literal or a list-valued variable, so the bracket count
                // alone does not bound the depth of the encoded value. Decoding it applies the same
                // bound as every other value.
                tari_bor::decode::<tari_bor::Value>(&bytes).map_err(|_| ManifestError::InvalidInstruction {
                    reason: format!("list argument nests deeper than {MAX_LIST_DEPTH} levels"),
                })?;
                Ok(InstructionArg::raw_literal_bytes(bytes))
            },
            ManifestLiteral::Special(SpecialLiteral::Null) => {
                Ok(InstructionArg::literal(tari_bor::Value::Null).expect("Null literal serialization should not fail"))
            },
            ManifestLiteral::Special(SpecialLiteral::Amount(amount)) => Ok(call_arg!(amount)),
            ManifestLiteral::Special(SpecialLiteral::NonFungibleId(id)) => Ok(call_arg!(id)),
            ManifestLiteral::Special(SpecialLiteral::Cbor(value)) => Ok(InstructionArg::literal(value)?),
            ManifestLiteral::Special(SpecialLiteral::Metadata(metadata)) => Ok(call_arg!(metadata)),
            ManifestLiteral::Special(SpecialLiteral::SubstateId(id_or_var)) => {
                self.resolve_id_or_var(id_or_var, "substate_id", |id| Ok(call_arg!(id)))
            },
            ManifestLiteral::Special(SpecialLiteral::Address(var_or_id)) => {
                self.resolve_id_or_var(var_or_id, "address", |id| {
                    Ok(InstructionArg::literal(address_value(id)?)?)
                })
            },
        }
    }

    /// The value `item` holds as an element of a list, which is written into the transaction as
    /// one literal and so cannot hold a workspace value or a blob.
    fn list_element_value(&mut self, item: ManifestLiteral) -> Result<tari_bor::Value, ManifestError> {
        match &item {
            ManifestLiteral::Workspace(ident) |
            ManifestLiteral::Special(
                SpecialLiteral::SubstateId(OrVar::Var(ident)) | SpecialLiteral::Address(OrVar::Var(ident)),
            ) => {
                let name = ident_name(ident);
                if let Ok(Resolved::Workspace(_)) = self.resolve(&name) {
                    return Err(ManifestError::InvalidInstruction {
                        reason: format!(
                            "'{name}' is a workspace value, which is only known when the transaction runs, so it \
                             cannot be an element of a list"
                        ),
                    });
                }
            },
            ManifestLiteral::Blob(ident) => {
                let name = ident_name(ident);
                return Err(ManifestError::InvalidInstruction {
                    reason: format!("blob!({name}) refers to a transaction blob and cannot be an element of a list"),
                });
            },
            _ => {},
        }
        arg_to_value(self.process_arg(item)?)
    }

    /// Resolve `blob!(name)` to an `InstructionArg::Blob(idx)`. The name must have a payload
    /// in the `blob_inputs` map (supplied to `parse_manifest`); the blob is appended to the
    /// output `Blobs` on first reference and assigned the next free `BlobIndex`. Repeated
    /// references to the same name reuse the same index.
    fn resolve_blob_arg(&mut self, name: &str) -> Result<InstructionArg, ManifestError> {
        if let Some(idx) = self.blob_indices.get(name) {
            return Ok(InstructionArg::Blob(*idx));
        }
        let blob = self
            .blob_inputs
            .get(name)
            .ok_or_else(|| ManifestError::BlobNotProvided { name: name.to_string() })?
            .clone();
        let idx = self
            .output_blobs
            .push(blob)
            .map_err(|e| ManifestError::BlobIndexOverflow { max: e.max })?;
        self.blob_indices.insert(name.to_string(), idx);
        Ok(InstructionArg::Blob(idx))
    }

    fn get_imported_template(&self, name: &Ident) -> Result<TemplateAddress, ManifestError> {
        let name = ident_name(name);
        self.imported_templates
            .get(&name)
            .copied()
            .ok_or(ManifestError::TemplateNotImported { name })
    }

    fn get_global(&self, name: &str) -> Result<&ManifestValue, ManifestError> {
        self.globals
            .get(name)
            .ok_or_else(|| ManifestError::UndefinedGlobal { name: name.to_string() })
    }

    /// The component a method call or rule change names: an input component address or a single workspace value.
    fn resolve_component(&self, name: &str) -> Result<ComponentReference, ManifestError> {
        match self.resolve(name)? {
            Resolved::Value(value) => Ok(ComponentReference::Address(Self::extract_component_address(value)?)),
            Resolved::Workspace(workspace_offset) => {
                if workspace_offset.offset().is_some() {
                    return Err(ManifestError::InvalidInstruction {
                        reason: format!(
                            "Tuple-destructured variable '{name}' cannot be used as a component reference. Use a \
                             single variable binding instead."
                        ),
                    });
                }
                Ok(ComponentReference::Workspace(workspace_offset.id()))
            },
            Resolved::Blob => Err(Self::misplaced_blob(name)),
        }
    }

    fn extract_component_address(value: &ManifestValue) -> Result<ComponentAddress, ManifestError> {
        value
            .as_address()
            .and_then(|addr| addr.as_component_address())
            .ok_or_else(|| {
                ManifestError::InvalidVariableType(format!("Expected component variable but got {:?}", value))
            })
    }

    fn extract_public_key(&self, name: &str) -> Result<RistrettoPublicKeyBytes, ManifestError> {
        let value = self.resolve_value(name)?;

        match value {
            ManifestValue::Value(tari_bor::Value::Bytes(bytes)) => RistrettoPublicKeyBytes::from_bytes(bytes)
                .map_err(|e| ManifestError::InvalidVariableType(e.to_string())),
            _ => Err(ManifestError::InvalidVariableType(format!(
                "Expected public key bytes for variable '{name}' but got {value:?}"
            ))),
        }
    }

    fn extract_from_global<T>(&self, name: &str) -> Result<T, ManifestError>
    where T: tari_bor::DeserializeOwned + for<'b> tari_bor::Decode<'b, ()> {
        let value = self.resolve_value(name)?;

        match value {
            ManifestValue::Value(v) => tari_bor::from_value(v).map_err(|e| {
                ManifestError::InvalidVariableType(format!("Failed to deserialize variable '{name}': {e}"))
            }),
            _ => Err(ManifestError::InvalidVariableType(format!(
                "Expected serialized value for variable '{name}' but got {value:?}"
            ))),
        }
    }

    /// Resolves a bare identifier. Every position an identifier can appear in resolves it here, so a name means the
    /// same thing throughout a manifest.
    fn resolve(&self, name: &str) -> Result<Resolved<'_>, ManifestError> {
        match self.bindings.get(name) {
            Some(Binding::Input(value)) => Ok(Resolved::Value(value)),
            Some(Binding::Workspace(id)) => Ok(Resolved::Workspace(*id)),
            Some(Binding::Blob(_)) => Ok(Resolved::Blob),
            None => self
                .globals
                .get(name)
                .map(Resolved::Value)
                .ok_or_else(|| ManifestError::UndefinedVariable { name: name.to_string() }),
        }
    }

    fn resolve_value(&self, name: &str) -> Result<&ManifestValue, ManifestError> {
        match self.resolve(name)? {
            Resolved::Value(value) => Ok(value),
            Resolved::Workspace(_) => Err(ManifestError::InvalidVariableType(format!(
                "'{name}' is a workspace value, which is only known when the transaction runs, but this position \
                 requires a value known when the manifest is built"
            ))),
            Resolved::Blob => Err(Self::misplaced_blob(name)),
        }
    }

    fn get_workspace_id(&self, name: &str) -> Result<WorkspaceOffsetId, ManifestError> {
        match self.resolve(name)? {
            Resolved::Workspace(id) => Ok(id),
            Resolved::Value(_) => Err(ManifestError::InvalidVariableType(format!(
                "'{name}' is an input value, but this position requires a workspace value"
            ))),
            Resolved::Blob => Err(Self::misplaced_blob(name)),
        }
    }

    /// Resolves the argument of `substate_id!(..)` or `address!(..)`. An input variable must hold a substate ID and is
    /// written with the macro's own encoding, so the variable and literal forms produce the same bytes.
    fn resolve_id_or_var(
        &self,
        id_or_var: OrVar<SubstateId>,
        macro_name: &str,
        encode: impl FnOnce(&SubstateId) -> Result<InstructionArg, ManifestError>,
    ) -> Result<InstructionArg, ManifestError> {
        match id_or_var {
            OrVar::Value(id) => encode(&id),
            OrVar::Var(ident) => {
                let name = ident_name(&ident);
                match self.resolve(&name)? {
                    Resolved::Value(ManifestValue::SubstateId(id)) => encode(id),
                    Resolved::Value(other) => Err(ManifestError::InvalidVariableType(format!(
                        "Expected a substate address in {macro_name}!({name}), got {other:?}"
                    ))),
                    Resolved::Workspace(id) => Ok(InstructionArg::Workspace(id)),
                    Resolved::Blob => Err(Self::misplaced_blob(&name)),
                }
            },
        }
    }

    fn get_ident(&self, name: &str) -> Result<InstructionArg, ManifestError> {
        match self.resolve(name)? {
            Resolved::Value(value) => value.to_arg(),
            Resolved::Workspace(id) => Ok(InstructionArg::Workspace(id)),
            Resolved::Blob => Err(Self::misplaced_blob(name)),
        }
    }

    fn misplaced_blob(name: &str) -> ManifestError {
        ManifestError::InvalidVariableType(format!(
            "'{name}' is bound to a blob, which only publish_template!({name}) accepts; pass blob!(..) directly to \
             use a blob as an argument"
        ))
    }
}

impl RuleVariables for ManifestInstructionGenerator {
    fn rule_variable(&self, name: &str) -> Result<&ManifestValue, ManifestError> {
        self.resolve_value(name.strip_prefix("r#").unwrap_or(name))
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use proc_macro2::TokenStream;
    use syn::parse2;
    use tari_ootle_transaction::AllocatableAddressType;
    use tari_template_lib_types::ObjectKey;

    use super::*;

    fn parse_ast(src: &str) -> ManifestAst {
        parse2(TokenStream::from_str(src).unwrap()).unwrap()
    }

    #[test]
    fn generator_resets_blobs_bindings_and_call_depth_across_invocations() {
        let tpl = TemplateAddress::from_array([0x77; ObjectKey::LENGTH]);
        let templates = HashMap::from([("MyTemplate".to_string(), tpl)]);
        let blobs = HashMap::from([("wasm".to_string(), Blob::from(vec![1u8, 2, 3, 4]))]);
        let mut generator = ManifestInstructionGenerator::new(HashMap::new(), templates, blobs);

        // 1. An error inside a nested local helper must not leave `call_depth` elevated on subsequent runs.
        let failing = parse_ast(
            r#"
            fn f1() { authorize!(missing_var); }
            fn f0() { f1(); }
            fn main() { f0(); }
        "#,
        );
        for _ in 0..20 {
            assert!(generator.generate_instructions(failing.clone()).is_err());
        }

        // 2. First valid invocation emits a blob and binds a variable inside `fee_main()`.
        let first_ast = parse_ast(
            r#"
            use MyTemplate;
            fn fee_main() {
                let fee_only = new_component_addr!();
                MyTemplate::pay(fee_only);
            }
            fn main() {
                publish_template!(wasm);
            }
        "#,
        );
        let first = generator.generate_instructions(first_ast).unwrap();
        assert_eq!(first.blobs.len(), 1);
        assert_eq!(first.blobs.get(0).unwrap().as_bytes(), &[1u8, 2, 3, 4]);

        // 3. Reusing the same generator must re-populate `blobs` (matching `binary: 0`), start workspace IDs at 0, and
        //    not leak `fee_main()` bindings into the next `main()`.
        let leaked_ast = parse_ast("fn main() { authorize!(fee_only); }");
        assert!(
            matches!(
                generator.generate_instructions(leaked_ast),
                Err(ManifestError::UndefinedVariable { ref name }) if name == "fee_only"
            ),
            "fee_main binding leaked into subsequent generate_instructions call"
        );

        let second_ast = parse_ast(
            r#"
            fn main() {
                let fresh = new_component_addr!();
                publish_template!(wasm);
            }
        "#,
        );
        let second = generator.generate_instructions(second_ast).unwrap();
        assert_eq!(second.blobs.len(), 1);
        assert_eq!(second.blobs.get(0).unwrap().as_bytes(), &[1u8, 2, 3, 4]);
        assert_eq!(second.instructions, vec![
            Instruction::AllocateAddress {
                allocatable_type: AllocatableAddressType::Component,
                workspace_id: 0,
            },
            Instruction::PublishTemplate {
                binary: 0,
                metadata_hash: None,
            },
        ]);
    }
}
