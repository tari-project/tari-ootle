//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { filterColumnNameToId, orderingColumnNameToId } from "../src/routes/VN/Components/blockColumns.ts";

describe("blockColumns", () => {
  it("maps proposed_by to filter index 7 and ordering index 8", () => {
    assert.equal(filterColumnNameToId("proposed_by"), 7);
    assert.equal(orderingColumnNameToId("proposed_by"), 8);
  });

  it("maps shared and ordering-only block columns to their backend indices", () => {
    assert.equal(filterColumnNameToId("id"), 0);
    assert.equal(filterColumnNameToId("epoch"), 1);
    assert.equal(filterColumnNameToId("height"), 2);
    assert.equal(filterColumnNameToId("transactions_cnt"), 4);
    assert.equal(filterColumnNameToId("total_leader_fee"), 5);
    assert.equal(filterColumnNameToId("unknown"), 0);

    assert.equal(orderingColumnNameToId("id"), 0);
    assert.equal(orderingColumnNameToId("epoch"), 1);
    assert.equal(orderingColumnNameToId("height"), 2);
    assert.equal(orderingColumnNameToId("transactions_cnt"), 4);
    assert.equal(orderingColumnNameToId("total_leader_fee"), 5);
    assert.equal(orderingColumnNameToId("block_time"), 6);
    assert.equal(orderingColumnNameToId("stored_at"), 7);
    assert.equal(orderingColumnNameToId("unknown"), 0);
  });
});
