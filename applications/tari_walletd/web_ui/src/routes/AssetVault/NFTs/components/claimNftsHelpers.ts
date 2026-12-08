//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import { type ComponentAddress, substateIdToString } from "@tari-project/ootle-ts-bindings";

export function resolveClaimNftsAccountAddress(
  routeAccountId: string | undefined,
  storeAccountAddress: ComponentAddress | null | undefined,
): ComponentAddress | null {
  const trimmedRouteId = routeAccountId?.trim();
  if (trimmedRouteId) {
    return substateIdToString(trimmedRouteId) as ComponentAddress;
  }
  if (storeAccountAddress) {
    return substateIdToString(storeAccountAddress) as ComponentAddress;
  }
  return null;
}
