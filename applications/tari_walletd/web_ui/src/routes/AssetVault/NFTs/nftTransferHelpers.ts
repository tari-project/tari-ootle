//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import {
  getRejectReasonFromTransactionResult,
  type NonFungibleId,
  type NonFungibleToken,
  rejectReasonToString,
  type ResourceAddress,
  type TransferNftResponse,
} from "@tari-project/ootle-ts-bindings";
import { nftIdToString } from "@utils/helpers";

export interface SelectedNftTransferState {
  nfts: NonFungibleId[];
  resourceAddress: ResourceAddress;
  maxFee: string;
}

/**
 * Resolve multi-select dropdown values (JSON-serialized NonFungibleId strings) into the next
 * NFT transfer form state. Always clears `maxFee` so any prior fee estimate is recalculated.
 */
export function resolveSelectedNftTransferState(
  selectedValues: string[],
  availableNfts: NonFungibleToken[],
  fallbackResourceAddress?: ResourceAddress,
): SelectedNftTransferState {
  const candidates = fallbackResourceAddress
    ? availableNfts.filter((nft) => nft.resource_address === fallbackResourceAddress)
    : availableNfts;
  const nftsSelected = selectedValues
    .map((raw) => {
      const nftId = JSON.parse(raw) as NonFungibleId;
      const key = nftIdToString(nftId);
      return candidates.find((nft) => nftIdToString(nft.nft_id) === key);
    })
    .filter((value): value is NonFungibleToken => Boolean(value));

  if (nftsSelected.length === 0) {
    return {
      nfts: [],
      resourceAddress: (fallbackResourceAddress || "") as ResourceAddress,
      maxFee: "",
    };
  }

  return {
    nfts: nftsSelected.map((item) => item.nft_id),
    resourceAddress: nftsSelected[0].resource_address,
    maxFee: "",
  };
}

/**
 * Format a rejected NFT transfer (or fee estimation) response into a human-readable message.
 */
export function formatNftTransferRejection(result?: TransferNftResponse): string {
  const reason = result ? getRejectReasonFromTransactionResult(result.result.result) : null;
  return reason ? rejectReasonToString(reason) : "Transaction was rejected";
}
