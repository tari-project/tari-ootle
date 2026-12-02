//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import { parseFeeInput, parseTransferAmountInput } from "./formValidation";

describe("SendMoney formValidation", () => {
  describe("parseTransferAmountInput", () => {
    it("returns empty for blank input", () => {
      expect(parseTransferAmountInput("", 6)).toEqual({ kind: "empty" });
      expect(parseTransferAmountInput("   ", 6)).toEqual({ kind: "empty" });
    });

    it("rejects zero and sub-minimum amounts that truncate to zero base units", () => {
      expect(parseTransferAmountInput("0", 6)).toEqual({ kind: "zero" });
      expect(parseTransferAmountInput("0.000000", 6)).toEqual({ kind: "zero" });
      expect(parseTransferAmountInput("0.0000009", 6)).toEqual({ kind: "zero" });
      expect(parseTransferAmountInput(".0", 6)).toEqual({ kind: "zero" });
    });

    it("rejects malformed decimal strings", () => {
      expect(parseTransferAmountInput(".", 6)).toEqual({ kind: "invalid" });
      expect(parseTransferAmountInput("1.2.3", 6)).toEqual({ kind: "invalid" });
      expect(parseTransferAmountInput("-5", 6)).toEqual({ kind: "invalid" });
      expect(parseTransferAmountInput("abc", 6)).toEqual({ kind: "invalid" });
    });

    it("parses valid positive decimal amounts into base units", () => {
      expect(parseTransferAmountInput("1.5", 6)).toEqual({ kind: "valid", baseUnits: 1_500_000n });
      expect(parseTransferAmountInput(".25", 6)).toEqual({ kind: "valid", baseUnits: 250_000n });
      expect(parseTransferAmountInput("10.", 6)).toEqual({ kind: "valid", baseUnits: 10_000_000n });
      expect(parseTransferAmountInput("42", 0)).toEqual({ kind: "valid", baseUnits: 42n });
    });
  });

  describe("parseFeeInput", () => {
    it("accepts empty or positive integers and rejects zero, negative, or non-integer fees", () => {
      expect(parseFeeInput("")).toEqual({ kind: "empty" });
      expect(parseFeeInput("1500")).toEqual({ kind: "valid", value: 1500n });
      expect(parseFeeInput("0")).toEqual({ kind: "invalid" });
      expect(parseFeeInput("-50")).toEqual({ kind: "invalid" });
      expect(parseFeeInput("abc")).toEqual({ kind: "invalid" });
      expect(parseFeeInput("12.5")).toEqual({ kind: "invalid" });
    });
  });
});
