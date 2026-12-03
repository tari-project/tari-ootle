//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  buildCfQueryParams,
  DEFAULT_CF_SORT_MODEL,
  isDescendingSort,
  normalizeCfSortModel,
} from "../src/routes/inspectCfHelpers.ts";

describe("inspectCfHelpers", () => {
  it("defaults to descending key order", () => {
    assert.deepEqual(DEFAULT_CF_SORT_MODEL, [{ field: "id", sort: "desc" }]);
    assert.equal(isDescendingSort(DEFAULT_CF_SORT_MODEL), true);
    assert.equal(isDescendingSort([]), true);
    assert.deepEqual(buildCfQueryParams({ page: 0, pageSize: 20 }, DEFAULT_CF_SORT_MODEL), {
      limit: 20,
      page: 0,
      query: "",
      desc: true,
    });
  });

  it("toggles desc to false when key sort is ascending and forwards query", () => {
    const ascModel = normalizeCfSortModel([{ field: "id", sort: "asc" }]);
    assert.deepEqual(ascModel, [{ field: "id", sort: "asc" }]);
    assert.equal(isDescendingSort(ascModel), false);
    assert.deepEqual(buildCfQueryParams({ page: 2, pageSize: 50, query: "abcd" }, ascModel), {
      limit: 50,
      page: 2,
      query: "abcd",
      desc: false,
    });
  });

  it("normalizes cleared or null sort models back to descending key sort", () => {
    assert.deepEqual(normalizeCfSortModel([]), [{ field: "id", sort: "desc" }]);
    assert.deepEqual(normalizeCfSortModel([{ field: "id", sort: null }]), [{ field: "id", sort: "desc" }]);
  });
});
