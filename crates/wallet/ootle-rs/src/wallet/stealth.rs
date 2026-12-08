//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use async_trait::async_trait;
use indexmap::IndexSet;
use tari_ootle_transaction::{
    AuthorizationContext,
    AuthorizerSet,
    Transaction,
    TransactionMessage,
    TransactionSignature,
    UnsealedTransaction,
    UnsignedTransaction,
};
use tari_template_lib_types::crypto::RistrettoPublicKeyBytes;

use crate::{
    Address,
    TransactionRequest,
    signer,
    stealth::{SealSource, SignatureRequirements, StealthSignerRequirement},
    transaction::{TransactionSealSigner, ephemeral_signer::EphemeralKeySigner},
    wallet::{NetworkWallet, OotleWallet, TransactionAuthorization, WalletResult},
};

/// The seal key this authorizer will use, resolved from a [`SealSource`].
///
/// The ephemeral key is drawn when the authorizer is constructed rather than when the transaction is sealed, so that
/// an authorization taken from [`WalletStealthAuthorizer::authorization_message`] commits to the key that actually
/// ends up sealing.
#[allow(clippy::large_enum_variant)]
enum Seal {
    AccountKey,
    StealthInput(StealthSignerRequirement),
    Ephemeral(EphemeralKeySigner),
}

impl From<SealSource> for Seal {
    fn from(source: SealSource) -> Self {
        match source {
            SealSource::AccountKey => Self::AccountKey,
            SealSource::StealthInput(signer) => Self::StealthInput(signer),
            SealSource::Ephemeral => Self::Ephemeral(EphemeralKeySigner::random()),
        }
    }
}

/// Seals a stealth transaction and produces the stealth authorization signatures its inputs require.
///
/// Both halves live here because an authorization signs a message committing to the seal signer's public key: only
/// whoever decides the seal key can produce them, and they must be attached before the seal signature is made over
/// them.
///
/// Build one authorizer per transaction. An ephemeral seal draws its key once, when the authorizer is constructed, so
/// reusing an authorizer seals every transaction with the same key and links them to each other.
pub struct WalletStealthAuthorizer<'a, W: ?Sized> {
    wallet: &'a W,
    seal: Seal,
    authorizers: IndexSet<StealthSignerRequirement>,
}

impl<'a, W: ?Sized> WalletStealthAuthorizer<'a, W> {
    pub fn new(wallet: &'a W, required_signatures: SignatureRequirements) -> Self {
        let (seal, authorizers) = required_signatures.into_parts();
        Self {
            wallet,
            seal: seal.into(),
            authorizers,
        }
    }
}

impl WalletStealthAuthorizer<'_, OotleWallet> {
    /// The public key that seals the transaction. A stealth seal derives the input owner's one-time key, so this
    /// consults the owning key provider.
    pub async fn seal_public_key(&self) -> signer::Result<RistrettoPublicKeyBytes> {
        match &self.seal {
            Seal::AccountKey => Ok(*self.wallet.default_address().account_public_key()),
            Seal::StealthInput(signer) => {
                self.wallet
                    .stealth_public_key(signer.signer(), signer.public_nonce())
                    .await
            },
            Seal::Ephemeral(signer) => Ok(signer.public_key()),
        }
    }

    /// Stealth inputs requiring authorization signatures on `unsigned`.
    fn required_stealth_authorizers<'a>(
        &'a self,
        unsigned: &UnsignedTransaction,
    ) -> impl Iterator<Item = &'a StealthSignerRequirement> {
        let seal_input = match &self.seal {
            Seal::StealthInput(req) if !unsigned.main_signer().is_seal_signer_authorized() => Some(req),
            _ => None,
        };
        seal_input
            .into_iter()
            .chain(self.authorizers.iter().filter(move |req| seal_input != Some(*req)))
    }

    /// The one-time keys of the stealth inputs this authorizer signs for on `unsigned`.
    async fn own_authorizers(&self, unsigned: &UnsignedTransaction) -> signer::Result<Vec<RistrettoPublicKeyBytes>> {
        let mut keys = Vec::new();
        for req in self.required_stealth_authorizers(unsigned) {
            keys.push(self.wallet.stealth_public_key(req.signer(), req.public_nonce()).await?);
        }
        Ok(keys)
    }

    /// The full authorizer set: `external_authorizers` together with this authorizer's own stealth input keys.
    async fn authorizer_set(
        &self,
        unsigned: &UnsignedTransaction,
        external_authorizers: &[RistrettoPublicKeyBytes],
    ) -> signer::Result<AuthorizerSet> {
        let mut set: AuthorizerSet = external_authorizers.iter().collect();
        for key in self.own_authorizers(unsigned).await? {
            set.insert(key);
        }
        Ok(set)
    }

    /// The exact message every authorization signature for this transaction must sign, given the keys of every
    /// externally produced authorization that will be attached. An external co-signer (or an adaptor pre-signer)
    /// produces its signature over [`TransactionMessage::as_bytes`]; the resulting [`TransactionAuthorization`] is
    /// attached via [`crate::TransactionRequest::add_authorization`]. Every external authorization must come from one
    /// of `external_authorizers`, and each of them must be attached, or none verifies.
    pub async fn authorization_message(
        &self,
        unsigned: &UnsignedTransaction,
        external_authorizers: &[RistrettoPublicKeyBytes],
    ) -> signer::Result<TransactionMessage> {
        let seal_signer = self.seal_public_key().await?;
        let authorizers = self.authorizer_set(unsigned, external_authorizers).await?;
        Ok(TransactionSignature::create_message(
            AuthorizationContext::new(&seal_signer, &authorizers),
            unsigned.body(),
        ))
    }
}

#[async_trait]
impl TransactionSealSigner for WalletStealthAuthorizer<'_, OotleWallet> {
    async fn authorizations_for(
        &self,
        unsigned: &UnsignedTransaction,
        external_authorizers: &AuthorizerSet,
    ) -> signer::Result<Vec<TransactionAuthorization>> {
        let required: Vec<_> = self.required_stealth_authorizers(unsigned).collect();
        if required.is_empty() {
            return Ok(Vec::new());
        }

        let seal_signer = self.seal_public_key().await?;
        let authorizers = self.authorizer_set(unsigned, external_authorizers.keys()).await?;
        let context = AuthorizationContext::new(&seal_signer, &authorizers);
        let mut authorizations = Vec::with_capacity(required.len());
        for req in required {
            let auth = self
                .wallet
                .authorize_transaction_with_stealth_key(req.signer(), req.public_nonce(), context, unsigned)
                .await?;
            authorizations.push(auth);
        }
        Ok(authorizations)
    }

    async fn seal_transaction(&self, transaction: UnsealedTransaction) -> signer::Result<Transaction> {
        match &self.seal {
            Seal::AccountKey => self.wallet.seal_transaction(transaction).await,
            Seal::StealthInput(signer) => {
                self.wallet
                    .seal_transaction_with_stealth_key(signer.signer(), signer.public_nonce(), &transaction)
                    .await
            },
            Seal::Ephemeral(signer) => Ok(signer.seal_transaction(transaction)),
        }
    }
}

impl NetworkWallet for WalletStealthAuthorizer<'_, OotleWallet> {
    fn default_address(&self) -> &Address {
        self.wallet.default_address()
    }

    async fn sign_transaction(&self, unsigned: UnsignedTransaction) -> WalletResult<Transaction> {
        TransactionRequest::new().with_transaction(unsigned).build(self).await
    }
}

#[cfg(test)]
mod tests {
    use ootle_byte_type::ToByteType;
    use tari_crypto::{
        keys::{PublicKey, SecretKey},
        ristretto::{RistrettoPublicKey, RistrettoSecretKey},
    };
    use tari_ootle_common_types::Epoch;
    use tari_ootle_transaction::{MainSigner, is_canonical_authorization_list};

    use super::*;
    use crate::{
        Network,
        key_provider::PrivateKeyProvider,
        transaction::{TransactionSigner, adaptor::sign_authorization},
    };

    /// A distinct sender public nonce, standing in for the one recorded on a spent UTXO.
    fn public_nonce(seed: u8) -> RistrettoPublicKey {
        let secret = RistrettoSecretKey::from_uniform_bytes(&[seed; 64]).expect("seed is the right length");
        RistrettoPublicKey::from_secret_key(&secret)
    }

    fn wallet() -> (OotleWallet, Address) {
        let provider = PrivateKeyProvider::random(Network::LocalNet);
        let address = provider.address().clone();
        (OotleWallet::from(provider), address)
    }

    /// The stealth inputs `seeds` describes, all owned by `address`.
    fn signers<const N: usize>(address: &Address, seeds: [u8; N]) -> IndexSet<StealthSignerRequirement> {
        seeds
            .into_iter()
            .map(|seed| StealthSignerRequirement::new(address.clone(), public_nonce(seed)))
            .collect()
    }

    fn unsigned() -> UnsignedTransaction {
        Transaction::builder(Network::LocalNet, Epoch(1)).build_unsigned()
    }

    /// Several stealth inputs owned by the same address: one seals with its one-time key and the rest authorize
    /// against it. Every authorization must verify under the key that actually sealed.
    #[tokio::test]
    async fn stealth_authorizations_verify_against_the_sealing_one_time_key() {
        let (wallet, address) = wallet();
        let authorizer = wallet.stealth_authorizer(SignatureRequirements::stealth_seal(signers(&address, [1, 2, 3])));

        let transaction = TransactionRequest::new()
            .with_transaction(unsigned())
            .build(&authorizer)
            .await
            .expect("sealing a multi-input stealth transfer must succeed");

        // The two inputs that did not seal each contribute an authorization.
        assert_eq!(transaction.signatures().len(), 2);
        assert!(transaction.verify_all_signatures());

        // The seal is the first input's one-time key, never the account key it derives from.
        let expected_seal = wallet
            .stealth_public_key(&address, &public_nonce(1))
            .await
            .expect("the wallet owns the sealing input");
        assert_eq!(transaction.seal_signature().public_key(), &expected_seal);
        assert_ne!(transaction.seal_signature().public_key(), address.account_public_key());
    }

    /// A single stealth input seals and authorizes nothing: the seal signature is its own spend authorization.
    #[tokio::test]
    async fn a_single_stealth_input_seals_without_authorizations() {
        let (wallet, address) = wallet();
        let authorizer = wallet.stealth_authorizer(SignatureRequirements::stealth_seal(signers(&address, [1])));

        let transaction = TransactionRequest::new()
            .with_transaction(unsigned())
            .build(&authorizer)
            .await
            .expect("sealing a single-input stealth transfer must succeed");

        assert!(transaction.signatures().is_empty());
        assert!(transaction.verify_all_signatures());
    }

    /// When the account component is accessed the account key seals, and every stealth input authorizes against it.
    #[tokio::test]
    async fn account_key_seal_authorizes_every_stealth_input() {
        let (wallet, address) = wallet();
        let authorizer =
            wallet.stealth_authorizer(SignatureRequirements::account_key_seal_with(signers(&address, [1, 2])));

        let transaction = TransactionRequest::new()
            .with_transaction(unsigned())
            .build(&authorizer)
            .await
            .expect("sealing with the account key must succeed");

        assert_eq!(transaction.signatures().len(), 2);
        assert!(transaction.verify_all_signatures());
        assert_eq!(transaction.seal_signature().public_key(), address.account_public_key());
    }

    /// An externally produced authorization signs `authorization_message`, so the key that message names must be the
    /// key that ends up sealing — including the ephemeral one, which is drawn before the message is handed out.
    #[tokio::test]
    async fn an_external_authorization_verifies_against_every_seal_source() {
        let (wallet, address) = wallet();
        let requirements = [
            SignatureRequirements::stealth_seal(signers(&address, [1, 2])),
            SignatureRequirements::account_key_seal(),
            SignatureRequirements::stealth_seal(IndexSet::new()),
        ];

        for requirement in requirements {
            let authorizer = wallet.stealth_authorizer(requirement);
            let unsigned = unsigned();

            let secret = RistrettoSecretKey::random(&mut rand::rng());
            let external = RistrettoPublicKey::from_secret_key(&secret).to_byte_type();
            let message = authorizer
                .authorization_message(&unsigned, &[external])
                .await
                .expect("the seal key is resolvable before sealing");

            let transaction = TransactionRequest::new()
                .with_transaction(unsigned)
                .add_authorization(sign_authorization(&secret, &message))
                .build(&authorizer)
                .await
                .expect("sealing must succeed");

            assert!(transaction.verify_all_signatures());
            assert!(
                transaction
                    .signatures()
                    .iter()
                    .any(|sig| sig.public_key() == &RistrettoPublicKey::from_secret_key(&secret).to_byte_type()),
                "the external authorization must be attached"
            );
        }
    }

    /// The ephemeral seal key is drawn per authorizer and is neither the account key nor reused.
    #[tokio::test]
    async fn an_ephemeral_seal_uses_a_fresh_key() {
        let (wallet, address) = wallet();

        let first = wallet
            .stealth_authorizer(SignatureRequirements::stealth_seal(IndexSet::new()))
            .seal_public_key()
            .await
            .expect("an ephemeral key needs no key provider");
        let second = wallet
            .stealth_authorizer(SignatureRequirements::stealth_seal(IndexSet::new()))
            .seal_public_key()
            .await
            .expect("an ephemeral key needs no key provider");

        assert_ne!(first, second);
        assert_ne!(&first, address.account_public_key());
    }

    #[tokio::test]
    async fn unauthorized_seal_signer_authorizes_sealing_stealth_input() {
        let (wallet, address) = wallet();
        let expected_seal = wallet
            .stealth_public_key(&address, &public_nonce(1))
            .await
            .expect("the wallet owns the sealing input");
        let second_key = wallet
            .stealth_public_key(&address, &public_nonce(2))
            .await
            .expect("the wallet owns the second input");

        for main_signer in [MainSigner::None, MainSigner::Authorizer(expected_seal)] {
            let authorizer = wallet.stealth_authorizer(SignatureRequirements::stealth_seal(signers(&address, [1])));
            let unsigned_tx = Transaction::builder(Network::LocalNet, Epoch(1))
                .with_main_signer(main_signer)
                .build_unsigned();
            let tx = authorizer
                .sign_transaction(unsigned_tx)
                .await
                .expect("signing must succeed");

            assert!(tx.has_authorizer());
            assert!(tx.verify_all_signatures());
            assert_eq!(tx.signatures().len(), 1);
            assert!(tx.signers_iter().any(|k| k == &expected_seal));
            if let MainSigner::Authorizer(expected_main) = main_signer {
                assert_eq!(tx.main_signer(), Some(expected_main));
            }

            let multi_auth = wallet.stealth_authorizer(SignatureRequirements::stealth_seal(signers(&address, [1, 2])));
            let unsigned_multi = Transaction::builder(Network::LocalNet, Epoch(1))
                .with_main_signer(main_signer)
                .build_unsigned();
            let ext_secret = RistrettoSecretKey::random(&mut rand::rng());
            let ext_key = RistrettoPublicKey::from_secret_key(&ext_secret).to_byte_type();
            let msg = multi_auth
                .authorization_message(&unsigned_multi, &[ext_key])
                .await
                .expect("authorization message must succeed");
            let tx_multi = TransactionRequest::new()
                .with_transaction(unsigned_multi)
                .add_authorization(sign_authorization(&ext_secret, &msg))
                .build(&multi_auth)
                .await
                .expect("multi-input signing must succeed");

            assert!(tx_multi.verify_all_signatures());
            assert!(is_canonical_authorization_list(tx_multi.signatures()));
            assert_eq!(tx_multi.signatures().len(), 3);
            assert!(tx_multi.signers_iter().any(|k| k == &expected_seal));
            assert!(tx_multi.signers_iter().any(|k| k == &second_key));
            assert!(tx_multi.signers_iter().any(|k| k == &ext_key));
        }
    }
}
