//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import type { BalanceEntry } from "@tari-project/ootle-ts-bindings";
import { describe, expect, it } from "vitest";
import { formatResourceBalance, formatXtrBalance, XTR_RESOURCE } from "./xtrBalanceHelpers";

function makeEntry(overrides: Partial<BalanceEntry> = {}): BalanceEntry {
  return {
    vault_address: "vault_01",
    resource_address: XTR_RESOURCE,
    balance: "1500000",
    confidential_balance: "500000",
    resource_type: "Stealth",
    token_symbol: "XTR",
    divisibility: 6,
    ...overrides,
  };
}

describe("xtrBalanceHelpers", () => {
  it("formats total and confidential XTR balances and respects loading and hidden states", () => {
    const entries = [makeEntry()];

    expect(formatXtrBalance(entries, { mode: "total", showBalance: true, isLoading: false })).toEqual({
      formattedBalance: "2",
      symbol: "XTR",
    });
    expect(formatXtrBalance(entries, { mode: "confidential", showBalance: true, isLoading: false })).toEqual({
      formattedBalance: "0.500000",
      symbol: "XTR",
    });
    expect(formatXtrBalance(entries, { mode: "total", showBalance: false, isLoading: false })).toEqual({
      formattedBalance: "************",
      symbol: "XTR",
    });
    expect(formatXtrBalance(undefined, { mode: "total", showBalance: true, isLoading: true })).toEqual({
      formattedBalance: "...",
      symbol: "",
    });
  });

  it("falls back to zero balance and empty symbol when no XTR entry is present", () => {
    expect(formatXtrBalance([], { mode: "total", showBalance: true, isLoading: false })).toEqual({
      formattedBalance: "0",
      symbol: "",
    });
    expect(formatXtrBalance([], { mode: "confidential", showBalance: true, isLoading: false })).toEqual({
      formattedBalance: "0",
      symbol: "",
    });
  });

  it("preserves zero divisibility when provided on a balance entry", () => {
    const entries = [makeEntry({ balance: "100", confidential_balance: "25", divisibility: 0 })];

    expect(formatXtrBalance(entries, { mode: "total", showBalance: true, isLoading: false })).toEqual({
      formattedBalance: "125",
      symbol: "XTR",
    });
    expect(formatXtrBalance(entries, { mode: "confidential", showBalance: true, isLoading: false })).toEqual({
      formattedBalance: "25",
      symbol: "XTR",
    });
  });

  it("formats confidential balance, symbol, and divisibility for the requested non-XTR resource", () => {
    const customResource = "resource_2222222222222222222222222222222222222222222222222222222222222222";
    const entries = [
      makeEntry({ confidential_balance: "500000", token_symbol: "XTR", divisibility: 6 }),
      makeEntry({
        vault_address: "vault_02",
        resource_address: customResource,
        resource_type: "Confidential",
        balance: "0",
        confidential_balance: "42",
        token_symbol: "USDc",
        divisibility: 0,
      }),
    ];

    expect(
      formatResourceBalance(entries, {
        resourceAddress: customResource,
        mode: "confidential",
        showBalance: true,
        isLoading: false,
      }),
    ).toEqual({
      formattedBalance: "42",
      symbol: "USDc",
    });
    expect(
      formatResourceBalance(entries, {
        mode: "confidential",
        showBalance: true,
        isLoading: false,
      }),
    ).toEqual({
      formattedBalance: "0.500000",
      symbol: "XTR",
    });
    expect(
      formatResourceBalance(entries, {
        resourceAddress: "resource_3333333333333333333333333333333333333333333333333333333333333333",
        mode: "confidential",
        showBalance: true,
        isLoading: false,
      }),
    ).toEqual({
      formattedBalance: "0",
      symbol: "",
    });
  });
});
