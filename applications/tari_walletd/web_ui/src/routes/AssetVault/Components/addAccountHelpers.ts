//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import type { AccountsCreateResponse } from "@tari-project/ootle-ts-bindings";

const DEFAULT_CREATE_ACCOUNT_ERROR = "Failed to create account. Please try again.";

export function formatAddAccountError(error: unknown): string {
  if (!error) {
    return "";
  }
  let rawMessage = "";
  if (typeof error === "string") {
    rawMessage = error;
  } else if (typeof error === "object" && "message" in error && typeof error.message === "string") {
    rawMessage = error.message;
  }

  const trimmed = rawMessage.trim();
  if (!trimmed) {
    return DEFAULT_CREATE_ACCOUNT_ERROR;
  }

  const invalidRequestMatch = trimmed.match(/Invalid request:\s*(.+)/);
  if (invalidRequestMatch) {
    const detail = invalidRequestMatch[1].trim();
    return detail || DEFAULT_CREATE_ACCOUNT_ERROR;
  }
  return trimmed;
}

export async function submitAccountCreate(
  rawName: string,
  deps: {
    submittingRef: { current: boolean };
    isActive: () => boolean;
    mutateAddAccount: (params: { accountName: string }) => Promise<AccountsCreateResponse>;
    setAccount: (account: AccountsCreateResponse["account"]) => void;
    setOotleAddress: (address: AccountsCreateResponse["address"]) => void;
    invalidateAccounts: () => Promise<unknown>;
    onError?: (error: unknown) => void;
  },
): Promise<boolean> {
  const accountName = rawName.trim();
  if (deps.submittingRef.current || !accountName) {
    return false;
  }
  deps.submittingRef.current = true;
  try {
    const newAccount = await deps.mutateAddAccount({ accountName });
    if (deps.isActive()) {
      deps.setAccount(newAccount.account);
      deps.setOotleAddress(newAccount.address);
    }
    await deps.invalidateAccounts();
    return true;
  } catch (err) {
    deps.onError?.(err);
    return false;
  } finally {
    deps.submittingRef.current = false;
  }
}
