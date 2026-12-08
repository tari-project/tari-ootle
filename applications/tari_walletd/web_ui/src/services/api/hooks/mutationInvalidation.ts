//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import type { QueryClient } from "@tanstack/react-query";
import { ACCOUNT_BALANCES_QUERY_KEY } from "./accountQueryKeys";

type QueryInvalidator = Pick<QueryClient, "invalidateQueries">;

const NFT_QUERY_KEYS = new Set(["nfts", "list_nfts", "nfts_list"]);

export function shouldInvalidateAfterMutation(dryRun: boolean | undefined, error: unknown): boolean {
  return !dryRun && !error;
}

export function invalidateAfterNftTransfer(
  client: QueryInvalidator,
  dryRun: boolean | undefined,
  error: unknown,
): void {
  if (!shouldInvalidateAfterMutation(dryRun, error)) {
    return;
  }
  client.invalidateQueries({
    predicate: (query) => {
      const key = query.queryKey[0];
      return typeof key === "string" && NFT_QUERY_KEYS.has(key);
    },
  });
  client.invalidateQueries({ queryKey: [ACCOUNT_BALANCES_QUERY_KEY] });
  client.invalidateQueries({ queryKey: ["transactions"] });
}

export function invalidateAfterPublishTemplate(
  client: QueryInvalidator,
  dryRun: boolean | undefined,
  error: unknown,
): void {
  if (!shouldInvalidateAfterMutation(dryRun, error)) {
    return;
  }
  client.invalidateQueries({ queryKey: ["transactions"] });
  client.invalidateQueries({ queryKey: [ACCOUNT_BALANCES_QUERY_KEY] });
  client.invalidateQueries({ queryKey: ["templates_list_authored"] });
}

export function invalidateAfterSubmitManifest(
  client: QueryInvalidator,
  dryRun: boolean | undefined,
  error: unknown,
): void {
  if (!shouldInvalidateAfterMutation(dryRun, error)) {
    return;
  }
  client.invalidateQueries({ queryKey: ["transactions"] });
  client.invalidateQueries({ queryKey: [ACCOUNT_BALANCES_QUERY_KEY] });
}
