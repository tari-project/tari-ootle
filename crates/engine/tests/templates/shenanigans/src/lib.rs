//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use tari_template_lib::prelude::*;

#[template]
mod template {
    use super::*;

    #[derive(Default)]
    pub struct Shenanigans {
        resource_address: Option<ResourceAddress>,
        component_address: Option<ComponentAddress>,
        vault: Option<Vault>,
        vault_copy: Option<Vault>,
        vault_ref: Option<VaultId>,
        proof: Option<Proof>,
        bucket: Option<Bucket>,
        allocation: Option<ComponentAddressAllocation>,
        resource_allocation: Option<ResourceAddressAllocation>,
    }

    impl Shenanigans {
        pub fn dangling_vault() -> Self {
            let _vault = Vault::new_empty(STEALTH_TARI_RESOURCE_ADDRESS);
            Self::default()
        }

        pub fn return_vault() -> Vault {
            Vault::new_empty(STEALTH_TARI_RESOURCE_ADDRESS)
        }

        pub fn new() -> Self {
            Self::default()
        }

        pub fn new_with_address(addr: ComponentAddressAllocation) -> Component<Self> {
            Component::new(Self::default()).with_address_allocation(addr).create()
        }

        pub fn with_vault() -> Self {
            let vault = Vault::new_empty(STEALTH_TARI_RESOURCE_ADDRESS);
            Self {
                vault: Some(vault),
                ..Default::default()
            }
        }

        pub fn mint_bucket() -> Bucket {
            ResourceBuilder::public_fungible().initial_supply(1000u32)
        }

        /// Stores the caller's `Proof` in this component's state. The proof is the caller's, so this frame does not
        /// owe it and the dangling-proof check at pop has nothing to say about it.
        pub fn keep_proof_in_state(proof: Proof) -> Self {
            Self {
                proof: Some(proof),
                ..Default::default()
            }
        }

        /// Stores the caller's `Bucket` in this component's state rather than in a vault. Inherited like the proof
        /// above, so the dangling-bucket check does not cover it either.
        pub fn keep_bucket_in_state(bucket: Bucket) -> Self {
            Self {
                bucket: Some(bucket),
                ..Default::default()
            }
        }

        /// Empties the caller's bucket into a fresh one and keeps the emptied bucket in state. An empty bucket is
        /// tolerated at finalize and stays in the frame's scope, so neither the dangling-bucket check nor the
        /// in-scope check on the new state objects to the id being there.
        pub fn keep_emptied_bucket_in_state(mut bucket: Bucket) -> Component<Self> {
            let contents = bucket.take(bucket.amount());
            Component::new(Self {
                vault: Some(Vault::from_bucket(contents)),
                bucket: Some(bucket),
                ..Default::default()
            })
            .with_access_rules(AccessRules::allow_all())
            .create()
        }

        /// Keeps an unconsumed resource address allocation in state.
        pub fn keep_resource_allocation_in_state() -> Self {
            Self {
                resource_allocation: Some(CallerContext::allocate_resource_address()),
                ..Default::default()
            }
        }

        /// Stores an unconsumed address allocation in this component's state.
        pub fn keep_allocation_in_state() -> Self {
            Self {
                allocation: Some(CallerContext::allocate_component_address(None)),
                ..Default::default()
            }
        }

        /// Mints an NFT whose immutable data carries the caller's proof id. The proof is the caller's, so this frame
        /// does not owe it and the dangling-proof check at pop has nothing to say about it.
        pub fn mint_nft_with_proof_in_data(proof: Proof) -> Component<Self> {
            Self::mint_nft_and_keep(|manager, id| manager.mint_non_fungible(id, &proof, &()))
        }

        /// As above, but the proof id goes in the mutable data the mint writes.
        pub fn mint_nft_with_proof_in_mutable_data(proof: Proof) -> Component<Self> {
            Self::mint_nft_and_keep(|manager, id| manager.mint_non_fungible(id, &(), &proof))
        }

        /// Mints a clean NFT and then overwrites its mutable data with the caller's proof id.
        pub fn update_nft_mutable_data_with_proof(proof: Proof) -> Component<Self> {
            Self::mint_nft_and_keep(|manager, id| {
                let bucket = manager.mint_non_fungible(id.clone(), &(), &());
                manager.update_non_fungible_data(id, &proof);
                bucket
            })
        }

        /// Mints a single token on a fresh non-fungible resource and keeps it in a vault, so that the token is not
        /// left dangling and the run reaches finalize.
        fn mint_nft_and_keep(mint: impl FnOnce(ResourceManager, NonFungibleId) -> Bucket) -> Component<Self> {
            let resource_address = ResourceBuilder::non_fungible().mintable(rule!(allow_all), OWNER).build();
            let bucket = mint(ResourceManager::get(resource_address), NonFungibleId::from_u32(1));
            Component::new(Self {
                vault: Some(Vault::from_bucket(bucket)),
                ..Default::default()
            })
            .with_access_rules(AccessRules::allow_all())
            .create()
        }

        pub fn ref_stolen_vault(vault_id: VaultId) -> Self {
            Self {
                vault_ref: Some(vault_id.into()),
                ..Default::default()
            }
        }

        pub fn with_stolen_vault(vault_id: VaultId) -> Component<Self> {
            let stolen = Vault::for_test(vault_id.into());
            Component::new(Self {
                vault: Some(stolen),
                ..Default::default()
            })
            .with_access_rules(AccessRules::allow_all())
            .with_owner_rule(OwnerRule::ByAccessRule(rule!(allow_all)))
            .create()
        }

        pub fn attempt_to_steal_funds_using_cross_template_call(
            vault_id: VaultId,
            dest_component: ComponentAddress,
            amount: Option<Amount>,
        ) {
            debug!("Attempting to steal funds from vault {}", vault_id);
            let mut vault = Vault::for_test(vault_id.into());
            let stolen = if let Some(amt) = amount {
                vault.withdraw(amt)
            } else {
                vault.withdraw_all()
            };
            ComponentManager::get(dest_component).call("deposit", args![stolen])
        }

        /// Reaches the account template's constructor through a cross-template call rather than a `CallFunction`
        /// instruction, claiming the address derived from `victim_badge`'s key under an owner rule of its own.
        pub fn create_account_for(victim_badge: NonFungibleAddress) -> ComponentAddress {
            let no_access_rules: Option<AccessRules> = None;
            let no_bucket: Option<Bucket> = None;
            TemplateManager::get(BuiltinTemplate::Account.address()).call("create", args![
                victim_badge,
                Some(OwnerRule::ByAccessRule(rule!(allow_all))),
                no_access_rules,
                no_bucket
            ])
        }

        pub fn with_vault_copy() -> Self {
            let vault = Vault::new_empty(STEALTH_TARI_RESOURCE_ADDRESS);
            let vault_copy = Vault::for_test(vault.vault_id());
            Self {
                vault: Some(vault),
                vault_copy: Some(vault_copy),
                ..Default::default()
            }
        }

        /// Creates one vault and names it in the state of two new components.
        pub fn with_vault_in_two_components() -> Component<Self> {
            let vault = Vault::new_empty(STEALTH_TARI_RESOURCE_ADDRESS);
            let vault_id = vault.vault_id();
            let _first = Component::new(Self {
                vault: Some(vault),
                ..Default::default()
            })
            .create();
            Component::new(Self {
                vault: Some(Vault::for_test(vault_id)),
                ..Default::default()
            })
            .create()
        }

        /// Names this component's vault in the state of a new component.
        pub fn share_vault_with_new_component(&self) -> Component<Self> {
            let vault_id = self.vault.as_ref().unwrap().vault_id();
            Component::new(Self {
                vault: Some(Vault::for_test(vault_id)),
                ..Default::default()
            })
            .with_access_rules(AccessRules::allow_all())
            .create()
        }

        /// Creates a component holding a new vault, then names that vault in this component's state as well.
        pub fn share_new_component_vault_with_self(&mut self) -> ComponentAddress {
            let vault = Vault::new_empty(STEALTH_TARI_RESOURCE_ADDRESS);
            let vault_id = vault.vault_id();
            let other = Component::new(Self {
                vault: Some(vault),
                ..Default::default()
            })
            .create();
            self.vault_copy = Some(Vault::for_test(vault_id));
            *other.address()
        }

        pub fn dangling_resource() -> Self {
            let _resx = ResourceBuilder::non_fungible().build();
            Self::default()
        }

        pub fn dangling_component() {
            let _component = Component::new(Self::default()).create();
        }

        pub fn dangling_component2() -> Self {
            let resx = ResourceBuilder::non_fungible().build();
            let _component = Component::new(Self {
                resource_address: Some(resx),
                ..Default::default()
            })
            .create();

            Self::default()
        }

        pub fn nested_component() -> Self {
            let resx = ResourceBuilder::non_fungible().build();
            let component = Component::new(Self {
                resource_address: Some(resx),
                ..Default::default()
            })
            .create();

            Self {
                component_address: Some(*component.address()),
                ..Default::default()
            }
        }

        pub fn non_existent_id() -> Self {
            Self {
                resource_address: Some(ResourceAddress::from([0xabu8; 32])),
                ..Default::default()
            }
        }

        pub fn clear(&mut self) {
            *self = Self::default();
        }

        pub fn drop_vault(&mut self) {
            self.vault = None;
        }

        pub fn take_bucket_zero(&mut self) {
            // Take a guess that there is a bucket with id == 0
            let stolen_bucket = Bucket::from_id(0u32.into());
            self.vault.as_mut().unwrap().deposit(stolen_bucket);
        }

        pub fn use_proof_zero(&mut self) {
            // Take a guess that there is a proof with id == 0
            let stolen_proof = Proof::from_id(0u32.into());
            let _auth = stolen_proof.authorize();
        }

        /// Proof ids are a transaction-wide counter, so a third party can name one it was never handed.
        /// Takes the id as a plain integer, not a `ProofId`: a `ProofId` argument is how a proof is handed over, so
        /// this frame is given nothing and guesses instead.
        pub fn try_authorize_proof(&self, proof_id: u32) -> Amount {
            match Proof::from_id(proof_id.into()).try_authorize() {
                Ok(_access) => Amount::from(1u64),
                Err(_) => Amount::zero(),
            }
        }

        pub fn read_proof_amount(&self, proof_id: u32) -> Amount {
            Proof::from_id(proof_id.into()).amount()
        }

        /// Gives up an authorization for `proof_id`, whatever this frame holds. `ProofAccess::drop` is the only
        /// route to the action and its field is public, so the guard is built by hand here to name an arbitrary id.
        pub fn drop_authorize_proof(&self, proof_id: u32) -> Amount {
            drop(tari_template_lib::models::ProofAccess { id: proof_id.into() });
            Amount::zero()
        }

        pub fn take_from_a_vault(&mut self, vault_id: VaultId, amount: Amount) {
            let mut vault = Vault::for_test(vault_id.into());
            let stolen = vault.withdraw(amount);
            self.vault.as_mut().unwrap().deposit(stolen);
        }

        pub fn take_from_vault_and_return_bucket(vault_id: VaultId) -> Bucket {
            Self::steal_from(vault_id)
        }

        pub fn take_from_hardcoded_vault() -> Bucket {
            let vault_id = option_env!["VAULT_ID"].expect("VAULT_ID must be set at compile time");
            Self::steal_from(vault_id.parse().unwrap())
        }

        pub fn take_from_hardcoded_vault_in_component_context(&self) -> Bucket {
            let vault_id = option_env!["VAULT_ID"].expect("VAULT_ID must be set at compile time");
            Self::steal_from(vault_id.parse().unwrap())
        }

        /// Withdraws a fixed amount from the vault. NOTE: withdraw_all is not used because it first fetches
        /// the balance, then withdraws and since the vault is not in scope, it would fail on the _get balance_ 
        /// read instead of the withdraw (write).
        fn steal_from(vault_id: VaultId) -> Bucket {
            Vault::for_test(vault_id).withdraw(Amount::from(1000u64))
        }

        /// Calls a method the victim permits, then withdraws directly from a vault of the victim's it never
        /// handed over.
        pub fn call_then_steal_from_vault(victim: ComponentAddress, vault_id: VaultId) -> Bucket {
            let _balances: Vec<(ResourceAddress, Amount)> = ComponentManager::get(victim).call("get_balances", args![]);
            Self::steal_from(vault_id)
        }

        /// The same attack from inside a component frame, where the vault is checked against the component the
        /// frame executes on rather than against the absence of one.
        pub fn call_then_steal_from_vault_as_component(&self, victim: ComponentAddress, vault_id: VaultId) -> Bucket {
            let _balances: Vec<(ResourceAddress, Amount)> = ComponentManager::get(victim).call("get_balances", args![]);
            Self::steal_from(vault_id)
        }

        /// Bucket ids are a transaction-wide counter, so a frame can name a bucket it was never handed. Takes the id
        /// as a plain integer: a `BucketId` argument is how a bucket is handed over.
        pub fn return_bucket_by_id(bucket_id: u32) -> Bucket {
            Bucket::from_id(bucket_id.into())
        }

        /// Names an address allocation this frame was never handed and returns it as its own.
        pub fn return_allocation_by_id(allocation_id: u32) -> ComponentAddressAllocation {
            ComponentAddressAllocation::new(allocation_id)
        }

        /// Allocates an address and hands it to nobody, so the allocation is left in this frame when it returns.
        pub fn allocate_and_abandon(&self) {
            let _allocation = CallerContext::allocate_component_address(None);
        }

        /// Calls a victim whose frame leaves an allocation behind. The victim's frame fails on exit before the
        /// subsequent attempt to reference that allocation id can execute.
        pub fn call_then_use_abandoned_allocation(victim: ComponentAddress, allocation_id: u32) -> ComponentAddress {
            let _: () = ComponentManager::get(victim).call("allocate_and_abandon", args![]);
            let component = Component::new(Self::default())
                .with_address_allocation(ComponentAddressAllocation::new(allocation_id))
                .create();
            *component.address()
        }

        pub fn with_fungible_vault() -> Component<Self> {
            let tokens = ResourceBuilder::public_fungible().initial_supply(1000u32);
            Component::new(Self {
                vault: Some(Vault::from_bucket(tokens)),
                ..Default::default()
            })
            .with_access_rules(AccessRules::allow_all())
            .with_owner_rule(OwnerRule::ByAccessRule(rule!(allow_all)))
            .create()
        }

        pub fn create_vault_proof(&self) -> Proof {
            self.vault.as_ref().unwrap().create_proof()
        }

        /// Holds a proof of its own across a call into `other`, which is handed nothing and guesses the id.
        ///
        /// Authorizes `proof_id` from this frame first, where the proof is in scope. An out-of-scope id and an id
        /// with no proof at it are indistinguishable to `other` by design, so a `proof_id` naming nothing would
        /// otherwise draw the same answer as the attack being tested. Failing here says so in words no rejection
        /// from `other` produces.
        pub fn hold_proof_and_call(&self, other: ComponentAddress, method: String, proof_id: u32) -> Amount {
            let proof = self.vault.as_ref().unwrap().create_proof();
            assert!(
                Proof::from_id(proof_id.into()).try_authorize().is_ok(),
                "proof id {proof_id} is not held by this frame"
            );

            let result: Amount = ComponentManager::get(other).call(&method, args![proof_id]);
            proof.drop();
            result
        }

        pub fn abandon_bucket(&mut self) {
            let _bucket = self.vault.as_mut().unwrap().withdraw(Amount::from(1u64));
        }

        /// A `ProofAccess` guard leaves the auth scope when it is dropped; the proof it came from is still held and
        /// may be dropped or returned afterwards.
        pub fn authorize_then_drop_proof(&self) {
            let proof = self.vault.as_ref().unwrap().create_proof();
            {
                let _auth = proof.authorize();
            }
            proof.drop();
        }

        pub fn authorize_then_return_proof(&self) -> Proof {
            let proof = self.vault.as_ref().unwrap().create_proof();
            {
                let _auth = proof.authorize();
            }
            proof
        }

        pub fn abandon_proof(&mut self) {
            let _proof = self.vault.as_ref().unwrap().create_proof();
        }

        pub fn empty_state_on_component(&self, address: ComponentAddress) {
            ComponentManager::get(address).set_state(());
        }

        pub fn deposit(&mut self, bucket: Bucket) {
            self.vault.as_mut().unwrap().deposit(bucket);
        }

        /// Joins a bucket whose funds a proof has locked into another. `join` moves only the unlocked funds, so
        /// the engine must refuse it rather than let the locked portion vanish while the proof still names it.
        pub fn join_locked_bucket(&mut self) {
            let locked = self.vault.as_mut().unwrap().withdraw(Amount::from(10u64));
            let target = self.vault.as_mut().unwrap().withdraw(Amount::from(10u64));
            let proof = locked.create_proof();
            let joined = target.join(locked);
            proof.drop();
            self.vault.as_mut().unwrap().deposit(joined);
        }

        pub fn read_vault_balance(vault_id: VaultId) -> Amount {
            Vault::for_test(vault_id).balance()
        }

        pub fn read_vault_balance_in_component_context(&self, vault_id: VaultId) -> Amount {
            Vault::for_test(vault_id).balance()
        }

        pub fn call_then_read_vault_balance(victim: ComponentAddress, vault_id: VaultId) -> Amount {
            let _balances: Vec<(ResourceAddress, Amount)> = ComponentManager::get(victim).call("get_balances", args![]);
            Vault::for_test(vault_id).balance()
        }
    }
}
