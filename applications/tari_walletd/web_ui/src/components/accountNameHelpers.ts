//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export function getValidatedRename(draftName: string, currentName?: string | null): string | null {
  const trimmed = draftName.trim();
  if (!trimmed || trimmed === (currentName ?? "")) {
    return null;
  }
  return trimmed;
}

export function runIfAccountActive(targetAccount: string, activeAccount: string | null, callback: () => void): boolean {
  if (activeAccount !== targetAccount) {
    return false;
  }
  callback();
  return true;
}

export function formatRenameError(error: unknown): string {
  let raw = "";
  if (typeof error === "string") {
    raw = error.trim();
  } else if (error && typeof error === "object") {
    const record = error as { message?: unknown; description?: unknown };
    if (typeof record.message === "string" && record.message.trim()) {
      raw = record.message.trim();
    } else if (typeof record.description === "string" && record.description.trim()) {
      raw = record.description.trim();
    }
  }
  if (!raw) {
    return "Failed to rename account";
  }
  if (/unique constraint failed:\s*accounts\.name|account name already exists/i.test(raw)) {
    return "An account with this name already exists";
  }
  return raw;
}
