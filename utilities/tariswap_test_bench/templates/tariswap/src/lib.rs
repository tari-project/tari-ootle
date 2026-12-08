//   Copyright 2023. The Tari Project
//
//   Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//   following conditions are met:
//
//   1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//   disclaimer.
//
//   2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//   following disclaimer in the documentation and/or other materials provided with the distribution.
//
//   3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//   products derived from this software without specific prior written permission.
//
//   THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//   INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//   DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//   SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//   SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//   WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//   USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

use tari_template_abi::rust::collections::BTreeMap;
use tari_template_lib::prelude::*;

#[template]
mod tariswap {

    use super::*;

    // Constant product AMM
    pub struct TariSwapPool {
        pools: BTreeMap<ResourceAddress, Vault>,
        lp_resource: ResourceAddress,
        fee: u16,
    }

    impl TariSwapPool {
        /// Initialises a new pool component for the pool A - B
        /// the fees is represented as a per-mil quantity (e.g. "1" represents "0.1%")
        pub fn new(a_addr: ResourceAddress, b_addr: ResourceAddress, fee: u16) -> Component<Self> {
            // check that the resource pair is correct
            assert_ne!(a_addr, b_addr, "The resources of the pair must be different");
            Self::check_resource_is_fungible(a_addr);
            Self::check_resource_is_fungible(b_addr);

            // the fee represents a percentage, so it must be between 0 and 100
            let valid_fee_range = 0..100;
            assert!(valid_fee_range.contains(&fee), "Invalid fee {}", fee);

            // create the vaults to store the funds
            let mut pools = BTreeMap::new();
            pools.insert(a_addr, Vault::new_empty(a_addr));
            pools.insert(b_addr, Vault::new_empty(b_addr));

            // create the lp resource
            // TODO: add lp resource minting/burning security, only this component should be allowed
            let lp_resource = ResourceBuilder::public_fungible().with_token_symbol("LP").build();

            Component::new(Self {
                pools,
                lp_resource,
                fee,
            })
            // TODO: proper access rules
            .with_access_rules(AccessRules::allow_all())
            .create()
        }

        /// swap A tokens for B tokens or vice versa
        pub fn swap(&mut self, input_bucket: Bucket, output_resource: ResourceAddress) -> Bucket {
            // check that the parameters are correct
            let input_resource = input_bucket.resource_address();
            self.check_pool_resources(input_resource, output_resource);

            // get the data needed to calculate the pool rebalancing
            let input_pool_balance = self.get_pool_balance(input_resource);
            let output_pool_balance = self.get_pool_balance(output_resource);

            // check that the pools are not empty, to prevent division by 0 errors later
            assert!(
                !input_pool_balance.is_zero(),
                "The pool for resource '{}' is empty",
                input_resource
            );
            assert!(
                !output_pool_balance.is_zero(),
                "The pool for resource '{}' is empty",
                output_resource
            );

            // apply the fee to the input bucket
            // so the user will get a lesser amout of tokens than the theoritical (for the gain of the LP holders)
            let input_bucket_balance = input_bucket.amount();
            let effective_input_balance =
                input_bucket_balance - (input_bucket_balance * Amount::from(self.fee)) / 1000u64;

            // recalculate the new vault balances for the swap
            // constant product AMM formula is "k = a * b"
            // so the new output vault balance should be "b = k / a"
            let k = input_pool_balance * output_pool_balance;
            let new_input_pool_balance = input_pool_balance + effective_input_balance;
            let new_output_pool_balance = k / new_input_pool_balance;

            // calculate the amount of output tokens to return to the user
            let output_bucket_amount = output_pool_balance - new_output_pool_balance;

            // perform the swap
            self.pools.get_mut(&input_resource).unwrap().deposit(input_bucket);
            self.pools
                .get_mut(&output_resource)
                .unwrap()
                .withdraw(output_bucket_amount)
        }

        /// Contribute A and B liquidity to the pool, returning LP tokens
        pub fn add_liquidity(&mut self, a_bucket: Bucket, b_bucket: Bucket) -> Bucket {
            // check that the buckets are correct
            let a_resource = a_bucket.resource_address();
            let b_resource = b_bucket.resource_address();
            self.check_pool_resources(a_resource, b_resource);

            // read amounts and pre-deposit reserves before mutating the vaults
            let a_amount = a_bucket.amount();
            let b_amount = b_bucket.amount();
            let a_reserve = self.get_pool_balance(a_resource);
            let b_reserve = self.get_pool_balance(b_resource);
            let lp_supply = self.lp_total_supply();

            let new_lp_amount = calculate_lp_mint_amount(a_amount, b_amount, a_reserve, b_reserve, lp_supply);

            // add the liquidity to the pool
            self.pools.get_mut(&a_resource).unwrap().deposit(a_bucket);
            self.pools.get_mut(&b_resource).unwrap().deposit(b_bucket);

            // mint and return the new lp tokens
            ResourceManager::get(self.lp_resource).mint_fungible(new_lp_amount)
        }

        /// Exchange LP token for (token A, token B) at the current exchange rate
        pub fn remove_liquidity(&mut self, lp_bucket: Bucket) -> (Bucket, Bucket) {
            assert_eq!(lp_bucket.resource_address(), self.lp_resource, "Invalid LP resource");

            // get the pool information
            let a_resource = self.get_a_resource();
            let a_balance = self.get_pool_balance(a_resource);
            let b_resource = self.get_b_resource();
            let b_balance = self.get_pool_balance(b_resource);

            // calculate the amount of tokens to take from each pool
            let decimals = Amount::from(1_000_000u64);
            let lp_ratio = (lp_bucket.amount() * decimals)
                .checked_div(self.lp_total_supply())
                .expect("lp total supply is zero");
            let a_amount = (lp_ratio * a_balance).div_ceil(decimals);
            let b_amount = (lp_ratio * b_balance).div_ceil(decimals);

            // burn the LP tokens
            lp_bucket.burn();

            // return the pool tokens
            let a_bucket = self.pools.get_mut(&a_resource).unwrap().withdraw(a_amount);
            let b_bucket = self.pools.get_mut(&b_resource).unwrap().withdraw(b_amount);
            (a_bucket, b_bucket)
        }

        fn get_a_resource(&self) -> ResourceAddress {
            *self.pools.keys().nth(0).unwrap()
        }

        fn get_b_resource(&self) -> ResourceAddress {
            *self.pools.keys().nth(1).unwrap()
        }

        pub fn get_pool_balances(&self) -> BTreeMap<ResourceAddress, Amount> {
            let mut balances = BTreeMap::new();

            for (resource, vault) in &self.pools {
                balances.insert(*resource, vault.balance());
            }

            balances
        }

        /// Returns the amount of tokens in the pool for A or B
        pub fn get_pool_balance(&self, resource_address: ResourceAddress) -> Amount {
            let vault = self
                .pools
                .get(&resource_address)
                .unwrap_or_else(|| panic!("Resource {} is not in the pool", resource_address));
            vault.balance()
        }

        /// Get amount * floor(1/balance_of(resource))
        pub fn get_pool_ratio(&self, resource: ResourceAddress, amount: Amount) -> Amount {
            let balance = self.get_pool_balance(resource);

            if balance == 0 {
                Amount::ONE
            } else {
                amount / balance
            }
        }

        fn lp_total_supply(&self) -> Amount {
            ResourceManager::get(self.lp_resource).total_supply()
        }

        fn check_pool_resources(&self, a_resource: ResourceAddress, b_resource: ResourceAddress) {
            assert_ne!(a_resource, b_resource, "The resource addresses are the same");
            assert!(
                self.pools.contains_key(&a_resource),
                "The resource {} is not in the pool",
                a_resource
            );
            assert!(
                self.pools.contains_key(&b_resource),
                "The resource {} is not in the pool",
                b_resource
            );
        }

        fn check_resource_is_fungible(resource: ResourceAddress) {
            let resource_type = ResourceManager::get(resource).resource_type();
            assert!(
                matches!(
                    resource_type,
                    ResourceType::Fungible | ResourceType::Confidential | ResourceType::Stealth
                ),
                "Resource {} is not fungible (fungible, stealth, confidential)",
                resource
            );
        }
    }
}
fn calculate_lp_mint_amount(
    a_amount: Amount,
    b_amount: Amount,
    a_reserve: Amount,
    b_reserve: Amount,
    lp_supply: Amount,
) -> Amount {
    assert!(!a_amount.is_zero() && !b_amount.is_zero(), "Cannot add zero liquidity");

    if lp_supply.is_zero() {
        return a_amount + b_amount;
    }

    assert!(
        !a_reserve.is_zero() && !b_reserve.is_zero(),
        "Inconsistent pool state: non-zero LP supply with empty reserve"
    );

    let lp_supply = lp_supply.into_precision_amount();
    let a_lp = a_amount
        .into_precision_amount()
        .checked_mul(lp_supply)
        .and_then(|num| num.checked_div(a_reserve.into_precision_amount()))
        .expect("Overflow calculating LP amount for resource A");
    let b_lp = b_amount
        .into_precision_amount()
        .checked_mul(lp_supply)
        .and_then(|num| num.checked_div(b_reserve.into_precision_amount()))
        .expect("Overflow calculating LP amount for resource B");

    let new_lp_amount = Amount::try_from(a_lp.min(b_lp)).expect("LP amount conversion failed");
    assert!(!new_lp_amount.is_zero(), "Deposit too small to mint LP tokens");
    new_lp_amount
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_deposit_mints_sum_of_amounts() {
        let lp = calculate_lp_mint_amount(
            Amount::from(1_000u64),
            Amount::from(100u64),
            Amount::ZERO,
            Amount::ZERO,
            Amount::ZERO,
        );
        assert_eq!(lp, Amount::from(1_100u64));
    }

    #[test]
    fn subsequent_equal_and_smaller_deposits_mint_proportional_lp_tokens() {
        let equal_lp = calculate_lp_mint_amount(
            Amount::from(1_000u64),
            Amount::from(100u64),
            Amount::from(1_000u64),
            Amount::from(100u64),
            Amount::from(1_100u64),
        );
        assert_eq!(equal_lp, Amount::from(1_100u64));

        let smaller_lp = calculate_lp_mint_amount(
            Amount::from(100u64),
            Amount::from(10u64),
            Amount::from(1_000u64),
            Amount::from(100u64),
            Amount::from(1_100u64),
        );
        assert_eq!(smaller_lp, Amount::from(110u64));
    }

    #[test]
    fn imbalanced_subsequent_deposit_mints_minimum_ratio_share() {
        let lp = calculate_lp_mint_amount(
            Amount::from(2_000u64),
            Amount::from(100u64),
            Amount::from(1_000u64),
            Amount::from(100u64),
            Amount::from(1_100u64),
        );
        assert_eq!(lp, Amount::from(1_100u64));
    }
}
