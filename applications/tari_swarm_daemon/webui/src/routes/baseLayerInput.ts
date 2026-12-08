//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export function parseIntegerDraft(raw: string): number {
  const trimmed = raw.trim();
  if (trimmed === "") {
    return Number.NaN;
  }
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed)) {
    return Number.NaN;
  }
  return Math.floor(parsed);
}

export function isValidPositiveSafeInt(value: number): boolean {
  return Number.isSafeInteger(value) && value > 0;
}

export function formatIntegerInput(value: number): number | "" {
  return Number.isFinite(value) ? value : "";
}
