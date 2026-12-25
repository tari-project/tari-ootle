//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::fmt::Display;

use indexmap::IndexSet;
use tari_engine_types::{indexed_value::IndexedWellKnownTypes, lock::LockId, substate::SubstateId};
use tari_template_lib::{
    models::{AddressAllocationId, BucketId, ProofId},
    types::{ComponentAddress, EntityId, TemplateAddress, constants::TARI_TOKEN},
};

use crate::runtime::{AuthorizationScope, RuntimeError, locking::LockedSubstate};

#[derive(Debug, Clone)]
pub struct CallScope {
    orphans: IndexSet<SubstateId>,
    owned: IndexSet<SubstateId>,
    /// Substates that belong to a component rather than to this frame: seeded at push from the state of the
    /// component the frame executes on, and extended as orphans are attached to a component's state. They are in
    /// scope for this frame alone and are dropped when it is popped, so a component's vaults stay reachable only
    /// from that component.
    component_owned: IndexSet<SubstateId>,
    referenced: IndexSet<SubstateId>,
    /// The proofs this frame holds: those it created and those a callee returned to it. Holding authorizes nothing
    /// by itself — `auth_scope.proofs()` is the subset the frame has opened a window over — but only a held proof
    /// can be authorized, passed on, returned or dropped.
    proof_scope: IndexSet<ProofId>,
    /// Buckets the caller passed in as arguments. They remain the caller's: this frame may leave them unconsumed,
    /// and the caller keeps them once the frame is popped.
    inherited_buckets: IndexSet<BucketId>,
    /// Address allocations the caller passed in as arguments. Like inherited buckets, they remain the caller's if
    /// left unconsumed by this frame.
    inherited_address_allocations: IndexSet<AddressAllocationId>,
    /// Proofs the caller passed in as arguments. A shown proof proves that the immediate caller holds it and is
    /// read-only here: the frame may inspect its resource, amount and ids, but cannot authorize, pass on, return,
    /// store or drop it.
    shown_proofs: IndexSet<ProofId>,
    component_lock: Option<LockedSubstate>,
    /// For a resource auth hook frame, the component whose action triggered the hook. The hook may read that
    /// component's vaults, so that it can judge the action against the acting component's holdings, but nothing
    /// that component owns enters this frame's scope.
    acting_component: Option<ComponentAddress>,
    lock_scope: IndexSet<LockId>,
    bucket_scope: IndexSet<BucketId>,
    address_allocation_scope: IndexSet<AddressAllocationId>,
    auth_scope: AuthorizationScope,
}

impl CallScope {
    pub fn new() -> Self {
        // NOTE: HashSet is not appropriate due to non-determinism
        Self {
            orphans: IndexSet::new(),
            owned: IndexSet::new(),
            component_owned: IndexSet::new(),
            referenced: IndexSet::new(),
            proof_scope: IndexSet::new(),
            inherited_buckets: IndexSet::new(),
            inherited_address_allocations: IndexSet::new(),
            shown_proofs: IndexSet::new(),
            component_lock: None,
            acting_component: None,
            lock_scope: IndexSet::new(),
            bucket_scope: IndexSet::new(),
            address_allocation_scope: IndexSet::new(),
            auth_scope: AuthorizationScope::empty(),
        }
    }

    /// The transaction's base scope, whose badges are the signers' public-key badges.
    pub fn with_auth_scope(auth_scope: AuthorizationScope) -> Self {
        let mut this = Self::new();
        this.auth_scope = auth_scope;
        this
    }

    pub fn for_component(component_lock: LockedSubstate) -> Self {
        let mut this = Self::new();
        this.component_lock = Some(component_lock);
        this
    }

    pub fn lock_scope(&self) -> &IndexSet<LockId> {
        &self.lock_scope
    }

    /// Whether this frame holds `proof_id`.
    pub fn is_proof_in_scope(&self, proof_id: &ProofId) -> bool {
        self.proof_scope.contains(proof_id)
    }

    pub fn is_proof_shown(&self, proof_id: &ProofId) -> bool {
        self.shown_proofs.contains(proof_id)
    }

    /// Whether this frame may read `proof_id`: it holds it, or it was shown it.
    pub fn can_read_proof(&self, proof_id: &ProofId) -> bool {
        self.is_proof_in_scope(proof_id) || self.is_proof_shown(proof_id)
    }

    /// Requires that this frame holds `proof_id`, for an action only the holder may take: authorizing, passing on,
    /// returning, storing or dropping it. A shown proof is named separately from one the frame cannot see at all,
    /// since the caller of a shown proof is the one who could act on it.
    pub fn require_held_proof(&self, proof_id: &ProofId) -> Result<(), RuntimeError> {
        if self.is_proof_in_scope(proof_id) {
            return Ok(());
        }
        if self.is_proof_shown(proof_id) {
            return Err(RuntimeError::ProofNotHeld { proof_id: *proof_id });
        }
        Err(RuntimeError::ProofNotInScope { proof_id: *proof_id })
    }

    pub fn is_bucket_in_scope(&self, bucket_id: BucketId) -> bool {
        self.bucket_scope.contains(&bucket_id)
    }

    pub fn is_substate_in_scope(&self, address: &SubstateId) -> bool {
        // TODO: Hacky
        // If the address is the XTR resource, it is always in scope
        if *address == TARI_TOKEN {
            return true;
        }

        // Engine-issued badges are identifiers only: naming one confers nothing, so every frame may name any of them
        if address.is_virtual_badge() {
            return true;
        }

        self.owned.contains(address) ||
            self.component_owned.contains(address) ||
            self.referenced.contains(address) ||
            self.orphans.contains(address)
    }

    pub fn add_lock_to_scope(&mut self, lock_id: LockId) {
        self.lock_scope.insert(lock_id);
    }

    pub fn add_bucket_to_scope(&mut self, bucket_id: BucketId) {
        self.bucket_scope.insert(bucket_id);
    }

    pub fn remove_bucket_from_scope(&mut self, bucket_id: BucketId) -> bool {
        self.bucket_scope.swap_remove(&bucket_id)
    }

    pub fn is_address_allocation_in_scope(&self, id: AddressAllocationId) -> bool {
        self.address_allocation_scope.contains(&id)
    }

    pub fn add_address_allocation_to_scope(&mut self, id: AddressAllocationId) {
        self.address_allocation_scope.insert(id);
    }

    pub fn remove_address_allocation_from_scope(&mut self, id: AddressAllocationId) -> bool {
        self.address_allocation_scope.swap_remove(&id)
    }

    /// Brings a proof into this frame as held: created here or handed back by a callee. Holding authorizes nothing;
    /// the frame opens a window over the proof with an explicit authorize.
    pub fn add_proof_to_scope(&mut self, proof_id: ProofId) {
        self.proof_scope.insert(proof_id);
    }

    pub fn remove_proof_from_scope(&mut self, proof_id: &ProofId) {
        self.proof_scope.swap_remove(proof_id);
        self.auth_scope.remove_proof(proof_id);
    }

    /// Releases `lock_id` from this frame, reporting whether the frame held it. A frame may release a lock its
    /// caller took — a component lock is taken by the caller and released when the frame it was pushed into is
    /// popped — so the caller of this searches the frame stack rather than assuming the current frame.
    pub fn remove_lock_from_scope(&mut self, lock_id: LockId) -> bool {
        self.lock_scope.swap_remove(&lock_id)
    }

    pub fn get_current_component_lock(&self) -> Option<&LockedSubstate> {
        self.component_lock.as_ref()
    }

    pub fn take_current_component_lock(&mut self) -> Option<LockedSubstate> {
        self.component_lock.take()
    }

    pub fn acting_component(&self) -> Option<&ComponentAddress> {
        self.acting_component.as_ref()
    }

    fn set_acting_component(&mut self, acting_component: Option<ComponentAddress>) {
        self.acting_component = acting_component;
    }

    /// Whether `address` belongs to a component's state rather than to this frame. For vaults this is the vaults of
    /// the state of the component this frame executes on, plus those of components this frame created: a state
    /// written in this frame, whether a state update or a new component, attaches the vaults it holds here. The set
    /// stays complete for the life of the frame, as the frame holds its component's lock and a vault never leaves a
    /// component's state. A vault the frame created stays in `orphans` until it is attached.
    pub fn is_component_owned(&self, address: &SubstateId) -> bool {
        self.component_owned.contains(address)
    }

    pub fn owned_nodes(&self) -> &IndexSet<SubstateId> {
        &self.owned
    }

    pub fn orphans(&self) -> &IndexSet<SubstateId> {
        &self.orphans
    }

    pub fn move_node_to_owned(&mut self, address: &SubstateId) -> Result<(), RuntimeError> {
        if self.orphans.swap_remove(address) && !self.owned.insert(address.clone()) {
            return Err(RuntimeError::DuplicateSubstate {
                address: address.clone(),
            });
        }
        Ok(())
    }

    /// Records that an orphan of this frame is now reachable from a component's state. Vaults and other non-root
    /// substates stay with the component when the frame is popped, while resources and already-owned root substates
    /// keep or take their place in `owned` and cross to the caller, as they are gated by access rules rather than by
    /// scope.
    pub fn attach_node_to_component(&mut self, address: &SubstateId) -> Result<(), RuntimeError> {
        if self.orphans.swap_remove(address) {
            let target = if address.is_resource() {
                &mut self.owned
            } else {
                &mut self.component_owned
            };
            if !target.insert(address.clone()) {
                return Err(RuntimeError::DuplicateSubstate {
                    address: address.clone(),
                });
            }
        }
        Ok(())
    }

    pub fn auth_scope(&self) -> &AuthorizationScope {
        &self.auth_scope
    }

    pub fn auth_scope_mut(&mut self) -> &mut AuthorizationScope {
        &mut self.auth_scope
    }

    pub fn add_substate_to_scope(&mut self, address: SubstateId) -> Result<(), RuntimeError> {
        if self.owned.contains(&address) || self.orphans.contains(&address) {
            return Err(RuntimeError::DuplicateSubstate { address });
        }

        self.add_substate_to_scope_unchecked(address);
        Ok(())
    }

    fn add_substate_to_scope_unchecked(&mut self, address: SubstateId) {
        self.referenced.swap_remove(&address);
        self.component_owned.swap_remove(&address);
        if address.is_root() {
            self.owned.insert(address);
        } else {
            self.orphans.insert(address);
        }
    }

    /// Add a substate to the owned nodes set without checking if it is already in the scope. This is used when
    /// initializing the root scope from the state store and for resources used in buckets.
    pub fn add_substate_to_owned(&mut self, address: SubstateId) {
        self.referenced.swap_remove(&address);
        self.orphans.swap_remove(&address);
        self.owned.insert(address);
    }

    pub fn add_substate_to_referenced(&mut self, address: SubstateId) {
        if self.is_substate_in_scope(&address) {
            return;
        }
        self.referenced.insert(address);
    }

    pub fn remove_substate_from_referenced(&mut self, address: &SubstateId) -> bool {
        self.referenced.swap_remove(address)
    }

    /// Merges what a completed child frame hands back into this scope. Only substates the child created and still
    /// holds loosely, plus the buckets, proofs and address allocations named in its return value, cross the
    /// boundary: everything the child could reach through a component's state stays behind with that component.
    ///
    /// An allocation is as much a capability as a bucket — [`WorkingState::use_allocated_address`] gates on scope
    /// membership alone, and nothing checks that the template consuming an allocation is the one that made it — so
    /// it crosses on the same terms.
    pub fn update_from_child_scope(&mut self, child: CallScope, returned: &IndexedWellKnownTypes) {
        self.owned.extend(child.owned.iter().cloned());
        for owned in &child.owned {
            self.orphans.swap_remove(owned);
        }
        for bucket_id in returned.bucket_ids() {
            if child.bucket_scope.contains(bucket_id) {
                self.bucket_scope.insert(*bucket_id);
            }
        }
        for proof_id in returned.proof_ids() {
            if child.proof_scope.contains(proof_id) {
                self.add_proof_to_scope(*proof_id);
            }
        }
        for allocation in returned.component_address_allocations() {
            if child.address_allocation_scope.contains(&allocation.id()) {
                self.address_allocation_scope.insert(allocation.id());
            }
        }
        for allocation in returned.resource_address_allocations() {
            if child.address_allocation_scope.contains(&allocation.id()) {
                self.address_allocation_scope.insert(allocation.id());
            }
        }
    }

    /// The buckets this frame must account for before it is popped: those it holds that its caller did not lend it.
    pub fn buckets_owed(&self) -> impl Iterator<Item = &BucketId> {
        self.bucket_scope
            .iter()
            .filter(|id| !self.inherited_buckets.contains(*id))
    }

    /// The proofs this frame must account for before it is popped: every proof it holds. A shown proof is the
    /// caller's and is not owed.
    pub fn proofs_owed(&self) -> impl Iterator<Item = &ProofId> {
        self.proof_scope.iter()
    }

    /// The address allocations this frame must account for before it is popped: those it holds that its caller did not
    /// lend it.
    pub fn address_allocations_owed(&self) -> impl Iterator<Item = &AddressAllocationId> {
        self.address_allocation_scope
            .iter()
            .filter(|id| !self.inherited_address_allocations.contains(*id))
    }

    pub fn include_owned_in_scope(&mut self, values: &IndexedWellKnownTypes) {
        for addr in values.referenced_substates() {
            // These are never able to bring these into scope
            if addr.is_virtual() || addr.is_transaction_receipt() || addr.is_template() {
                continue;
            }
            self.component_owned.insert(addr);
        }
    }

    /// Brings what a caller passed in as arguments into this frame. Buckets, proofs, and address allocations stay
    /// the caller's, so this frame need not account for them. A proof among them is shown, not held: the frame can
    /// read it and nothing more. Authority is lent through the caller's authorization window, never through an
    /// argument.
    pub fn include_refs_in_scope(&mut self, values: &IndexedWellKnownTypes) {
        for addr in values.referenced_substates() {
            // Never able to bring these into scope
            if addr.is_virtual() || addr.is_vault() || addr.is_read_only() {
                continue;
            }
            self.add_substate_to_referenced(addr);
        }

        for bucket_id in values.bucket_ids() {
            self.add_bucket_to_scope(*bucket_id);
            self.inherited_buckets.insert(*bucket_id);
        }
        for proof_id in values.proof_ids() {
            self.shown_proofs.insert(*proof_id);
        }
        for allocation in values.component_address_allocations() {
            self.add_address_allocation_to_scope(allocation.id());
            self.inherited_address_allocations.insert(allocation.id());
        }
        for allocation in values.resource_address_allocations() {
            self.add_address_allocation_to_scope(allocation.id());
            self.inherited_address_allocations.insert(allocation.id());
        }
    }
}

impl Default for CallScope {
    fn default() -> Self {
        Self::new()
    }
}

impl Display for CallScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !self.owned.is_empty() {
            writeln!(f, "Owned:")?;
            for owned in &self.owned {
                writeln!(f, "  {}", owned)?;
            }
        }
        if !self.component_owned.is_empty() {
            writeln!(f, "Component owned:")?;
            for owned in &self.component_owned {
                writeln!(f, "  {}", owned)?;
            }
        }
        if !self.referenced.is_empty() {
            writeln!(f, "Referenced:")?;
            for referenced in &self.referenced {
                writeln!(f, "  {}", referenced)?;
            }
        }
        if !self.orphans.is_empty() {
            writeln!(f, "Orphans:")?;
            for orphan in &self.orphans {
                writeln!(f, "  {}", orphan)?;
            }
        }

        if !self.lock_scope.is_empty() {
            writeln!(f, "Locks:")?;
            for lock in &self.lock_scope {
                writeln!(f, "  {}", lock)?;
            }
        }

        if !self.proof_scope.is_empty() {
            writeln!(f, "Proofs:")?;
            for proof in &self.proof_scope {
                writeln!(f, "  {}", proof)?;
            }
        }
        if !self.shown_proofs.is_empty() {
            writeln!(f, "Shown proofs:")?;
            for proof in &self.shown_proofs {
                writeln!(f, "  {}", proof)?;
            }
        }

        if !self.bucket_scope.is_empty() {
            writeln!(f, "Buckets:")?;
            for bucket in &self.bucket_scope {
                writeln!(f, "  {}", bucket)?;
            }
        }
        if !self.address_allocation_scope.is_empty() {
            writeln!(f, "Address allocations:")?;
            for id in &self.address_allocation_scope {
                writeln!(f, "  {}", id)?;
            }
        }
        Ok(())
    }
}

/// Why a frame runs in [`FrameWriteMode::OwnComponent`]. Named in the errors a confined frame produces, so a refusal
/// says which kind of code was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestrictedFrame {
    /// A resource auth hook: code the acting frame did not choose.
    AuthHook,
    /// A component migration: reformats the component's own state and nothing else.
    Migration,
}

impl Display for RestrictedFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AuthHook => write!(f, "a resource auth hook"),
            Self::Migration => write!(f, "a component migration"),
        }
    }
}

/// How much of the ledger a call frame may mutate. Ordered from least to most restrictive so that a child frame
/// can never be less restricted than its parent (`FrameWriteMode::max`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FrameWriteMode {
    /// Any substate the frame can lock may be written.
    Full,
    /// Only the component the frame is executing on, through the lock taken at push. Every write lock the frame
    /// asks for and every new substate it creates is rejected, so it cannot touch a vault, resource or any other
    /// component. Resource auth hooks run in this mode: the acting component did not choose the hook code, so the
    /// hook must not be able to act on the acting component's behalf beyond its own state.
    OwnComponent,
    /// No state mutation at all. Spend-script predicate frames run in this mode so they are provably
    /// side-effect-free.
    ReadOnly,
}

#[derive(Debug, Clone)]
pub struct CallFrame {
    scope: CallScope,
    current_template: TemplateAddress,
    current_template_name: String,
    entity_id: EntityId,
    allow_cross_template_calls: bool,
    allow_migration_calls: bool,
    write_mode: FrameWriteMode,
}

impl CallFrame {
    pub fn for_static(current_template: TemplateAddress, current_module: String, entity_id: EntityId) -> Self {
        Self {
            scope: CallScope::new(),
            current_template,
            current_template_name: current_module,
            entity_id,
            allow_cross_template_calls: true,
            allow_migration_calls: false,
            write_mode: FrameWriteMode::Full,
        }
    }

    pub fn for_component(
        current_template: TemplateAddress,
        current_module: String,
        component_lock: LockedSubstate,
        entity_id: EntityId,
    ) -> Self {
        Self {
            scope: CallScope::for_component(component_lock),
            current_template,
            current_template_name: current_module,
            entity_id,
            allow_cross_template_calls: true,
            allow_migration_calls: false,
            write_mode: FrameWriteMode::Full,
        }
    }

    /// A migration frame reformats its component's own state and nothing else, so it is confined like a resource
    /// auth hook: it may write only the component it was pushed for and cannot call out.
    pub fn migration_context(
        current_template: TemplateAddress,
        current_module: String,
        component_lock: LockedSubstate,
        entity_id: EntityId,
    ) -> Self {
        Self {
            scope: CallScope::for_component(component_lock),
            current_template,
            current_template_name: current_module,
            entity_id,
            allow_cross_template_calls: false,
            allow_migration_calls: true,
            write_mode: FrameWriteMode::OwnComponent,
        }
    }

    pub fn scope(&self) -> &CallScope {
        &self.scope
    }

    pub fn scope_mut(&mut self) -> &mut CallScope {
        &mut self.scope
    }

    pub fn into_scope(self) -> CallScope {
        self.scope
    }

    pub fn entity_id(&self) -> EntityId {
        self.entity_id
    }

    pub fn set_entity_id(&mut self, entity_id: EntityId) {
        self.entity_id = entity_id;
    }

    pub fn current_template(&self) -> &TemplateAddress {
        &self.current_template
    }

    pub fn current_template_name(&self) -> &str {
        &self.current_template_name
    }

    pub fn is_cross_template_calls_allowed(&self) -> bool {
        self.allow_cross_template_calls
    }

    pub fn are_migration_calls_allowed(&self) -> bool {
        self.allow_migration_calls
    }

    pub fn write_mode(&self) -> FrameWriteMode {
        self.write_mode
    }

    /// Whether this frame runs with less than a full frame's write authority. A restricted frame is pushed without a
    /// loan of its caller's authorized proofs; one that is also confined to its own component
    /// ([`Self::restricted_frame`]) is pushed without signer badges as well.
    pub fn is_restricted(&self) -> bool {
        self.write_mode != FrameWriteMode::Full
    }

    /// Which kind of confined frame this is, when it runs in `OwnComponent` mode.
    pub fn restricted_frame(&self) -> Option<RestrictedFrame> {
        match self.write_mode {
            FrameWriteMode::OwnComponent if self.allow_migration_calls => Some(RestrictedFrame::Migration),
            FrameWriteMode::OwnComponent => Some(RestrictedFrame::AuthHook),
            FrameWriteMode::Full | FrameWriteMode::ReadOnly => None,
        }
    }

    /// Restricts this frame to `mode` (never loosening an existing restriction) and disables cross-template calls.
    /// Applied before the frame is pushed, so the push installs the authority a confined frame gets. The two
    /// restrictions are load-bearing in tandem: the write mode blocks state writes at the lock layer, while disabling
    /// cross-template calls prevents the frame from re-entering other templates, which would otherwise run with the
    /// identity of this frame as their caller.
    pub fn restrict(&mut self, mode: FrameWriteMode) {
        self.write_mode = self.write_mode.max(mode);
        self.allow_cross_template_calls = false;
    }

    /// A frame is never less restricted than the frame that pushed it: a sandboxed frame must not be able to
    /// escape its sandbox by calling into a frame that would then write on its behalf.
    pub fn inherit_restrictions(&mut self, parent: &CallFrame) {
        self.write_mode = self.write_mode.max(parent.write_mode);
        if !parent.allow_cross_template_calls {
            self.allow_cross_template_calls = false;
        }
    }
}

/// How the engine pushes a resource auth hook's frame, in place of a plain method call's defaults.
#[derive(Debug)]
pub struct HookFrame {
    /// The hook frame's argument scope, in place of the one derived from the call's arguments.
    pub arg_scope: IndexedWellKnownTypes,
    /// The component whose action triggered the hook, if a component triggered it.
    pub acting_component: Option<ComponentAddress>,
}

#[derive(Debug)]
pub enum PushCallFrame {
    ForComponent {
        template_address: TemplateAddress,
        module_name: String,
        component_scope: IndexedWellKnownTypes,
        component_lock: LockedSubstate,
        arg_scope: Box<IndexedWellKnownTypes>,
        entity_id: EntityId,
        /// See [`CallScope::acting_component`]. Set for resource auth hook frames only.
        acting_component: Option<ComponentAddress>,
    },
    MigrationContext {
        template_address: TemplateAddress,
        module_name: String,
        component_scope: IndexedWellKnownTypes,
        component_lock: LockedSubstate,
        arg_scope: Box<IndexedWellKnownTypes>,
        entity_id: EntityId,
    },
    Static {
        template_address: TemplateAddress,
        module_name: String,
        arg_scope: IndexedWellKnownTypes,
        entity_id: EntityId,
    },
}

impl PushCallFrame {
    pub fn component_lock(&self) -> Option<&LockedSubstate> {
        match self {
            Self::ForComponent { component_lock, .. } => Some(component_lock),
            Self::MigrationContext { component_lock, .. } => Some(component_lock),
            Self::Static { .. } => None,
        }
    }

    pub fn arg_scope(&self) -> &IndexedWellKnownTypes {
        match self {
            Self::ForComponent { arg_scope, .. } => arg_scope,
            Self::MigrationContext { arg_scope, .. } => arg_scope,
            Self::Static { arg_scope, .. } => arg_scope,
        }
    }

    pub(super) fn into_new_call_frame(self) -> CallFrame {
        match self {
            Self::ForComponent {
                template_address,
                module_name,
                component_scope,
                component_lock,
                arg_scope,
                entity_id,
                acting_component,
            } => {
                let mut frame = CallFrame::for_component(template_address, module_name, component_lock, entity_id);
                frame.scope_mut().include_owned_in_scope(&component_scope);
                frame.scope_mut().include_refs_in_scope(&arg_scope);
                frame.scope_mut().set_acting_component(acting_component);
                frame
            },
            Self::MigrationContext {
                template_address,
                module_name,
                component_scope,
                component_lock,
                arg_scope,
                entity_id,
            } => {
                let mut frame = CallFrame::migration_context(template_address, module_name, component_lock, entity_id);
                frame.scope_mut().include_owned_in_scope(&component_scope);
                frame.scope_mut().include_refs_in_scope(&arg_scope);
                frame
            },
            Self::Static {
                template_address,
                module_name,
                arg_scope,
                entity_id,
            } => {
                let mut frame = CallFrame::for_static(template_address, module_name, entity_id);
                frame.scope_mut().include_refs_in_scope(&arg_scope);
                frame
            },
        }
    }

    pub fn entity_id(&self) -> Option<EntityId> {
        match self {
            Self::ForComponent { entity_id, .. } => Some(*entity_id),
            Self::MigrationContext { entity_id, .. } => Some(*entity_id),
            Self::Static { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use tari_template_lib::types::{ComponentAddress, ObjectKey, ResourceAddress, VaultId};

    use super::*;

    #[test]
    fn unminted_resource_attached_to_component_moves_to_owned_and_crosses_frame() {
        let resource_id = SubstateId::Resource(ResourceAddress::new(ObjectKey::from_array([1u8; ObjectKey::LENGTH])));
        let vault_id = SubstateId::Vault(VaultId::new(ObjectKey::from_array([2u8; ObjectKey::LENGTH])));

        let mut child_scope = CallScope::new();
        child_scope.add_substate_to_scope(resource_id.clone()).unwrap();
        child_scope.add_substate_to_scope(vault_id.clone()).unwrap();
        assert!(child_scope.orphans().contains(&resource_id));
        assert!(child_scope.orphans().contains(&vault_id));

        // Attaching both to a component keeps the vault component-private while promoting the resource to `owned`.
        child_scope.attach_node_to_component(&resource_id).unwrap();
        child_scope.attach_node_to_component(&vault_id).unwrap();
        assert!(child_scope.orphans().is_empty());
        assert!(child_scope.owned_nodes().contains(&resource_id));
        assert!(!child_scope.owned_nodes().contains(&vault_id));

        let mut parent_scope = CallScope::new();
        parent_scope.update_from_child_scope(child_scope, &IndexedWellKnownTypes::new());
        assert!(parent_scope.is_substate_in_scope(&resource_id));
        assert!(!parent_scope.is_substate_in_scope(&vault_id));
    }

    #[test]
    fn move_node_to_owned_does_not_promote_resource_from_component_owned() {
        let resource_addr = ResourceAddress::new(ObjectKey::from_array([3u8; ObjectKey::LENGTH]));
        let resource_id = SubstateId::Resource(resource_addr);
        let state_types = IndexedWellKnownTypes::from_value(&tari_bor::to_value(&resource_addr).unwrap()).unwrap();

        let mut child_scope = CallScope::new();
        child_scope.include_owned_in_scope(&state_types);
        assert!(!child_scope.owned_nodes().contains(&resource_id));

        child_scope.move_node_to_owned(&resource_id).unwrap();
        assert!(!child_scope.owned_nodes().contains(&resource_id));

        let mut parent_scope = CallScope::new();
        parent_scope.update_from_child_scope(child_scope, &IndexedWellKnownTypes::new());
        assert!(!parent_scope.is_substate_in_scope(&resource_id));
    }

    #[test]
    fn materializing_allocated_address_already_in_referenced_or_component_owned_succeeds() {
        let comp_addr = ComponentAddress::new(ObjectKey::from_array([4u8; ObjectKey::LENGTH]));
        let res_addr = ResourceAddress::new(ObjectKey::from_array([5u8; ObjectKey::LENGTH]));
        let comp_id = SubstateId::Component(comp_addr);
        let res_id = SubstateId::Resource(res_addr);

        let arg_types =
            IndexedWellKnownTypes::from_value(&tari_bor::to_value(&(comp_addr, res_addr)).unwrap()).unwrap();

        // Pre-referenced via call arguments:
        let mut scope = CallScope::new();
        scope.include_refs_in_scope(&arg_types);
        assert!(scope.is_substate_in_scope(&comp_id));
        assert!(scope.is_substate_in_scope(&res_id));

        scope.add_substate_to_scope(comp_id.clone()).unwrap();
        scope.add_substate_to_scope(res_id.clone()).unwrap();
        assert!(scope.owned_nodes().contains(&comp_id));
        assert!(scope.orphans().contains(&res_id));

        // Adding again while in `owned` or `orphans` still fails with `DuplicateSubstate`.
        assert!(matches!(
            scope.add_substate_to_scope(comp_id.clone()),
            Err(RuntimeError::DuplicateSubstate { .. })
        ));
        assert!(matches!(
            scope.add_substate_to_scope(res_id.clone()),
            Err(RuntimeError::DuplicateSubstate { .. })
        ));

        // Pre-seeded via component state (`component_owned`):
        let mut comp_scope = CallScope::new();
        comp_scope.include_owned_in_scope(&arg_types);
        comp_scope.add_substate_to_scope(comp_id.clone()).unwrap();
        comp_scope.add_substate_to_scope(res_id.clone()).unwrap();
        assert!(comp_scope.owned_nodes().contains(&comp_id));
        assert!(comp_scope.orphans().contains(&res_id));
    }

    #[test]
    fn inherited_address_allocations_are_not_owed_by_child_scope() {
        use tari_template_lib::models::{ComponentAddressAllocation, ResourceAddressAllocation};

        let inherited_comp = ComponentAddressAllocation::new(10);
        let inherited_resx = ResourceAddressAllocation::new(11);
        let arg_types =
            IndexedWellKnownTypes::from_value(&tari_bor::to_value(&(inherited_comp, inherited_resx)).unwrap()).unwrap();

        let mut scope = CallScope::new();
        scope.include_refs_in_scope(&arg_types);
        scope.add_address_allocation_to_scope(12);

        assert!(scope.is_address_allocation_in_scope(10));
        assert!(scope.is_address_allocation_in_scope(11));
        assert!(scope.is_address_allocation_in_scope(12));
        let owed: Vec<AddressAllocationId> = scope.address_allocations_owed().copied().collect();
        assert_eq!(owed, vec![12]);
    }
}
