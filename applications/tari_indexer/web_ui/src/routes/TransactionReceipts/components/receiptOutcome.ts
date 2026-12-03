//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import type { FinalizeOutcome } from "@tari-project/ootle-ts-bindings";

export interface ReceiptOutcomeChipProps {
  label: string;
  color: "success" | "warning" | "error";
}

export function getReceiptOutcomeChipProps(outcome: FinalizeOutcome): ReceiptOutcomeChipProps {
  switch (outcome) {
    case "Commit":
      return { label: "Commit", color: "success" };
    case "FeeIntentCommit":
      return { label: "Partial Commit (Fee Only)", color: "warning" };
    default:
      return { label: String(outcome), color: "error" };
  }
}
