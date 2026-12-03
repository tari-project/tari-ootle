//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import type { ResourceContainer } from "@tari-project/ootle-ts-bindings";
import { describe, expect, it } from "vitest";
import { extractVaultContainerDetails } from "./vaultDetailsHelpers";

describe("extractVaultContainerDetails", () => {
  const addr = "resource_0101010101010101010101010101010101010101010101010101010101010101";

  it("extracts Fungible vault details including non-zero locked amount", () => {
    const container: ResourceContainer = {
      Fungible: { address: addr, amount: "1000", locked_amount: "250" },
    };
    expect(extractVaultContainerDetails(container)).toEqual({
      kind: "Fungible",
      address: addr,
      amountLabel: "Amount",
      amount: "1000",
      lockedAmount: "250",
    });
  });

  it("extracts Stealth vault details and hides zero locked amount", () => {
    const container: ResourceContainer = {
      Stealth: { address: addr, revealed_amount: "500000", locked_amount: "0" },
    };
    expect(extractVaultContainerDetails(container)).toEqual({
      kind: "Stealth",
      address: addr,
      amountLabel: "Revealed Amount",
      amount: "500000",
      lockedAmount: null,
    });
  });

  it("extracts Confidential vault details", () => {
    const container: ResourceContainer = {
      Confidential: {
        address: addr,
        commitments: [],
        revealed_amount: "42",
        locked_commitments: [],
        locked_revealed_amount: "5",
      },
    };
    expect(extractVaultContainerDetails(container)).toEqual({
      kind: "Confidential",
      address: addr,
      amountLabel: "Revealed Amount",
      amount: "42",
      lockedAmount: "5",
    });
  });

  it("extracts NonFungible vault details including locked token IDs and handles nullish containers", () => {
    const container: ResourceContainer = {
      NonFungible: { address: addr, token_ids: [{ Uint32: 7 }], locked_token_ids: [{ String: "locked-1" }] },
    };
    expect(extractVaultContainerDetails(container)).toEqual({
      kind: "NonFungible",
      address: addr,
      tokenIds: [{ Uint32: 7 }],
      lockedTokenIds: [{ String: "locked-1" }],
    });
    expect(extractVaultContainerDetails(null)).toBeNull();
    expect(extractVaultContainerDetails(undefined)).toBeNull();
  });
});
