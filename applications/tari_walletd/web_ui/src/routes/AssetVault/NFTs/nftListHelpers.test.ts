//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import type { NonFungibleToken } from "@tari-project/ootle-ts-bindings";
import { describe, expect, it } from "vitest";
import { isNftSelectDisabled, nftKey, pruneNftSelections, toggleNftSelection } from "./nftListHelpers";

const RESOURCE_A = "resource_0000000000000000000000000000000000000000000000000000000000000001";
const RESOURCE_B = "resource_0000000000000000000000000000000000000000000000000000000000000002";
const VAULT_A = "vault_0000000000000000000000000000000000000000000000000000000000000001";

function makeNft(id: string, resourceAddress: string, isBurnt: boolean): NonFungibleToken {
  return {
    vault_id: VAULT_A,
    nft_id: { String: id },
    resource_address: resourceAddress,
    data: null,
    mutable_data: null,
    is_burnt: isBurnt,
  };
}

describe("nftListHelpers", () => {
  it("disables selection for burnt NFTs even when no resource is locked", () => {
    const active = makeNft("alpha", RESOURCE_A, false);
    const burnt = makeNft("beta", RESOURCE_A, true);
    const empty = new Map<string, NonFungibleToken>();

    expect(isNftSelectDisabled(active, null, empty)).toBe(false);
    expect(isNftSelectDisabled(burnt, null, empty)).toBe(true);
  });

  it("refuses to add burnt or cross-resource NFTs in toggleNftSelection", () => {
    const activeA = makeNft("alpha", RESOURCE_A, false);
    const burntA = makeNft("beta", RESOURCE_A, true);
    const activeB = makeNft("gamma", RESOURCE_B, false);

    let selected = new Map<string, NonFungibleToken>();
    selected = toggleNftSelection(selected, burntA);
    expect(selected.size).toBe(0);

    selected = toggleNftSelection(selected, activeA);
    expect(selected.has(nftKey(activeA))).toBe(true);

    const afterCrossResource = toggleNftSelection(selected, activeB);
    expect(afterCrossResource).toBe(selected);
    expect(afterCrossResource.size).toBe(1);

    const afterUnselect = toggleNftSelection(selected, activeA);
    expect(afterUnselect.size).toBe(0);
  });

  it("prunes NFTs that disappear or become burnt on refresh", () => {
    const activeA = makeNft("alpha", RESOURCE_A, false);
    const activeB = makeNft("beta", RESOURCE_A, false);
    const burntB = makeNft("beta", RESOURCE_A, true);

    const selected = new Map<string, NonFungibleToken>([
      [nftKey(activeA), activeA],
      [nftKey(activeB), activeB],
    ]);

    const pruned = pruneNftSelections(selected, [activeA, burntB]);
    expect(Array.from(pruned.keys())).toEqual([nftKey(activeA)]);

    const unchanged = pruneNftSelections(pruned, [activeA]);
    expect(unchanged).toBe(pruned);
  });
});
