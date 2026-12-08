//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import type { AccountsCreateResponse } from "@tari-project/ootle-ts-bindings";
import { describe, expect, it, vi } from "vitest";
import { formatAddAccountError, submitAccountCreate } from "./addAccountHelpers";

const SAMPLE_RESPONSE = {
  account: { name: "Savings" },
  address: "otl_loc_savings",
} as unknown as AccountsCreateResponse;

describe("formatAddAccountError", () => {
  it("extracts trimmed Invalid request details and falls back on blank details", () => {
    expect(formatAddAccountError(new Error("Invalid request: Account name already exists"))).toBe(
      "Account name already exists",
    );
    expect(formatAddAccountError(new Error("Invalid request:   "))).toBe("Failed to create account. Please try again.");
    expect(formatAddAccountError("Plain RPC failure")).toBe("Plain RPC failure");
    expect(formatAddAccountError(null)).toBe("");
  });
});

describe("submitAccountCreate", () => {
  it("blocks synchronous duplicate submits and releases the lock after completion", async () => {
    let resolveMutation!: (value: AccountsCreateResponse) => void;
    const mutateAddAccount = vi.fn(
      () =>
        new Promise<AccountsCreateResponse>((resolve) => {
          resolveMutation = resolve;
        }),
    );
    const setAccount = vi.fn();
    const setOotleAddress = vi.fn();
    const invalidateAccounts = vi.fn().mockResolvedValue(undefined);
    const submittingRef = { current: false };

    const first = submitAccountCreate("  Savings  ", {
      submittingRef,
      isActive: () => true,
      mutateAddAccount,
      setAccount,
      setOotleAddress,
      invalidateAccounts,
    });
    const second = submitAccountCreate("Savings", {
      submittingRef,
      isActive: () => true,
      mutateAddAccount,
      setAccount,
      setOotleAddress,
      invalidateAccounts,
    });

    expect(await second).toBe(false);
    expect(mutateAddAccount).toHaveBeenCalledTimes(1);
    expect(mutateAddAccount).toHaveBeenCalledWith({ accountName: "Savings" });

    resolveMutation(SAMPLE_RESPONSE);
    expect(await first).toBe(true);
    expect(submittingRef.current).toBe(false);
    expect(setAccount).toHaveBeenCalledWith(SAMPLE_RESPONSE.account);
    expect(setOotleAddress).toHaveBeenCalledWith(SAMPLE_RESPONSE.address);
    expect(invalidateAccounts).toHaveBeenCalledTimes(1);
  });

  it("ignores blank names and skips store updates when closed or unmounted", async () => {
    const submittingRef = { current: false };
    const mutateAddAccount = vi.fn().mockResolvedValue(SAMPLE_RESPONSE);
    const setAccount = vi.fn();
    const setOotleAddress = vi.fn();
    const invalidateAccounts = vi.fn().mockResolvedValue(undefined);

    expect(
      await submitAccountCreate("   ", {
        submittingRef,
        isActive: () => true,
        mutateAddAccount,
        setAccount,
        setOotleAddress,
        invalidateAccounts,
      }),
    ).toBe(false);
    expect(mutateAddAccount).not.toHaveBeenCalled();

    expect(
      await submitAccountCreate("Savings", {
        submittingRef,
        isActive: () => false,
        mutateAddAccount,
        setAccount,
        setOotleAddress,
        invalidateAccounts,
      }),
    ).toBe(true);
    expect(setAccount).not.toHaveBeenCalled();
    expect(setOotleAddress).not.toHaveBeenCalled();
    expect(invalidateAccounts).toHaveBeenCalledTimes(1);
  });
});
