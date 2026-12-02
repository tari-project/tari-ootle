//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export type ParsedExpiryResult =
  | { expiresAt: bigint; error?: undefined }
  | { error: string; expiresAt?: undefined };

/**
 * Parses a local-timezone YYYY-MM-DD expiry string into an end-of-day Unix timestamp (seconds),
 * validating that the calendar date is representable and strictly in the future.
 */
export function parseCustomExpiryDate(
  dateStr: string,
  nowSeconds: number = Math.floor(Date.now() / 1000),
): ParsedExpiryResult {
  if (!dateStr) {
    return { error: "Pick an expiry date, or choose 'Never expires'." };
  }
  const parts = dateStr.split("-");
  if (parts.length !== 3 || parts.some((part) => !/^\d+$/.test(part))) {
    return { error: "Expiry date must be a valid calendar date." };
  }
  const [y, m, d] = parts.map((part) => Number(part));
  if (!Number.isSafeInteger(y) || y < 1 || m < 1 || m > 12 || d < 1 || d > 31) {
    return { error: "Expiry date must be a valid calendar date." };
  }
  const localEndOfDay = new Date(y, m - 1, d, 23, 59, 59);
  const ms = localEndOfDay.getTime();
  if (
    !Number.isFinite(ms) ||
    localEndOfDay.getFullYear() !== y ||
    localEndOfDay.getMonth() !== m - 1 ||
    localEndOfDay.getDate() !== d
  ) {
    return { error: "Expiry date must be a valid calendar date." };
  }
  const ts = Math.floor(ms / 1000);
  if (ts <= nowSeconds) {
    return { error: "Expiry must be in the future." };
  }
  return { expiresAt: BigInt(ts) };
}
