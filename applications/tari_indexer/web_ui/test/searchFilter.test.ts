//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { resolveFilterLabel } from "../src/routes/RecentTransactions/components/searchFilterHelpers.ts";

describe("resolveFilterLabel", () => {
  it("resolves selected field keys to their display title", () => {
    assert.equal(resolveFilterLabel("id", [{ title: "Transaction ID", value: "id" }]), "Transaction ID");
    assert.equal(resolveFilterLabel("id", [{ title: "Receipt Address", value: "id" }]), "Receipt Address");
  });

  it("falls back to the raw value when no filter item matches", () => {
    assert.equal(resolveFilterLabel("unknown", [{ title: "Transaction ID", value: "id" }]), "unknown");
    assert.equal(resolveFilterLabel("id", []), "id");
  });
});
