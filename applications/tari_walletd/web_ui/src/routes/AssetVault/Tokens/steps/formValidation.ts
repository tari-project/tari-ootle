//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import { parseAmountToBaseUnits, parseFeeInput } from "@utils/helpers";

export type ParsedSendAmount =
  | { kind: "empty" }
  | { kind: "invalid" }
  | { kind: "zero" }
  | { kind: "valid"; baseUnits: bigint };

/**
 * Validates a user-entered transfer amount string and converts it to base units.
 * Rejects malformed decimals and zero/sub-minimum amounts that truncate to 0 base units.
 */
export function parseTransferAmountInput(raw: string, divisibility: number): ParsedSendAmount {
  const trimmed = raw.trim();
  if (trimmed === "") {
    return { kind: "empty" };
  }
  if (!/^\d+(?:\.\d*)?$|^\.\d+$/.test(trimmed)) {
    return { kind: "invalid" };
  }
  const baseUnits = parseAmountToBaseUnits(trimmed, divisibility);
  if (baseUnits <= 0n) {
    return { kind: "zero" };
  }
  return { kind: "valid", baseUnits };
}

export { parseFeeInput };
