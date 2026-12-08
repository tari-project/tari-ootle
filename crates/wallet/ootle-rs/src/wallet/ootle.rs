//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use tari_crypto::ristretto::{RistrettoPublicKey, RistrettoSecretKey};
use tari_ootle_transaction::{
    AuthorizationContext,
    AuthorizerSet,
    IntoSigned,
    Transaction,
    TransactionSignature,
    UnsealedTransaction,
    UnsignedTransaction,
};
use tari_template_lib_types::{crypto::RistrettoPublicKeyBytes, stealth::StealthTransferStatement};

use crate::{
    signer,
    stealth::{ResolvedStealthTransferSpec, SignatureRequirements},
    transaction::TransactionSealSigner,
    types::Address,
    wallet::{NetworkWallet, WalletStealthAuthorizer, error::WalletError, traits::WalletKeyProvider},
};

pub type WalletResult<T> = Result<T, WalletError>;
type AddressHashMap<T> = HashMap<Address, T>;

/// A wallet that manages multiple key providers and handles transaction signing.
///
/// `OotleWallet` can hold several key providers (each associated with an [`Address`]),
/// with one designated as the default signer. It supports both standard account-key
/// signing and stealth-key signing for confidential transactions.
///
/// Create a wallet from any type implementing [`WalletKeyProvider`]:
///
/// ```rust,ignore
/// let signer = PrivateKeyProvider::random(Network::LocalNet);
/// let mut wallet = OotleWallet::from(signer);
///
/// // Optionally register additional signers
/// let second_signer = PrivateKeyProvider::random(Network::LocalNet);
/// wallet.register_key_provider(second_signer);
/// ```
#[derive(Clone)]
pub struct OotleWallet {
    default: Address,
    key_providers: AddressHashMap<Arc<dyn WalletKeyProvider + Send + Sync>>,
}

impl std::fmt::Debug for OotleWallet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OotleWallet")
            .field("default", &self.default)
            .field("num_credentials", &self.key_providers.len())
            .finish()
    }
}

impl<S: WalletKeyProvider + Send + Sync + 'static> From<S> for OotleWallet {
    fn from(signer: S) -> Self {
        Self::new(signer)
    }
}

impl OotleWallet {
    /// Create a new wallet with the given signer as the default signer.
    pub fn new<S>(key: S) -> Self
    where S: WalletKeyProvider + Send + Sync + 'static {
        let mut this = Self {
            default: key.address().clone(),
            key_providers: Default::default(),
        };
        this.register_key_provider(key);
        this
    }

    /// Register a new signer on this wallet
    pub fn register_key_provider<K>(&mut self, key: K)
    where K: WalletKeyProvider + Send + Sync + 'static {
        self.key_providers.insert(key.address().clone(), Arc::new(key));
    }

    /// Set the given signer as default.
    /// This signer will be used to sign `TransactionRequest`s.
    pub fn set_default_signer(&mut self, address: &Address) -> WalletResult<()> {
        if self.key_providers.contains_key(address) {
            self.default = address.clone();
            Ok(())
        } else {
            Err(WalletError::KeyProviderNotFound {
                address: address.clone(),
            })
        }
    }

    /// Authorizes `unsigned` with `address`'s key, sealed by the default address. `authorizers` is the full set of
    /// keys that will authorize the transaction and must hold `address`'s account key.
    ///
    /// `unsigned` must be a [`SchemaVersion::CURRENT`](tari_ootle_transaction::SchemaVersion::CURRENT) transaction.
    pub async fn authorize_transaction(
        &self,
        address: &Address,
        authorizers: &AuthorizerSet,
        unsigned: &UnsignedTransaction,
    ) -> WalletResult<TransactionAuthorization> {
        unsigned
            .schema()
            .ensure_current()
            .map_err(|e| signer::SignerError::other(e.to_string()))?;
        let default_address = self.default_address();
        let signer = self
            .key_providers
            .get(address)
            .ok_or_else(|| WalletError::KeyProviderNotFound {
                address: address.clone(),
            })?;
        let signature = signer
            .sign_authorization(
                AuthorizationContext::new(default_address.account_public_key(), authorizers),
                unsigned,
            )
            .await?;
        Ok(signature)
    }

    pub fn additional_signers(&self) -> impl Iterator<Item = &Address> {
        self.key_providers.keys().filter(move |addr| *addr != &self.default)
    }

    /// Build the complete stealth transfer statement for `spec` using the default key provider.
    /// See [`crate::stealth::StealthStatementProvider::create_transfer_statement`].
    pub async fn create_transfer_statement(
        &self,
        spec: ResolvedStealthTransferSpec,
    ) -> WalletResult<StealthTransferStatement> {
        self.create_transfer_statement_for(self.default_address(), spec).await
    }

    /// Build the complete stealth transfer statement for `spec` using the registered key provider for `address`.
    /// See [`crate::stealth::StealthStatementProvider::create_transfer_statement`].
    pub async fn create_transfer_statement_for(
        &self,
        address: &Address,
        spec: ResolvedStealthTransferSpec,
    ) -> WalletResult<StealthTransferStatement> {
        let signer = self
            .key_providers
            .get(address)
            .ok_or_else(|| WalletError::KeyProviderNotFound {
                address: address.clone(),
            })?;
        let statement = signer.create_transfer_statement(spec).await?;
        Ok(statement)
    }

    /// Derive the L1 burn-claim stealth secret `s = H(p·R) + p` using the default key provider.
    /// See [`crate::stealth::BurnClaimKeyProvider::derive_burn_claim_secret`].
    pub async fn derive_burn_claim_secret(
        &self,
        sender_offset_public_key: &RistrettoPublicKey,
    ) -> WalletResult<RistrettoSecretKey> {
        let address = self.default_address();
        let signer = self
            .key_providers
            .get(address)
            .ok_or_else(|| WalletError::KeyProviderNotFound {
                address: address.clone(),
            })?;
        let secret = signer.derive_burn_claim_secret(sender_offset_public_key).await?;
        Ok(secret)
    }

    /// An authorizer for one transaction. Call this per transaction rather than reusing the result: an ephemeral seal
    /// draws its key here, so a shared authorizer seals every transaction with the same key and links them.
    pub fn stealth_authorizer(&self, required_signatures: SignatureRequirements) -> WalletStealthAuthorizer<'_, Self> {
        WalletStealthAuthorizer::new(self, required_signatures)
    }

    /// The one-time public key `address` signs a stealth input with, derived from the input's `public_nonce`.
    /// See [`crate::transaction::TransactionStealthKeySigner::stealth_public_key`].
    pub async fn stealth_public_key(
        &self,
        address: &Address,
        public_nonce: &RistrettoPublicKey,
    ) -> signer::Result<RistrettoPublicKeyBytes> {
        let signer = self.key_providers.get(address).ok_or_else(|| {
            signer::SignerError::other(format!("Signer for address {address} not found in wallet signers"))
        })?;

        signer.stealth_public_key(public_nonce).await
    }

    pub async fn authorize_transaction_with_stealth_key(
        &self,
        address: &Address,
        public_nonce: &RistrettoPublicKey,
        context: AuthorizationContext<'_>,
        unsigned: &UnsignedTransaction,
    ) -> signer::Result<TransactionAuthorization> {
        unsigned
            .schema()
            .ensure_current()
            .map_err(|e| signer::SignerError::other(e.to_string()))?;
        let signer = self.key_providers.get(address).ok_or_else(|| {
            signer::SignerError::other(format!("Signer for address {address} not found in wallet signers"))
        })?;

        signer
            .sign_authorization_with_stealth(public_nonce, context, unsigned)
            .await
    }

    pub async fn seal_transaction_with_stealth_key(
        &self,
        address: &Address,
        public_nonce: &RistrettoPublicKey,
        unsealed: &UnsealedTransaction,
    ) -> signer::Result<Transaction> {
        let signer = self.key_providers.get(address).ok_or_else(|| {
            signer::SignerError::other(format!("Signer for address {address} not found in wallet signers"))
        })?;

        let sig = signer.seal_transaction_with_stealth(public_nonce, unsealed).await?;
        Ok(<UnsealedTransaction as IntoSigned<()>>::into_signed(
            unsealed.clone(),
            sig,
        ))
    }
}

impl NetworkWallet for OotleWallet {
    fn default_address(&self) -> &Address {
        &self.default
    }

    async fn sign_transaction(&self, unsigned: UnsignedTransaction) -> WalletResult<Transaction> {
        // The seal signature authorizes the default signer under `MainSigner::SealSigner`; otherwise the default
        // signer adds its own authorization alongside the additional signers.
        let default_signer = (!unsigned.main_signer().is_seal_signer_authorized()).then_some(&self.default);
        let signers = default_signer
            .into_iter()
            .chain(self.additional_signers())
            .collect::<Vec<_>>();
        let authorizers: AuthorizerSet = signers.iter().map(|address| *address.account_public_key()).collect();
        let mut signatures = Vec::with_capacity(signers.len());
        for signer in signers {
            let sig = self.authorize_transaction(signer, &authorizers, &unsigned).await?;
            signatures.push(sig.into_signature());
        }
        let transaction = self.seal_transaction(unsigned.with_signatures(signatures)).await?;
        Ok(transaction)
    }
}

#[async_trait]
impl TransactionSealSigner for OotleWallet {
    async fn seal_transaction(&self, tx: UnsealedTransaction) -> signer::Result<Transaction> {
        let signer = self
            .key_providers
            .get(self.default_address())
            .ok_or_else(|| signer::SignerError::other("Default signer not found in wallet signers"))?;
        let signature = signer.sign_transaction(&tx).await?;
        Ok(<UnsealedTransaction as IntoSigned<()>>::into_signed(tx, signature))
    }
}

#[derive(Clone, Debug)]
pub struct TransactionAuthorization {
    signature: TransactionSignature,
}

impl TransactionAuthorization {
    pub fn new(signature: TransactionSignature) -> Self {
        Self { signature }
    }

    pub fn signature(&self) -> &TransactionSignature {
        &self.signature
    }

    pub fn into_signature(self) -> TransactionSignature {
        self.signature
    }
}

impl From<TransactionSignature> for TransactionAuthorization {
    fn from(signature: TransactionSignature) -> Self {
        Self::new(signature)
    }
}

#[cfg(test)]
mod tests {
    use tari_ootle_transaction::{Epoch, MainSigner, Transaction, is_canonical_authorization_list};

    use super::*;
    use crate::{Network, key_provider::PrivateKeyProvider, transaction::TransactionSigner};

    fn two_signer_wallet() -> (OotleWallet, Address, Address) {
        let signer_a = PrivateKeyProvider::random(Network::LocalNet);
        let addr_a = signer_a.address().clone();
        let signer_b = PrivateKeyProvider::random(Network::LocalNet);
        let addr_b = signer_b.address().clone();
        let mut wallet = OotleWallet::new(signer_a);
        wallet.register_key_provider(signer_b);
        (wallet, addr_a, addr_b)
    }

    fn signature_keys(tx: &Transaction) -> Vec<RistrettoPublicKeyBytes> {
        tx.signatures().iter().map(|sig| *sig.public_key()).collect()
    }

    #[tokio::test]
    async fn default_signer_is_not_duplicated_in_additional_signers() {
        let signer_a = PrivateKeyProvider::random(Network::LocalNet);
        let addr_a = signer_a.address().clone();
        let signer_b = PrivateKeyProvider::random(Network::LocalNet);
        let addr_b = signer_b.address().clone();

        let mut wallet = OotleWallet::new(signer_a);
        assert_eq!(wallet.additional_signers().count(), 0);

        let unsigned = Transaction::builder_localnet(Epoch(100)).build_unsigned();
        let signed = wallet.sign_transaction(unsigned).await.unwrap();
        assert!(signed.signatures().is_empty());
        assert!(signed.verify_all_signatures());

        wallet.register_key_provider(signer_b);
        assert_eq!(wallet.additional_signers().collect::<Vec<_>>(), vec![&addr_b]);

        wallet.set_default_signer(&addr_b).unwrap();
        assert_eq!(wallet.additional_signers().collect::<Vec<_>>(), vec![&addr_a]);
    }

    #[tokio::test]
    async fn seal_signer_main_signer_authorizes_only_additional_signers() {
        let (wallet, _addr_a, addr_b) = two_signer_wallet();

        let unsigned = Transaction::builder_localnet(Epoch(100)).build_unsigned();
        let signed = wallet.sign_transaction(unsigned).await.unwrap();

        assert_eq!(signature_keys(&signed), vec![*addr_b.account_public_key()]);
        assert!(signed.verify_all_signatures());
    }

    #[tokio::test]
    async fn unauthorized_seal_signer_adds_default_authorization_in_canonical_order() {
        let (wallet, addr_a, addr_b) = two_signer_wallet();
        let mut expected = vec![*addr_a.account_public_key(), *addr_b.account_public_key()];
        expected.sort();

        for main_signer in [MainSigner::None, MainSigner::Authorizer(*addr_a.account_public_key())] {
            let unsigned = Transaction::builder_localnet(Epoch(100))
                .with_main_signer(main_signer)
                .build_unsigned();
            let signed = wallet.sign_transaction(unsigned).await.unwrap();

            assert_eq!(signature_keys(&signed), expected);
            assert!(is_canonical_authorization_list(signed.signatures()));
            assert!(signed.verify_all_signatures());
        }
    }
}
