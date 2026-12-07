//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  buildWatchedSubstatesQuery,
  MAX_WATCHED_SUBSTATES_OFFSET,
  parseWatchedSubstatesPage,
  WATCHED_SUBSTATES_PAGE_SIZE,
} from "../src/routes/WatchedSubstates/pagination.ts";

describe("watched substates pagination", () => {
  it("requests a +1 lookahead item to detect whether a next page exists", () => {
    const query = buildWatchedSubstatesQuery("template_abc", 2);
    assert.deepEqual(query, {
      template_address: "template_abc",
      limit: BigInt(WATCHED_SUBSTATES_PAGE_SIZE + 1),
      offset: BigInt(2 * WATCHED_SUBSTATES_PAGE_SIZE),
    });
  });

  it("sets hasNextPage to false on an exact multiple of page size", () => {
    const exactPage = Array.from({ length: WATCHED_SUBSTATES_PAGE_SIZE }, (_, i) => i);
    const parsed = parseWatchedSubstatesPage(exactPage, 0);
    assert.equal(parsed.items.length, WATCHED_SUBSTATES_PAGE_SIZE);
    assert.equal(parsed.hasNextPage, false);
  });

  it("trims the lookahead item and sets hasNextPage to true when more items exist", () => {
    const withLookahead = Array.from({ length: WATCHED_SUBSTATES_PAGE_SIZE + 1 }, (_, i) => i);
    const parsed = parseWatchedSubstatesPage(withLookahead, 0);
    assert.equal(parsed.items.length, WATCHED_SUBSTATES_PAGE_SIZE);
    assert.equal(parsed.hasNextPage, true);
  });

  it("disables next page at the backend MAX_WATCHED_SUBSTATES_OFFSET boundary", () => {
    const lastAllowedPage = MAX_WATCHED_SUBSTATES_OFFSET / WATCHED_SUBSTATES_PAGE_SIZE;
    const withLookahead = Array.from({ length: WATCHED_SUBSTATES_PAGE_SIZE + 1 }, (_, i) => i);
    assert.equal(parseWatchedSubstatesPage(withLookahead, lastAllowedPage - 1).hasNextPage, true);
    assert.equal(parseWatchedSubstatesPage(withLookahead, lastAllowedPage).hasNextPage, false);
  });
});
