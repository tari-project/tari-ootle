//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export type ParsedExpiryResult = { ok: true; expiresAt: bigint } | { ok: false; error: string };

/**
 * Parses a local-timezone YYYY-MM-DD expiry string into an end-of-day Unix timestamp (seconds),
 * validating that the calendar date is representable and strictly in the future.
 */
export function parseCustomExpiryDate(
  dateStr: string,
  nowSeconds: number = Math.floor(Date.now() / 1000),
): ParsedExpiryResult {
  if (!dateStr) {
    return { ok: false, error: "Pick an expiry date, or choose 'Never expires'." };
  }
  const [y, m, d] = dateStr.split("-").map((part) => parseInt(part, 10));
  if (!y || !m || !d) {
    return { ok: false, error: "Expiry date must be a valid calendar date." };
  }
  const localEndOfDay = new Date(y, m - 1, d, 23, 59, 59);
  const ts = Math.floor(localEndOfDay.getTime() / 1000);
  if (
    !Number.isFinite(ts) ||
    localEndOfDay.getFullYear() !== y ||
    localEndOfDay.getMonth() !== m - 1 ||
    localEndOfDay.getDate() !== d
  ) {
    return { ok: false, error: "Expiry date must be a valid calendar date." };
  }
  if (ts <= nowSeconds) {
    return { ok: false, error: "Expiry must be in the future." };
  }
  return { ok: true, expiresAt: BigInt(ts) };
}
