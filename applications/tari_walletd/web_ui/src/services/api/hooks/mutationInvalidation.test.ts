//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import { QueryClient } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { ACCOUNT_BALANCES_QUERY_KEY } from "./accountQueryKeys";
import {
  invalidateAfterNftTransfer,
  invalidateAfterPublishTemplate,
  invalidateAfterSubmitManifest,
} from "./mutationInvalidation";

function createSeededClient() {
  const client = new QueryClient();
  client.setQueryData(["nfts_list", "component_01", 0, 100], { nfts: [] });
  client.setQueryData([ACCOUNT_BALANCES_QUERY_KEY, "component_01"], { balances: [] });
  client.setQueryData(["transactions", null, null], { transactions: [] });
  client.setQueryData(["templates_list_authored", { page: 0 }], { templates: [] });
  client.setQueryData(["unrelated"], { ok: true });
  return client;
}

describe("mutationInvalidation", () => {
  it("skips invalidation for dry_run estimates and failed mutations", () => {
    const client = createSeededClient();
    const spy = vi.spyOn(client, "invalidateQueries");

    invalidateAfterNftTransfer(client, true, null);
    invalidateAfterNftTransfer(client, false, new Error("rpc failed"));
    invalidateAfterPublishTemplate(client, true, null);
    invalidateAfterPublishTemplate(client, false, new Error("rpc failed"));
    invalidateAfterSubmitManifest(client, true, null);
    invalidateAfterSubmitManifest(client, false, new Error("rpc failed"));

    expect(spy).not.toHaveBeenCalled();
  });

  it("invalidates NFTs, balances, and transactions after a real NFT transfer", () => {
    const client = createSeededClient();

    invalidateAfterNftTransfer(client, false, null);

    expect(client.getQueryState(["nfts_list", "component_01", 0, 100])?.isInvalidated).toBe(true);
    expect(client.getQueryState([ACCOUNT_BALANCES_QUERY_KEY, "component_01"])?.isInvalidated).toBe(true);
    expect(client.getQueryState(["transactions", null, null])?.isInvalidated).toBe(true);
    expect(client.getQueryState(["unrelated"])?.isInvalidated).toBe(false);
  });

  it("invalidates transactions, balances, and authored templates after publishing a template", () => {
    const client = createSeededClient();

    invalidateAfterPublishTemplate(client, false, null);

    expect(client.getQueryState(["transactions", null, null])?.isInvalidated).toBe(true);
    expect(client.getQueryState([ACCOUNT_BALANCES_QUERY_KEY, "component_01"])?.isInvalidated).toBe(true);
    expect(client.getQueryState(["templates_list_authored", { page: 0 }])?.isInvalidated).toBe(true);
    expect(client.getQueryState(["unrelated"])?.isInvalidated).toBe(false);
  });

  it("invalidates transactions and balances after submitting a real manifest", () => {
    const client = createSeededClient();

    invalidateAfterSubmitManifest(client, false, null);

    expect(client.getQueryState(["transactions", null, null])?.isInvalidated).toBe(true);
    expect(client.getQueryState([ACCOUNT_BALANCES_QUERY_KEY, "component_01"])?.isInvalidated).toBe(true);
    expect(client.getQueryState(["templates_list_authored", { page: 0 }])?.isInvalidated).toBe(false);
  });
});
