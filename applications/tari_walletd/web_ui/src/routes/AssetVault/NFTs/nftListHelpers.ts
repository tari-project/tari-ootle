//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import type { NonFungibleToken } from "@tari-project/ootle-ts-bindings";
import { nftIdToString } from "@utils/helpers";

export function nftKey(nft: NonFungibleToken): string {
  return `${nft.resource_address}:${nftIdToString(nft.nft_id)}`;
}

export function isNftSelectDisabled(
  nft: NonFungibleToken,
  lockedResourceAddress: string | null,
  selectedMap: ReadonlyMap<string, NonFungibleToken>,
): boolean {
  if (nft.is_burnt) {
    return true;
  }
  return (
    lockedResourceAddress !== null &&
    !selectedMap.has(nftKey(nft)) &&
    nft.resource_address !== lockedResourceAddress
  );
}

export function toggleNftSelection(
  prev: ReadonlyMap<string, NonFungibleToken>,
  nft: NonFungibleToken,
): Map<string, NonFungibleToken> {
  const key = nftKey(nft);
  if (prev.has(key)) {
    const next = new Map(prev);
    next.delete(key);
    return next;
  }
  if (nft.is_burnt) {
    return prev instanceof Map ? prev : new Map(prev);
  }
  if (prev.size > 0) {
    const lockedResourceAddress = Array.from(prev.values())[0].resource_address;
    if (nft.resource_address !== lockedResourceAddress) {
      return prev instanceof Map ? prev : new Map(prev);
    }
  }
  const next = new Map(prev);
  next.set(key, nft);
  return next;
}

export function pruneNftSelections(
  prev: Map<string, NonFungibleToken>,
  displayedNfts: readonly NonFungibleToken[],
): Map<string, NonFungibleToken> {
  if (prev.size === 0) {
    return prev;
  }
  const currentByKey = new Map(displayedNfts.map((nft) => [nftKey(nft), nft]));
  let changed = false;
  const next = new Map<string, NonFungibleToken>();
  for (const [key, prevNft] of prev) {
    const current = currentByKey.get(key);
    if (current && !current.is_burnt) {
      next.set(key, prevNft);
    } else {
      changed = true;
    }
  }
  return changed ? next : prev;
}
