//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import type { FinalizeOutcome } from "@tari-project/ootle-ts-bindings";
import { getReceiptOutcomeChipProps } from "../src/routes/TransactionReceipts/components/receiptOutcome.ts";

describe("getReceiptOutcomeChipProps", () => {
  it("maps Commit to a green success chip", () => {
    assert.deepEqual(getReceiptOutcomeChipProps("Commit"), {
      label: "Commit",
      color: "success",
    });
  });

  it("maps FeeIntentCommit to a warning partial-commit chip rather than success", () => {
    assert.deepEqual(getReceiptOutcomeChipProps("FeeIntentCommit"), {
      label: "Partial Commit (Fee Only)",
      color: "warning",
    });
  });

  it("maps unexpected runtime outcome values to an error chip", () => {
    assert.deepEqual(getReceiptOutcomeChipProps("Rejected" as unknown as FinalizeOutcome), {
      label: "Rejected",
      color: "error",
    });
  });
});
