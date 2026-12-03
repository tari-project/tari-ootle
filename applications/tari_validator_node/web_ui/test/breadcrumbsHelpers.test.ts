//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { resolveValidatorBreadcrumbItem } from "../src/Components/breadcrumbsHelpers.ts";

describe("resolveValidatorBreadcrumbItem", () => {
  it("renders valid parent routes as links", () => {
    assert.deepEqual(
      resolveValidatorBreadcrumbItem(
        { pathname: "/blocks", route: { label: "Blocks", path: "/blocks", dynamic: false } },
        "Blocks",
        1,
        3,
      ),
      { key: "/blocks-1", label: "Blocks", to: "/blocks", isLink: true },
    );
  });

  it("renders non-navigable parent routes as plain text instead of dead 404 links", () => {
    for (const [pathname, label] of [
      ["/transactions", "Transactions"],
      ["/templates", "Templates"],
      ["/committees", "Committees"],
    ]) {
      assert.deepEqual(
        resolveValidatorBreadcrumbItem(
          { pathname, route: { label, path: pathname, dynamic: false, navigable: false } },
          label,
          1,
          3,
        ),
        { key: `${pathname}-1`, label, isLink: false },
      );
    }
  });

  it("renders unmatched auto-generated parent segments as plain text", () => {
    assert.deepEqual(resolveValidatorBreadcrumbItem({ pathname: "/unknown" }, "Unknown", 1, 3), {
      key: "/unknown-1",
      label: "Unknown",
      isLink: false,
    });
  });

  it("renders the final dynamic segment as lowercased plain text", () => {
    assert.deepEqual(
      resolveValidatorBreadcrumbItem(
        {
          pathname: "/transactions/ABCD1234",
          route: { label: "Transactions", path: "/transactions/:transactionHash", dynamic: true },
        },
        "ABCD1234",
        2,
        3,
      ),
      { key: "/transactions/ABCD1234-2", label: "abcd1234", isLink: false },
    );
  });
});
