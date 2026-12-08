// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

export function canSubmitAddPasskey(adding: boolean): boolean {
  return !adding;
}

export type PasskeyRenameValidation =
  | { ok: true; label: string }
  | { ok: false; reason: "pending" | "empty"; error?: string };

export function validatePasskeyRename(label: string, isPending: boolean): PasskeyRenameValidation {
  if (isPending) {
    return { ok: false, reason: "pending" };
  }
  const trimmed = label.trim();
  if (!trimmed) {
    return { ok: false, reason: "empty", error: "Passkey label must not be empty" };
  }
  return { ok: true, label: trimmed };
}

export type PasskeyRemovalCheck = { ok: true } | { ok: false; error?: string };

export function canConfirmPasskeyRemoval(params: {
  hasTarget: boolean;
  isPending: boolean;
  passkeyCount: number;
}): PasskeyRemovalCheck {
  if (!params.hasTarget || params.isPending) {
    return { ok: false };
  }
  if (params.passkeyCount <= 1) {
    return { ok: false, error: "Cannot remove the last passkey from the wallet" };
  }
  return { ok: true };
}

export function extractPasskeyError(err: unknown, fallback: string): string {
  return err instanceof Error && err.message ? err.message : fallback;
}
