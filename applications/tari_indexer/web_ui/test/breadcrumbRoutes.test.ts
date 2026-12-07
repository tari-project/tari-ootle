//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { type BreadcrumbRoute, breadcrumbRoutes } from "../src/breadcrumbRoutes.ts";

// Mirrors use-react-router-breadcrumbs sequential first-match lookup for a pathname segment.
function matchFirstBreadcrumbRoute(pathname: string): BreadcrumbRoute | undefined {
  const pathSegments = pathname.split("/").filter(Boolean);
  return breadcrumbRoutes.find((route) => {
    if (route.path === "*") {
      return true;
    }
    const routeSegments = route.path.split("/").filter(Boolean);
    if (routeSegments.length !== pathSegments.length) {
      return false;
    }
    return routeSegments.every((seg, i) => seg.startsWith(":") || seg === pathSegments[i]);
  });
}

describe("indexer breadcrumbRoutes ordering", () => {
  it("matches every static single-segment route before the /:resourceAddress catch-all", () => {
    const expected: Array<[string, string]> = [
      ["/connections", "Connections"],
      ["/economics", "Economics"],
      ["/transactions", "Transactions"],
      ["/events", "Events"],
      ["/substates", "Substates"],
      ["/templates", "Templates"],
      ["/watched", "Watched Substates"],
      ["/validators", "Validators"],
      ["/sync", "Sync"],
      ["/transaction-receipts", "Transaction Receipts"],
    ];

    for (const [path, label] of expected) {
      const matched = matchFirstBreadcrumbRoute(path);
      assert.ok(matched, `expected match for ${path}`);
      assert.equal(matched.path, path);
      assert.equal(matched.label, label);
      assert.equal(matched.dynamic, false);
    }
  });

  it("matches receipt detail routes and still matches arbitrary resource addresses dynamically", () => {
    const receiptParent = matchFirstBreadcrumbRoute("/transaction-receipts");
    const receiptDetail = matchFirstBreadcrumbRoute("/transaction-receipts/txreceipt_abc");
    const resourceRoute = matchFirstBreadcrumbRoute("/resource_010203");

    assert.equal(receiptParent?.label, "Transaction Receipts");
    assert.equal(receiptParent?.dynamic, false);
    assert.equal(receiptDetail?.path, "/transaction-receipts/:receipt_address");
    assert.equal(receiptDetail?.dynamic, true);
    assert.equal(resourceRoute?.path, "/:resourceAddress");
    assert.equal(resourceRoute?.dynamic, true);
  });
});
