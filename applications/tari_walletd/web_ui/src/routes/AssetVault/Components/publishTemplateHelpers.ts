//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import { ComponentAddress, substateIdToString } from "@tari-project/ootle-ts-bindings";

export interface PublishAccountCandidate {
  account: {
    component_address: ComponentAddress;
    is_default: boolean;
  };
}

export function isWasmFile(fileName: string): boolean {
  return fileName.toLowerCase().endsWith(".wasm");
}

export function isCborMetadataFile(fileName: string | null | undefined): boolean {
  return Boolean(fileName?.toLowerCase().endsWith(".cbor"));
}

export function resolveInitialPublishAccount(
  storeAccountAddress: string | null,
  accounts: readonly PublishAccountCandidate[] | undefined,
): string | null {
  if (storeAccountAddress) {
    return storeAccountAddress;
  }
  const defaultAccount = accounts?.find((a) => a.account.is_default);
  return defaultAccount ? substateIdToString(defaultAccount.account.component_address) : null;
}
