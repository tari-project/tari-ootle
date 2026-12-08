//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { buildApiUrl, DEFAULT_DEV_API_BASE_URL, resolveApiBaseUrl } from "../src/clientUrl.ts";

describe("db_inspector clientUrl", () => {
  it("defaults to same-origin /api in production builds", () => {
    assert.equal(resolveApiBaseUrl(undefined, false), "/api");
    assert.equal(resolveApiBaseUrl("", false), "/api");
    assert.equal(resolveApiBaseUrl("   ", false), "/api");
    assert.equal(resolveApiBaseUrl("///", false), "/api");
  });

  it("keeps localhost:9090/api fallback during Vite dev when unconfigured", () => {
    assert.equal(resolveApiBaseUrl(undefined, true), DEFAULT_DEV_API_BASE_URL);
    assert.equal(resolveApiBaseUrl("", true), DEFAULT_DEV_API_BASE_URL);
  });

  it("uses configured VITE_API_ADDRESS and trims trailing slashes", () => {
    assert.equal(resolveApiBaseUrl("http://127.0.0.1:9091/api///", false), "http://127.0.0.1:9091/api");
    assert.equal(resolveApiBaseUrl("  https://node.example/api/ ", true), "https://node.example/api");
  });

  it("builds API URLs and omits null parameters", () => {
    assert.equal(buildApiUrl("databases"), "/api/databases");
    assert.equal(
      buildApiUrl("databases/state/column-families/blocks", { page: 0, limit: 100, query: null }, "/api"),
      "/api/databases/state/column-families/blocks?page=0&limit=100",
    );
  });
});
