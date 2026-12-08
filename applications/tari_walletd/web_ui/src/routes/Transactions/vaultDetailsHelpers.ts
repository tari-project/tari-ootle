//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import type { NonFungibleId, ResourceContainer } from "@tari-project/ootle-ts-bindings";

export type VaultContainerDetails =
  | {
      kind: "Fungible" | "Stealth" | "Confidential";
      address: string;
      amountLabel: "Amount" | "Revealed Amount";
      amount: string;
      lockedAmount: string | null;
    }
  | {
      kind: "NonFungible";
      address: string;
      tokenIds: NonFungibleId[];
      lockedTokenIds: NonFungibleId[];
    };

function nonZeroAmount(value: string | number | bigint | null | undefined): string | null {
  if (value === null || value === undefined) {
    return null;
  }
  const str = String(value);
  return str !== "0" ? str : null;
}

/** Normalizes any `ResourceContainer` variant into displayable vault details. */
export function extractVaultContainerDetails(
  container: ResourceContainer | null | undefined,
): VaultContainerDetails | null {
  if (!container) {
    return null;
  }
  if ("Fungible" in container && container.Fungible) {
    return {
      kind: "Fungible",
      address: container.Fungible.address,
      amountLabel: "Amount",
      amount: String(container.Fungible.amount),
      lockedAmount: nonZeroAmount(container.Fungible.locked_amount),
    };
  }
  if ("Stealth" in container && container.Stealth) {
    return {
      kind: "Stealth",
      address: container.Stealth.address,
      amountLabel: "Revealed Amount",
      amount: String(container.Stealth.revealed_amount),
      lockedAmount: nonZeroAmount(container.Stealth.locked_amount),
    };
  }
  if ("Confidential" in container && container.Confidential) {
    return {
      kind: "Confidential",
      address: container.Confidential.address,
      amountLabel: "Revealed Amount",
      amount: String(container.Confidential.revealed_amount),
      lockedAmount: nonZeroAmount(container.Confidential.locked_revealed_amount),
    };
  }
  if ("NonFungible" in container && container.NonFungible) {
    return {
      kind: "NonFungible",
      address: container.NonFungible.address,
      tokenIds: container.NonFungible.token_ids ?? [],
      lockedTokenIds: container.NonFungible.locked_token_ids ?? [],
    };
  }
  return null;
}
