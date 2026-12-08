//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isExactNavLink } from "../src/Components/menuItemsHelpers.ts";

describe("isExactNavLink", () => {
  it("returns true for root Home links so they only match exact /", () => {
    assert.equal(isExactNavLink("/"), true);
    assert.equal(isExactNavLink(" / "), true);
    assert.equal(isExactNavLink(""), true);
  });

  it("returns false for nested section links", () => {
    for (const link of ["blocks", "connections", "fees", "mempool", "diagnostics", "vns"]) {
      assert.equal(isExactNavLink(link), false, `expected ${link} to allow nested route matching`);
    }
  });
});
