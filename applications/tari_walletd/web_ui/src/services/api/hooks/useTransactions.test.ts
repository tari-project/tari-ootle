//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it, vi } from "vitest";
import { buildListTemplatesAuthoredQueryOptions, TEMPLATES_LIST_AUTHORED_QUERY_KEY } from "./useTemplatesAuthored";
import { invalidateAfterTemplatePublish } from "./useTransactions";

describe("authored template query invalidation and tracking", () => {
  it("invalidates transactions, account balances, and authored templates after publishing", () => {
    const invalidateQueries = vi.fn();
    invalidateAfterTemplatePublish({ invalidateQueries });

    expect(invalidateQueries).toHaveBeenCalledTimes(3);
    expect(invalidateQueries).toHaveBeenNthCalledWith(1, { queryKey: ["transactions"] });
    expect(invalidateQueries).toHaveBeenNthCalledWith(2, { queryKey: ["accounts_balances"] });
    expect(invalidateQueries).toHaveBeenNthCalledWith(3, { queryKey: TEMPLATES_LIST_AUTHORED_QUERY_KEY });
  });

  it("tracks loading and error state by not restricting notifyOnChangeProps", () => {
    const request = { author_public_key: "aa".repeat(32), page: 0, page_size: 10 };
    const options = buildListTemplatesAuthoredQueryOptions(request, { enabled: true });

    expect(options.queryKey).toEqual([...TEMPLATES_LIST_AUTHORED_QUERY_KEY, request]);
    expect("notifyOnChangeProps" in options).toBe(false);
  });
});
