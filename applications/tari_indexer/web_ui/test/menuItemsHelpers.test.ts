//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isMenuItemActive, normalizeMenuLink, shouldMatchEnd } from "../src/Components/menuItemsHelpers.ts";

describe("menuItemsHelpers", () => {
  it("normalizes menu links with a single leading slash", () => {
    assert.equal(normalizeMenuLink("/"), "/");
    assert.equal(normalizeMenuLink("transactions"), "/transactions");
    assert.equal(normalizeMenuLink("/sync"), "/sync");
  });

  it("enables exact end matching only for the root Home link", () => {
    assert.equal(shouldMatchEnd("/"), true);
    assert.equal(shouldMatchEnd("/transactions"), false);
    assert.equal(shouldMatchEnd("events"), false);
  });

  it("keeps Home inactive on non-home routes while matching nested section routes", () => {
    assert.equal(isMenuItemActive("/", "/"), true);
    assert.equal(isMenuItemActive("/", "/transactions"), false);
    assert.equal(isMenuItemActive("/", "/sync"), false);

    assert.equal(isMenuItemActive("/transactions", "/transactions"), true);
    assert.equal(isMenuItemActive("/transactions", "/transactions/abc123"), true);
    assert.equal(isMenuItemActive("/transactions", "/transaction-receipts"), false);
  });
});
