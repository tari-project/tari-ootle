# Changelog

All notable changes to this project will be documented in this file.
See [standard-version](https://github.com/conventional-changelog/standard-version) for commit guidelines.

## [0.58.0](https://github.com/tari-project/tari-ootle/compare/v0.57.0...v0.58.0) (2026-12-29)

A hardening release. Leader skipping is read from the justify block's own chain, so validators
agree on the next proposer after a dummy block. Published templates have a cap on exports, and the
work of decoding a peer's block is bounded. The indexer syncs only from validator sets that a
verified checkpoint commits to, and the wallet counts only stealth outputs the account alone can
spend.

### ⚠️ Upgrade notes

- **Validators upgrade together.** Leader selection and template admission change on deployment
  with no activation epoch. Validators on different binaries can expect different proposers in the
  three blocks after a dummy block, and disagree on whether a template may be published. (#4418,
  #4425)
- **Operators:**
  - Each node recompiles its cached templates once, on first use, because the engine fingerprint
    covers the new export limits. Fees and execution are unchanged. (#4425)
  - When the validator set changes, an indexer pauses a shard group until it has a verified
    checkpoint that commits to the new set. If no committee member serves that checkpoint, check
    the epoch oracle configuration and resync from an empty data directory. (#4427)
- **Template authors:** publishing refuses a module with more than 16 mutable globals, more than
  64 exports, or an export name longer than 128 bytes. Templates already published keep loading.
  (#4425)
- **App and wallet developers:**
  - Stealth outputs with a condition root no longer count toward the balance, so a wallet holding
    them reports a lower balance after upgrading. An output with both a spend key and a condition
    root is spent only by naming it in `InputSelection::Specific`: a transfer that selects by
    amount rejects it in its `inputs`. `stealth_utxos.list` still reports such an output as
    `Unspent`, so a client that totals the list must check `auth`. A script-only output is listed
    as `Invalid`. The wallet database migrates automatically. (#4426)
  - A transaction that declares a validator fee pool as an input is refused at submission unless
    the pool's claim key signs it. (#4093)
  - Manifests refuse access rules nested deeper than 64 levels, and apply the transaction's
    instruction limits when parsed. (#4071)
  - `ootle-wasm` refuses to seal a transaction with an invalid authorization signature, and refuses
    an all-zero secret key. (#4257)
  - JSON memos are validated when deserialized, so a malformed `U256`, `SenderAddress` or
    `DestinationTagAndBytes` memo is rejected. (#4258)
  - Crates that embed the wallet SDK link `libsqlite3-sys` 0.40 through diesel 2.4. (#4381)
- **Wallet CLI users:** `accounts create` takes `--is-default`, `--default` or `-d`, and
  `transactions send` takes `--source-account-name`, `--account` or `-a`. The positional forms no
  longer parse. (#4405)

### Bug fixes

- **consensus:** the leader skip set is anchored on the last 3-chain below the justify block, so
  every node holding that block computes the same proposer and dummy block ids. (#4418)
- **consensus:** LocalAccept pledges the exact version a transaction locked, so a leader fee
  deposit into a locked fee pool no longer stops a shard group from producing blocks. (#4091)
- **consensus:** a block's transaction root is computed without building a tree, and a block with
  more than 2,048 commands is refused before its commands are converted. (#4430)
- **consensus:** quorum and timeout certificates with an oversized signer bitmap are refused on
  decode. (#3760)
- **engine:** instantiating a template keeps only the exports the engine uses, and publishing caps
  exports and mutable globals. (#4425)
- **mempool:** a transaction that declares a fee pool input without the signature of the pool's
  claim key is refused at submission, so a client cannot hold up a validator's fee claims. (#4093)
- **epoch_manager:** concurrent committee lookups on a cold cache no longer deadlock the epoch
  manager, and a committee with no members is an error rather than a zero quorum. (#4255, #3549)
- **state sync:** a stream that completes in the middle of a state version is rejected, and epoch
  checkpoints for the global shard are refused. (#3798, #3455)
- **state store:** clearing a transaction's leader fee takes effect, and the state tree iterator
  stays finished after its last item. (#3505, #3766)
- **validator_rollback:** rollback cleans up the block, foreign proposal and finalized transaction
  indexes, and `inspect` prints the real format version. (#3505)
- **networking:** peer sync wakes queued connections and bounds its retries, dial results reach the
  caller that started the dial, and messaging and substream events stay balanced when a connection
  closes. (#4379, #3494, #4384, #4385, #3526)
- **rpc:** the last payload of a stream is delivered when it arrives with the closing flag, pings
  are no longer refused for having no deadline, and a substate batch must account for every
  requested ID. (#3555, #3483, #3496)
- **rpc_macros:** `#[tari_rpc]` accepts path-qualified types and reports invalid `#[rpc]`
  attributes. (#3495)
- **base_node_client:** connection failures and gRPC status codes are returned instead of panicking
  or being replaced. (#4383)
- **indexer:** state is synced only from validator sets a verified checkpoint commits to. (#4427)
- **indexer:** a committed transaction no longer reports an earlier mempool rejection. (#4261)
- **indexer_client:** substate IDs are percent-encoded, and endpoints under a subpath work without
  a trailing slash. (#4256)
- **wallet:** balances and automatic input selection leave out stealth outputs with a condition
  root. (#4426)
- **wallet SDK:** input detection resolves live component versions and their resources, and omits
  spent substates. (#4090)
- **wallet storage:** a transaction with several locks on one vault finalizes instead of staying
  pending, and never rewinds a newer vault version. (#4079)
- **wallet crypto:** a stealth output with a malformed memo is recovered with its raw memo bytes
  instead of being skipped. (#4258)
- **walletd:** `CreateAccount` for an existing account declares that account as an input, and
  funding from the faucet reports `AccountCreatedOnChain` only for a new account. (#4089, #4262)
- **transaction:** auto-filled inputs include the substates that `CreateAccount` rules reference.
  (#4084)
- **ootle-rs:** `get_receipt_trusting` reports `TransactionRejected` with the reason when a pending
  transaction aborts. (#4380)
- **ootle-wasm:** signing again with the same key replaces the old signature, and odd-length hex is
  reported as `InvalidHex`. (#4257, #4382)
- **ootle_sdk_ffi_c:** an error message containing a NUL keeps its text. (#4259)
- **ootle_address:** addresses deserialize from bytes-only binary formats, with a length limit.
  (#4260)
- **template_macros:** templates can use module-local and `super::` types in public functions, and
  raw identifiers and destructured parameters produce valid ABI names. (#4082)
- **ledger:** the device app builds with the current Ledger builder image. (#4409)
- **web UIs:** WalletConnect pairing and events work in the wallet daemon UI, and the swarm UI shows
  stopped validators as stopped. (#4051, #4036)
- **dependencies:** `snow` 0.10.3 fixes a denial of service in the Noise handshake
  (RUSTSEC-2026-0626). Updates to `curve25519-dalek`, `serde_json`, `ark-crypto-primitives` and
  `webrtc` clear further advisories. (#4429, #4414, #4413, #4424)

## [0.57.0](https://github.com/tari-project/tari-ootle/compare/v0.56.0...v0.57.0) (2026-11-27)

A consensus and wallet hardening release. Timeout views advance on certificates rather than local
timeouts, so a committee resumes after a long loss of quorum. The engine charges for confidential
commitments it moves and stops walking component state on every auth hook vault read. Stealth
revealed amounts are committed at full `Amount` width. The wallet daemon, SDKs and web UIs get a
broad sweep of fixes.

### ⚠️ Upgrade notes

- **Validators upgrade together.** The engine and consensus changes below take effect on
  deployment with no activation epoch. Validators on different binaries reach different results
  for the same transaction, and an un-upgraded validator drops the new `TimeoutVote` message.
  (#3965, #4064, #4065, #3780, #4074, #3758)
- **App and wallet developers:**
  - Moving confidential commitments between containers (take, join, deposit, withdraw, recall and
    proofs) is charged per commitment, so operations on large confidential vaults cost more.
    (#4065)
  - A stealth transfer that repeats an input commitment, or whose output repeats an input, is
    rejected with `ResourceError::InvalidSpend`. A repeated output commitment is rejected with
    `InvalidConfidentialProof`. (#3780)
  - `tari_engine_types`: `commit_amount` commits at full `Amount` width and returns a
    `PedersenCommitment`. The `u64`-capped variant is `commit_range_provable_amount`, and
    `commit_amount_unchecked` is gone. (#3965)
  - SDK hosts: `ootle_sdk_core` carries revealed amounts (`StealthTransferIntent`,
    `StealthOutputSpec`, `DecodedSubstate::Vault`, `ResourceBalance`) as `U128 { hi, lo }`. The
    FFI ABI tag is `ootle-sdk-ffi-c/21`, and the golden vectors are regenerated. (#3965)
  - `ootle_ledger_common` holds `SignStreamState` and `TxDisplay`, and the Ledger app enforces
    exact segment lengths when it streams a `SignTransaction`. (#3823)
- **Wallet daemon operators:** `transaction_request_ttl` and `signing_request_ttl` take
  human-readable durations such as `"45m"`, like every other duration in the config. (#3690)

### Features

- **indexer web UI:** the sync shard map has a Bias mode showing whether traffic favours some
  shards. (#4001)
- **swarm web UI:** validators and indexers show sync progress. (#4075)

### Bug fixes

- **consensus:** timeout views come from certificates and the committee's timeout votes, and every
  member counts lean `TimeoutVote`s, so the committee times out a dead leader's view together.
  (#4074)
- **consensus:** timeout votes are capped per sender instead of by a lookahead from the current
  height, and NEWVIEW verification is rate-limited per sender, so committees resume after a long
  quorum loss. (#3758)
- **consensus:** a catch-up page's continuation cursor no longer raises the catch-up target. Only
  heights backed by a verified quorum certificate do. (#4066)
- **engine:** a resource auth hook's read of the acting component's vault is a set lookup, not an
  uncharged walk of both components' state. (#4064)
- **engine:** stealth transfer commitments are checked for duplicates on admission, before any
  execution is charged. (#3780)
- **engine:** stealth transfers and covenant balance claims commit revealed amounts above
  `u64::MAX` correctly, and the wallet verifier matches. (#3965)
- **validator_node:** transaction prewarming looks up each called component once, up to 32 per
  transaction. (#3809)
- **wallet SDK:** stealth transfers emit change for selected inputs, count a revealed fee input
  toward change, and authorize the badge proof around the whole transfer. (#3840, #3836, #3837)
- **wallet SDK:** revealed recipient outputs add optional account and vault wants, missing
  referenced vaults and duplicate stealth inputs are rejected, and a commit with no execution
  result is a parse error. (#3830, #3676, #3688)
- **wallet storage:** balances stay correct for several locks on one vault version, a finalized
  diff that leaves the revealed vault unchanged, burnt stealth UTXOs, and confidential outputs
  spent elsewhere. (#3849, #3842, #3304, #3983)
- **wallet:** batched substate fetches reject substates and proofs that were not requested. (#3805)
- **walletd:** stealth transfers clamp `max_fee` to at least 1, a transfer stops looking up
  destination vaults once it finds one, and the embedded web UI serves binary assets. (#3843,
  #3884, #3588)
- **wallet CLI:** `submit` no longer panics without fee instructions, `submit-manifest` keeps
  manifest blobs and adds no second `pay_fee`, and `auth request` prints the JWT. (#3685, #3870)
- **ootle-rs:** faucet builders keep the workspace account across `pay_fee` and allocate distinct
  workspace IDs, balances sum every vault of a resource, and transaction watches handle concurrent
  and repeated waits. (#3835, #3488, #3340, #3598)
- **walletd_client:** a non-2xx HTTP response surfaces as `RequestFailed` with its status. (#3292)
- **ootle_address:** decoding accepts only Bech32m checksums with canonical padding, so each
  address has one string form. (#3523, #3810)
- **common_types:** `SubstateType::ClaimedOutputTombstone` filters on the `tombstone_` prefix.
  (#3741)
- **indexer:** `GET /templates/watched` lists watched templates missing from the catalogue.
  (#3544)
- **app_utilities:** `-p key=val` keeps any `=` in the value, and `SeedPeer` displays in its
  parseable form. (#3501)
- **watcher:** `--unmanaged` and `--no-auto-register` each disable auto-registration, relative
  `vn_base_dir` paths resolve, exits forward their signature, and status channels stay open.
  (#3541, #3499, #3589)
- **validator_rollback:** preflight checks pruned values, and `convert` validates the audit's
  header and footer before writing output. (#3730, #3745)
- **bindings:** ConfidentialOutput and BucketId CBOR tags decode, `matchesTypeEnum` compares
  payloads structurally, `rejectReasonToString` covers every variant, and `OotleAddress` enforces
  the 64-byte destination tag limit. (#3979, #3909, #3903, #3901, #3985)
- **web UIs:** fixes to pagination, error handling, stale responses and display across the wallet
  daemon UI (#3384, #3722, #3729, #3902, #3905, #3906, #3908, #3910, #3913, #3914, #3917, #3918,
  #3922, #3923, #3925, #3926, #3928, #3929, #3931, #3932, #3935–#3961, #3963, #3968–#3970,
  #3976–#3978, #3981, #3982, #3987–#3992, #3994–#3998, #4000, #4002, #4063), the indexer UI (#3924, #3927,
  #3930, #3984, #4003–#4007, #4009, #4018, #4020, #4021, #4024, #4032, #4041), the validator
  node UI (#3915, #3916, #3919–#3921, #3933, #4011, #4012, #4015–#4017, #4019, #4025, #4054), the
  swarm UI (#4044, #4046, #4050), the db inspector UI (#4057) and shared helpers (#3713, #3904,
  #3907).
- **dev tools:** fixes to the swarm daemon, db inspector, transaction generator and submitter,
  traffic sim, tariswap bench, vn bench and value lookup generator. (#3315, #3503, #3540, #3546,
  #3551, #3563, #3564, #3571, #3583, #3586, #3587, #3590, #3591, #3594, #3599, #3728, #3882)

## [0.56.0](https://github.com/tari-project/tari-ootle/compare/v0.55.0...v0.56.0) (2026-11-23)

A hardening release. The engine refuses templates whose branch tables can trigger a Cranelift
miscompile on aarch64, a component's vaults can no longer be read from outside its scope, stealth
outputs with an unspendable key are rejected, and serde decoding of transactions and template
types is bounded the same way CBOR decoding already was.

### ⚠️ Upgrade notes

- **Validators and indexers upgrade together.** The engine changes below take effect on deployment
  with no activation epoch, so validators on different binaries reach different results for the
  same transaction. (#3773, #3726, #3866, #3710, #3716, #3818)
- **Operators:** each node recompiles every template once, on first use, because the
  compiled-module cache key now covers the branch-table limit. Fees and metering are unchanged.
  (#3898)
- **Template authors:** read-only vault operations (`GetBalance`, `GetResourceAddress`,
  `GetNonFungibleIds` and the like) now require the vault to be in the caller's scope or owned by
  the executing component, as writes already did. A resource auth hook may still read the vaults
  of the component whose action triggered it. (#3773)
- **App and wallet developers:**
  - A stealth output whose spend key is the identity point or a non-canonical encoding is
    rejected with `ResourceError::InvalidSpend`. (#3726)
  - Manifests: a 64-digit hex string made only of decimal digits now decodes as 32 bytes, not an
    integer, and `substate_id!(var)` encodes a `SubstateId`, as `substate_id!("...")` does. Both
    `substate_id!(var)` and `address!(var)` reject a variable that is not an address. (#3709,
    #3774)
  - Manifests reject a negated unsigned literal such as `-0u8`, and `fee_main()` rejects
    instructions a fee intent may not carry, such as `publish_template!`. (#3642)
  - `CreateAccount`, `SetComponentAccessRules` and `SetComponentOwnerRule` weigh every node of
    their owner and access rules, so instructions carrying large rules cost more. (#3818)
  - `TemplateMetadata::commit_hash` is an `Option<CommitHash>`, replacing `gix_hash::ObjectId`;
    the CBOR encoding is unchanged. (#3897)

### Features

- **template_lib:** `ResourceAddressAllocation`, `BucketId` and `ProofId` implement `Tagged`, as
  `ComponentAddressAllocation` does. (#3484)

### Bug fixes

- **engine:** templates with a `br_table` of more than 16,384 targets are refused before
  Cranelift compiles them, closing a sandbox escape on aarch64 validators and indexers
  (CVE-2026-115893). No built-in or published template comes near the cap. (#3898)
- **engine:** every vault operation checks component scope, so a static function, read-only frame
  or another component can no longer read a vault it does not own. (#3773)
- **engine_types:** stealth outputs with an unspendable spend key are rejected instead of locking
  their funds, and malformed output proofs fail before range-proof verification. (#3726)
- **engine:** freezing or unfreezing a burnt stealth UTXO is rejected with
  `ResourceRestricted`. (#3716)
- **engine_types:** confidential withdraws check revealed amounts and the balance proof encoding
  before range-proof verification, and a revealed amount above `u64::MAX` now balances. (#3710)
- **transaction:** instruction weight counts the nodes of owner and access rules in
  `CreateAccount` and `SetComponent*`, matching the instruction limit tracker. (#3818)
- **transaction:** the builder declares the on-chain UTXO inputs of a stealth transfer, leaving
  out UTXOs an earlier transfer in the same transaction outputs, and referenced substates skip
  the implicit TARI resource. (#3644)
- **transaction_manifest:** negated unsigned literals and disallowed `fee_main()` instructions are
  rejected; `cbor!` and `metadata!` accept byte literals. (#3642)
- **storage:** a transaction aborted locally drops the locks a foreign shard group's commit
  would otherwise leave in its pool record. (#3866)
- **serde:** transactions, blobs and template types cap sequence lengths and preallocation during
  serde decoding, matching their CBOR limits. (#3711, #3896, #3771)
- **engine_types:** JSON-to-CBOR conversion refuses input nested deeper than the 50 levels the
  engine accepts. (#3788)
- **template_lib_types:** `rule!` accepts nested `any_of`, `all_of` and `m_of_n`; `Amount` and
  `PrecisionAmount` CBOR decoding is hardened; `Metadata::from_str` rejects empty keys. (#3516,
  #3481)
- **template_macros:** `#[template_non_wasm]` runs the same validation as wasm templates, `impl`
  blocks may come before the component struct, and invalid receivers give a spanned error
  instead of a macro panic. (#3468)
- **template_lib:** `invoke_args!` accepts a trailing comma. (#3742)
- **template_metadata:** the `gix-hash` dependency is gone, which removes `heapless` 0.8.0 and
  RUSTSEC-2026-0574 to RUSTSEC-2026-0582; the borsh build works and `MetadataHash` derives
  `BorshDeserialize`. (#3897, #3498)
- **template_build:** tags and category are trimmed, lowercased and deduplicated. (#3497)
- **wallet:** an account is scanned for every stealth resource it receives in a transaction, not
  only the resources already associated with it. (#3888)
- **ootle_sdk_core:** stealth transfers declare the transfer resource as an input, always want the
  XTR fee vault, and send a single revealed output straight from the bucket. (#3500)
- **wallet_cli:** template address arguments, NFT mint outputs and WebRTC arguments parse
  correctly. (#3581)
- **bindings:** CBOR decoding renders non-fungible, UTXO and validator fee pool addresses as
  `nft_…`, `utxo_…` and `vnfp_…` strings. (#3911)
- **indexer:** a `state_scanning_interval` of zero no longer panics the state sync. (#3886)
- **ootle_address:** builds outside the workspace. (#3772)

## [0.55.0](https://github.com/tari-project/tari-ootle/compare/v0.54.0...v0.55.0) (2026-11-19)

Transactions move to schema V2, which binds every authorization to the whole authorizer set and
takes signature bytes out of the transaction id. Component access and owner rules can now be
changed by transaction instruction, under a rules updater fixed when the component is created.
Validators catch up in bounded pages instead of an unterminated block stream.

### ⚠️ Upgrade notes

- **Validators and indexers upgrade together.** The catch-up protocol changed (#3833), and the
  engine changes below switch at deployment with no activation epoch: validators on different
  binaries diverge on V2 transactions, the new rules instructions and template admission.
  (#3827, #3807, #3860)
- **Operators:** each node recompiles every template once, on first use, because the compiled-module
  cache key now includes the metering middleware version. Fees and metering are unchanged. (#3867)
- **App and wallet developers:**
  - Clients build V2 transactions. V2 changes the authorization message and the transaction id,
    and the mempool rejects a V2 authorization list that is not strictly ascending by key
    (`AuthorizationsNotCanonical`) or an authorization not over the full key set. V1 transactions
    are still accepted. Go, Python, FFI and wasm consumers move to the new co-sign signatures; the
    C FFI ABI tag is `ootle-sdk-ffi-c/20`. (#3827)
  - Ledger: an installed Ootle app rejects V2 authorizations until a rebuilt app is released.
    (#3827)
  - `WalletNetworkInterface::get_substate_versions` is a new required method, and
    `IndexerRestApiNetworkInterfaceError` gains `UnrequestedSubstateVersion`. (#3829)
- **walletd users:**
  - `keys.create`, `keys.list` and `keys.set_active` are removed; account and view keys come with
    their account (`accounts.create` / `accounts.list`), and `keys.import` stays. Account key
    indices are allocated from the accounts table, so `accounts.create` with a `key_index` already
    in use returns an "already exists" error. (#3864)
  - The `validators:*` permission becomes `vn_fees:read[:<claim_pk>]` and
    `vn_fees:claim[:<claim_pk>]`, scoped by claim key. The old `validators:*` strings are still
    parsed for this release. (#3796)
  - Submitting `SetComponentAccessRules` or `SetComponentOwnerRule` directly requires `admin`.
    (#3831)
- **Template authors:** a component built with `tari_template_lib` 0.42.0 defaults to
  `RulesUpdater::Locked`, so `ComponentManager::set_access_rules` and `set_owner_rule` refuse it
  unless the template sets `ComponentBuilder::with_rules_updater`. Components and templates
  created before this release behave as `TemplateManaged`, as before. (#3807)

### Features

- **engine:** `SetComponentAccessRules` and `SetComponentOwnerRule` replace a component's method
  access rules or owner rule, as permitted by its `rules_updater` (`Locked`, `TemplateManaged`,
  `Owner` or `AccessRule`), with `set_access_rules!` / `set_owner_rule!` manifest macros. (#3807)
- **engine:** template admission rules run only when a template is published, so a tightened rule
  never retires a template that is already published. (#3860)
- **transaction:** schema V2 binds each authorization to the authorizer set, so a sealer can no
  longer reorder, duplicate or pad co-signatures to mint a new transaction id. (#3827)
- **consensus:** a catch-up request is answered by one page of at most 3 MiB that says where the
  next page starts, so a catching-up validator no longer waits on stall re-requests or opens
  duplicate streams. (#3833)
- **indexer:** `POST /substates/versions` returns the live versions of up to 20 substates in one
  call, unproven, for wallets that only need versions to pin inputs. (#3829)
- **walletd:** signing requests, transaction requests and dry runs list component rules changes
  and show a warning before signing. (#3831)

### Bug fixes

- **networking:** nodes dial a peer's identify listen addresses only within the connection's
  scope, which ends the indexers' `Unexpected peer ID` dial failures through validators' loopback
  and Docker bridge addresses. (#3855)
- **engine:** the compiled-module cache is keyed on the metering middleware version, so a
  middleware patch cannot leave warm-cache nodes metering differently from fresh ones. (#3867)
- **engine:** a template whose `TemplateDef` has duplicate function names or colliding dispatch
  identifiers is rejected at publish. (#3841)
- **engine:** method access rules naming a static function or migration are rejected. (#3862)
- **consensus:** foreign proposals naming the local shard group are rejected. (#3779)
- **state store:** a substate's head is its highest committed version whatever order a batch lists
  its transitions in, so a validator that state-synced a version streamed out of order no longer
  resolves an unversioned input to a down version. (#3820)
- **consensus:** fee-pool withdrawals keep their `Output` lock across several withdrawals in one
  block, and versioned lock conflicts are deferred. (#3632)
- **consensus:** catch-up parks blocks behind a parked justify block instead of dropping them, and
  a restarted pacemaker keeps its timeout backoff. (#3826, #3794, #3858)
- **walletd:** a stealth transfer submits the inputs its dry run priced, manifest narrowing keeps
  `ValidatorFeePool` inputs write-declared, and burn-claim retries honour their budgets.
  (#3832, #3638, #3342)
- **wallet:** dependent-substate resolution includes `ValidatorFeePool` inputs and the TARI token,
  and stealth transfers declare badge inputs read-only. (#3634, #3666)
- **wallet:** an unconfirmed stealth output relocked for spend is confirmed when its transaction
  mints it on chain unspent, instead of being deleted from the wallet. (#3851)
- **transaction:** `call_args!` accepts `Blob(idx)` and `Workspace(id, offset)`. (#3732)
- **config:** `-p` and `TARI_*` overrides win over network-scoped preset tables. (#3861)
- **indexer:** networking and libp2p log to `network.log` and `libp2p.log`, and the esmeralda scan
  starts at block 1024283. (#3859)
- **deps:** `libz-sys` 1.1.33 fixes RUSTSEC-2026-0544, and the unmaintained `chrono` and
  `humantime` dependencies are removed. (#3856)

## [0.54.0](https://github.com/tari-project/tari-ootle/compare/v0.53.5...v0.54.0) (2026-11-17)

Components can no longer change their template in place. To change a component's code, deploy the
new template as a new component and move the state across.

### ⚠️ Upgrade notes

- **Validators and indexers upgrade together.** Validators reject any transaction containing
  `UpdateComponentTemplate`, in mempool validation and in the engine, with no activation epoch.
  (#3824)
- **Template authors:** `ComponentBuilder::with_upgrade_rule` is removed from `tari_template_lib`
  0.41.0, and a template that calls it no longer compiles; remove the call. Deployed templates run
  unchanged. (#3824)
- **App and wallet developers:** `TransactionBuilder::update_component_template` and
  `update_component_template_address_with_migrate` are removed. A transaction carrying the
  instruction is rejected with `ComponentTemplateUpdateNotSupported`. (#3824)

### Features

- **engine:** `UpdateComponentTemplate` is rejected, so a component's template never changes after
  creation. (#3824)

## [0.53.5](https://github.com/tari-project/tari-ootle/compare/v0.53.4...v0.53.5) (2026-11-16)

Indexers verify a transaction result from one validator with a proof instead of polling several,
and follow validator set changes from the validators' config. The configured oracle can schedule
validator exits, and catch-up and multi-shard consensus fixes land.

### ⚠️ Upgrade notes

- **Validators and indexers upgrade together.** The catch-up, multi-shard evidence and guest export
  changes alter which blocks and templates are accepted, with no activation epoch. (#3660, #3662,
  #3702)
- **Operators:** every validator must run this release before a configured validator entry sets
  `exit_epoch`; older binaries ignore it. (#3782)
- **Indexer operators:** `indexer.follow_validator_oracle_config` defaults to `true`, so the indexer
  adopts validator set changes the validators serve. Set it to `false` to keep only the config
  shipped with the release. (#3783)
- **Indexer operators:** an abort finalized before the validators upgraded shows as pending until
  its bookkeeping is pruned (6 epochs by default). (#3801)

### Features

- **indexer:** a transaction result comes from one validator and is checked against a proof: a
  commit against its receipt, an abort against the block's transaction merkle root. A verified
  result is cached. (#3801)
- **validator_node:** validators store an inclusion proof for each aborted transaction and serve it
  with `GetTransactionResult`. (#3789, #3803)
- **indexer:** indexers fetch the configured epoch oracle config from validators at startup and each
  epoch (new validator RPC `get_epoch_oracle_config`), and adopt it once two validators agree and it
  matches the epochs already processed. (#3783)
- **epoch_oracles:** a configured validator entry can set `exit_epoch`, the first epoch it is no
  longer active. (#3782)

### Bug fixes

- **consensus:** a catch-up block at or below the last voted height reports `AlreadyVotedAtHeight`
  and never triggers a leader timeout, a catch-up batch ends on a complete height across forks, and
  a stalled catch-up re-requests the rest of its range. (#3660)
- **consensus:** a shard group involved only through a dynamic output records its own evidence, an
  output-only shard group ignores foreign `LocalPrepare`, and a fee-intent-only commit propagates.
  (#3662)
- **engine:** a template that exports a name starting with `__tari_global_` is rejected when it
  loads. (#3702)
- **deps:** `quinn-proto` 0.11.19 and `quinn-udp` 0.5.16 (RUSTSEC-2026-0523, 0524, 0538), and
  `webauthn-rs` 0.5.5 (GHSA-22w3-693w-x895). (#3787, #3800)

## [0.53.4](https://github.com/tari-project/tari-ootle/compare/v0.53.3...v0.53.4) (2026-11-13)

A transaction may persist at most 1,000 substates, minted non-fungibles included. Consensus checks
foreign evidence, `min_epoch` and vote windows more tightly, and the wallet daemon closes several
session and WebRTC authorization gaps.

### ⚠️ Upgrade notes

- **Validators and indexers upgrade together.** The engine limit and scope check, foreign evidence
  range check, `min_epoch` enforcement and block execution point accounting change which
  transactions and blocks are accepted, with no activation epoch. (#3767, #3701, #3764, #3704,
  #3522)
- **Template authors and app developers:** a transaction whose main or fee intent persists more than
  1,000 substates is rejected with `SubstateOutputsExceeded`. Every new or written substate counts,
  including each minted non-fungible, so split large mints across transactions. (#3767)
- **Template authors:** reading another component's template address requires that component to be
  in the call's scope, as reading its state already did. (#3701)
- **Wallet daemon clients:**
  - `auth.list_sessions` and `auth.revoke` require an interactive admin session, and `auth.revoke`
    returns not found for an unknown or expired session. (#3651)
  - `webrtc.start` rejects delegated tokens. The WebRTC data channel always uses the session's scoped
    token and rejects `auth.*`, `webauthn.*` and `webrtc.*` methods. (#3651, #3763)
  - `nfts.transfer` rejects an empty or duplicated NFT list. (#3297)
- **SDK hosts:** `ootle_sdk_core` byte and key types parse only lowercase hex. (#3738)

### Features

- **template_lib_types:** `ResourceAddress`, `VaultId` and `ClaimedOutputTombstoneAddress` gain
  `from_array`. (#3757)
- **docs:** a fungible token (ERC-20) guide with a tested `FungibleToken` template, and guides for
  running, networking and operating a validator node. (#3756)

### Bug fixes

- **engine:** a main or fee intent is held to `max_substate_outputs` across every substate it
  persists, and `GetTemplateAddress` on another component checks the call scope. (#3767, #3701)
- **consensus:** foreign evidence naming a substate outside the foreign shard group is rejected, and
  an input this shard group pledged resolves to its own pledge. (#3764)
- **consensus:** a transaction is never pinned or committed in a block before its `min_epoch`, and a
  transaction whose validity window is too far ahead is rejected as the sender's fault. (#3704,
  #3667)
- **consensus:** proposer and validators charge block execution points from the same derived
  execution. (#3522)
- **consensus:** votes are kept after a quorum forms so a later conflicting vote is caught as
  equivocation, and wrong-epoch or out-of-window votes are dropped before any signature check.
  (#3706)
- **consensus:** a forced beat survives a block timer tick, the pacemaker runs inside the worker
  loop, a validator rotating out drains and ends its last epoch, stale `EpochChanged` events are
  ignored, and catch-up requests its final batch. (#3727, #3754, #3675, #3527)
- **epoch_manager:** committee counts stay fixed once an epoch is committed, and a pending
  activation clears when the validator exits or is deactivated. (#3459)
- **epoch_oracles:** the configured oracle persists an epoch only after its events are consumed,
  rejects global-shard or never-activating validators, and the base layer oracle forgets an orphaned
  epoch hash after a reorg. (#3548, #3522)
- **indexer:** a substate value whose type differs from its id, or a batch with unrequested,
  duplicate or `DoesNotExist` entries, disqualifies the answering validator, and cached substates
  are served when proof verification is off. (#3456, #3522)
- **validator_node:** `get_committed_block_proof` shares the state sync read permits and response
  budget, the RPC server ends open sessions at shutdown, and identity files are written atomically
  with their public key checked against the secret key. (#3668, #3755, #3565)
- **state_store_rocksdb:** a write transaction pins the pending state generation on its first read,
  and versioned substate ids encode their full 64-bit version. (#3734, #3750)
- **tari_bor:** serde decoding of `Value` enforces the 64-level depth limit, enums and indefinite
  maps and arrays decode at their boundaries, and JSON numbers outside the CBOR range are rejected.
  (#3707, #3761)
- **wallet:** a stealth transfer that falls back to separate fee and transfer statements releases its
  first input lock, and fee swaps and badges declare the account and vaults they touch. (#3296)
- **ootle_sdk_core:** sealing a stealth transfer sets the main signer before signing, and account
  balances count each vault once. (#3738)
- **walletd:** validator fee handlers enforce account scopes, `substates.get` returns the latest
  network version, and WebRTC sessions forward to the bound address and close their peer
  connection. (#3297, #3751, #3763)

## [0.53.3](https://github.com/tari-project/tari-ootle/compare/v0.53.2...v0.53.3) (2026-11-11)

Rust clients read fee receipts from JSON again.

### ⚠️ Upgrade notes

- **App and SDK developers:** do not use 0.53.2 crates to read receipts over JSON-RPC; upgrade to
  0.53.3. Validators and indexers on 0.53.2 are unaffected. (#3712)

### Bug fixes

- **engine_types:** `FeeBreakdown` decoding keeps rows in wire order and rejects only repeated
  sources, so wallet daemon responses no longer fail with "FeeBreakdown sources are repeated or out
  of ascending order". (#3712)

## [0.53.2](https://github.com/tari-project/tari-ootle/compare/v0.53.1...v0.53.2) (2026-11-11)

Engine metering and confidential validation tighten, the wallet daemon defaults to MainNet, and
wallet UTXO recovery no longer misattributes or stalls on outputs.

### ⚠️ Upgrade notes

- **Validators upgrade together.** Workspace argument metering, confidential withdraw admission,
  commitment uniqueness and freeze event metadata change execution results with no activation epoch.
  (#3661, #3683, #3646, #3533)
- **Wallet daemon operators:** `--network` now defaults to `mainnet`. Pass `--network esmeralda` or
  set `TARI_NETWORK=esmeralda` to stay on testnet. (#3694)
- **Template authors:** `ProofAccess` is no longer `Clone`, since dropping a clone deauthorized the
  proof while the original guard was still in scope. (#3533)
- **App and SDK developers:** a transaction that passes workspace values as arguments costs more
  native execution points, so re-estimate its fee. (#3661)

### Features

- **walletd-ui:** transfers default to spending confidential funds first. (#3699)

### Bug fixes

- **engine:** resolving a workspace argument is charged per item, a return value's item scan is
  bounded by the remaining compute, and call info is encoded once and stops at the size limit.
  (#3661)
- **engine:** a confidential withdraw's input count is capped at 1000 when decoded, and the withdraw
  is admitted before vault reads, auth hooks or view-key decompression. (#3683)
- **engine:** a confidential or stealth statement or withdraw whose output or change commitment
  repeats an input, sibling output or held commitment is rejected. (#3646)
- **engine:** a resource address placed directly on the workspace resolves, including tuple
  elements. (#3674)
- **template_abi:** a truncated argument length prefix panics instead of silently ending the argument
  list, and the packed-size calculation checks for overflow. (#3689)
- **template_lib:** `VaultFreezeFlags` iterates and displays every set flag, setting a component's
  address twice is caught, and `ResourceAddressAllocation` is `Tagged`. (#3533)
- **engine_types:** a decoded `FeeBreakdown` must list its fee sources in canonical order, so a
  receipt hashes the same whatever order the wire gave, and component access rules naming a method
  twice fail to decode. (#3684)
- **engine_types:** a template binary with two `tari_tdef` sections is rejected by the indexer and
  walletd as it is by the engine. (#3659)
- **wallet:** UTXO recovery checks an output against every candidate account and acknowledges only
  the work it looked up, and only a spend of an output it returned discards a lookup, so recovery no
  longer stalls during a busy sync. (#3672, #3693)
- **walletd:** the startup log links the web UI at its WebAuthn origin, and `authentication=none`
  prints a warning banner. (#3692)
- **indexer:** the web UI shows fees in TARI. (#3695)

## [0.53.1](https://github.com/tari-project/tari-ootle/compare/v0.53.0...v0.53.1) (2026-11-10)

Validators keep six epochs of history instead of one, so peers further behind can still sync from
them, and engine and manifest fixes land.

### ⚠️ Upgrade notes

- **Validators upgrade together.** The engine fix changes the outcome of a transaction that drops a
  proof and later drains the workspace's proofs, and takes effect with no activation epoch. (#3514)
- **Operators:** block, certificate and foreign proposal storage grows with the default
  `epoch_history_length` of 6 (about 2 hours). Set `validator_node.epoch_history_length`,
  `down_proof_history_length` or `state_history_length` to change a window. (#3678)

### Features

- **validator_node:** epoch history defaults to 6 epochs, and the epoch, down proof and state
  history lengths are configurable; an epoch history below 1 is raised to 1 with a warning. (#3678)

### Bug fixes

- **engine:** a dropped proof leaves the workspace, so a later `drop_all_proofs!`, drop-all or fee
  checkpoint no longer fails with `ProofNotInScope`. Consuming an address allocation keeps the
  others in order, and an unpaid fee-intent commit reports its own charges. (#3514)
- **transaction_manifest:** every intent counts toward the 10,000 instruction cap, workspace macros
  resolve global inputs, `blob!` checks the blob exists, overflowing integer literals are rejected
  when parsed, and a digit-only hex string parses as bytes. (#3462)

## [0.53.0](https://github.com/tari-project/tari-ootle/compare/v0.52.0...v0.53.0) (2026-11-10)

Template definitions now tag `tari_template_lib` types as `Type::WellKnown`, checked at build time,
and a fresh network starts consensus at its birthday epoch without operators agreeing on a start
epoch.

### ⚠️ Upgrade notes

- **Validators, indexers, wallets and SDKs upgrade together.** A decoder without `Type::WellKnown`
  (CBOR variant 17) cannot read the definition of a template built with `tari_template_lib` 0.40.
  That covers walletd, the indexer and ootle-go/py/ts before this release. (#3657)
- **Template authors:** deployed templates are unaffected. A rebuilt template whose signature uses a
  type of its own, imported from another module or crate, under a well-known name (e.g. `Bucket`)
  fails to build until that type is renamed; a type defined in the template module is fine. (#3657)
- **Template authors:** upgrading a component's template is rejected if its access rules name a
  method the new template lacks; keep a stub method or reset the rules before upgrading. Reading
  another component's state requires that component to be in the call's scope. (#3658)
- **App and SDK developers:**
  - `Type` gains the `WellKnown(WellKnownType)` variant, so an exhaustive `match` needs a new arm,
    and the TS bindings add `WellKnownType`. (#3657)
  - The FFI's stealth outputs statement rejects an uppercase `revealed_receiver_hex` with a
    `PARSE` error. (#3485)
  - In the wallet SDK, `CommittableStore::commit` and `rollback` take `self`. (#3653)

### Features

- **template_abi:** the 21 library types (addresses, `Amount`, `Bucket`, `Proof`, access rules,
  `SpendContext` and others) are named by tag, and the template macro checks each tagged path
  resolves to the real type. The VN, indexer and walletd template views show the tag. (#3657)
- **consensus:** a node with no consensus state opens genesis at the birthday epoch and walks to the
  oracle's epoch, so validators that start after their activation epoch still start the network.
  (#3654)
- **wallet:** `tari_ootle_wallet_sdk_services` is published to crates.io. (#3655)

### Bug fixes

- **p2p:** QC and TC signature lists, foreign proposal shard groups and checkpoint shard summaries
  are length-capped on decode, and transaction gossip frames with trailing bytes are rejected.
  (#3471)
- **consensus:** the proposer and replicas derive every transaction command through one
  `CommandSequencer`, closing six places where they disagreed (fee-intent commits, leader fee,
  exhaust burn source, LocalAccept epoch, foreign pledge checks, LocalOnly pinning). (#3629)
- **consensus:** pool repair re-sequences a transaction this node finalized as aborted instead of
  skipping it. (#3669)
- **consensus:** a timeout certificate never justifies the zero block. (#3534)
- **engine:** a zero-amount fee payment from a bucket is rejected, and the Ristretto, scalar and
  hash intrinsics reject the wrong number of arguments. (#3543)
- **engine:** a frame can read only the state of components in its scope, an unminted resource
  attached to component state returns to the caller as owned, and an allocated address already
  referenced can be materialized. (#3658)
- **sidechain:** every QC in a commit proof must share the header's epoch and step down one height
  at a time, and the proof must reach the header's height. (#3469, #3525)
- **tari_bor:** serde decoding rejects trailing bytes and accepts indefinite-length strings and
  byte strings, and `IndexMap` decoding rejects duplicate keys. (#3480)
- **template_abi:** encoding a template definition for WASM embedding errors instead of truncating
  a length past `u32`. (#3485)
- **types:** `NonFungibleId::String("")` is rejected by every decoder, and `NonFungibleAddress`
  parsing keeps its specific error. (#3558)
- **types:** `PrecisionAmount` decodes CBOR integers outside the 64-bit range, and template
  addresses and substate ids parse only in canonical `<prefix>_<body>` form. (#3521)
- **wallet:** the stealth scan reports outputs it already holds, and no longer warns of an
  uncommitted transaction or deadlocks on its probe. (#3639, #3652)
- **wallet:** locking stealth outputs checks the lock exists and every output is spendable before
  changing any row, and the non-fungible substate filter and vault version encoding are fixed.
  (#3645)
- **walletd:** with `indexer_trust` set to verify, the epoch stamped on signed transactions and the
  shard layout used to price inputs come from the verified validator set. (#3229)

## [0.52.0](https://github.com/tari-project/tari-ootle/compare/v0.51.0...v0.52.0) (2026-11-09)

An L1 burn claim now yields a bucket of revealed TARI, so a burn can no longer be made unclaimable
by occupying its UTXO address, and consensus certificate and command list checks tighten.

### ⚠️ Upgrade notes

- **Validators, indexers and wallets upgrade together.** A claim transaction built by a 0.51 wallet
  fails on the upgraded network, and the engine change takes effect with no activation epoch. No
  reset. (#3633)
- **`ClaimBurn` returns a bucket of `claim.value` revealed TARI** and no longer creates a stealth
  UTXO at the burn commitment. The transaction must move the bucket on: the standard claim passes it
  as the revealed input of a stealth transfer to the account. A claim that leaves the bucket in the
  workspace is rejected. (#3633)
- **App and SDK developers:**
  - `Instruction::ClaimBurn` drops `output_data`, and `ClaimBurnOutputData` is removed;
    `TransactionBuilder::claim_burn` takes only the proof.
  - In `ootle-rs`, `ClaimBurn::new(provider, claim_proof, max_epoch)` drops `encrypted_data`.
  - `BurnClaimKeyProvider` keeps only `derive_burn_claim_secret`.
  - The TS bindings change to match. (#3633)

### Bug fixes

- **engine:** the party that makes an L1 burn can no longer block its claim by creating or
  spending a UTXO at the burn commitment. (#3633)
- **consensus:** a certificate justifies the zero block only in the canonical genesis shape, and a
  stored foreign proposal's command list must be in block form, so it is the same whichever peer
  relayed it. (#3470, #3626)
- **consensus:** a failed in-place substate update leaves no orphan `Down` change, and version
  overflow in the change log is an error instead of a panic. (#3472)

## [0.51.0](https://github.com/tari-project/tari-ootle/compare/v0.50.1...v0.51.0) (2026-11-09)

Validators can restore their node identity from a seed phrase and must name a wallet key to claim
fees. Consensus commits a block only with the change set it executed, `Amount` drops its
negative-value helpers, and engine, state tree, storage, state sync, indexer and wallet checks
tighten.

### ⚠️ Upgrade notes

- **Validators need a nonzero `validator_node.fee_claim_public_key`** to start: set it to a wallet
  account public key. A validator left on the default key fails at startup with a config error.
  (#3386)
- **The whole fleet upgrades together**: engine, fee breakdown, transaction weight and state tree
  changes take effect with no activation epoch. (#3451, #3482, #3486, #3510, #3513, #3537, #3584,
  #3613, #3616)
- **`Amount::is_negative`, `non_negative_checked` and `negative_checked` are removed** from
  `tari_template_lib_types` 0.38 (`tari_template_lib` 0.39); `Amount` is unsigned, so drop the
  calls. The wallet crypto and SDK crates drop their `NegativeAmount` error variants. Templates
  pinned to `tari_template_lib` 0.38 keep building and need no change. (#3623)
- **No reset**: data directories are kept, and the validator database migrates on first start.
  (#3519)
- **Every MainNet node runs the same epoch oracle validator set**, either the bundled one or one
  configured with `epoch_oracle.configured`. Nodes on different sets compute different state roots.
  (#3603)
- **walletd:** `nfts.list` also needs `accounts:read` for the queried account, and an API key can
  no longer be granted `signing_requests:approve`. (#3473, #3545)
- **A transaction with `min_epoch` above `max_epoch` is rejected** as invalid rather than held
  until its window opens. (#3475)

### Features

- **validator_node:** `--seed-words`, `--seed-words-file` and `--seed-passphrase` derive the node
  identity from a 24-word seed phrase, and `generate-identity` writes new recovery words to an
  owner-only backup file. (#3386)
- **epoch-oracle:** MainNet's validator set is configurable, and the bundled set holds seven
  validators. (#3603)

### Bug fixes

- **consensus:** a replica commits a block only with the change set it saved for it, executing
  blocks at heights it already voted on and catch-up blocks below its last vote; a block it holds
  no change set for sends it to sync. (#3301, #3519)
- **consensus:** the next epoch's genesis block is committed at the epoch change, and messages
  buffered at an epoch boundary are kept. (#3334)
- **consensus:** a proposal's attached foreign proposals must match the ones its block commits to,
  and replicas accept an epoch-end abort only for a transaction not yet ready for LocalAccept.
  (#3359, #3615)
- **consensus:** a later local-only validator fee claim can lock a fee pool while an earlier
  withdrawal is pending, and lock conflicts clear when the blocking transaction or proposal is
  removed. (#3226, #3332)
- **engine:** `get_template_address` works on the component whose method is running, and a
  `ResourceContainer` operation that fails leaves the container unchanged; it also refuses locked
  funds and duplicate tokens or commitments. (#3348, #3513, #3518)
- **engine:** a mask-proof stealth UTXO burn needs the UTXO's spend key signature, a resource auth
  hook receives the acting component's state as data only, allocating an address of an existing
  component fails early, and a template name's length is checked at load. (#3482, #3584, #3613,
  #3616)
- **engine_types:** a fee breakdown omits zero charges, and object id, indexed value path, event
  topic and ElGamal identity checks are fixed. (#3451, #3559)
- **transaction:** every stealth spend-script template function call is charged the invocation
  weight floor, merging builders keeps their named workspace keys, an envelope with trailing bytes
  is rejected, and weight math saturates. (#3486, #3537)
- **storage:** an output lock or pledge no longer satisfies an input requirement, and a duplicate
  parked block keeps the first record's missing transactions. (#3357, #3466, #3520)
- **state sync:** a version proof is accepted only at the version the stream last wrote, and must
  follow the proof schedule. (#3507)
- **state_tree:** a substate created and destroyed in one state version leaves no leaf whatever
  order the transitions arrive in, duplicate transitions are rejected, and an empty shard with a
  nonzero transition accumulator is committed as a leaf, so an exclusion proof cannot pair it with
  a forged accumulator. (#3316, #3510)
- **state_store_rocksdb:** range queries, rewinds and tree truncation include keys at the maximum
  version. (#3478)
- **jellyfish:** CBOR decoding rejects malformed nibble paths, out-of-range nibbles, bad child
  counts and duplicate child keys. (#3512)
- **networking:** gossip message ids include the author, so a copy from one peer cannot suppress
  another's; message streams keep event order, and consensus gossip with trailing bytes is
  rejected. (#3506, #3509, #3573)
- **validator_node:** when a service fails, the node shuts its other services down cleanly before
  exiting. (#3573)
- **indexer:** every commit proof the indexer caches and serves has its QC chain validated.
  (#3614)
- **wallet:** a transaction can be submitted with several wallet locks, duplicate stealth input
  commitments and zero balance proof signatures are rejected, UTXO streams record indexer health,
  and a UTXO page cursor that does not advance is refused. (#3218, #3580, #3601)
- **ootle-rs:** the local key provider refuses unbalanced revealed-only transfers and burn claims.
  (#3531)
- **walletd:** WebRTC JSON-RPC requests reach `/json_rpc`, and refresh tokens are bounded.
  (#3593)
- **wallet storage:** opening a database no longer panics on bare paths, and moving a database
  removes the destination's stale SQLite sidecar files. (#3538, #3596)
- **ledger:** signing sequences include the transaction nonce. (#3577)
- **template_macros:** explicit `#[cbor(n(..))]` indices are detected, and singleton, nested and
  unit tuples in signatures compile and are described correctly. (#3576)
- **ootle_wasm:** address parsing and stealth `revealed_receiver` reject non-canonical public keys.
  (#3487)
- **wallet_cli:** IPv6 daemon addresses work. (#3542)
- **template_abi:** a template rebuilt against 0.23.1 frees engine call results with the layout
  they were allocated with. (#3557)
- Broadcast channel listeners in the validator, indexer and walletd handle lagged and closed
  channels. (#3341, #3554)

## [0.50.1](https://github.com/tari-project/tari-ootle/compare/v0.50.0...v0.50.1) (2026-11-07)

Ships the macOS arm64 binaries and FFI library that 0.50.0 could not build, plus engine and
validator-registration fixes.

### ⚠️ Upgrade notes

- **Validators and indexers run 0.50.1 before Esmeralda epoch 12951**, when protocol V1 activates;
  the 0.50.0 notes apply unchanged. The engine changes in #3309 take effect with no activation
  epoch, so the fleet upgrades together. (#3309)

### Bug fixes

- **build:** macOS arm64 binaries and FFI libraries build on the `macos-15` runner. (#3443)
- **engine:** spend-script bound arguments may name substates in the transaction's base scope,
  read-only and own-component frames cannot re-enter resource hooks or spend scripts, and stealth
  transfers and vault fee payments check write access first. (#3309)
- **storage_sqlite:** deactivating a re-registered validator keeps its earlier exit epochs, and
  registrations in the same epoch are ordered by id. (#3338)

## [0.50.0](https://github.com/tari-project/tari-ootle/compare/v0.49.2...v0.50.0) (2026-11-06)

Esmeralda moves to protocol V1 without a reset: from epoch 12951, substate hashes commit to each
value's CBOR encoding. Engine metering, call resolution and state validation tighten, validators
gain vote power and weighted leader rotation, and a validator syncs its committee's state before it
activates.

### ⚠️ Upgrade notes

- **Validators and indexers run 0.50.0 before Esmeralda epoch 12951** (L1 height 1,036,080, early
  on 2026-11-08 UTC at recent block times), when protocol V1 activates. A node upgraded in time keeps its data
  directory, and walletd migrates its database on first start. A node still on 0.49 at that epoch
  forks off, and 0.50.0 refuses to start it on that data: delete its data directory and resync.
  (#3327)
- **The whole fleet upgrades together**: metering, call resolution and state validation change
  with no activation epoch. (#3213, #3219, #3228, #3261, #3262, #3267, #3268, #3273, #3282, #3328,
  #3345, #3351, #3381, #3394)
- **Template authors rebuild and republish against `tari_template_lib` 0.38.** Template
  definitions move to V2, which records how each function is called, and a template built against an
  earlier `tari_template_lib` fails to load. walletd drops authored templates stored in the old
  layout. (#3281, #3398)
- **`CallFunction` reaches only static functions and `CallMethod` only methods**, failing with
  `MethodCalledAsFunction` or `FunctionCalledAsMethod`. (#3273)
- **A vault lives in one component's state**: placing a vault another component holds fails with
  `VaultAlreadyOwned`. (#3262)
- **Stored access rules reject an empty `any_of` or `all_of`**; use `deny_all` for a rule that
  always denies. (#3323)
- **Account `approve` is compare-and-set**: `approve(spender_badge, resource, expected_current,
  amount)` writes only if the live allowance is `expected_current`, which the new `approval` getter
  reads. (#3365)
- **Template wasm takes one active element segment**, and `table.init`, `table.set`, `table.grow`,
  `table.fill` and `table.copy` are refused at compile. (#3328)
- **A shard group loads at most 4 MiB of inputs for one transaction and 16 MiB for a block**: a
  transaction over the first cap aborts with `InputLoadTooLarge`, and a leader defers one that would
  take its block over the second. (#3381)
- **Fee instructions must be able to pay**: a fee intent without a fee-paying instruction is
  rejected, and `PublishTemplate` and `UpdateComponentTemplate` are refused there. (#3228)
- **Fees rise for call arguments**: every literal and blob argument is metered as it is decoded,
  and a template table slot costs 24 points. (#3213, #3261, #3328)
- **ootle-rs trusts the indexer by default**; pass `IndexerTrust::Verify` to keep verifying
  receipts and substate reads. (#3369)
- **Host SDKs**: ootle-go, ootle-py and ootle.ts must decode the V2 template definition layout,
  the only one the engine loads, and the `InputLoadTooLarge` abort reason. (#3281, #3381, #3398)

### Features

- **Committee presync**: a validator scheduled to activate syncs its shard group's state before its
  activation epoch. (#3324)
- **Weighted consensus**: validator vote power comes from the epoch oracle (configured `power`,
  default 1, at most 65,536 in total), and leaders rotate by smooth weighted round robin. (#3272,
  #3329)
- **walletd upgrade warnings**: dry runs list the upgradable components a transaction calls, and the
  signing view shows the component upgrades it makes. (#3263, #3271)
- **`ConfidentialResourceBuilder::update_metadata`**, matching the other resource builders. (#3354)
- **MainNet settings ship in the binary**: the epoch oracle settings, a 100% fee burn at genesis,
  the genesis council key, and the indexers walletd and ootle-rs use by default. (#3269, #3322,
  #3374, #3383)

### Bug fixes

- **consensus:** a multishard transaction that aborts on a lock conflict releases its locks, and
  every shard group runs it under the transaction's pinned epoch. (#3282, #3267)
- **consensus:** `LastExecuted` never rewinds, and pending executions are reused only on their own
  chain. (#3268)
- **consensus:** proposal certificates are held to their block's shard group, QCs bind their shard
  group, `put_diff` is atomic and NEWVIEW timeouts are validated. (#3371, #3285)
- **consensus:** LocalAccept is fully validated, SomeAccept abort fields are checked, the catch-up
  leaf is sent, and a validator votes on a proposal first processed from catch-up. (#3227, #3287,
  #3375)
- **consensus:** a transaction that arrives is removed from every parked local block waiting on
  it, and unparked blocks are processed parent first. (#3335)
- **consensus:** proposals no longer leak locks or carry stale foreign proposal state, and a
  LocalAccept stall is fixed. (#3283)
- **engine:** vault and resource locks are released across auth hooks, `SetAccessRules` checks its
  method names, the wasm ABI check covers function outputs and nested types, and spend-script bound
  arguments cannot carry transient handles. (#3345, #3351, #3219)
- **engine:** stealth transfer limits are enforced before authorization, and spend-script bound
  arguments are metered. (#3295)
- **engine:** each spend-script evaluation incurs an additional `per_module_call_cost` fee, recorded
  as `FeeSource::RuntimeCall`, in addition to bound-argument metering. (#3309)
- **engine:** scoped rules evaluate outside frames, and the fee intent is priced and the last output
  cleared at the fee checkpoint. (#3294, #3266)
- **engine:** a frame cannot return buckets or address allocations it does not hold, and component
  address allocations are bound to their template and call scope. (#3231, #3221)
- **engine_types:** substates, metadata and manifest arguments decode exactly, trailing bytes in
  indexed values and template definition sections are rejected, and u64 values above `i64::MAX`
  survive JSON-to-CBOR conversion. (#3331, #3302, #3366)
- **template_lib_types:** `Amount` and `PrecisionAmount` check their sequence lengths,
  `PrecisionAmount::checked_div_ceil` rounds quotients between -1 and 0 correctly, and
  `PassthroughHasher` accumulates writes and bounds its decode. (#3293, #3347, #3350)
- **template_lib:** a non-fungible `initial_supply` rejects duplicate IDs. (#3354)
- **template_builtin:** the liquidity pool's `contribute` takes its buckets in either order, and
  `NftFaucet::mint` allows 10 NFTs. (#3346)
- **transaction:** stealth script-path references and non-TARI `Assert` resources are included in
  referenced substates, builder inputs are merged, inputs, signatures and blobs decode within bounds,
  and `from_unsigned` advances workspace ids. (#3308, #3289, #3394)
- **transaction_validation:** fee instructions are checked for a fee payment. (#3228)
- **ootle_sdk_core:** fee-phase template blobs are kept, and input declarations are merged. (#3391)
- **state_tree:** a shard group root over only empty shards is the null root. (#3353)
- **transaction_manifest:** call and argument paths, local call arguments and duplicate bindings
  are validated, `fee_main()` bindings are isolated from `main()`, `cbor!` and `metadata!` literals
  respect the decode depth, and duplicate macro keyword arguments are rejected. (#3234, #3352)
- **state_store_rocksdb:** a locked substate created in an uncommitted ancestor block resolves from
  the pending block diffs. (#3336)
- **epoch_manager:** a re-registered validator's earlier deactivations are kept, and an epoch hash
  correction emits an epoch change. (#3307)
- **template_metadata:** `Cargo.toml` metadata fields are validated. (#3246)
- **state sync:** unverified synced state rewinds one version per write transaction, merged-group
  checkpoints match, every shard group checkpoint is verified at the local epoch, and transfer
  responses are memory-bounded. (#3376, #3286, #3312, #3370)
- **indexer:** nonexistence with f=0 is deferred, unproven batch downs are confirmed, and burnt UTXO
  substates are indexed when a shard snapshot is promoted. (#3313, #3300)
- **light_client:** the diff check verifies implied downs, the receipt substate and fee withdrawals.
  (#3303)
- **epoch oracles:** the configured oracle reports done at epoch 0, its real-time ticker stops at
  `initial_epoch`, and the hybrid oracle forwards errors. (#3364, #3355)
- **networking:** messaging sinks cycle, connection-close events fire and streams queue correctly,
  and peer sync completes its want list. (#3238, #3236)
- **rpc_framework:** a response whose flags do not fit a byte no longer panics the reader, a
  panicked session task is logged and frees its peer slot, and a rejected request deadline reports
  its bounds. (#3368)
- **watcher:** base-node tip errors propagate, closed channels end their loops, and registration and
  PID checks are fixed. (#3235)
- **validator_node_client:** null JSON-RPC errors and HTTP status errors are handled. (#3243)
- **wallet:** a transaction can hold several locks and never orphans a linked lock, request
  summaries count locked inputs, invalid M-of-N and oversized spend conditions are refused, and a
  nonexistent imported key cannot sign. (#3270, #3284, #3325, #3225)
- **wallet:** stealth and confidential transfers declare the swap view key and account inputs, and
  revealed locks are finalized across every locked vault. (#3343, #3298)
- **walletd:** auto-claimed burns stay queued through network failures, submits check lock
  ownership, and passkeys register with the daemon's algorithms and user id. (#3378, #3258, #3260)
- **walletd UI:** transaction request cards describe account withdrawals, and the first passkey
  registration URL is highlighted. (#3377, #3264)
- **web_ui:** an empty `dist` is tracked so the build always finds it. (#3321)

## [0.49.2](https://github.com/tari-project/tari-ootle/compare/v0.49.1...v0.49.2) (2026-11-02)

Ships the validator, indexer, wallet daemon and swarm binaries that 0.49.0 and 0.49.1 failed to
build.

### Bug fixes

- **build:** release binaries build again; the audited release build rejected the workspace's
  feature set. (#3259)

## [0.49.1](https://github.com/tari-project/tari-ootle/compare/v0.49.0...v0.49.1) (2026-11-02)

Ships the validator, indexer, wallet daemon and swarm binaries that 0.49.0 failed to build.

### Features

- **FFI decoders for indexer-served values**: events, substate values, execution results,
  receipts, resources and UTXOs, matching `ootle-wasm-bor`, for Go and C hosts. The ABI tag stays
  `ootle-sdk-ffi-c/19`. (#3257)

### Bug fixes

- **build:** release binaries build again; the indexer web UI's wasm build failed on every
  platform for 0.48.0 and 0.49.0. (#3256)
- **networking:** substream events queued before a poll are all delivered, and a closed connection
  reports its pending outbound requests as outbound failures. (#3239)
- **ootle_serde:** optional hex and duration fields round-trip through binary serde formats. (#3247)
- **db_inspector:** state transition totals, proposal certificate signature counts and prefix
  scans are fixed. (#3248)

## [0.49.0](https://github.com/tari-project/tari-ootle/compare/v0.48.0...v0.49.0) (2026-11-02)

A second testnet reset, for a new authorization model. Proofs authorize only inside a window the
caller opens, a window lends one hop, signer badges stay in the frame they are stamped into, and a
component's template can be upgraded only if it opts in.

### ⚠️ Upgrade notes

- **Every node, indexer and wallet resets**: component headers gain an upgrade rule, so delete
  validator, indexer and wallet data directories before starting 0.49.0. (#3195)
- **The whole fleet upgrades together**: authorization, metering and fee rules change with no
  activation epoch. (#3190, #3202, #3206, #3207)
- **A proof authorizes only inside an explicit window, and a window lends one hop.** Templates that
  authorize a `Proof` argument, and callers of the account's `*_with_auth` methods, open the window
  on the caller's side instead (see the authorization guide). The faucet's `take_with_proof` is
  gone. (#3199, #3206)
- **Public-key badges authorize only the frame they are stamped into.** `template_lib` drops the
  signer and owner proof getters (use `transaction_signer_public_key` or `assert_badge_in_scope`),
  the account's `withdraw_approved` takes the spender's badge address, and `create_ownership_proof`
  is gone. (#3190)
- **Component template upgrades are opt-in**: components default to `UpgradeRule::Locked`, and a
  template that upgrades must set `.with_upgrade_rule(..)`. Rebuild templates against
  `tari_template_lib` 0.37. (#3195)
- **Component migrations run confined, like a resource auth hook, and neither carries signer
  badges.** A migration may only rewrite its component's own state; anything else happens in a
  method call after the upgrade. (#3206)
- **A resource's auth hook component must be declared as an input**, or the transaction is rejected
  with `AuthHookComponentNotDeclared`. walletd, the wallet SDK and ootle-rs do not add it yet.
  (#3188)
- **Fees rise**: declared templates and the governance component count toward the input load and
  fanout charges, and each authorization is metered per rule node and proof examined. (#3202,
  #3207)
- **Host SDKs**: transactions gain `AuthorizeProof` and `DropProofAuthorization`, and component
  headers gain `upgrade_rule`. ootle-go, ootle-py and ootle.ts must decode both and resync the
  regenerated golden vectors. (#3195, #3199)
- **walletd WebAuthn: the first passkey needs a setup token**, printed at startup and written to
  `<base_path>/setup_token`. `tari_ootle_walletd reset-passkeys` clears enrolled passkeys. (#3114)

### Features

- **Proof authorization windows** in transactions and manifests (`authorize!` /
  `drop_authorize!`), and `with_authorized_proof` in the transaction builder. (#3199, #3206)
- **Opt-in component template upgrades** with an upgrade rule in the component header. (#3195)
- **walletd `reset-passkeys`** recovers a wallet locked out of WebAuthn. (#3114)

### Bug fixes

- **consensus:** future timeout-recovery proposals are released at the right height, catch-up
  proposes as soon as its batch lands, and the persisted NewView height survives a restart.
  (#3233)
- **consensus:** a block's foreign proposals are applied in block command order when proposing.
  (#3254)
- **consensus:** a fee-intent commit's evidence counts the shard groups of rejected outputs.
  (#3191)
- **common_types:** a committee tolerates fewer than a third of its members failing, and shard
  state versions and shard groups reject malformed input. (#3244)
- **transaction:** component template updates declare their migration arguments and are checked
  against the target template. (#3233)
- **engine:** a resource auth hook runs unless its component is an unused allocation. (#3188)
- **epoch oracle:** a multi-batch scan no longer stops short of the tip. (#3192)
- **indexer:** batch cache writes are bounded, and component references are deduplicated. (#3249)
- **networking:** identified peers are disconnected only for a different network, and IPv6 scope,
  bootstrap completion and topic peers are fixed. (#3252, #3237)
- **tari_bor:** decoding a `Value` no longer preallocates from an untrusted length. (#3244)
- **wallet:** a stored transaction is reported as submitted when its network call fails. (#3204)
- **template_build:** stateless templates get docs, `extra_entry` merges, and a bad `source_path`
  is reported. (#3241)
- **swarm:** L1 watch paths, registration counts and protocol parsing are fixed. (#3240, #3242)
- **deps:** libz-sys 1.1.31 (RUSTSEC-2026-0418). (#3196)

## [0.48.0](https://github.com/tari-project/tari-ootle/compare/v0.47.0...v0.48.0) (2026-10-29)

The testnet reset release. Protocol history collapses to a single `V0`, transaction and libp2p
signatures become standard sr25519, and every validator, indexer and wallet database starts over.
Indexers now sync verified shard state end to end: each shard from genesis or from a verified
snapshot at a checkpoint, with every streamed version checked against a verified shard leaf.

### ⚠️ Upgrade notes

- **Every node, indexer and wallet resets**: delete validator, indexer and wallet data directories
  before starting 0.48.0. RocksDB and SQLite schemas restart from a single initial migration, and
  genesis state roots change. (#3061, #3062, #3063, #3073)
- **The whole network upgrades together**: libp2p identities sign with standard sr25519 under key
  type 5, so every PeerId changes and old and new nodes cannot connect. Stored peer records go
  stale. (#3126, #3129)
- **Transactions are signed with standard sr25519** and name their main signer explicitly. Wallets,
  SDKs, ootle-go, ootle-py, ootle.ts and the Ledger app must all upgrade; the FFI C ABI tag is now
  `ootle-sdk-ffi-c/19`. (#3019, #3069)
- **Clients send every field**: decoders drop their defaults for missing fields. `MainSigner` JSON
  accepts only `"None"`, `"SealSigner"` or `{"Authorizer": …}` (no boolean, no
  `is_seal_signer_authorized`); `UnsignedTransactionV1.blobs` / `nonce`, `StealthInput.witness` and
  `FunctionDef.is_migration` are required; and `FinalizeResult` CBOR fields from `result` on move
  down one index. (#3077)
- **Deprecated aliases are removed**: manifests and templates use `TARI` / `TARI_TOKEN` (`XTR` no
  longer resolves), walletd drops `transactions.get_all` (use `transactions.list`), and a swarm
  instance takes `settings` in place of `extra_args`. (#3076)
- **Substate requirements and `--input` declarations parse their suffixes from the right** and
  reject trailing segments such as `component_<hex>:3:junk`. (#3111)
- **Stealth spend keys derive from the view key** (`c = H(v·R)`), so a view key can confirm
  ownership. (#3080)
- **Validator and indexer logging moves from log4rs to `[validator_node.logging]` and
  `[indexer.logging]`.** `log4rs_sample.yml` is gone, file lines use the tracing format with UTC
  timestamps, and `console_format = "json"` prints one object per event. (#3115, #3123)
- **Host names are checked**: the validator JSON-RPC/web UI and walletd refuse requests addressed to
  a host name other than localhost, an IP address or one listed in `json_rpc_allowed_hosts` /
  `allowed_hosts`. Add the name a reverse proxy forwards. (#3087, #3066)
- **Indexer config: `block_scanning_interval` and `-i`/`--scanning-interval` are removed**, and an
  unknown key under `[epoch_oracle]` now fails to load on both indexers and validators. (#3075)
- **Indexers prune by default**: receipts and events after 1000 epochs and spent-UTXO tombstones
  after 504. Set `"forever"` to keep full history. The event stream answers a pruned cursor with
  410. (#3133, #3165)
- **Wallets default to `indexer_trust = "trust"`.** Set `"verify"` to keep verifying receipts and
  substates against the validator set handover. (#3161)
- **Indexer REST serves values as CBOR**: substate values, receipts, events, resources, dry-run
  results and UTXOs are base64 CBOR blobs, decoded with `tari_engine_types` or `ootle-wasm-bor`.
  Substate proofs carry the committed `value` encoding. `GET /utxos` is removed and `/utxos/fetch`
  is paged by UTXO id. (#3100, #3101, #3110, #3174, #3180)
- **Fees change**: a created substate costs 250 µT on every network, declared inputs are charged
  for loading and pledging, and every charge is multiplied by a release-scheduled fee scale (10 000
  bps today). (#3012, #3060, #3078)
- **Template authors**: the template metadata hash is opaque bytes and may not be empty, a
  template's binary hash commits to its value hash, and creating an existing substate fails as
  `Conflict`. Rebuild and republish templates after the reset. (#3108, #3109, #3128, #3136)
- **walletd JSON-RPC**: `PayRef` is renamed `DestinationTag`, `value_summary` becomes
  `value_summaries`, `webauthn.auth_start` takes no `username`, and `OutputStatus` gains `Burnt`.
  (#3140, #3124, #3064, #3169)
- **`tari_sidechain` 9.0.0**: `SidechainBlockHeader::transaction_merkle_root` is required. The
  Minotari base layer needs the new pin before it reads Ootle headers from this release. (#3063)

### Features

- **Verified indexer sync**: each shard syncs from its genesis version or from a verified snapshot
  of its tree, and a streamed version is promoted only once a verified shard leaf covers it.
  (#3146, #3160, #3166, #3177)
- **Validators keep each shard's tree at the last checkpoints** (`pinned_checkpoint_epochs`,
  default 2), so indexers snapshot a new shard at a checkpoint. (#3183)
- **Per-shard transition accumulator** committed in each shard state leaf, and shard leaves proven
  on `GetCommittedBlockProof`. (#3083, #3137)
- **Certificate signers indexed by committee bitmap** in quorum, proposal and timeout certificates.
  (#3009, #3018, #3054)
- **UTXO tombstone horizon**: the indexer records one per shard, and wallets check the outputs they
  hold in a shard whose spends the indexer may lack. (#3142, #3143, #3145, #3147)
- **Issuer-burnt stealth outputs** are reported on the UTXO stream and recorded as `Burnt`. (#3168,
  #3169)
- **Indexer web UI** decodes CBOR values and gains a sync page showing each shard's verification
  and the network's activity. (#3107, #3182)
- **walletd**: cookie-file authentication for local clients, multiple WebAuthn passkeys,
  view-only account import/export, a signed docker image, and graceful shutdown that checkpoints the
  WAL-mode database. (#3113, #3112, #3099, #3082, #3171, #3163)
- **Templates verify sr25519 signatures.** (#3091)
- **ootle-wasm attaches signatures from external signers.** (#3103)
- **Validator backups**: snapshot a running validator over JSON-RPC. (#3086)
- **MainNet genesis seats a single-member council.** (#3026)
- **Esmeralda defaults point at the esme-indexer hosts.** (#3027)
- **`tari_sidechain` and `tari_jellyfish` live in this repo.** (#3008, #3067)

### Performance

- **Validator logging** no longer serialises execution threads on a log4rs mutex; engine events
  per call and per charge log at trace. (#3115, #3120)
- **Engine** shares cached template definitions instead of cloning them. (#3041, #3044)
- **Wallet** reads every shard group's latest checkpoint in one request and resumes stealth scans
  from the indexer's claimed cursor. (#3043, #3053)

### Bug fixes

- **consensus:** the fee intent of a transaction whose output already exists is committed, on one
  shard or many, and applied when a foreign proposal adopts it alongside AllAccept. (#3117, #3125,
  #3130)
- **consensus:** an aborting LocalAccept involves the output-only shard group. (#3181)
- **consensus:** each command leaf binds the shard groups that need it in full, and timeout votes
  bind the network and protocol version. (#2990, #3032)
- **consensus:** replicas do not vote on catch-up blocks, and a New transaction must be ready before
  a replica votes to move it. (#3095, #3139)
- **consensus:** templates resolve from the chain a block builds on, foreign proposals are fetched
  from the named shard group, and foreign evidence QC ids derive from the proven block. (#3017,
  #3025, #3021)
- **epoch oracle:** the base-layer scan position persists only after its events are applied, so a
  restart at an epoch boundary no longer wedges a validator in the old epoch. (#3185)
- **engine:** template loads are charged, stored substates are sized by `CborLen`, component state
  validation is linear, and confidential revealed change is bounded by the locked balance. (#3039,
  #3072, #3093, #3014)
- **engine:** a fee-intent commit settles on the fee intent's own charges. (#3040)
- **validation:** transaction receipts and claim tombstones cannot be declared as inputs. (#3074)
- **storage:** substate locks are released when transactions leave the pool. (#3079)
- **indexer:** a missing checkpoint is synced as soon as the stream shows the next epoch, instead
  of after the scan interval. (#3184)
- **indexer:** the sync loop futurelock that wedged store writes is removed, every unspent UTXO
  sharing a nonce and tag is indexed, and only the downed version of a UTXO is marked spent.
  (#3122, #3174, #3141)
- **indexer:** version-mismatched Up proofs are rejected, cached proofs past their anchor epoch are
  refetched, and the event replay task ends with its SSE response. (#3149, #3029, #3015)
- **indexer_client:** non-2xx responses are errors, and REST bodies and SSE lines are bounded.
  (#3023, #3035, #3058)
- **networking:** peer records are verified with bounded timestamps, disconnected peers are
  released, and substream negotiation errors are reported. (#2914, #3045, #3071)
- **sidechain:** commit proof validation is hardened. (#3024)
- **manifest:** parser recursion is bounded. (#3016)
- **wallet:** stealth outputs are proven to exist, to be frozen and to have gone down before the
  wallet acts on them, and malformed recovered outputs are skipped. (#3057, #3059, #3092, #3175,
  #3022)
- **wallet:** verified reads hash the committed value encoding, so a substate holding a NaN or
  infinite float, or non-canonical metadata CBOR, verifies, and one failing account no longer stops
  the others refreshing. (#3100)
- **wallet:** stealth scan cursors are bounded by verified checkpoints and committed once per
  stream. (#3037, #3047, #3051, #3162)
- **wallet:** a transaction with no outcome expires once it can no longer finalize, one submitted
  before the anchor settles, and dry runs keep no wallet state. (#3065, #3161, #3121)
- **wallet:** a queued UTXO whose tombstone was pruned stops retrying, and a vault is rescanned
  until every confidential output it names is recorded. (#3170, #3052, #3055)
- **ootle-rs:** batch reads and account balances bind to the requested substates. (#3038)
- **walletd:** stealth transfer statements record wallet outputs, and the WebAuthn sign counter
  persists. (#3155, #3066)
- **walletd:** a transaction request's approval card counts as change only key-spendable outputs
  locked under the request. (#3158)
- **wallet_cli:** transfer commands honour `--dry-run` and the wait timeout. (#3135)

## [0.47.0](https://github.com/tari-project/tari-ootle/compare/v0.46.1...v0.47.0) (2026-10-19)

Wallets stop trusting their indexer: end-of-epoch blocks now sign over the next epoch's validator
set, and the wallet SDK and ootle-rs walk that handover to verify every receipt and substate read.
The indexer's GraphQL server and the `tari_debug` host function are removed.

### ⚠️ Upgrade notes

- **Validators and indexers upgrade and restart together**: end-of-epoch blocks carry the next
  epoch's validator set hash, committees are ordered by public key, and engine metering and
  confidential proof rules change. (#2943, #2996, #2934, #2955, #2978)
- **Indexer config: `graphql_address` and `web_ui_public_graphql_url` are removed**, along with the
  `--web-ui-public-graphql-url` flag. A config that still sets them fails to load. (#2926)
- **Wallets verify their indexer by default** (`indexer_trust = "verify"`) and need a 0.47.0
  indexer. Set `indexer_trust = "trust"` only for development against an indexer that serves no
  proofs. (#2961, #2976, #2977)
- **Indexer REST: `GET /substates/{id}` returns `state` in place of `substate`**, and answers a
  proven spent version with 200 and a down proof. `GET /substates` shares commit proofs per anchor
  in `commit_proofs`, and `GET /epoch-checkpoints` returns typed entries. (#2968, #3002, #2954)
- **Templates that import `tari_debug` are refused**, and `engine_debug!` is removed from
  `tari_template_lib` 0.35; log with `log!`, `debug!` or `info!`. (#2949)
- **Confidential outputs must promise a minimum value of at least 1**; zero-value confidential
  outputs are rejected. (#2978)
- **walletd: result waits time out after five minutes** with `TransactionPending` (1003), and
  transactions are signed only with account, transaction, nonce and imported keys. (#2987, #2960)

### Features

- **Validator set handover**: each epoch's committees commit to a versioned Merkle-root validator
  set hash, and end-of-epoch blocks sign the next one. (#2932, #2937, #2943, #3005)
- **Indexer serves the handover and down proofs**, and verifies every checkpoint it syncs. (#2954,
  #2968)
- **Verified wallet reads and finalization** in the wallet SDK and ootle-rs, walked by the new
  `tari_ootle_light_client` crate. (#2956, #2961, #2976, #2977)
- **walletd reports its trusted validator set**, anchor and re-anchors, with a web UI page. (#2975,
  #3000)
- **Wallet accounts refresh from finalized transactions**, with a 10-minute poll. (#3001)
- **Swarm hot-reloads `[[executables]]` config.** (#2974)

### Performance

- **Indexer:** batch substate reads come from fresh cache entries, committee proofs and settled
  checkpoints are cached, and a batch carries each commit proof once. (#2971, #2972, #3002)
- **Wallet:** an account's vaults are read in one batched fetch. (#2999)

### Bug fixes

- **consensus:** only requested foreign proposals are accepted, and future-view messages only from
  committee members under a per-sender budget. (#2920, #2921)
- **consensus:** cross-shard transactions drain before an epoch end that changes committees, and
  out-of-window ones abort before locking local inputs. (#2957, #2988)
- **consensus:** a transaction with locked inputs is deferred before it executes, and held-back
  transactions are sequenced again after the post-epoch sync. (#2945, #2964)
- **consensus:** foreign proposals settle at their epoch's burn rate, and duplicate foreign pledge
  versions are validated in output-only transactions. (#2952, #2915)
- **consensus:** parked blocks, ready records and missing-transactions responses are bounded.
  (#2929, #2940, #2962)
- **consensus:** certificates sort their signatures, and a notifier's committee is looked up in the
  notification's epoch. (#2912, #2936)
- **engine:** every engine call and component load is charged, and the fee checkpoint is held to the
  output size cap. (#2933, #2934, #2955)
- **engine:** restricted frames cannot create buckets, proofs or address allocations, and
  confidential withdraw pricing tracks its verification. (#2970, #2925)
- **engine:** a confidential withdraw that reveals change without a change output is rejected.
  (#3006)
- **template_builtin:** LP contribute returns the unused remainder of both buckets. (#2928)
- **manifest:** identifiers resolve the same way in every position. (#2922)
- **transaction_validation:** dry-run transactions are refused at ingress. (#2924)
- **storage:** a transaction proof is refused when the header root disagrees with the commands.
  (#2938)
- **state sync:** synced substates that stay up carry their value, batches bound their commit
  epoch, and scans are tied to their peer. (#2935, #2944, #2967)
- **validator:** substate batch responses are bounded, reads are proven against the previous
  epoch's end block until the epoch commits, and block listings cap their page size. (#2953, #2966,
  #2994, #2923)
- **validator:** the unused `sync_blocks` RPC is removed. (#2965)
- **networking:** pending inbound connections time out, an RPC stream's idle budget is bounded,
  and an RPC session whose client stops reading is closed. (#2948, #2958, #3004)
- **indexer:** template addresses are verified before caching, UTXOs are indexed by shard, and UTXO
  stream reads are bounded. (#2913, #2989, #2995)
- **indexer:** previous-epoch checkpoints are fetched until produced, and synced ahead of the
  backfill. (#2985, #2998)
- **walletd:** confidential output proofs are encrypted to the destination view key, and
  transaction-request locks are bound to their creator. (#2946, #2930)
- **walletd:** every referenced substate kind is detected as an input, and stealth outputs whose
  total overflows are rejected. (#2942, #2939)
- **wallet:** a read waiting on an unserved checkpoint says so. (#2997)
- **ootle_wasm:** stealth amounts outside the u64 range are rejected. (#2983)
- **ootle_sdk_core:** a workspace fee payer resolves like any workspace component. (#2931)

### Dependencies

- **rustls 0.23.46** for RUSTSEC-2026-0346 and RUSTSEC-2026-0347. (#2941)
- **minotari crates 6.2.0-pre.2.** (#3003)

## [0.46.1](https://github.com/tari-project/tari-ootle/compare/v0.46.0...v0.46.1) (2026-10-14)

Fixes cross-shard transactions stuck past their expiry, tightens state sync and RPC streams, and
removes the indexer's non-fungibles route.

### ⚠️ Upgrade notes

- **Validators upgrade together**: cross-shard transactions left prepared past their max epoch now
  abort. (#2905)
- **The indexer's `GET /non-fungibles` route is removed**, along with `get_non_fungibles` in the
  Rust and JS indexer clients. (#2904)

### Features

- **Transaction execution time histogram** in validator metrics. (#2909)

### Bug fixes

- **consensus:** cross-shard transactions left in LocalPrepared after their max epoch abort. (#2905)
- **state sync:** every batch of a state version must carry one epoch. (#2910)
- **rpc:** abandoned streams end, and the indexer follows state on a dedicated session. (#2917)
- **indexer:** indexed receipts and templates survive conflicting sync updates. (#2901)

### Dependencies

- **ruzstd 0.9.1** for RUSTSEC-2026-0344. (#2906)

## [0.46.0](https://github.com/tari-project/tari-ootle/compare/v0.45.0...v0.46.0) (2026-10-13)

Introduces protocol version V2: block headers commit to a transaction merkle root, substate proofs
bind to their shard, and foreign pledges are authenticated. Esmeralda activates V2 at epoch 12220.
Validator storage moves hot consensus state into memory, and a broad hardening pass bounds what
peers, templates and transactions can make a node do.

### ⚠️ Upgrade notes

- **Esmeralda activates protocol V2 at epoch 12220.** All esmeralda validators and indexers must run
  0.46.0 before that epoch. (#2804, #2762, #2798)
- **Every other network starts at V2 and must be reset**; wipe its data directory before
  upgrading. (#2804, #2867)
- **Validator databases migrate on first start** and cannot then be opened by an older binary.
  (#2862, #2863, #2868, #2878)
- **Template return values are no longer in transaction results** or dry runs; read component state
  or events instead, and use `TemplateTest::return_values()` in tests. (#2859)
- **Publish fees change** and modules with too many functions or too much compile work are refused.
  (#2881)
- **Cross-shard transactions whose inputs in one shard group exceed 1.5 MiB abort** with
  `INPUT_PLEDGE_TOO_LARGE`. (#2894)
- **Transactions may persist at most 4 MiB of state**; larger ones fail. (#2821)
- **m-of-n access rules that list a requirement twice are rejected.** (#2851)
- **A claimed burn UTXO is minted to the claim key, not the sealer.** (#2800)
- **Wallet daemon: only the wallet's own session can approve a transaction request.** API keys can no
  longer hold that grant, and WebRTC apps need walletd started with `--enable-webrtc`. (#2855)

### Features

- **Transaction merkle root in block headers**, proving whether a block finalized a transaction. (#2804)
- **Shard-bound substate proofs and sound Down proofs.** (#2762, #2867)
- **Wallet daemon signing requests** for out-of-band co-signing, with an approval page in the UI.
  (#2849, #2850)
- **Faster validator storage**: substate locks, block diffs and pending state tree diffs are held in
  memory. (#2862, #2863, #2868, #2879)

### Bug fixes

- **consensus:** foreign pledge values and embedded foreign proposals are authenticated. (#2798, #2827)
- **consensus:** blocks bound the bytes they write per shard and pledge across shard groups, and
  the foreign proposals they carry. (#2821, #2894)
- **consensus:** proposals are packed in random order and oversized transactions get a capped share
  of a block. (#2866)
- **consensus:** a timeout certificate is bound to its epoch and view, and the future-epoch sync
  probe to the local shard group. (#2835, #2836)
- **consensus:** the leader-skip walk saturates at the top of the height range. (#2825)
- **engine:** nested template calls share one WASM compute budget. (#2817)
- **engine:** scanning and decoding call arguments, and handling return values, are charged. (#2858, #2888)
- **engine:** template log output is bounded and reaches the host log only once the receipt keeps
  it. (#2882, #2884)
- **engine:** event topics and view keys are validated in full. (#2880, #2895)
- **transaction:** access rules and call arguments are bounded at decode, and the builder signs the
  finished body. (#2852, #2893)
- **template_builtin:** the liquidity pool rejects confidential deposits, and the account vault map
  is bounded. (#2853, #2900)
- **template_macros:** constructors returning a tuple compile. (#2871)
- **state sync:** liveness is hardened, streamed state is proven only at proof points, and pruned
  blocks' state versions stay provable. (#2864, #2876, #2878)
- **state sync:** batches split by encoded size. (#2812)
- **storage:** down proofs, state version proofs and commit proofs are pruned once nothing cites
  them. (#2874, #2877)
- **storage:** a block's commands are held in a validated canonical list, and a non-numeric block
  filter matches nothing. (#2869, #2897)
- **epoch_manager:** committees are reassigned when the current epoch's hash is corrected. (#2810)
- **networking:** idle RPC sessions close, inbound connections and peer-learnt relays are capped,
  and direct messages decode in the consumer. (#2816, #2856, #2887, #2896)
- **validator:** the metrics server is split from JSON-RPC. (#2815)
- **indexer:** transaction results need committee agreement, verified substate reads need a recent
  anchor, and public read routes are rate limited. (#2823, #2838, #2885)
- **indexer:** submit bursts no longer fail with "database is locked", and cached component state
  keeps null. (#2865, #2870)
- **wallet:** indexer requests are bounded so an unresponsive indexer fails over, and substates
  whose value does not match their id are refused. (#2802, #2813)
- **wallet:** confidential outputs finalize against the transaction diff, and paying a fee with a
  swap needs an explicit swap input. (#2837, #2898)
- **walletd:** a burn claim's revealed fee is capped at its local price, a transfer proof's change
  nets out the revealed amount, `detect_inputs` refuses signed submissions, and pending WebAuthn
  sessions are bounded. (#2803, #2824, #2854, #2899)

### Dependencies

- **wasmer 7.5.0**; event-listener, cxx and gix-hash bumped to drop unsound or advisory-flagged
  releases. (#2828, #2829, #2830, #2831, #2834)

## [0.45.0](https://github.com/tari-project/tari-ootle/compare/v0.44.0...v0.45.0) (2026-10-06)

Updates the minotari dependencies to 6.1.0-pre.0 and tari_crypto to 0.24.

### ⚠️ Upgrade notes

- **V1 block IDs change.** Networks already running V1 upgrade together; esmeralda, still on V0
  until epoch 11925, is unaffected now but must run 0.45.0 before activation. (#2799)
- **Validator L1 registration and exit signatures commit to the network**, and an exit also
  commits to the activation epoch of the registration it exits. Exit payload files written by an
  older validator no longer load. (#2799)

### Other

- `chore!` — **minotari 6.1.0-pre.0 and tari_crypto 0.24.** (#2799)

## [0.44.0](https://github.com/tari-project/tari-ootle/compare/v0.43.0...v0.44.0) (2026-10-06)

Introduces protocol version V1, which commits each shard's state version in the state merkle root
and lets state sync verify streamed state incrementally. Esmeralda activates V1 at epoch 11925;
every other network starts at V1. Also tightens resource authorization and bounds several peer and
indexer inputs.

### ⚠️ Upgrade notes

- **Every esmeralda validator upgrades before epoch 11925.** V1 activates there and changes the state
  merkle root; a node still on 0.43.x forks off. (#2784)
- **A synced node below its checkpoint version must resync.** (#2795)
- **Non-fungible data updates are denied to non-owners by default.** `ResourceAccessRules::new()`
  sets `update_nft_data` to `DenyAll`; templates that relied on the open default must allow it
  explicitly. (#2786)
- **The resource auth hook runs on stealth and confidential actions.** `AuthHookCaller::template()`
  returns `Option` — `None` when a transaction instruction performed the action. (#2787)
- **Only a liquidity pool may mint or burn its LP tokens.** Pools created before this release keep
  their old rules. (#2759)
- **Wallet daemon settings take `indexer_urls`.** `settings.get` also returns the configured list.
  (#2753)

### Consensus

- `feat!` — **Each shard's state version is committed in the state merkle root under V1.** (#2784)
- `fix` — **A transaction is voted forward only once its shard groups are ready.** (#2771)
- `fix` — **Requested transactions are decoded only once the response is matched.** (#2788)

### State sync

- `feat` — **Streamed state is verified incrementally with state version proofs.** (#2796)
- `fix!` — **Synced shards end at the checkpoint version.** (#2795)
- `fix` — **Synced state that never matches the checkpoint is discarded.** (#2765)
- `fix` — **Only a signed same-group QC counts as stall-probe progress.** (#2774)

### Engine

- `fix!` — **Non-fungible data updates are denied to non-owners by default.** (#2786)
- `fix` — **The resource auth hook runs on stealth and confidential actions.** (#2787)
- `fix` — **Scalar inversion is priced as an exponentiation.** (#2794)
- `fix!` — **Only the pool may mint or burn its LP tokens**, and swaps are rejected while either
  reserve is empty. (#2759, #2763)

### Validator node and networking

- `fix` — **Transaction decode is bounded by byte size and instruction count.** (#2761)
- `fix` — **A history sync request is bounded in the epoch it may ask for.** (#2776)
- `fix` — **A peer can hold a messaging stream only for a bounded time.** (#2770)
- `fix` — **A failed RPC session start releases its per-client slot.** (#2764)

### Indexer

- `feat!` — **Substate and transaction receipt proofs are served on request** with `include_proofs`.
  (#2760)
- `feat` — **Receipts and events have a retention period**, and SQLite contention is reported as
  metrics. (#2757)
- `feat` — **The economics page reports the fees validators can claim.** (#2756)
- `fix` — **State versions accepted from sync peers are bounded.** (#2767)
- `fix` — **Checkpoint exhaust burns are bounded and overflowing economic totals refused.** (#2789)
- `fix` — **Rate limits key on `CF-Connecting-IP` or the last `X-Forwarded-For` entry.** (#2755)
- `fix` — **The UI shows transactions whose execution result validators have pruned.** (#2768)

### Wallet

- `feat` — **The wallet daemon takes several indexers and fails over between them.** (#2753)
- `fix` — **`nfts.transfer` requires transfer scope on the fee payer.** (#2785)

### Other

- `fix` — **`tari_bor` escapes text-keyed maps holding a reserved key in the JSON form.** (#2777)
- `fix` — **A `blob!` name that is not an identifier is a manifest error.** (#2766)
- `feat` — **A swarm smoke test script.** (#2782)

## [0.43.0](https://github.com/tari-project/tari-ootle/compare/v0.42.0...v0.43.0) (2026-10-01)

A security release on v0.42.0. Empty proofs no longer pass resource access rules, covenant balance
proofs and template compiles are metered, transactions declare at most 1,024 inputs, and consensus
drops malformed and unauthorised peer messages. The indexer bounds dry-runs and event queries.

### ⚠️ Upgrade notes

- **Every validator upgrades and restarts together. No reset, no data migration.** Execution and
  validation rules change without a protocol version gate, so validators on different binaries
  compute different results for the same transaction.
- **Transactions may declare at most 1,024 inputs.** Every node rejects a transaction with more at
  ingress and in block validation. The wallet selects at most 992 stealth inputs. (#2744)
- **Covenant spends cost more.** A covenant balance proof is charged native points, and a statement
  with a duplicate or out-of-range covenant claim is rejected. The wallet fee estimate does not yet
  include the proof charge. (#2739)
- **A template may hold at most 2,048 functions and 512Ki parameters and locals.** Publishing one
  over either cap is rejected, and its compile is priced by function count as well as size. A
  template already published over a cap no longer loads; the built-in templates hold 157–357
  functions. (#2747)
- **A zero-amount or empty proof is an error.** Creating one fails with `OperationNotAllowed`, and
  an empty proof no longer satisfies a `resource(..)` access rule.
- **Operators — indexer rate limits are on by default.** An indexer behind a reverse proxy must set
  `indexer.rate_limits.trust_proxy_headers = true`, or every client shares the proxy's bucket.
  (#2744)
- **Indexer dry-runs fail on a missing or down input** with a 400, as consensus does, and a rejected
  transaction is a 400 rather than a 500. (#2744)
- **Indexer dry-runs run a bounded number at a time.** `indexer.dry_run_max_concurrent_executions`
  defaults to half the cores; a dry run that waits 5 s for a slot gets a 503, and each one spends
  rate-limit tokens by the compute it used. (#2745)
- **The C FFI ABI tag is `ootle-sdk-ffi-c/17`.** Hosts must expect the new tag. (#2736)

### Consensus

- `fix` — **Foreign proposals are verified against the committee of the shard group they name.**
  (#2737)
- `fix` — **Malformed and unauthorised peer messages are dropped** before they reach consensus.
  (#2738)
- `fix` — **A validator restarted across an epoch boundary resumes its unfinished leaf epoch**
  instead of stalling at height 0. (#2746)
- `fix` — **A node serves bounded state sync only for the epochs and shards it holds**, and a
  syncing node stores a checkpoint only once its state has synced. (#2733)
- `fix` — **A replica that misses proposals catches up as soon as a later proposal shows it is
  behind**, instead of waiting out three leader timeouts. (#2743)

### Engine

- `fix!` — **An empty proof no longer counts as holding its resource.** A proof of amount 0 or of no
  token ids could pass any rule gated on the resource, including mint, burn, withdraw and owner
  rules.
- `fix!` — **Covenant balance proofs are charged and verified once per partition**, so repeated
  covenant atoms cost a cache lookup. (#2739)
- `fix!` — **A transaction declares at most 1,024 inputs.** (#2744)
- `fix!` — **A template's function and variable counts are capped and priced before it compiles.**
  (#2747)

### Indexer

- `fix!` — **Dry-runs are validated and their inputs fetched in batches**, and per-IP rate limits are
  on by default. (#2744)
- `fix` — **An event query examines a bounded number of rows**, paging with a `before_id` cursor.
  (#2742)
- `fix` — **Wildcard topic filters containing `_` match**, e.g. `my_template.*`. (#2740)
- `fix` — **Dry-runs are capped in concurrency and rate-limited by compute spent**; a client that
  disconnects mid-run pays the ceiling. (#2745)
- `fix` — **Dry-runs execute in the consensus epoch**, and `/epoch-manager/stats` reports it as
  `consensus_epoch`. (#2749)

### Wallet

- `fix` — **Seed recovery finds stealth-only keys and removes the accounts it found unused**, and
  `accounts.create` works after recovery. (#2735)
- `fix!` — **The C FFI ABI tag is bumped to `ootle-sdk-ffi-c/17`.** (#2736)
- `fix` — **Auto-claim resubmits a burn claim that is not yet claimable** until its transaction
  finalizes, and the wallet reads the consensus epoch from the indexer. (#2749)
- `feat` — **An indexer client can switch endpoints at runtime.** `IndexerRestApiClient::set_endpoint`
  and ootle-rs `IndexerProvider::set_indexer_url` let an application fail over to another indexer.
  (#2750)

### Other

- `fix` — **The swarm creates the claim key before starting any validator**, and reuses one that
  already exists. (#2741, #2752)
- `fix` — **The macOS release binaries vendor OpenSSL.** (#2751)

## [0.42.0](https://github.com/tari-project/tari-ootle/compare/v0.41.4...v0.42.0) (2026-09-30)

The testnet reset release. Every network restarts at `ProtocolVersion::V0` with a wiped state.
Metadata values become CBOR, transactions declare read or write intent per input, burn claims prove
the L1 burn output, a council sets the exhaust burn rate, and the consensus audit's lock and
certificate fixes land.

### ⚠️ Upgrade notes

- **Testnet reset: every node wipes its data before upgrading.** Every network starts at
  `ProtocolVersion::V0`; the V0 substate preimage now covers `exhaust_burn` and
  `auth_hook_updater`, the substate version is a `u64`, and the storage schemas restart with no
  migration.
- **Operators — the validator's web UI is served from its JSON-RPC port, and CORS is off.** Remove
  `validator_node.web_ui_listener_address` and `validator_node.json_rpc_public_url` from
  `config.toml`; a stale key fails to load. Set `validator_node.enable_permissive_cors = true` or
  pass `--enable-permissive-cors` to allow cross-origin browsers. (#2726)
- **Metadata values are CBOR, not strings.** `Metadata::get` returns the raw encoding: read a value
  with `get_as::<T>()` or `get_str()`, and pass `insert` any encodable value by reference. The
  engine's `std.*` event payloads carry typed amounts and addresses. (#2679)
- **Manifests write typed values as macros only.** `Amount(..)`, `Address(..)`, `SubstateId(..)`,
  `NonFungibleId(..)`, `Metadata(..)`, `PublicKey(..)`, `HexBytes(..)` and `Cbor(..)` are gone; use
  `amount!(..)`, `address!(..)` and the rest. (#2679)
- **SDK `ArgValue::Metadata` maps to `ArgValue`s, and event payload values are JSON.** A text value
  is written `{"String": ".."}`; `EventSummary::payload` and the indexer's GraphQL event `payload`
  carry each value's JSON form. (#2679)
- **Transaction inputs declare read or write intent.** `Transaction::inputs` holds
  `InputDeclaration`s, and a write to a read-declared input aborts the transaction. (#2640)
- **A burn claim proves the L1 burn output and must be signed by its claim key.**
  `MinotariBurnClaimProof` is replaced in place; a claim without the claim key among the
  transaction's signers is rejected with `AccessDenied`. (#2709)
- **A stealth statement's revealed amount names its receiver.**
  `StealthOutputsStatement::revealed_output` pairs the amount with a public key whose badge must be
  in the transaction's auth scope. (#2645)
- **L1 code template registrations are ignored.** Publish templates on Ootle instead. The node's
  global database no longer has a `templates` table. (#2725)

### Consensus

- `feat!` — **A council sets the exhaust burn rate without a release.** A builtin
  `BurnRateGovernance` component holds the schedule; the rate for each epoch is ratified in the
  end-of-epoch block header. (#2675)
- `feat!` — **The timeout certificate binds the committee's high certificate, and the block header
  commits to it.** (#2636, #2642)
- `fix!` — **A block id commits to whether the block is a dummy**, so an empty proposal no longer
  collides with its dummy. (#2694)
- `feat!` — **LocalOnly commands carry no evidence.** (#2688)
- `fix!` — **A substate's lock is resolved from the chain that granted it**, so two honest nodes with
  different branch history agree on it. Pledges and foreign conflict checks read one chain too, and
  every lock a block grants on one substate is kept. (#2711, #2716, #2720, #2722)
- `fix` — **Votes and proposals are fsynced before they are sent.** (#2721)
- `fix` — **Replicas vote on blocks with lock conflicts an honest proposer defers**, as in v0.41.4,
  so a replica whose lock view differs from the proposer's no longer stalls the chain. (#2730)
- `perf` — **The pending chain is read once per block, RocksDB point lookups are cheaper, and epoch
  and state tree GC run in small transactions.** (#2718, #2719, #2723)

### Engine

- `feat!` — **Metadata values are arbitrary CBOR**, so an address in metadata costs 32 bytes rather
  than 64 hex characters. Substate hashes change; this ships with the testnet reset. (#2679)
- `feat!` — **Metadata is indexed like the rest of a substate**: an address in it counts as a
  reference, and a bucket or proof in it is rejected as transient. (#2679)
- `feat!` — **The substate version is a `u64`**, so a hot substate cannot overflow it. (#2596, #2687)
- `fix!` — **A fee claim no longer writes the validator fee pool into the transaction diff**: the
  receipt records the claim only as a fee withdrawal, and the pool is no longer priced as storage.
  (#2693)
- `feat!` — **Transaction receipts list the substates a transaction spent**: `DiffSummary::downed`
  records each substate downed without a later version, such as a spent UTXO. Receipt hashes and
  stealth fee estimates change; this ships with the testnet reset. (#2692)
- `fix` — **A write to a read-declared input aborts when the substate is kept, not when it is
  locked.** (#2715)
- `fix` — **A burn claim must cite an L1 header from an earlier epoch**, so every validator reaches the
  same verdict; a claim citing the current epoch is not yet valid and is retried in the next one.
  (#2686, #2706)
- `fix` — **A node that cannot read its own L1 headers aborts the transaction's execution** instead
  of rejecting a claim that may be valid.
- `perf` — **One WASM instance per template is reused within a transaction, and guest memory
  reservations are pooled.** Fees are unchanged. (#2697, #2701)
- `perf` — **Transaction signatures are batch-verified.** (#2695)

### Transaction manifest

- `feat!` — **`metadata!` and `cbor!` take a JSON-shaped value with typed values nested in it**, e.g.
  `metadata!({"resource": address!("resource_..")})`. Negative numbers and the full `u64` range now
  parse, where the old `cbor!` rejected the first and turned the second into a float. (#2679)
- `feat` — **Manifests take list arguments**, e.g. `gov.set_council(1u16, [var!["k1"], var!["k2"]])`,
  and a variable passed as `"[a, b]"` is a list. `var!` may now be written directly as an argument.
  (#2717)

### Validator node

- `fix!` — **The web UI is served from the JSON-RPC port and CORS is opt-in.** A page open in a
  browser on the validator's host can no longer call its JSON-RPC. (#2726)
- `feat!` — **Each base-layer header stores the L1 `block_output_mr`.** (#2707)
- `fix` — **The state store is released at shutdown.** (#2714)

### Indexer

- `feat!` — **The Validators page marks a snapshot stale when the latest probe failed, and shows the
  failure.** `/network/stats` nests each validator's snapshot under `snapshot`, beside
  `probed_at_unix_s` and `probe_error`. (#2691)
- `refactor!` — **`/templates/cached` is removed; use `/templates/catalogue`.** The Rust client's
  `list_cached_templates` and the JS client's `templatesListCached` go with it. (#2725)
- `fix` — **Failed sync peers are forgotten when the epoch moves.** (#2689)

### Wallet

- `feat!` — **Public testnets start with an empty tTARI faucet.** Claim tTARI by burning on L1; anyone can
  refill the faucet through its `deposit` method. LocalNet keeps a funded faucet. (#2724)
- `feat` — **The web UI disables "Claim Testnet Funds" while the faucet is empty.** `accounts.get_faucet_balance`
  reports the balance, and a claim against an empty faucet fails with error code `1002`. (#2724)
- `feat` — **`resources.get` and `resources.get_many` JSON-RPC methods.** (#2700)
- `fix` — **The JS client covers every walletd JSON-RPC route.** (#2699)

## [0.41.4](https://github.com/tari-project/tari-ootle/compare/v0.41.3...v0.41.4) (2026-09-26)

Hotfix on v0.41.3 to get a testnet that stopped committing, and an indexer that could not sync,
running again. Both changes are stopgaps until the next testnet reset.

### ⚠️ Upgrade notes

- **Every validator upgrades together.** Replicas vote on blocks v0.41.3 refused, so a mixed
  committee disagrees on votes. No reset, no data migration.

### Consensus

- `fix` — **Replicas no longer refuse blocks for lock conflicts an honest proposer defers**
  (#2650's audit H3 guard). A replica's lock state after `prepare` can differ from the proposer's,
  so every replica refused blocks an honest proposer built and the chain stopped committing. The
  proposer still defers such transactions; the replica-side check returns once the two lock views
  are proven identical.

### Engine

- `fix` — **Receipts written before v0.41.0 decode again.** v0.41.0 removed the
  `SignatureVerification` fee source, so a stored receipt that charged it failed to decode and state
  sync aborted on it. The variant is restored for decoding only: it is never charged and is left out
  of `FeeSource::ALL`, so fees are unchanged.

## [0.41.3](https://github.com/tari-project/tari-ootle/compare/v0.41.2...v0.41.3) (2026-09-26)

Hotfix on v0.41.2. A `ClaimBurn` transaction with a crafted merkle proof aborted every validator
that executed it, and kept aborting them on restart because the transaction stays in the pool.

### ⚠️ Upgrade notes

- **Every validator upgrades together.** A validator still on v0.41.2 aborts when it executes such
  a transaction; a patched one rejects it. No reset, no data migration.

### Engine

- `fix` — **A claim's merkle proof is decoded with every length prefix bounded by the input.**
  `tari_mmr` preallocated the declared hash count, so a count of 2^52 aborted the node on an
  allocation failure before verification could reject it.

## [0.41.2](https://github.com/tari-project/tari-ootle/compare/v0.41.1...v0.41.2) (2026-09-23)

The engine and wallet security review release. It closes the ways a crafted template or payload
could crash a validator, a wallet daemon that let anyone enrol an admin credential, and a module
cache that trusted what it read from disk. Also: validators that stop proposing are skipped instead
of costing the network a timeout, and templates compile before the transaction that needs them.

### ⚠️ Upgrade notes

- **Coordinated upgrade required.** Leader selection and execution change in ways that cannot be
  epoch-gated, so every validator and indexer restarts on the new binary together. No reset.
- **Operators — every cached template recompiles once.** The on-disk module cache is keyed to the
  new engine fingerprint, so existing artifacts are ignored after the upgrade.
- **Wallet — a WebAuthn wallet accepts no second enrolment.** Once one credential is registered,
  `webauthn.reg_start` and `reg_finish` refuse, and the requested permissions are no longer taken
  from the caller.
- **A client holding only `settings:update` can no longer change the indexer URL.** That one field of
  `settings.set` now needs `admin`; the remaining fields are unchanged, and the web UI already holds
  `admin`.
- **`ConfidentialViewVaultBalanceResponse` and `StealthUtxosDecryptValueResponse` carry a new
  `searched` field.** Additive on the wire; Rust callers that construct either response must set it.
- **Rust API** — `WalletStoreReader::webauthn_is_user_registered` is now
  `webauthn_has_any_registration`; `WebauthnAlreadyRegisteredRequest` drops `username` and
  `WebauthnFinishRegisterRequest` drops `requested_permissions`.

### Consensus

- `feat!` — **A validator that stops proposing is skipped as leader** instead of costing the network
  a timeout each time its slot comes round. Its votes keep counting, and it gets its slot back once
  it is seen participating again. (#2652)
- `feat` — **A node withholds its vote from a proposer it caught equivocating.** (#2652)

### Wallet

- `fix!` — **Any process that could reach a WebAuthn wallet's RPC port could enrol itself as an
  admin.** Enrolment is now refused once the wallet has a credential. (#2671)
- `fix!` — **Choosing which indexer the wallet trusts now takes an administrative token.** A
  preference-level permission could decide which server the wallet believes is the chain, and the URL
  itself was unchecked. (#2673)
- `fix` — **JSON-RPC parameters are no longer written to the log.** Under the shipped log config an
  imported spending key was left in plaintext in `json_rpc.log`. (#2673)
- `fix` — **One balance-recovery request can no longer occupy a thread indefinitely.** The
  brute-force value scan is bounded whatever the caller asks for, a vault's proof count is bounded,
  and the work no longer runs on a runtime worker thread. (#2673)
- `feat!` — **A balance recovery now reports which values it searched**, so an undecryptable balance
  can be told apart from one the search never reached. `confidential.view_vault_balance` and
  `stealth_utxos.decrypt_value` both gain a `searched` field. (#2673)

### Engine

- `feat!` — **A component's owner can now replace its owner rule**, including handing ownership to
  someone else or setting it to `None`, which is final. (#2677)
- `fix!` — **`ComponentManager::get_owner_proof` returns `Option<Proof>`** and no longer panics for a
  component whose owner is not a single public key. (#2677)
- `fix!` — **An `m_of_n` rule must require between 1 and all of its requirements.** A zero threshold
  used to admit everyone and one above the count admitted no one; both are now rejected. (#2678)
- `fix!` — **A deeply nested CBOR payload can no longer crash a validator**, including one hidden in
  a published template's definition. (#2666)
- `fix!` — **CBOR integers the encoder cannot produce are rejected on decode.** (#2666)
- `fix!` — **Removes undefined behaviour in how nested calls share the runtime.** (#2667)
- `fix!` — **A corrupted or stale module cache file is recompiled instead of loaded.** (#2668)
- `fix!` — **Closes the rest of the engine review**: a multi-scalar multiplication priced by only
  one of its arguments, amount arithmetic that could wrap, and four panic sites beside the
  execution path. (#2672)
- `feat` — **Templates compile in the background** as soon as a node learns it will need them,
  instead of inside the block that first calls them. (#2660)
- `perf` — **Writing a compiled template to the disk cache no longer blocks execution.** (#2661)
- `fix` — **Module cache and engine log lines reach the engine log** instead of being dropped.
  (#2663)

### Other

- `chore` — **All open dependency advisories are closed**, and advisories now fail CI. (#2670)
- `docs` — **New guide: burning Minotari and claiming TARI.** (#2680)

## [0.41.1](https://github.com/tari-project/tari-ootle/compare/v0.41.0...v0.41.1) (2026-09-21)

The consensus audit release. It closes the ways a byzantine leader could fork a committee, stall it
or crash its replicas, and stops a peer deciding how much work a node does for it. Also: a wallet
send that could hang the daemon, a disk cache that only ever grew, and a queryable log of what a
validator saw go wrong.

### ⚠️ Upgrade notes

- **Coordinated upgrade required.** Consensus and execution both change in ways that cannot be
  epoch-gated, so every validator and indexer restarts on the new binary together. No reset.
- **Operators — the memory budget rises.** The in-memory module cache default moves from 200 MiB to
  1 GiB, taking the node's enforced budget to roughly 2.3 GiB and the RAM it asks of the machine
  from \~2.3 GiB to \~3.5 GiB.
- **Operators — two new config sections**: `templates.max_disk_cache_size_bytes`
  (default 10 GiB, and the indexer gains a `templates` section of its own) and
  `[validator_node.diagnostics]`.
- **Template authors** — a non-fungible's `data` or `mutable_data` can no longer hold a `BucketId`,
  `ProofId` or address allocation.
- **Rust API** — `WasmModuleCache::open` takes a `cap_bytes` argument,
  `RuntimeError::transient_in_component_state` is now `transient_value_in_substate`, and
  `TemplateBlob` is `MaxBytes<MAX_TEMPLATE_BLOB_WIRE_BYTES>`.

### Consensus

- `fix!` — **Fixes a possible committee split**, where a byzantine leader could get two conflicting
  branches of the chain committed. (#2635)
- `fix!` — **A byzantine leader can no longer make replicas vote for a transaction an honest leader
  would have deferred.** (#2650)
- `fix!` — **A byzantine leader can no longer crash every replica's consensus worker**, repeatedly.
  (#2651)
- `fix!` — **Substate lock checks are tightened**, closing a gap the audit found in how output
  locks are granted. (#2650)
- `fix` — **A committee member can no longer take back a vote it has already cast** to break a
  quorum that is forming. (#2649)
- `feat` — **Equivocation is recorded as evidence** when a committee member votes two ways, visible
  as a diagnostic event, a Prometheus counter and in db-inspector. Nothing acts on it yet. (#2649)
- `fix` — **A node that crashes just after voting can no longer vote again at that height.** (#2649)
- `fix` — **Only committee members can feed a node's consensus**, and a response is accepted only
  from the peer that was asked. (#2646)
- `fix` — **A peer can no longer decide how much memory and work a node spends on it** — catch-up
  responses, buffered messages and stored votes are all bounded. (#2647)
- `fix` — **A leader that is ahead of the committee can still end its view**, where it previously
  had to wait one out. (#2638)
- `refactor` — **A commit proof is now a fixed size**, small enough that a long stall cannot push it
  past what the base layer will verify. (#2643)

### Engine

- `fix!` — **Transaction-scoped ids can no longer be stored in non-fungible data**, where they would
  outlive the transaction that named them. (#2634)
- `fix!` — **Anyone may call `deposit_with_auth`**, which is the point of the method — it was locked
  to the account owner, the one caller who never needs it. (#2627)
- `feat!` — **The compiled-template caches are bounded.** The on-disk one only ever grew, and would
  have reached about 29 GiB at 10,000 templates. (#2619)
- `perf` — **Templates are compiled before they are needed**, and a cached artifact is written
  off the execution path, so a transaction no longer waits on a cold compile or a disk flush.
  (#2660, #2661)
- `refactor` — **The maximum published-template size can now be changed** without making larger
  already-published templates unreadable. (#2629)

### Wallet

- `fix` — **A wallet holding many equal-valued outputs could hang the whole daemon** while selecting
  inputs for a send. The search is now capped. (#2639)

### Validator observability

- `feat` — **A validator records its own abnormal moments** — leader failures, no-votes, consensus
  errors, sync transitions, panics — in a bounded event log, queryable over JSON-RPC and in the web
  UI. (#2644)

### Release tooling and CI

- `feat` — **Release checklists, plus a pre-tag gate and a post-tag dashboard**
  (`scripts/release_check.py`, `scripts/release_status.py`). (#2630)
- `fix` — **The release build selects packages**, which is why v0.41.0 shipped no Windows binaries.
  (#2631)
- `fix` — **A failed required build leg turns the tag run red** instead of reporting green over an
  incomplete draft. Tag builds also restore the cargo cache, riscv64 is dropped, and windows-arm64
  links again. (#2632, #2633)
- `fix` — **The swarm burns funds into the wallet daemon**, not the console wallet. (#2628)
- `fix` — **The tariswap bench stamps a distinct nonce per transaction**, so identical calls no
  longer collide on one id. (#2626)

### Tests

- `test` — **Within-epoch catch-up sync has a cucumber scenario**, covering over real networking
  what only the in-process harness covered. (#2648)

## [0.41.0](https://github.com/tari-project/tari-ootle/compare/v0.40.2...v0.41.0) (2026-09-16)

The security release. Four waves of an execution-engine audit close every fund-theft and
validator-kill finding that was open against the engine — a callee's vaults leaking into a caller's
scope, a stealth UTXO spendable more than once in one transaction, account squatting, proofs
authorising frames that were never handed them, and a dozen ways a submitter could abort every
validator that touched their transaction. Alongside them: a wallet can finally spend a balance split
across many stealth UTXOs, the indexer follows each shard group's tip instead of polling for state,
and the WASM meter starts charging for work it was letting through free.

### ⚠️ Upgrade notes

**A coordinated upgrade, not a reset.** Esmeralda takes a scheduled `ProtocolVersion::V1` activation
at **epoch 11086**, which is what lets the hashed-schema changes — a receipt's `exhaust_burn`, a
resource's `auth_hook_updater`, the block header and vote shape — pivot on an epoch boundary instead
of mid-epoch. Substates created under V0 keep hashing under V0. Two conditions: every validator is on
the new binary *before* epoch 11086 (`check_activation_schedule` refuses to start a node whose
schedule disagrees with what it has already run past), and esmeralda must never have run a
post-#2520 binary while still on V0 — a receipt committed that way is hashed with `exhaust_burn` and
no epoch-granular activation can describe it.

The stricter requirement is separate: the **ungated** engine changes — metering rates, the weight
floor, event payloads, the proof scope model, the account-ownership gate — switch at *binary
deployment*, not at an epoch boundary. Two validators on different binaries compute different
receipts for the same transaction, so the fleet upgrades and restarts together.

- `fix!` — **Proofs reach a frame only as arguments.** A top-level instruction no longer copies the
  transaction's workspace proofs into a callee's frame: a method rule is evaluated at the call
  boundary and those proofs are revoked immediately after. A template method that acts on a
  badge-guarded resource must now take the badge as a `Proof` parameter. The builtin account gains
  `_with_auth` variants of every affected method and the wallet and SDK flows are migrated onto them;
  a deployed third-party template exposing no proof-taking method needs updating before those flows
  work again.
- `feat!` — **The authorization signature cap rises from 16 to 1024**, the stealth input ceiling.
  Transactions carrying 17–1024 signatures are now admitted where they were rejected at ingress and
  in block validation, so every node must run this before any node submits one.
- `feat!` — **Publishing a template costs execution points**, charged before the compile runs at
  `140_000_000 + 2100` per binary byte — `hello_world` comes to ~0.72 TARI.
  `max_template_binary_size_bytes` drops **1.5 MiB → 1 MiB**, and a publish in the **fee
  instructions is refused outright**. Block weight budgets are re-denominated with it (a call now
  weighs at least `INVOCATION_FLOOR` = 30): `max_block_weight` 10000 → 24000 and
  `max_block_validation_weight` 15000 → 36000, holding the same ~160 commands per block and the same
  ~3.7 s of propose-time execution.
- `refactor!` — **Node eviction and `epoch_end_spread_blocks` are removed.**
  `ConsensusConfig::enable_eviction_proposal`, `ConsensusConstantsFile::missed_proposal_evict_threshold`
  and `epoch_end_spread_blocks` are gone from structs that are `deny_unknown_fields`, so **a node
  config or localnet constants file still setting any of them fails to load**. Drop the lines.
  Missed-proposal suspension and recovery are untouched.
- **Operator note — a byte cap at ingress narrows a wire parameter.** New
  `ConsensusConstants::max_transaction_size_bytes` (1.75 MiB) is enforced at ingress and
  `max_gossip_message_size` is derived from it, so gossip messages drop **2 MiB → 1.77 MiB**: a node
  on the new limit cannot decode a frame an unupgraded peer relays. Mainnet
  `base_layer_confirmations` also drops 1000 → 780, taking a burn claim's wait from ~33 h to ~26 h
  and landing the lag on an L1 epoch boundary.
- `feat!` — **Builtin event payloads shrink.** `std.resource.{create,update_nonfungible_data,
  update_metadata}` now carry an empty payload and `std.vault.{deposit,withdraw}` carry only
  `amount`. The indexer's `resource_address` event filter is derived from `substate_id` alone, so it
  matches the `std.resource.*` family and **no longer matches vault events** — a subscriber wanting
  one resource's transfers filters on the vault's `substate_id`, which is the more precise
  subscription anyway. `events.resource_address` is NULL for vault events going forward; existing
  rows are untouched.
- **What breaks on esmeralda without a reset**, all accepted as testnet costs: a deployed template
  calling the retired `EngineOp::SignatureInvoke` (discriminant `0x10` reserved), or whose binary
  lacks the `tari_tdef` custom section, since the ABI is no longer read from guest memory; a
  component whose state already holds a `BucketId`, `ProofId` or address allocation, which can no
  longer be written to; and any substate already over 1 MiB, which is rejected on touch until a
  transaction brings it back under the limit. Indexer economics accumulators are in the old fee units
  until a resync.
- **Operator note — wipe the WASM artifact cache** (`wasm_cache/`) on any node built from
  `development` since #2589. `ENGINE_FINGERPRINT` stays at `v5` while the entry header grew from 8 to
  48 bytes, so a leftover file is read with the wrong layout. It fails its new CRC and self-heals,
  but wiping is the clean move.
- `fix!` — **An underfunded transaction now aborts as `InsufficientFeesPaid`** where WASM or native
  metering exhaustion previously reported `ExecutionFailure`, so a wallet can tell "resubmit with a
  bigger fee" from "this will never work". The reason rides in `Decision::Abort(..)` and the
  prepare-vote path compares the whole decision.
- `refactor!` — **API breaks worth naming:** `tari_bor::encoded_len`/`encoded_len_with` return
  `usize` rather than `Result`; `derive_fee_pool_address` returns `Result<_, InvalidFeePoolShard>`;
  `ShardGroup`'s `Deserialize`/`Decode` go through `new_checked`, so an inverted group is a decode
  error; `GetSubstatesBatchResponse` becomes a `oneof` and `GetSubstatesBatchRequest` gains
  `include_proofs`; `RpcClientConfig` gains a public field; `IdProvider`/`ObjectIds`/`EntityIdProvider`
  take `&mut self`; `SubstateCache::read` loses its `version` parameter; `tari_ootle_wallet_sdk`
  gains a required trait method.
- **Build note — Windows ships the wallet daemon only.** `wasmer-compiler-cranelift` 7.4 is a
  `compile_error!` on Windows, so the fee table and the static template-def extractor moved down to
  `tari_engine_types` and the validator node and indexer stay Linux/macOS. Intel macOS is dropped
  from the release matrix: `tari_ootle-*-macos-x86_64.zip` and `tari_ootle-*-macos-universal.zip` are
  gone and `macos-arm64` is no longer best-effort. Windows code signing is still failing on an
  expired Azure Trusted Signing secret, which is a portal change rather than a code one.

### Wallet

- `feat!` — **A fragmented balance is spendable again.** A key-path stealth spend authorizes each
  input with its own one-time key, so spending *n* stealth inputs takes *n* signatures. At a cap of
  16 that made the signature cap — not `STEALTH_LIMITS`, which admits 1024 inputs — the binding limit
  on a multi-input spend, expressed in the wrong units and in a crate a wallet author reading the
  stealth limits would never consult. A wallet whose balance was split across more than 17 stealth
  UTXOs could not spend it in one transaction, and a coinjoin was capped at 17 participants. The cap
  is now 1024, made affordable by verifying a transaction's whole signature set as one batch: one
  multiscalar multiplication over `2n + 1` terms in place of *n* double-base multiplications, ~3x at
  the cap with the per-signature cost falling as the set grows, and **2.6x cheaper to refuse** an
  invalid set than the per-signature path it replaces. Weights are hash-derived rather than sampled,
  so a validity predicate a committee votes on does not depend on local randomness. A spend at the
  cap costs 22,628 of the 24,000 weight a leader packs, so weight — not the count — is what stops one
  monopolising a block.
- `fix` — **A transfer and its fee now share one input budget.** Selection used
  `STEALTH_LIMITS.max_inputs`, the cap on a single *statement* (1000), but what bounds a wallet is
  the per-*transaction* total (1024) — and a transfer that cannot source its fee from its own
  revealed remainder carries a second statement whose inputs come out of that same total. Both
  selections were capped independently, so a fragmented wallet could build a transaction of up to
  2000 inputs against a ceiling of 1024, which the engine refuses and ingress refuses before that:
  the wallet building what the network will not take. Now `MAX_TRANSFER_INPUTS` = 960 and a
  `FEE_INTENT_INPUT_RESERVE` of 64, held back unconditionally — whether a merged statement fits the
  fee-intent credit is only known after selection, and a selection that had already claimed the whole
  budget could not fall back.
- `feat` — **Transaction finality is driven from the indexer's event stream.** The transaction
  service learned of finality only by polling the indexer for every pending transaction every 5 s. It
  now subscribes to `/events` and queries a transaction's result the moment a `TransactionFinalized`
  notification names it. An aborted transaction writes no substate and is silent on the stream, so
  the 5 s poll stays as a backstop — but while the stream is connected it only queries transactions
  pending longer than `silent_transaction_timeout` (10 s). Commits are reported as soon as the
  indexer's stream delivers the receipt, an abort is noticed within ~10 s instead of ~5 s, at a third
  of the previous query load. `/events` has no replay, so each reconnection requests a full check.
- `fix` — **A UTXO scan could silently skip outputs** — no error, no gap in the frame sequence, and
  nothing to notice after the fact. Two independent causes in the `/utxos/stream` resume protocol.
  `state_version` is stamped per sync *batch*, so every UTXO a block touches on a shard shares one
  version and a `LIMIT n` cut landing inside a version group reported that group's version as the
  watermark — the next request's `> V` filter then dropped the rest of the group, and one busy block
  on a shard was enough. And `EndOfShard.max_state_version` came from `MAX(state_version)` over the
  whole shard, ignoring `from_epoch`, `unspent_only` and truncation, so a truncated pass jumped its
  cursor past its own undelivered remainder. Reads now end on a version boundary, and truncation is
  the server's answer (`has_more`) rather than each client's inference.
- `fix` — **A missing substate answers `NotFound`, not a general error.** A caller polling for
  something that does not exist *yet* — an account it has just created, an input whose creating
  transaction has not reached the indexer — could not distinguish that from the wallet being broken,
  and only one of the two is worth retrying. The distinction was already carried by
  `SubstateApiError`'s `IsNotFoundError` impl and simply never reached the JSON-RPC layer.
- `fix` — `X-Accel-Buffering: no` on `/events`, `/transactions/events/stream` and `/utxos/stream`;
  nginx and the proxies following its conventions buffer upstream responses by default, which on a
  long-lived SSE stream means indefinitely. `/utxos/stream` declares its negotiated content type
  (`application/x-protobuf` or `application/x-ndjson`) instead of always answering
  `application/octet-stream`.
- `feat` — `put_workspace` alias on the transaction builder.

### Indexer and state sync

- `feat` — **Follow mode: the indexer stops polling.** Each shard group holds a `sync_state` stream
  open past the validator's tip and receives transitions as they commit, so cache invalidation
  latency drops from one sync round (~60 s) to roughly **one block**. Shard groups run concurrently
  under a `FuturesUnordered`; each winds its own stream down between messages on an epoch advance,
  syncs the new epoch's checkpoints, re-resolves its committee and reopens from the cursor it holds.
  A global re-plan happens only when the set of shard groups itself changes. Keepalives re-stamp the
  watermark of every shard a stream has closed off, so a quiet shard stays served for as long as its
  validator keeps answering and `state_sync_stream_deadline` (now 600 s) is only how often a quiet
  stream is reopened.
- `feat` — **Per-request deadlines and keepalives made it possible.** Both were already per-request
  fields on the wire, but the only way to set either was `RpcClientConfig`, fixed when the session is
  created — and `RpcMultiPool` caches one client per peer, so buying a long deadline for one
  long-lived stream applied it to every ordinary read on that session. New ACK keepalive frames let
  an idle streaming response prove liveness *within* its deadline rather than extending it; before,
  a responder with nothing to send was indistinguishable from one that had died. Restoring the
  framework's dead test suite (~1,900 lines behind two commented-out `mod` lines) turned up several
  pre-existing bugs, fixed here: read timeouts that restarted on *every* frame including keepalives,
  so asking for keepalives made the client wait longer and an idle stream never timed out at all; a
  refused session reported as `Ok`; a fixed budget of twenty discarded stale frames tearing down a
  whole pooled session; and a server that could not be driven without a libp2p transport.
- `fix` — **A `sync_state` responder answers only for shards it stores, at the epoch of sending.** An
  unbounded request for shards a node no longer serves streamed no transitions — because none arrive
  for those shards any more — and then closed each shard off with a completion marker. The indexer
  takes a completion marker as evidence that a shard is level with its committee, so that silence
  read as freshness and the cache kept serving values it believed current. Follow mode makes this
  load-bearing: a held-open stream spans epoch boundaries, and "peer went quiet" must read as
  *unknown*, never as *caught up*. A peer-attributable failure now skips only that shard group rather
  than costing every other group its state sync.
- `fix` — **Three ways a stale value could be installed as the live head**, all closed. A committee
  member that is behind answers with a version this indexer has already watched the substate pass —
  legitimately, from its own point of view — and the transition had already deleted the cached row
  that would have ranked the answer down, so a write below the version the stream has shown is now
  refused. A destroy with no successor no longer admits an `Up` at the destroyed version while still
  admitting a `Down` at it. And a finalized transaction result retires what it created or destroyed
  ahead of the stream, which is what the `transfer.feature` "substate does not exist" failures were:
  the wallet asked whether a destination account existed, that nonexistence was cached, it learned
  the transfer committed, and read back the stale answer.
- `feat` — **Substates the committee agrees do not exist are cached.** `DoesNotExist` is the most
  expensive lookup the indexer makes: `Up` and `Down` return on the first acceptable response, but
  absence has nothing to prove against the state tree, so it is settled by `f + 1` agreement and
  walks that many committee members — every time, because it was also the one result the cache would
  not keep. Recorded as a row with no version rather than a sentinel, so `Option`'s own ordering
  gives the head-ranking rule for free. Served only while the shard's stream is demonstrably alive
  (`state_sync_keepalive_interval × 3`), because a nonexistence is correct at the instant it is taken
  and false ever after; transaction receipts are excluded, since they are the bulk of the stream by
  count and are answered from the indexer's own tables anyway.
- `feat` — **Committee members are raced on a substate read**, up to `READ_RACE_WIDTH = 3` in flight,
  settling on the first response that decides the read. Members were asked one at a time, so an
  unreachable first pick waited out the full 10 s connect timeout — on a small committee, a 1-in-n
  chance per read of a multi-second stall. The decision rules move into one `CommitteeReadTally`, and
  `DoesNotExist` now settles at `f + 1` throughout rather than needing `f + 2` on the way through the
  loop.
- `feat!` — **The batched substate read path carries proofs.** `get_substate_batch` streamed bare
  values, so every batch result was written unverified — and with proof verification on the read path
  refused those entries and refetched singly, so the batch populated a cache it could not then use.
  `SubstateProofGenerator` hoists the parts that do not vary per substate out of the loop: 50
  substates across 50 distinct shards costs ~449 µs against ~10.68 ms one-shot, which also means one
  batched request is ~25x cheaper for a validator to serve than the 50 single reads it replaces. Two
  responder defects fixed with it — it never checked it stored the requested ids, and `missing` was
  logged and dropped rather than put on the wire.
- `refactor!` — **The cache serves only the head.** The indexer is a gateway to the network's current
  state, not to its history, so a lookup naming a version is only ever asking whether that version is
  still current; what the head says about it is decided once, in `SubstateCacheEntry::answer_at`.
- `feat` — Cache refusals, invalidations and evictions are logged and counted. A read refused because
  the shard's watermark was missing or stale came back as `Ok(None)`, indistinguishable from an empty
  cache, so an indexer whose every read had started costing a committee round trip gave no hint why.
  `api_sse_connections_active` gauges streaming connections per endpoint — the principal load signal
  from wallets now that the daemon follows `/events` — and `api_http_response_body_size_bytes` was
  constructed and observed but never registered, so it was exported nowhere.
- `fix` — A shard group with no committee answers 503 naming the group rather than a masked 500, and
  a spent version answers 404 rather than 500. A `resource_address` entry in a *template's* event
  payload can no longer make an event match a resource filter.
- `fix` — **State is served from the current committee and validated against the previous.** Only the
  quorum that makes an `EpochCheckpoint` valid needs to be the previous committee; using it to pick
  serving peers preferentially targeted validators that may have left the register, while continuing
  members of the same shard group hold identical state and are `Running`. `SyncSource` orders
  continuing members, then members that joined at this epoch, then departed prev-only members as the
  full-turnover fallback, each tier shuffled.

### Execution engine — security

Four audit waves. Every item is reachable by an ordinary submitter unless stated, and each has a
regression test verified to fail on the pre-fix code.

- `fix!` — **A callee's vaults no longer leak into the caller's scope.** `include_owned_in_scope`
  seeded a callee frame with every substate reachable from the component's state, and
  `update_from_child_scope` extended the caller's owned set with the callee's whole set on pop. So a
  template could call any `allow_all` method on a victim (`Account::get_balances`), come away with
  the victim's vault in its own scope, and `withdraw_all()` — TARI's withdraw rule is `AllowAll` — or
  persist the victim's vault id into its own state permanently. Component-reachable substates now
  live in a separate `component_owned` set, in scope for that frame alone. Buckets and proofs no
  longer merge upward either: a frame hands back only what it names in its return value.
- `fix!` — **A stealth UTXO could be spent more than once in one transaction.** `WorkingStateStore`
  kept no spent set its own reads consulted, so `exists()` answered from the immutable input snapshot
  and a downed UTXO still read as present. Three spends followed: one UTXO listed *n* times in a
  single statement — the inputs fold positionally into the excess, so a spender who knows the mask
  builds a valid balance proof for *n·v* — up to 65 statements over one UTXO in one transaction with
  one down and *k* output sets, and spend-then-`StealthUtxoBurn`, whose diff carried both a down and
  an up@v+1 of the same address.
- `fix!` — **Proof access was unscoped, and `SetVaultFreeze` froze any vault.** Proof ids come from a
  transaction-wide counter, so a component called by a frame holding a proof could name it by id and
  authorize with a badge it was never handed, or read its amount, resource and non-fungible ids.
  Separately, `SetVaultFreeze` authorized `Freeze` against a resource and then write-locked any vault
  id without checking what it held — so anyone could publish a resource with
  `freezable(rule!(allow_all))` and freeze any vault on the network, a TARI vault included, leaving
  its owner unable to withdraw or pay fees. Network-wide, and cheap.
- `fix!` — **Attacker-reachable panics are removed from execution.** The release profile is
  `panic = 'abort'` with `overflow-checks = true`, so each of these stopped every validator that
  executed the transaction: `schnorr_verify` on `PublicKey::Zero`; guest-controlled pointer
  arithmetic at publish (a ~50-byte module declaring `_ABI_TEMPLATE_DEF` as `-1`); resource balance
  overflow, including the locked/unlocked pair that bounding only the unlocked field left open; and
  `FeeBreakdown::add`. Two more in the same file: `lock_all`'s `Confidential` arm copied the revealed
  amount where it moved it, so taking and dropping a proof over a confidential vault **doubled** its
  revealed balance; and its `Stealth` arm returned the wrong container type, so every proof over a
  stealth vault — TARI included — aborted the transaction. A workspace-wide
  `clippy::arithmetic_side_effects` sweep (962 hits, every one read in context) closed the rest,
  including two wallet daemon RPCs that could crash the daemon (`claim_fees` with `shards: [0]`) or
  hang it allocating ~4 billion shard ids (`get_fees` with an inverted shard group).
- `fix!` — **Template modules are validated before they are instantiated.** `finalize_loaded_module`
  instantiated an untrusted module and validated it afterwards, and the legacy ABI path read a
  template definition out of guest-controlled linear memory — both on the `PublishTemplate` path.
  Table types were passed through untouched, so `table.grow` with a delta of `0xFFFFFFFF` asked the
  host for tens of gigabytes at a cost of two metering points. Also: `tari_alloc` and `tari_free` are
  now inside the metering window, return values are capped at `max_call_size`, and an operator the
  metering table does not price costs 1000 rather than 1.
- `fix!` — **Limits the engine documented but did not enforce on every path.** `check_write_allowed`
  now lives in a `try_lock` helper every lock passes through (five sites took a write lock without
  it); `max_substate_size` binds on mutation as well as creation, so a vault's non-fungible id set
  can no longer grow past 1 MiB one deposit at a time; and a new `max_event_size_bytes` (2 KiB)
  bounds an event payload, which the receipt could not reject for being oversized because it is built
  after fees settle. Transient ids are also rejected in component state — a `BucketId`, `ProofId` or
  address allocation written there reaches the ledger where it can only alias an unrelated object of
  a later transaction, and `invoke_resource_access_hook` passes component state into the hook frame
  as an *argument*, where a tagged proof id is treated as an authorizing proof.
- `fix!` — **Resource and proof lifecycle corrections.** A bucket whose funds a proof has locked can
  no longer be consumed by `Bucket::join`, `PayFee::FromBucket` or the stealth-transfer
  revealed-funds path. `GetOwnerProof` works on a component created earlier in the same transaction.
  A resource's auth hook can read the resource it guards — the write lock is released across the hook
  call. `validate_finalized` tests confidential vaults with `has_locked_funds()` rather than
  `locked_balance()`, which reports zero for hidden amounts.
- `fix` — **The workspace is deterministic and lock scope is enforced.** `Workspace.items`,
  `Workspace.proofs` and `address_allocations` were hash collections iterated on paths that reach
  consensus. Separately, `CallScope`'s lock-scope methods had no callers, so `DanglingSubstateLocks`
  was unreachable and a callee could leak a lock and grief the rest of the caller's transaction; the
  one place the engine really leaked a lock is fixed with it, so two `ClaimValidatorFees` against one
  pool in a transaction now succeed.

### Execution engine — pricing and metering

- `perf!` — **Engine responses cross the WASM ABI as their encoding, not a `Value` tree.** The host
  built the tree with an encode-then-decode and the guest tore it down with another, on a path where
  the guest's half is metered. Carrying `tari_bor::RawCbor` instead: a tariswap swap **−53%** guest
  metering points, an account balance read −49%, account create + fund −23%. Points are user fees, so
  that is a direct cost reduction. The wire does not move and a published template keeps working
  unchanged; only a recompiled one gets the saving. This is also what rejected the original zero-copy
  (rkyv) plan — per-byte marshalling turned out to be near free, and the cost was per call.
- `feat!` — **Bulk memory and table operators are charged by length.** `memory.copy`, `fill` and
  `init` were priced at a flat 2–4 points regardless of the length operand, so the meter bounded a
  template's instruction count and not its work — on the order of 70 TB of `memory.copy` fit the 250M
  per-transaction budget. A `BulkMetering` middleware emits an inline length-proportional charge
  against the same metering global before each bulk operator runs: 1 point per byte, 16 per table
  element.
- `feat!` — **Template instantiation is priced per data-segment byte, not per binary byte.** Compiled
  code is laid down once at publish; the faucet (151 KiB), liquidity pool (322 KiB) and account
  (530 KiB) all instantiate in the same ~0.015 ms, so pricing off `code_size()` would have
  overcharged the account template by **18x** on every instruction of every transaction.
  `memory.grow` is repriced with it — wasmer grows by mapping and the zeroing is the OS's, lazily on
  first touch, so the work is per *call* — and the builtins now declare the memory they use rather
  than taking a grow per instantiation for a page they always need. A faucet claim's WASM points:
  272,989 → 94,321 → **76,264**.
- `feat!` — **Native intrinsics.** Templates had no hashing at all and no group or scalar arithmetic,
  so anything cryptographic had to be compiled to WASM at roughly ten times the native cost — a
  Groth16 verification measured at ~112M metering points against ~9.9M natively. Ristretto and scalar
  arithmetic, MSM, four hash functions with a `_parts` variant for Merkle walks, and Schnorr
  verification. Every intrinsic is a pure function of its arguments, which is what lets the engine
  price one *before* running it; they are addressed by a permanent numeric `IntrinsicId` behind a
  single op, so adding one later changes no wire type and leaves every published template working.
  Signature verification moves onto them, from a flat 10 µT fee charge and zero metering points to
  `NativeExecutionPoints::PER_SCHNORR_VERIFY`, counting against the block execution budget.
  *The prices are provisional* — derived from the existing `PER_INPUT` calibration, not measured.
- `feat!` — **The exhaust burn is a share of what was collected, not a surcharge on top.** The fee
  table alone is now the user's price; the rate splits what was collected (`B = ⌊F·s/10_000⌋`, every
  network at 500 bps). `FEE_ESTIMATE_ALLOWANCE` drops 25 → 12, `FeeReceipt` gains `exhaust_burn`, and
  `FeeSource::ExhaustBurn` becomes `Reserved` at the same index with a JSON alias so existing
  receipts still render.
- `fix!` — **A receipt's `exhaust_burn` is hashed only from protocol version 1.** The field was added
  with `#[cbor(default)]` so old receipts decode, but the substate hash preimage is borsh and the
  derive writes every field — so a pre-change receipt re-hashed with an extra `0` that the committing
  node never covered, and any node deriving a receipt hash from its value disagreed with the
  quorum-signed state roots. Found by resyncing a validator across a localnet upgrade: 179 of 380
  receipt leaves hashed differently and a fresh validator could not sync at all.
- `perf` — Thread-safe primitives are dropped from the strictly single-threaded execution path,
  taking a heap allocation off every call-frame push.

### Execution engine — authorization

- `feat!` — **Caller identity is a badge, as in Radix.** It was a predicate evaluated once at method
  entry, so "resource R may only be withdrawn while executing on behalf of A" was inexpressible — the
  gate had to be replicated on every holder of R and was consumed at the door. Two virtual resources
  are reserved and stamped into a callee's scope by `push_frame`, so the identity holds for the
  frame's lifetime and is checkable at every auth point, resource rules included. Never inherited,
  not capturable as a `Proof`, and the addresses are unforgeable. Three vulnerabilities were fixed
  with it: hook frames run in `FrameWriteMode::OwnComponent`; a pushed frame inherits its parent's
  write mode, closing a sandbox escape; and `Recall` must match the vault's resource, where
  `recallable(allow_all)` could previously drain a vault of any other resource.
- `feat!` — **Account ownership is gated on the signer badge.** `CreateAccount` derived the canonical
  address for any public key and forwarded a caller-supplied `owner_rule`/`access_rules`, so a
  squatter could create the victim's account ahead of them, name itself the owner, and collect every
  subsequent deposit — including the ones the victim's own senders make. Custom rules now require
  that key's signer badge, and `Account::create` is no longer reachable as a `CallFunction` or
  through `TemplateManager::call`. Creating an account on the default rules stays permissionless, so
  deposits to an account that does not exist yet still work.
- `feat!` — **A resource's auth hook can be replaced or removed.** The hook was fixed at creation and
  runs on nearly every resource action, so one that panics, denies unconditionally or fails to decode
  its arguments took the whole resource offline and made the balances in its vaults unspendable —
  with no recovery at all if its component was created under `OwnerRule::None`. `ResourceAccessRules`
  gains `auth_hook_updater`, defaulting to `UpdateRule::Locked`, so today's immutability is preserved
  for every existing resource. The hook being replaced is deliberately not invoked.
- `feat!` — `caller_component(addr)` / `caller_template(addr)` rule requirements land first (#2503),
  and proof-taking `_with_auth` account methods ship ahead of the proof-scope change so call sites
  could migrate before the protocol flipped.

### Consensus

- `fix` — **A leader's proposal is anchored entirely at the state anchor.** When a leader fills a
  timeout gap with a dummy chain the candidate extends from the justify block, but the proposal
  batch, the pool query, foreign proposal selection, the change set and command generation still read
  at the highest seen block — an orphan the candidate abandons, whose pool records carry stages no
  replica reproduces. In the same class, a `drain(..)` was discarding every pending pool update and
  foreign pledge the proposer had just recorded, so the leader committed to a fee no replica
  computed: nobody voted, the next leader rebuilt the identical block from the same still-pending
  inputs, and the committee wedged at `high_qc = NodeHeight(6)` until nextest's 600 s kill.
- `fix` — **A foreign proposal that fails to process while proposing is dropped and rejected.** The
  atom had already shipped into `commands` before processing, the failure arm only logged, and
  nothing recorded the proposal as proposed — so the next leader selected it again, the same
  deterministic failure repeated, and another unvotable block shipped, with no self-clearing path.
  Only a *validation* failure condemns a proposal; a storage or epoch-manager error retries.
- `fix` — **A validator whose shard group changes can actually sync.** The refusal to open the next
  epoch was an `Err` returned from inside the write transaction that had just saved the epoch
  checkpoint, so the checkpoint was rolled back on every member on every attempt — and `check_sync`
  then answered `UpToDate`, because a node whose shard group moved is behind by neither height nor
  epoch. Sixty seconds of a six-validator swarm splitting into two committees, with the epoch never
  advancing and the joining validator never getting its checkpoint.
- `fix` — **Justified-block evidence is re-recorded on the surviving branch.** The "already
  justified" guard was a persisted per-block flag stamped by the first block to justify it, certified
  or not — so when that branch was abandoned the evidence went with it, and a multi-shard transaction
  sat at `LocalAccepted` with `is_ready=false` forever while its shard group proposed empty blocks.
- `fix!` — **Unauthenticated peers can no longer abort or restart the consensus worker.** One
  Proposal with `justify.height = u64::MAX` plus a timeout certificate aborted every validator that
  received it, and three handlers propagated errors reachable from unauthenticated gossip into the
  worker's fatal catch-all, dropping it into `Failure → Sleeping (5s) → Initialising` on demand.
- `fix` — **An `EndEpoch` hash is ratified from an observed boundary, not an activated epoch**, so a
  node that has scanned the boundary block but is behind on applying epoch activations stops
  no-voting. A deferred end-of-epoch now also resumes on the worker's 10 s periodic tick rather than
  waiting for a whole scan to complete. Sync-class errors are no longer published as consensus
  failures.

### Node, networking and swarm

- `fix` — **Connections that stop answering pings are closed.** `libp2p-ping` reports failures and
  leaves the connection open — the policy decision belongs to the user, and we were not making it —
  so a connection that could no longer carry traffic was held until the kernel exhausted
  `tcp_retries2`, roughly 15 minutes during which every message routed over it was silently lost. Hit
  on a local swarm when a VPN interface was torn down: one validator lost its path to three of six
  peers, missed every proposal those peers led, and saw-toothed behind the chain for sixteen minutes
  — *while holding healthy connections to the same peers* that traffic never used, because
  `obtain_message_channel` returns the existing sink. Default 3 consecutive failures.
- `feat` — **The validator node's memory ceiling drops 3.2 GiB → 2.4 GiB.** ~1.4 GiB of the old
  figure was RocksDB and libp2p defaults: nine column families each with their own 64 MiB × 2
  memtable budget and 32 MiB cache, and a gossipsub send queue of libp2p's default 5000 messages
  against a 2 MiB message size. Now one shared RocksDB budget with memtables charged to the same
  cache, explicit gossipsub bounds, a startup check that logs the budget table and warns when
  `MemAvailable` is short, and metrics reporting capacity and live usage at scrape time. New
  `tari-vn-bench` grades a candidate machine on whether it can keep *voting*, not just start, and
  adds a requirements page with disk capacity and bandwidth marked **not established** rather than
  guessed.
- `fix` — A block's WASM execution points are reported in the web UI; `transactions_finalize_all`
  deleted the reverse index as it finalized, so every block a user can actually look at summed to 0.
  The WASM cache entry header is CRC-checksummed and the tempfile fsync'd before the rename — the
  header sits outside the wasmer artifact and its four shape counts are consensus inputs, so
  corruption confined to it yielded a divergent receipt with no error raised anywhere.
- `feat` — Swarm log files are paged through mmap-backed byte windows instead of being fetched whole
  on each poll, which locked up or killed the tab on a long-running swarm. A process that exits
  non-zero prints its panic message to the daemon's own stdout, logs are attributed by `InstanceId`
  rather than by longest-matching path prefix, and the console filters at `Info` while `swarm.log`
  keeps `Debug`.

### Build, CI and docs

- `chore` — wasmer 7.1 → 7.4 (Cranelift 0.129 → 0.135), unblocked by bumping the libp2p fork, which
  removed the `wasm-bindgen` pin that made 7.2+ unresolvable. Consensus impact verified against the
  diff: no new `Features`, and the metering operator cost path is byte-identical. wasmer was capped
  at `~7.1.0` first, because `^7.1.0` meant published `tari_engine` 0.39.3 and 0.40.0 did not compile
  against a fresh resolve.
- `ci` — Docker images build on tags only; every merge to `development` was kicking off a full
  multi-binary image build and GHCR push that nothing consumes. The nightly binary build sheds three
  pieces of dead configuration and moves to an off-peak cron, after scheduled runs drifted from
  ~1.7 h to ~4.5 h behind their slot.
- `test` — Several CI flakes fixed at the cause: validators no longer promote themselves to `Running`
  before their peers exist, the transaction service tests wait on events rather than the clock, and
  the harness timeout is a wall-clock bound rather than one every ignored event reset — which is why
  a livelock burned 600 s and produced a 14 GB job log instead of panicking at its declared 60 s with
  the dumps the code already emits. Plus a committee-split integration scenario, enabled by a LocalNet
  consensus constants file: nothing had exercised a committee change before, because at the devnet
  default committee size of 7 a second shard group needed fourteen validators.
- `docs` — A new **Concepts** section: ten pages covering architecture, consensus, state and
  execution, privacy, stablecoins, templates and assets, tokenomics and a glossary, with sixteen
  hand-authored inline SVG diagrams. Every factual claim cites the source path it comes from, and
  RFCs and TIPs are explicitly *not* treated as authoritative where they disagree with the code. Plus
  a claim burn guide, a vulnerability disclosure policy, and corrected fee, version and WASM guidance
  across all ten agent skills — the old publish-fee guidance was unachievable for any template, since
  `per_template_publish_cost` alone is a flat 250,000 µT.

### Crate versions

`[workspace.package].version` moves to `0.41.0` (the whole tier-3 cohort). Independently versioned
crates affected:

| crate | version |
|---|---|
| `tari_bor` | 0.15.0 → 0.16.0 |
| `ootle_serde` | 0.5.0 → 0.6.0 |
| `ootle_byte_type` | 0.12.0 → 0.13.0 |
| `tari_ootle_address` | 0.10.0 → 0.11.0 |
| `tari_template_abi` | 0.19.1 → 0.20.0 |
| `tari_template_lib` | 0.31.0 → 0.32.0 |
| `tari_template_lib_types` | 0.31.0 → 0.32.0 |
| `tari_template_macros` | 0.22.1 → 0.23.0 |
| `tari_ootle_template_metadata` | 0.11.0 → 0.12.0 |
| `tari_ootle_template_build` | 0.11.0 → 0.12.0 |
| `tari_indexer_client` | 0.41.0 → 0.42.0 |
| `ootle-rs` | 0.22.0 → 0.23.0 |
| `ootle_ledger_client` | 0.6.0 → 0.7.0 |
| `tari_ootle_wallet_crypto` | 0.42.0 → 0.43.0 |
| `tari_ootle_wallet_sdk` | 0.42.0 → 0.43.0 |
| `tari_ootle_wallet_storage_sqlite` | 0.42.0 → 0.43.0 |
| `tari_ootle_walletd_client` | 0.42.0 → 0.43.0 |

`crate_versioning.py list` and `impact` now read the crates.io sparse index, so a crate whose in-tree
version was never published is reported as already covered rather than as a phantom cascade.

## [0.40.0](https://github.com/tari-project/tari-ootle/compare/v0.39.3...v0.40.0) (2026-09-02)

Two production incidents on esmeralda are fixed here — a state-sync off-by-one that corrupted the
state tree and permanently wedged a validator, and the pool-clear that kept the same node out of
consensus for an epoch. Alongside them: the WASM metering ceiling is raised to make non-trivial
cryptography viable in templates, the substate schema activation schedule becomes per-network, and
the indexer's substate cache is invalidated by the transition stream instead of a two-second timer.

### ⚠️ Upgrade notes

- `feat!` — **All validators must be upgraded together.** `max_block_validation_execution_points`
  moves from 7.1e9 to 7.25e9 and `MAX_WASM_POINTS_PER_TRANSACTION` from 100M to 250M. These are
  consensus rules requiring network-wide uniformity — two validators on different versions disagree
  on block validity.
- `fix!` — **Reject reasons change, so transaction receipts change.** A transaction aborting because
  an input has no live version now reports `"Substate {id} is not found or DOWN"` instead of
  `"Substate {id} is DOWN"`. The receipt is a substate and is hashed into the state tree, so mixed
  versions commit different receipts for the same transaction and diverge.
- **Operator note** — a validator node now **refuses to start** if its binary introduces a substate
  schema activation at an epoch the node has already run past, since that would silently re-hash
  committed substates. Override with `--allow-past-protocol-activation` (or
  `validator_node.allow_past_protocol_activation`) only for a node whose state is being discarded.
  No existing network is affected: every schedule is still `[(Epoch(0), V0)]`.
- **Operator note** — **indexer config**: `latest_substate_cache_ttl` is removed, replaced by
  `substate_cache_max_serve_lag` (default 300s) and `substate_cache_max_entries` (default 100k). The
  internal `DEFAULT_CACHE_TTL` moves 300s → 900s and is demoted from a correctness mechanism to a
  coarse backstop for entries the transitions never reach.
  `max_serve_lag` must comfortably exceed a *full* sync round
  (`state_scanning_interval` plus the time to sync every shard group), not just the interval, or the
  cache closes between rounds. A SQLite migration runs on first start; the old `cacache` directory
  is orphaned and can be deleted.
- `feat!` — **`tari_indexer_client`**: `GetIndexerInfoResponse.latest_substate_cache_ttl_secs` is
  renamed `substate_cache_max_serve_lag_secs`.

### Consensus

- `fix` — **A validator whose pool was cleared can no longer be locked out of consensus for the rest
  of the epoch.** After a state sync, `Syncing::on_enter` clears the transaction pool; the next
  epoch's block re-proposed a cleared transaction, and `evaluate_local_only_command` no-votes any
  block whose transaction is not in the pool. The node fell behind and failed the state merkle root
  check on every subsequent block — ~65 minutes out of consensus on esmeralda. Parking does not
  cover it: the transaction *record* was never missing, only the derived pool record, and there is
  nothing to request from a peer. The readiness check now widens from "which transactions do we not
  have?" to "which are not ready?", re-sequencing a held transaction through the same
  `validate_new_transaction` path used for peer-fetched ones. That path already refuses to sequence
  an id whose finalized decision is a commit or whose `TransactionReceipt` exists in state, so a
  repair cannot resurrect what the synced state committed.
- `fix!` — **A destroyed substate and one that never existed report as the same error.** Telling them
  apart is a property of how much history a node retained, not of the ledger, but the distinction was
  stringified into the reject reason and hashed into the state tree — so two honest nodes with
  different `epoch_history_length` settings committed different receipts for the same transaction.
  `SubstateIsDown` is folded into `SubstateNotFound` on both `SubstateStoreError` and
  `LockFailedError`. Nothing depended on the distinction: `try_lock_all` already classified both as
  hard conflicts. This also removes a trap — `is_not_found_error()` never matched `SubstateIsDown`,
  so merging the message without merging the variant would have turned an ordinary stale submission
  into a fatal error propagating out of consensus.
- `feat` — **The substate schema activation schedule is per network.** Networks run at independent
  epochs, so one hardcoded table cannot express when a schema goes live on each.
  `ProtocolVersion::activations` matches exhaustively on `Network`, so a new network must state its
  own schedule rather than silently inherit one; `at`, `newest_scheduled_activation` and
  `hash_substate` take a `Network` alongside the `Epoch` already threaded to every hashing site. The
  duplicate `ProtocolVersion` in `common_types` is removed and re-exported from `engine_types`, so
  the copy gating consensus and the copy gating substate hashing can no longer disagree. The
  unsatisfiable `MAX_SUPPORTED` guard in the hotstuff worker is removed — it compared two values read
  from the same binary's table.

### State sync

- `fix` — **The state stream starts at the first *unpersisted* version.** It opened at the shard's
  already-persisted version, and the stream is inclusive, so the peer replayed a version the client
  had already written. JMT nodes are keyed by `(version, nibble_path)`: the rewrite overwrote the
  live nodes at those keys while recording those same keys as stale at that version, and an hour
  later the stale-node GC deleted them out from under the current tree. The node then failed every
  block evaluation and every subsequent sync on `A node v6384:f9 expected to exist … was not found`,
  looping `CheckSync → Syncing → Failure → Sleeping` permanently — unrecoverable without a database
  wipe. `calculate_substate_changes` now also rejects a non-monotonic version, so a same-version
  write fails loudly rather than silently corrupting the tree.
- `fix` — **`UP_ONLY` decides liveness by destruction, not by value presence.** A destroyed substate
  keeps its value until epoch GC prunes it, which runs `epoch_history_length` epochs back (default
  1), so anything destroyed inside that window was streamed as an up with its down filtered out and
  no later transition to correct it. An indexer syncing from scratch recorded those substates as live
  **permanently** — later rounds resume past that state version, so a UTXO spent shortly before the
  sync was reported unspent for the rest of that indexer's life.

### Execution Engine

- `feat!` — **The per-transaction WASM metering ceiling is raised from 100M to 250M points** (~12ms →
  ~30ms of validator CPU at the calibrated ~8.4M points/ms). The old ceiling put non-trivial
  cryptography out of reach of templates entirely and was 24x tighter than the native ceiling a
  single transaction already enjoys, for the same real CPU at the same price. Measured against a
  Groth16/BN254 verifier written entirely in WASM: at 100M nothing fitted except a single-input
  verification, at 96% of budget with nothing left for contract logic; at 250M a sixteen-input
  statement fits at 70% of budget and two verifies fit in one transaction. Sixty-four inputs
  deliberately does not fit — cost is linear at ~5.3M points each, so a statement that wide belongs
  behind a hash. The proposal budget is unchanged, so a block packs fewer heavy transactions rather
  than doing more work, and still admits at least 18 max-compute transactions
  (`MIN_MAX_COMPUTE_TRANSACTIONS_PER_BLOCK`). `FREE_COMPUTE_GRACE_POINTS` stays at 32M: nothing this
  expensive should be fundable before a fee is paid.
- `feat` — `TemplateTest::last_execution_points()` exposes what a call cost. `ExecuteResult` carries
  the points, but `call_function`/`call_method` return only the decoded value and drop the result.

### Indexer

- `feat` — **The substate cache is invalidated by the state transition stream instead of expiring on
  a timer**, so an unversioned read is servable indefinitely rather than for two seconds. Every read
  past that TTL cost a validator committee round trip — one per vault and per resource on a wallet
  account refresh. Presence in the cache is now validity, resting on three changes: the down feed is
  completed (`ALL_HASHES` was honoured on the up arm but not the down arm, so a subscriber never
  learned of a *terminal* down — a spent `Utxo` or `ConfidentialOutput`, or a `ValidatorFeePool`
  drained to zero — and would serve it as live forever); the cache moves from a `cacache` directory
  into the indexer's SQLite database so invalidation commits in the same transaction that advances
  `Key::SyncProgress`; and `ShardWatermarks` records per shard and **per process run** that a
  completion marker put the indexer level with the committee, so a fresh or restarted indexer serves
  nothing from cache until its first round lands. A cached head settles every version below it
  locally, answering a versioned read below the head without a round trip.
- `fix` — **The WASM module cache resolves against the configured data dir.** The indexer built its
  path from `config.indexer.data_dir` directly, which is relative by default and, unlike the
  validator node's, is never absolutised at load — so `wasm_cache` was created relative to the
  process working directory instead of `{base_path}/{network}/data/indexer/`.

### Swarm daemon

- `fix` — Log output cleaned up.

### Build & CI

- `ci` — **`consensus_tests` gets a 600s kill timeout**, up from the 240s `[profile.ci]` bound, scoped
  to that package alone. Runs were failing on `development` with 663 of 664 tests passing and one
  killed by the clock. These tests wait on wall-clock timers rather than on work finishing, so they
  are slow by construction and stretch further under runner contention — nineteen crossed the 60s
  slow mark within the same second, and several reported slow went on to pass at 73–93s.
- `test` — The walletd balance-change fixture builds its 205 bulk rows in one transaction instead of
  205, each of which was its own `with_write_tx` and so its own fsync. 4.3s → 0.6s locally, and the
  runtime no longer scales with fsync latency; it was timing out at 60s in CI while passing locally.
- `chore` — Dependency bumps: `taiki-e/install-action` 2.86.5 → 2.87.0, `browserslist` 4.28.6 →
  4.28.8 (swarm daemon web UI).

### Docs

- `docs` — Changelog entries added for 0.39.1, 0.39.2 and 0.39.3, which the changelog had skipped.

### Crate versions

`[workspace.package].version` moves to `0.40.0` (the whole tier-3 cohort). Independently versioned
crates affected:

| crate | version |
|---|---|
| `tari_ootle_wallet_crypto` | 0.41.0 → 0.42.0 |
| `tari_indexer_client` | 0.40.0 → 0.41.0 |
| `ootle-rs` | 0.21.0 → 0.22.0 |
| `tari_ootle_wallet_sdk` | 0.41.0 → 0.42.0 |
| `tari_ootle_wallet_storage_sqlite` | 0.41.0 → 0.42.0 |
| `tari_ootle_walletd_client` | 0.41.0 → 0.42.0 |

## [0.39.3](https://github.com/tari-project/tari-ootle/compare/v0.39.2...v0.39.3) (2026-08-26)

### ⚠️ Upgrade notes

- `feat!` — **Validators and indexers must be upgraded together.** The `sync_state` RPC now takes a list of
  `(shard, start_state_version)` cursors instead of a single shard, and its batch/completion messages
  carry the shard they belong to. The protocol name is unversioned, so a mixed-version pair cannot sync.
- `feat!` — **`tari_indexer_client`**: `TransactionEntry` gains a non-optional `source` field, so
  struct-literal construction breaks for downstream consumers. `ListRecentTransactionsRequest` gains an
  optional `source` filter.
- **Operator note** — indexer `transaction_retention_epochs` now defaults to `Some(50)` instead of retaining
  forever. Transaction rows written before the retention column existed carry epoch 0, so the first pruner
  pass after upgrading clears that backlog — whether or not gossip indexing is enabled.

### Indexer

- `feat` — **Transactions are indexed from network gossip**, not just from direct submissions. The indexer
  joins the transaction gossip topic as a full mesh participant: it validates what it receives, reports a
  verdict that propagates the transaction onward, and stores it. New config `index_gossiped_transactions`
  (default true) and `max_transaction_gossip_queue_bytes` (128 MB); `index_gossiped_transactions` is
  reported on `/info`, and metrics for received/accepted/rejected/ignored/stored/dropped plus queue depth
  are exposed behind the `metrics` feature.
  The stored transaction set is explicitly **best effort** — an indexer misses whatever was gossiped while
  it was offline or its queue was full, and nothing backfills it. Receipts for committed transactions stay
  complete from genesis; transaction bodies and never-committed transactions do not.
- `feat!` — `source` on `TransactionEntry` records where a transaction was learned of, with an optional
  `source` filter on the recent-transactions listing. A direct submission upgrades a row already stored
  from gossip.
- `feat` — **At most two state-sync streams per shard group** instead of one per shard — previously 257
  serialized round-trips per round at `P256`, roughly 21s at 80ms RTT against a 30s work interval.
  Per-shard progress is still recorded as completion markers arrive, so an interrupted stream resumes from
  where it got to. A truncated stream is now an error rather than silent success.
- `fix` — **Default substate rate limit raised** — wallets hit the limiter during a normal poll.

### Consensus

- `feat!` — **`sync_state` streams many shards over one stream.** Cursors must be non-empty, at most
  `num_preshards + 1`, in range, strictly ascending, and start above version 0; the responder streams each
  shard contiguously and closes it with its own marker. Verification granularity is unchanged — checkpoints
  already carry per-shard tree roots. The validator passes a single-element cursor list, so its sync
  behaviour is unchanged; ranged validator sync follows separately.

### Wallet

- `fix` — **Bindings**: `shortenString` returns short strings unchanged instead of producing overlapping
  output such as `Rick Ast...k Astley` in NFT metadata cards. Long addresses, hashes and Substate IDs keep
  their existing format.

### Swarm daemon

- `fix` — **Mining stops at the validator activation epoch.** Mining a fixed 20 blocks after registration
  crossed two epoch boundaries with 7 validators, so no committee ever ran consensus in the activation
  epoch and no checkpoint was ever written for it — every cold-starting validator then looped
  `Syncing → Failure → Sleeping` forever. The daemon now mines to a computed height and polls the validators
  for activation instead of mining further.
- `feat` — **Web UI redesigned around divergence.** A consensus spine shows validators as channels on a
  shared rail at the committee tip, so a lagging validator falls off it by a distance sized to its block
  deficit; a pool matrix replaces the per-node "transactions from other pools" tables. App shell with
  sidebar navigation, a live status bar and pages for validators, wallets, indexers, base layer and
  instances. Every feature of the old UI is kept.
- `fix` — One shared polling loop replaces per-card 1s timers; RPC failures surface as toasts; the log viewer
  gains level filters, search, follow and wrap; instance data deletion calls the method that actually
  exists (`delete_data`); reading `final_decision` no longer throws on unfinalized transactions;
  `npm run dev` proxies to the daemon.

### Build & CI

- `build` — **`tari_comms`, `tari_core` and `tari_p2p` are gone from the walletd, indexer and validator node
  dependency graphs.** `minotari_app_grpc` is now depended on with `default-features = false`; only its
  generated protobuf types were ever used. `tari_watcher`, `tari_swarm_daemon` and `integration_tests`
  still pull the wrapper grpc client crates, so a full `--workspace` build still unifies the feature on.
- `ci` — The `windows-arm64` binary build enters the `amd64_arm64` MSVC developer environment, so
  `liblmdb-sys`' bare `cl.exe` fallback resolves.

### Docs

- `docs` — New template-testing tutorial covering account setup, epoch and epoch-hash overrides, direct
  component-state inspection and rejected-transaction error assertions, backed by executable engine tests
  and a snippet-drift check.

### Crate versions

`[workspace.package].version` moves to `0.39.3` (the whole tier-3 cohort). Independently versioned crates
affected by the breaking `tari_indexer_client` change:

| crate | version |
|---|---|
| `tari_indexer_client` | 0.39.0 → 0.40.0 |
| `ootle-rs` | 0.20.0 → 0.21.0 |
| `tari_ootle_wallet_sdk` | 0.40.1 → 0.41.0 |
| `tari_ootle_wallet_storage_sqlite` | 0.40.0 → 0.41.0 |
| `tari_ootle_walletd_client` | 0.40.0 → 0.41.0 |

## [0.39.2](https://github.com/tari-project/tari-ootle/compare/v0.39.1...v0.39.2) (2026-08-24)

A hardening release: several Byzantine-reachable liveness bugs in consensus, a privilege escalation in
the wallet daemon, two engine metering/scoping gaps, and storage read paths that returned data from
branches or tables they should never have seen.

### ⚠️ Upgrade notes

- **A RocksDB migration (`v1`) runs on first start.** The substate-lock substate-id index now encodes its
  table prefix, so existing entries are rewritten. The migration is idempotent and safe to interrupt;
  a fresh database skips it. Timing is logged.

### Consensus

- `fix` — **Proposal votes are aggregated per voted block.** Votes were bucketed by `(epoch, height)` only,
  but a `ProposalVote`'s signature binds `(block_id, decision)` and its `block_height` is
  attacker-controlled. One Byzantine member voting for an invented `block_id` at the current height got
  its signature folded into the honest block's certificate, which every peer then rejected — repeatable
  every height, halting the chain well below the fault threshold. Safety was never at risk.
- `fix` — **The zero-block QC exemption requires genuine genesis shape.** It keyed off an all-zero header
  hash alone, so a peer could skip signature and quorum validation entirely with an arbitrary
  height/parent and push a receiving validator into `FallenBehind` catch-up. It now also requires a
  `ProposalCertificate` at height 0 with a zero parent; timeout certificates are never exempt.
- `fix` — **`MissingTransactionsRequest` is capped at 1000 transaction ids**, mirroring the bound the
  response path already applied. One small request could otherwise run an unbounded number of blocking
  store lookups inline on the consensus worker thread and echo back a correspondingly huge reply.

### State store

- `fix` — **Range query scans are bounded to their logical table.** Logical tables share a physical column
  family, separated by a leading prefix byte, and two of the four range methods left one end open.
  **Epoch GC therefore never made progress**: a single stored foreign proposal failed the scan, rolling
  back the whole cleanup transaction — block, QC and finalized-transaction pruning included — so the
  database grew without bound.
- `fix` — **Block diff queries are scoped to the queried branch.** The branch filter tested the query's own
  argument rather than the block that recorded the entry, so pending substate state from forked-out
  branches leaked into the evaluation of blocks on the surviving branch — the root cause of the flaky
  `catch_up_rewind_below_leaf_recovers` failure. Same-version changes now order `(version, is_down)`, so a
  DOWN supersedes its UP rather than the winner depending on block-id iteration order.
- `fix` — **The committed substate lock lookup returns the most recent lock**, not an arbitrary index match
  that could be superseded and then feed `try_lock`'s conflict decisions.
- `fix` — **The substate-lock substate-id index carries its table prefix** (migration `v1`, above). Latent
  until a new `SubstateId` variant reached the prefix range, at which point it would have silently
  overlapped another table.
- `fix` — `parked_block_remove_missing_transaction` uses the query-aware key iterator, so a decode error is
  propagated instead of being read as "still missing".

### Wallet

- `fix` — **`webrtc.start` no longer mints session tokens above the caller's own grant.** It parsed a
  caller-chosen permission set out of the request body and signed it verbatim — including
  `Permission::Admin`, which satisfies every check in the daemon. An integration holding only the
  deliberately least-powerful `webrtc` scope could escalate to a full Admin bearer token. Requested
  permissions are now filtered through what the caller was actually granted.

### Execution Engine

- `fix` — **`VaultAction::PayFee` bills and caps its stealth verification.** The canonical
  `stealth_transfer` path pre-charged bulletproof and balance-proof verification and enforced
  `max_fee_intent_transfers`; `PayFee` reached the same verification doing neither, so a template could
  loop `vault.pay_fee` against an unfunded vault and run full ZK verification on every validator in the
  committee, free and uncapped.
- `fix` — **Address allocations are scoped to the owning call frame.** They were tracked in one
  transaction-wide map keyed by small sequential integers and checked only for existence. A template a
  victim contract called could brute-force `GetAddress(0..k)`, learn the victim's expected future
  component address and create its own substate there first. Allocations now travel across frames the way
  buckets and proofs already do.
- `fix` — **A refused engine call fails the transaction.** The entrypoint can only answer WASM with a null
  pointer, and a template is free to ignore it, so refusals must be recorded out of band — three of the
  five null paths did not, and the transaction committed with the call's effect never applied. Version
  skew (a template calling an op an older engine cannot map) was the realistic route in.
- `fix` — The engine's own error log is no longer emitted through the metered `emit_log`, so the payer is
  not charged a `RuntimeCall` plus byte rate and a `max_logs` slot for the engine's diagnostic.
- `feat` — **Dispatcher decode panics are rendered from the template definition.** Templates emit a 5-byte
  marker and the engine expands it from the `FunctionDef` it is already invoking: `account` drops 6,691
  bytes (−2.4%). Non-breaking in both directions — an unmarked or unrenderable message passes through
  untouched.
- `perf` — **`template_lib` sheds the `EngineOp` `Debug` table and its last prose panics** (253-byte string
  table plus its match, eight `expect` messages, and a formatted null branch): another −651 bytes on
  `account`, −424 on `state`, −215 on `hello_world`.

### Indexer

- `feat` — **Optional retention window for submitted transactions.** `transaction_retention` (seconds, unset
  by default, so existing deployments are unchanged) and `transaction_prune_interval` (default 3600).
  Only the submitted transaction body and its locally recorded rejection reason are pruned — synced
  receipts are keyed independently and never touched. Pruning is by age alone, including still-pending
  transactions, since never-sequenced spam is the growth this targets. Deletes run in bounded batches so
  SQLite's database-wide write lock is not held over a large backlog.

### Docs & CI

- `docs` — New reference page on reducing template size; the stealth guide covers script-path spends
  (TIP-0006).
- `test` — Cucumber reports which node failed to start, and integration tests run on GitHub-hosted runners.
- `ci` — `cargo machete` runs on a hosted runner with a prebuilt binary instead of holding a self-hosted
  slot to compile a check that takes 0.6s.

## [0.39.1](https://github.com/tari-project/tari-ootle/compare/v0.39.0...v0.39.1) (2026-08-20)

### Release tooling

- `fix` — **`publish_crates.py` had `ootle_serde` in the wrong position**, after a crate that now depends on
  it, so a release run would fail partway through. It moves to just after `tari_bor`, and `check_order()`
  now cross-references the hand-maintained `CRATES` list against `cargo metadata` and aborts before
  anything is uploaded. `ootle_serde`'s versioned dev-dependency on `tari_template_lib` — a cycle that
  aborts packaging — is replaced by a local fixture.

## [0.39.0](https://github.com/tari-project/tari-ootle/compare/v0.38.0...v0.39.0) (2026-08-20)

### ⚠️ Upgrade notes

- `breaking` — **Testnet reset required.** Transaction ids, `TransactionReceipt`, `max_epoch`, the CBOR 128-bit
  encoding and the fee tables all changed — existing transactions are not compatible.
- `breaking` — **Templates must be rebuilt and republished against the latest `tari_template_lib`.** `Amount`'s
  wire format is now minicbor's native integer encoding (compact up to `u64::MAX`, bignum above)
  instead of a two-element digit array. It's smaller, but not backwards compatible — a template built
  on the old lib can't decode an `Amount` from the engine, or produce one it can read.
- `feat!` — **Manifests: the `info!`/`debug!`/`warn!`/`error!` macros are gone** (`Instruction::EmitLog` was
  removed). Logging *inside* a template is unchanged.
- `fix!` — **JS clients no longer patch `BigInt.prototype.toJSON`.** All bigints now serialize as strings,
  consistently — previously small values went out as numbers.

### Wallet 

- `feat!` — **`max_epoch` is now mandatory** on every transaction. `Transaction::builder(network, max_epoch)`
  takes it at construction; the network caps the window at 2160 epochs (~30 days). This change ensures 
	transactions have bounded validity.
- `feat!` — **Stealth transfers can pay up to 16 recipients in one statement** (was 8), which is cheaper than
  splitting across statements.
- `fix` — **Stealth fee estimates now settle before they're reported.** The estimate is priced from the
  transfer's actual shape locally, instead of dry-running at a guessed fee — no more estimates that
  describe a cheaper transaction than the one that gets built, and no extra network round trips.
- `fix` — **`final_fee` reports what was actually paid** (`total_fees_paid`), not the dry-run minimum. Partly
  paid transactions no longer look like they were overcharged.
- `fix` — **NFT transfers**: the wallet waits for local NFT records to update before answering, so a sent NFT
  disappears from your NFT list immediately; the web UI send dialog now stays on its result step
  instead of snapping back to the form.
- `feat` — **Web UI**: indexer liveness pill in the app bar (colour + tooltip with URL/epoch/error).
- `fix` — **Web UI**: the login screen no longer issues authenticated RPCs.
- `feat` — **ootle-wasm**: new `buildScriptPathWitness`, `buildStealthInputsStatementFromInputs` and
  `createTransferStatement` bindings — `PayTo::Conditions` outputs (hashlock/timelock/covenant MAST
  trees) can now be spent from the browser.

### Indexer

- `feat` — **Blob references are validated at ingress**, so malformed blob lists are rejected before signature
  verification instead of being forwarded to committees.
- `fix!` — `tari_indexer_client` / `@tari-project/indexer-client` pick up the bigint-as-string encoding.

### Consensus

- `feat!` — **Transactions have a bounded lifetime.** `max_transaction_validity_epochs = 2160` on every network;
  a transaction can no longer stay sequenceable forever.
- `feat!` — **Transaction ids exclude the seal signature's witness data**, so re-sealing an identical body can't
  produce N distinct valid transactions (no approve-once-execute-many).
- `feat!` — **`TransactionReceipt` gains a 32-byte intent commitment** — you can prove a transaction
  produced a given receipt without revealing the signers' or sealer's public keys.
- `fix!` — The exhaust burn rate is now bounded at build time, so a network can't be configured above
  the rate the fee estimate assumes.
- `chore!` — 128-bit CBOR integers use minicbor's native encoding (wire-breaking for values inside the
  CBOR integer range).

### Execution Engine

- `feat!` — **Publish fees retuned.** Free allowance 30 KiB → 96 KiB plus a flat 250,000 µT per publish. A large
  template (~260 KiB) drops from ~5 tTARI to ~2.7 tTARI; oversized templates stay expensive.
- `fix!` — **Receipts no longer carry `logs`**; use events for anything you need to index.
- `fix!` — **Receipts are now paid for.** The receipt substate is now charged as storage.
- `fix!` — **A log is charged for the bytes it carries**, not a flat per-call fee. Ordinary diagnostics
  cost about what they did; filling `max_logs` with 32 KiB entries no longer does.
- `fix!` — **Finalization fees are charged against the state actually persisted.** A transaction that commits
  only its fee intent is no longer priced against state that gets thrown away.
- `fix!` — **Compute is funded from the payment's unspent balance**, and the fee intent's compute is capped at a
  flat credit — free compute from repeated fee-intent aborts is closed.
- `fix!` — **Confidential accounting**: `total_supply` now tracks confidential commitments (previously
  only the revealed amount, so burnt value was reported forever), and the ElGamal value proof is sound
  (it was forgeable for any claimed value).
- `fix!` — **Engine calls are refused outside a template invocation** — from `tari_alloc`, `tari_free` or the
  response allocation. Nothing legitimate does this; it was a route to unmetered effects and, via
  `tari_alloc`, a node crash.

## [0.3.0](https://github.com/tari-project/tari-ootle/compare/v0.2.0...v0.3.0) (2023-12-19)

### ⚠ BREAKING CHANGES

* libp2p (#827)

### Features

* add version to template
  WASMs ([#835](https://github.com/tari-project/tari-ootle/issues/835)) ([8612eab](https://github.com/tari-project/tari-ootle/commit/8612eab9a1e6a713b04f86e624c5501fcf1c1808))
* do fee estimation in UI
  transfer ([#826](https://github.com/tari-project/tari-ootle/issues/826)) ([93bfd45](https://github.com/tari-project/tari-ootle/commit/93bfd452bd33fe8138d98df164bddbe7642ed650))
*
libp2p ([#827](https://github.com/tari-project/tari-ootle/issues/827)) ([9c29995](https://github.com/tari-project/tari-ootle/commit/9c29995cf0e3f5e7bbb875ea20e02dfa20eab540))
* **p2p:** peer-sync
  protocol ([#844](https://github.com/tari-project/tari-ootle/issues/844)) ([b49af42](https://github.com/tari-project/tari-ootle/commit/b49af421ec3cb72af6df42a952e26eeb4c286c03))
* request foreign
  blocks ([#760](https://github.com/tari-project/tari-ootle/issues/760)) ([7a59c4d](https://github.com/tari-project/tari-ootle/commit/7a59c4d4d2f3d3dcf55880e9a3fd12a5a73dc25e))
* show dummy blocks in
  ui ([#843](https://github.com/tari-project/tari-ootle/issues/843)) ([d5c77f6](https://github.com/tari-project/tari-ootle/commit/d5c77f6e2dbcaa9518343bc453df77c56924e219))

### Bug Fixes

* claim burn in the
  ui ([#841](https://github.com/tari-project/tari-ootle/issues/841)) ([ca80982](https://github.com/tari-project/tari-ootle/commit/ca80982672e4849f52ee5befca8e5e2e7106a003))
* cli argument
  duplicate ([#837](https://github.com/tari-project/tari-ootle/issues/837)) ([cb2d694](https://github.com/tari-project/tari-ootle/commit/cb2d694feb259683a0c58697b6d37d55c6a91867))
* force txs refetch on account change in
  UI ([#833](https://github.com/tari-project/tari-ootle/issues/833)) ([3e09ad5](https://github.com/tari-project/tari-ootle/commit/3e09ad5a2bb00dc4e309a9874f968cd17c34f7ed))
* **p2p/messaging:** single stream per
  connection ([#845](https://github.com/tari-project/tari-ootle/issues/845)) ([c0e09fe](https://github.com/tari-project/tari-ootle/commit/c0e09fefffaee7666c55c36025c039026109f21d))
* **swarm:** exit with error if unsupported seed
  multiaddr ([#836](https://github.com/tari-project/tari-ootle/issues/836)) ([b54bde8](https://github.com/tari-project/tari-ootle/commit/b54bde8178883a49038aa9b0ce6f57450e7184d6))

## [0.2.0](https://github.com/tari-project/tari-ootle/compare/v0.1.1...v0.2.0) (2023-12-08)

### ⚠ BREAKING CHANGES

* foreign broadcast reliability counter (#757)

### Features

* add transaction json download to
  ui ([#815](https://github.com/tari-project/tari-ootle/issues/815)) ([50c0ff5](https://github.com/tari-project/tari-ootle/commit/50c0ff5e5bacbcc2deb221b0cd55f42f61174551))
* disable buttons on send, add result
  dialog ([#813](https://github.com/tari-project/tari-ootle/issues/813)) ([1d146b8](https://github.com/tari-project/tari-ootle/commit/1d146b8190696b58dab6dbdae6abe8132319ea97))
* foreign broadcast reliability
  counter ([#757](https://github.com/tari-project/tari-ootle/issues/757)) ([f0dc999](https://github.com/tari-project/tari-ootle/commit/f0dc99954f634a8ac995a65bf06837edacede808))
* foreign proposal
  command ([#792](https://github.com/tari-project/tari-ootle/issues/792)) ([186b20d](https://github.com/tari-project/tari-ootle/commit/186b20d338cd3ee2c152037a6f4ba806148e44eb))
* **integration_tests:** new test for downed
  substates ([#798](https://github.com/tari-project/tari-ootle/issues/798)) ([5a0c47a](https://github.com/tari-project/tari-ootle/commit/5a0c47af80c5690869be218afdb1415742be4317))
* proper transaction signature and
  validation ([#791](https://github.com/tari-project/tari-ootle/issues/791)) ([e6a1082](https://github.com/tari-project/tari-ootle/commit/e6a108215c6e88a1e79738914aa89489836faf9f))
* set refresh balance interval to 5
  sec ([#819](https://github.com/tari-project/tari-ootle/issues/819)) ([61dfa4d](https://github.com/tari-project/tari-ootle/commit/61dfa4d996854910712b050970fdbc5c18496942))
* show substate version in dan wallet
  ui ([#810](https://github.com/tari-project/tari-ootle/issues/810)) ([89b2879](https://github.com/tari-project/tari-ootle/commit/89b287987109b26da70eed596185145d9f4afe24))
* sort TXs in UI, add
  timestamp ([#804](https://github.com/tari-project/tari-ootle/issues/804)) ([7dad32e](https://github.com/tari-project/tari-ootle/commit/7dad32ec1e8cac548b88d1d0bd4e4fe41d0db89a))

### Bug Fixes

* indexer settings in dan wallet
  ui ([#805](https://github.com/tari-project/tari-ootle/issues/805)) ([068d1ad](https://github.com/tari-project/tari-ootle/commit/068d1ad1a3cd4b9eb1a378694dc9714febca1b85))
*
propagation ([#799](https://github.com/tari-project/tari-ootle/issues/799)) ([ef10627](https://github.com/tari-project/tari-ootle/commit/ef10627ea77af78d9c4799dd115b164f2507e942))
* shard range
  computation ([#796](https://github.com/tari-project/tari-ootle/issues/796)) ([892fe0c](https://github.com/tari-project/tari-ootle/commit/892fe0ce871e6c1a8a9f70d9c51ec196f86cd175))
* shorten string on small
  strings ([#823](https://github.com/tari-project/tari-ootle/issues/823)) ([064c540](https://github.com/tari-project/tari-ootle/commit/064c54067ce09b798022bda2e0bdcbbe7a31bb8e))
* **wallet_daemon_web_ui:** send correct max_fee param on
  transfers ([#795](https://github.com/tari-project/tari-ootle/issues/795)) ([0f07b81](https://github.com/tari-project/tari-ootle/commit/0f07b8161ce6493d76d549fc2fd1b8dd9d38dfd2))
