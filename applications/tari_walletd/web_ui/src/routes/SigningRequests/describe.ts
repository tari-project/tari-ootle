//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

//! Plain-language descriptions of what a signing or transaction request authorises, for the
//! instructions a person can verify by reading them. Everything else falls back
//! to the generic instruction list.

import type {
  Blobs,
  ComponentReference,
  Instruction,
  InstructionArg,
  WorkspaceOffsetId,
} from "@tari-project/ootle-ts-bindings";
import { blobBytes, toHexString } from "@utils/helpers";
import { decode } from "cbor2";

/// `BURN_RATE_GOVERNANCE_COMPONENT_ADDRESS`: the same fixed global component on every network.
export const BURN_RATE_GOVERNANCE_COMPONENT_ADDRESS = "component_0104" + "0".repeat(60);

const NETWORK_NAMES: Record<number, string> = {
  0x00: "mainnet",
  0x01: "stagenet",
  0x02: "nextnet",
  0x10: "localnet",
  0x24: "igor",
  0x26: "esmeralda",
};

export function networkName(byte: number): string {
  return NETWORK_NAMES[byte] ?? `unknown network 0x${byte.toString(16).padStart(2, "0")}`;
}

/// The first 8 bytes of the authorization message, grouped for reading aloud:
/// `3F9A-1C07-88D2-B4E1`. Every co-signer of a transaction signs the same
/// message, so the fingerprints match across wallets exactly when they are
/// signing the same transaction for the same sealer.
export function fingerprint(messageHashHex: string): string {
  return (
    messageHashHex
      .slice(0, 16)
      .toUpperCase()
      .match(/.{1,4}/g)
      ?.join("-") ?? ""
  );
}

/// The value an argument passes to the call. The engine decodes a blob
/// argument exactly like a literal, so both are read here.
function argValue(arg: InstructionArg | undefined, blobs: Blobs): unknown {
  if (arg && typeof arg === "object" && "Literal" in arg) {
    return decode(arg.Literal, { encoding: "hex" });
  }
  if (arg && typeof arg === "object" && "Blob" in arg) {
    const bytes = blobBytes(blobs, arg.Blob);
    if (bytes != null) {
      return decode(bytes);
    }
  }
  throw new Error("argument is not a literal or a blob the transaction carries");
}

function integer(value: unknown): bigint {
  if (typeof value === "number" && Number.isInteger(value)) {
    return BigInt(value);
  }
  if (typeof value === "bigint") {
    return value;
  }
  throw new Error("argument is not an integer");
}

function nonNegativeInteger(value: unknown): bigint {
  const n = integer(value);
  if (n < 0n) {
    throw new Error("argument is negative");
  }
  return n;
}

function publicKeyHex(value: unknown): string {
  if (value instanceof Uint8Array && value.length > 0) {
    return toHexString(value);
  }
  if (
    Array.isArray(value) &&
    value.length > 0 &&
    value.every((b) => typeof b === "number" && Number.isInteger(b) && b >= 0 && b <= 255)
  ) {
    return toHexString(value);
  }
  throw new Error("council member is not a byte array");
}

function formatBps(bps: bigint): string {
  const whole = bps / 100n;
  const frac = (bps % 100n).toString().padStart(2, "0");
  return `${whole}.${frac}%`;
}

function callTarget(instruction: Instruction): { address: string; method: string; args: InstructionArg[] } | null {
  if (typeof instruction !== "object" || !("CallMethod" in instruction)) {
    return null;
  }
  const { call, method, args } = instruction.CallMethod;
  if (!("Address" in call)) {
    return null;
  }
  return { address: call.Address, method, args };
}

export interface GovernanceDescription {
  headline: string;
  details: string[];
}

/// Describes a call on the burn-rate governance component, or returns `null`
/// for any other instruction.
export function describeGovernanceCall(instruction: Instruction, blobs: Blobs): GovernanceDescription | null {
  const target = callTarget(instruction);
  if (!target || target.address !== BURN_RATE_GOVERNANCE_COMPONENT_ADDRESS) {
    return null;
  }
  const { method, args } = target;
  try {
    switch (method) {
      case "set_burn_rate": {
        if (args.length !== 2) {
          throw new Error("unexpected argument count");
        }
        const rate = nonNegativeInteger(argValue(args[0], blobs));
        const epoch = nonNegativeInteger(argValue(args[1], blobs));
        return {
          headline: `Set the exhaust burn rate to ${formatBps(rate)} (${rate} bps) from epoch ${epoch}`,
          details: [],
        };
      }
      case "set_council": {
        if (args.length !== 2) {
          throw new Error("unexpected argument count");
        }
        const threshold = nonNegativeInteger(argValue(args[0], blobs));
        const council = argValue(args[1], blobs);
        if (!Array.isArray(council)) {
          throw new Error("council is not a list");
        }
        return {
          headline: `Replace the council: ${threshold} of ${council.length} members must sign from now on`,
          details: council.map((member) => publicKeyHex(member)),
        };
      }
      case "retire":
        if (args.length !== 0) {
          throw new Error("unexpected argument count");
        }
        return {
          headline: "Retire burn-rate governance: the council is dismissed and the release schedule sets the rate",
          details: [],
        };
      default:
        return { headline: `Call "${method}" on burn-rate governance`, details: [] };
    }
  } catch {
    return {
      headline: `Call "${method}" on burn-rate governance (its arguments could not be decoded)`,
      details: [],
    };
  }
}

const RESOURCE_ADDRESS_TAG = 131;
const U64_LIMIT = 1n << 64n;

function resourceAddress(value: unknown): string {
  if (typeof value === "object" && value !== null && "tag" in value && "contents" in value) {
    const { tag, contents } = value as { tag: unknown; contents: unknown };
    if (tag === RESOURCE_ADDRESS_TAG && (contents instanceof Uint8Array || Array.isArray(contents))) {
      return `resource_${toHexString(contents)}`;
    }
  }
  throw new Error("argument is not a resource address");
}

/// An `Amount` in any encoding the engine accepts for one: an integer, a
/// decimal string, or its canonical `[low, high]` pair of u64 digits.
function amount(value: unknown): bigint {
  if (typeof value === "string" && /^[0-9]+$/.test(value)) {
    return BigInt(value);
  }
  if (Array.isArray(value) && value.length === 2) {
    const [low, high] = value.map(integer);
    if (low >= 0n && high >= 0n && low < U64_LIMIT && high < U64_LIMIT) {
      return low + (high << 64n);
    }
  }
  const n = integer(value);
  if (n < 0n) {
    throw new Error("amount is negative");
  }
  return n;
}

export type WithdrawnValue =
  | { kind: "amount"; amount: bigint }
  | { kind: "all" }
  | { kind: "non_fungibles"; count: number }
  | { kind: "confidential" };

/// Where a withdrawn bucket goes. `unknown` covers every destination other than
/// a single `deposit` call or fee payment consuming the whole bucket; the
/// instruction list is then the only account of it.
export type WithdrawalDestination =
  | { kind: "deposit"; component: string; isOwnAccount: boolean }
  | { kind: "fee" }
  | { kind: "unknown" };

export interface AccountWithdrawal {
  account: string;
  resource: string;
  value: WithdrawnValue;
  destination: WithdrawalDestination;
}

export interface FeePayment {
  account: string;
  amount: bigint;
}

export interface InstructionsDescription {
  withdrawals: AccountWithdrawal[];
  fees: FeePayment[];
  /// Instructions that are neither part of a described withdrawal or fee
  /// payment nor a stealth transfer, which the wallet summarises itself.
  undescribed: number;
}

function withdrawnValue(method: string, args: InstructionArg[], blobs: Blobs): WithdrawnValue | null {
  switch (method) {
    case "withdraw":
      if (args.length !== 2) {
        return null;
      }
      return { kind: "amount", amount: amount(argValue(args[1], blobs)) };
    case "withdraw_approved":
      if (args.length !== 3) {
        return null;
      }
      argValue(args[0], blobs);
      return { kind: "amount", amount: amount(argValue(args[2], blobs)) };
    case "withdraw_all":
      if (args.length !== 1) {
        return null;
      }
      return { kind: "all" };
    case "withdraw_non_fungible":
      if (args.length !== 2) {
        return null;
      }
      argValue(args[1], blobs);
      return { kind: "non_fungibles", count: 1 };
    case "withdraw_many_non_fungibles": {
      if (args.length !== 2) {
        return null;
      }
      const ids = argValue(args[1], blobs);
      if (!Array.isArray(ids)) {
        throw new Error("non-fungible ids are not a list");
      }
      return { kind: "non_fungibles", count: ids.length };
    }
    case "withdraw_confidential":
      if (args.length !== 2) {
        return null;
      }
      argValue(args[1], blobs);
      return { kind: "confidential" };
    default:
      return null;
  }
}

function argKeys(args: InstructionArg[]): number[] {
  return args.flatMap((arg) => (typeof arg === "object" && "Workspace" in arg ? [arg.Workspace.id] : []));
}

function componentKeys(component: ComponentReference): number[] {
  return "Workspace" in component ? [component.Workspace] : [];
}

/// Every workspace key an instruction reads. A read leaves a bucket on the
/// workspace, so value can leave it by any of these, e.g. `TakeFromBucket`.
function workspaceKeysRead(instruction: Instruction): number[] {
  if (typeof instruction !== "object") {
    return [];
  }
  if ("CallMethod" in instruction) {
    const { call, args } = instruction.CallMethod;
    return [...componentKeys(call), ...argKeys(args)];
  }
  if ("CallFunction" in instruction) {
    return argKeys(instruction.CallFunction.args);
  }
  if ("CreateAccount" in instruction) {
    const bucket = instruction.CreateAccount.bucket_workspace_id;
    return bucket ? [bucket.id] : [];
  }
  if ("Assert" in instruction) {
    return [instruction.Assert.key.id];
  }
  if ("TakeFromBucket" in instruction) {
    return [instruction.TakeFromBucket.input_bucket.id];
  }
  if ("PutIntoBucket" in instruction) {
    const { src, dest } = instruction.PutIntoBucket;
    return [src.id, dest.id];
  }
  if ("PayFeeFromBucket" in instruction) {
    return [instruction.PayFeeFromBucket.bucket.id];
  }
  if ("StealthTransfer" in instruction) {
    const { resource_address_ref, revealed_input_bucket } = instruction.StealthTransfer;
    return [
      ...("Workspace" in resource_address_ref ? [resource_address_ref.Workspace.id] : []),
      ...(revealed_input_bucket ? [revealed_input_bucket.id] : []),
    ];
  }
  if ("AuthorizeProof" in instruction) {
    return [instruction.AuthorizeProof.proof.id];
  }
  if ("DropProofAuthorization" in instruction) {
    return [instruction.DropProofAuthorization.proof.id];
  }
  if ("UpdateComponentTemplate" in instruction) {
    const { component, migrate } = instruction.UpdateComponentTemplate;
    return [...componentKeys(component), ...(migrate ? argKeys(migrate.args) : [])];
  }
  if ("SetComponentAccessRules" in instruction) {
    return componentKeys(instruction.SetComponentAccessRules.component);
  }
  if ("SetComponentOwnerRule" in instruction) {
    return componentKeys(instruction.SetComponentOwnerRule.component);
  }
  return [];
}

function workspaceKeysWritten(instruction: Instruction): number[] {
  if (typeof instruction !== "object") {
    return [];
  }
  if ("PutLastInstructionOutputOnWorkspace" in instruction) {
    return [instruction.PutLastInstructionOutputOnWorkspace.key];
  }
  if ("TakeFromBucket" in instruction) {
    return [instruction.TakeFromBucket.output_bucket];
  }
  if ("AllocateAddress" in instruction) {
    return [instruction.AllocateAddress.workspace_id];
  }
  return [];
}

function wholeItem({ id, offset }: WorkspaceOffsetId): number | null {
  return offset == null ? id : null;
}

/// The bucket an instruction consumes whole, and where it goes, when the
/// instruction is a `deposit` of one workspace bucket or a fee payment from one.
function bucketConsumer(
  instruction: Instruction,
  ownAccounts: ReadonlySet<string>,
): { key: number; destination: WithdrawalDestination } | null {
  if (typeof instruction === "object" && "PayFeeFromBucket" in instruction) {
    const key = wholeItem(instruction.PayFeeFromBucket.bucket);
    return key == null ? null : { key, destination: { kind: "fee" } };
  }
  const target = callTarget(instruction);
  const [arg] = target?.args ?? [];
  if (!target || target.method !== "deposit" || target.args.length !== 1 || typeof arg !== "object") {
    return null;
  }
  const key = "Workspace" in arg ? wholeItem(arg.Workspace) : null;
  if (key == null) {
    return null;
  }
  const destination: WithdrawalDestination = {
    kind: "deposit",
    component: target.address,
    isOwnAccount: ownAccounts.has(target.address),
  };
  return { key, destination };
}

/// Describes the withdrawals from the wallet's own accounts and the fee
/// payments in one instruction list (a transaction's instructions or its fee
/// instructions), following each withdrawn bucket to the `deposit` or fee
/// payment that consumes it. A withdrawal whose bucket any other instruction
/// reads keeps an `unknown` destination. Every other instruction is counted as
/// undescribed, so a caller can tell when the summary is not the whole story.
export function describeInstructions(
  instructions: Instruction[],
  blobs: Blobs,
  ownAccounts: ReadonlySet<string>,
): InstructionsDescription {
  const withdrawals: AccountWithdrawal[] = [];
  const fees: FeePayment[] = [];
  let undescribed = 0;
  // Workspace key -> the withdrawal whose bucket it holds, until something
  // other than a whole-bucket deposit or fee payment touches it.
  const buckets = new Map<number, AccountWithdrawal>();
  // Workspace keys holding an untouched bucket produced by a `StealthTransfer`,
  // which can pay the transaction fee via `PayFeeFromBucket`.
  const stealthBuckets = new Set<number>();

  for (let i = 0; i < instructions.length; i++) {
    const instruction = instructions[i];

    const consumer = bucketConsumer(instruction, ownAccounts);
    for (const key of workspaceKeysRead(instruction)) {
      if (key !== consumer?.key) {
        buckets.delete(key);
        stealthBuckets.delete(key);
      } else if (consumer.destination.kind !== "fee") {
        stealthBuckets.delete(key);
      }
    }
    for (const key of workspaceKeysWritten(instruction)) {
      buckets.delete(key);
      stealthBuckets.delete(key);
    }
    if (consumer) {
      const consumed = buckets.get(consumer.key);
      if (consumed) {
        consumed.destination = consumer.destination;
        buckets.delete(consumer.key);
        continue;
      }
      if (consumer.destination.kind === "fee" && stealthBuckets.delete(consumer.key)) {
        continue;
      }
    }

    if (typeof instruction === "object" && "StealthTransfer" in instruction) {
      const next = instructions[i + 1];
      if (next && typeof next === "object" && "PutLastInstructionOutputOnWorkspace" in next) {
        const { key } = next.PutLastInstructionOutputOnWorkspace;
        buckets.delete(key);
        stealthBuckets.add(key);
        i++;
      }
      continue;
    }

    const target = callTarget(instruction);
    if (target && ownAccounts.has(target.address)) {
      const { address, method, args } = target;
      try {
        if (method === "pay_fee" && args.length === 1) {
          fees.push({ account: address, amount: amount(argValue(args[0], blobs)) });
          continue;
        }
        const resourceArg = method === "withdraw_approved" ? args[1] : args[0];
        const value = withdrawnValue(method, args, blobs);
        if (value) {
          const withdrawal: AccountWithdrawal = {
            account: address,
            resource: resourceAddress(argValue(resourceArg, blobs)),
            value,
            destination: { kind: "unknown" },
          };
          withdrawals.push(withdrawal);
          const next = instructions[i + 1];
          if (next && typeof next === "object" && "PutLastInstructionOutputOnWorkspace" in next) {
            const { key } = next.PutLastInstructionOutputOnWorkspace;
            stealthBuckets.delete(key);
            buckets.set(key, withdrawal);
            i++;
          }
          continue;
        }
      } catch {
        // An argument that cannot be read leaves the call undescribed.
      }
    }

    undescribed++;
  }

  return { withdrawals, fees, undescribed };
}

/// The fee an instruction commits to paying, when it is a `pay_fee` call whose
/// amount is a literal or a blob.
export function describeFee(instruction: Instruction, blobs: Blobs): string | null {
  const target = callTarget(instruction);
  if (!target || target.method !== "pay_fee" || target.args.length !== 1) {
    return null;
  }
  try {
    const fee = amount(argValue(target.args[0], blobs));
    return `Up to ${fee.toLocaleString()} µT, paid by ${target.address}`;
  } catch {
    return null;
  }
}
