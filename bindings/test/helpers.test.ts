//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import { rejectReasonToString, shortenString, shortenSubstateId } from "../src";

// The ellipsis inserted by shortenString is 3 characters, so a value is only
// worth shortening once it is at least `start + end + 3` characters long.
const DEFAULT_THRESHOLD = 8 + 8 + 3;

describe("shortenString", () => {
  // Regression for #1872: NFT metadata values such as `name: Rick Astley` were rendered as
  // `Rick Ast...k Astley`, because the head and the tail slice overlap for short values.
  it("leaves a short plain-text value untouched", () => {
    expect(shortenString("Rick Astley")).toBe("Rick Astley");
  });

  it("leaves a very short plain-text value untouched", () => {
    expect(shortenString("Hi")).toBe("Hi");
  });

  it("leaves an empty string empty rather than rendering a bare ellipsis", () => {
    expect(shortenString("")).toBe("");
  });

  it("leaves a value one character below the threshold untouched", () => {
    const value = "a".repeat(DEFAULT_THRESHOLD - 1);
    expect(value).toHaveLength(18);
    expect(shortenString(value)).toBe(value);
  });

  it("shortens a value at the threshold", () => {
    const value = "abcdefghijklmnopqrs";
    expect(value).toHaveLength(DEFAULT_THRESHOLD);
    expect(shortenString(value)).toBe("abcdefgh...lmnopqrs");
  });

  it("shortens a long plain-text value head-and-tail", () => {
    const value = "Never gonna give you up, never gonna let you down";
    expect(shortenString(value)).toBe("Never go...you down");
  });

  it("honours custom start and end lengths", () => {
    expect(shortenString("abcdefghijklmnopqrstuvwxyz", 4, 4)).toBe("abcd...wxyz");
    // The threshold follows start/end: 4 + 4 + 3 = 11, so 10 characters are left alone
    // and 11 characters are already worth shortening.
    expect(shortenString("abcdefghij", 4, 4)).toBe("abcdefghij");
    expect(shortenString("abcdefghijk", 4, 4)).toBe("abcd...hijk");
  });

  it("handles zero and negative start or end lengths without repeating the full string", () => {
    expect(shortenString("0123456789abcdef", 4, 0)).toBe("0123...");
    expect(shortenString("0123456789abcdef", 0, 4)).toBe("...cdef");
    expect(shortenString("0123456789abcdef", 0, 0)).toBe("...");
    expect(shortenString("ab", 0, 0)).toBe("ab");
    expect(shortenString("0123456789abcdef", -3, -2)).toBe("...");
  });
});

describe("shortenSubstateId", () => {
  // These are the address forms NFT metadata values are checked against before any
  // plain-text shortening happens; #1872 must not change how they render.
  const VAULT_ID = "vault_0f987d031de55aee41a7233426059b1c3506408832f3283eb2bdaed15a314021";
  const RESOURCE_ID = "resource_0101010101010101010101010101010101010101010101010101010101010101";
  const COMPONENT_ID = "component_23e5679a3e55e58e32318b94e258b73e72e3164b658f187fe5de833a861e2d45";

  it("keeps the prefix and shortens only the payload of a vault id", () => {
    expect(shortenSubstateId(VAULT_ID)).toBe("vault_0f98...4021");
  });

  it("keeps the prefix and shortens only the payload of a resource id", () => {
    expect(shortenSubstateId(RESOURCE_ID)).toBe("resource_0101...0101");
  });

  it("keeps the prefix and shortens only the payload of a component id", () => {
    expect(shortenSubstateId(COMPONENT_ID)).toBe("component_23e5...2d45");
  });

  it("preserves the trailing identifier of multi-segment substate ids (utxo, coutput, nft)", () => {
    const utxoId =
      "utxo_0000000000000000000000000000000000000000000000000000000000000000_abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123459876";
    const coutputId =
      "coutput_7cbfe29101c24924b1b6ccefbfff98986d648622272ae24f7585dab5eeeeeeee_11223344556677889900aabbccddeeff11223344556677889900aabbccddff00";
    const nftId = "nft_0101010101010101010101010101010101010101010101010101010101010101_str_token_42";

    expect(shortenSubstateId(utxoId)).toBe("utxo_0000...9876");
    expect(shortenSubstateId(coutputId)).toBe("coutput_7cbf...ff00");
    expect(shortenSubstateId(nftId)).toBe("nft_0101...n_42");
  });

  it("returns an empty string for null and undefined", () => {
    expect(shortenSubstateId(null)).toBe("");
    expect(shortenSubstateId(undefined)).toBe("");
  });

  it("returns a value without a prefix separator unchanged", () => {
    expect(shortenSubstateId("no-underscore-here")).toBe("no-underscore-here");
  });

  it("supports prefix-only truncation when end is 0", () => {
    expect(shortenSubstateId("component_0123456789abcdef", 4, 0)).toBe("component_0123...");
  });
});

describe("rejectReasonToString", () => {
  it("returns an empty string for null", () => {
    expect(rejectReasonToString(null)).toBe("");
  });

  it("returns unit string variants verbatim", () => {
    expect(rejectReasonToString("ForeignPledgeInputConflict")).toBe("ForeignPledgeInputConflict");
    expect(rejectReasonToString("FeePaymentInMainIntent")).toBe("FeePaymentInMainIntent");
  });

  it("formats ExecutionFailure with code and message", () => {
    expect(
      rejectReasonToString({
        ExecutionFailure: { code: "RuntimeError", message: "insufficient balance" },
      }),
    ).toBe("ExecutionFailure (RuntimeError): insufficient balance");
  });

  it("formats SubstateNotFound", () => {
    expect(rejectReasonToString({ SubstateNotFound: "component_abcd" })).toBe("SubstateNotFound: component_abcd");
  });

  it("formats Abort with its abort reason", () => {
    expect(rejectReasonToString({ Abort: { reason: "EpochExpired" } })).toBe("Abort: EpochExpired");
  });

  it("formats FailedToLockInputs, FailedToLockOutputs, and InsufficientFeesPaid", () => {
    expect(rejectReasonToString({ FailedToLockInputs: "input already downed" })).toBe(
      "FailedToLockInputs: input already downed",
    );
    expect(rejectReasonToString({ FailedToLockOutputs: "output conflict" })).toBe(
      "FailedToLockOutputs: output conflict",
    );
    expect(rejectReasonToString({ InsufficientFeesPaid: "paid 10, required 20" })).toBe(
      "InsufficientFeesPaid: paid 10, required 20",
    );
  });

  it("formats ForeignShardGroupDecidedToAbort", () => {
    expect(
      rejectReasonToString({
        ForeignShardGroupDecidedToAbort: {
          start_shard: 0,
          end_shard: 63,
          abort_reason: "LockInputsFailed",
        },
      }),
    ).toBe("ForeignShardGroupDecidedToAbort: 0-63, LockInputsFailed");
  });
});
