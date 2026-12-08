//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { FALLBACK_API_ADDRESS, parseApiUrl, resolveDefaultApiUrl } from "../src/utils/apiUrl.ts";

describe("parseApiUrl", () => {
  it("resolves same-origin root-relative paths against window origin", () => {
    const parsed = parseApiUrl("/api", "https://explorer.tari.com");
    assert.equal(parsed?.toString(), "https://explorer.tari.com/api");

    const nested = parseApiUrl("  /indexer/api/  ", "https://explorer.tari.com");
    assert.equal(nested?.toString(), "https://explorer.tari.com/indexer/api/");
  });

  it("parses absolute http and https URLs and trims surrounding whitespace", () => {
    const parsed = parseApiUrl("  https://indexer.tari.com:9000/\n", "https://explorer.tari.com");
    assert.equal(parsed?.toString(), "https://indexer.tari.com:9000/");

    const http = parseApiUrl("http://127.0.0.1:18300");
    assert.equal(http?.toString(), "http://127.0.0.1:18300/");
  });

  it("rejects empty, non-HTTP(S), protocol-relative, and HTML fallback strings", () => {
    assert.equal(parseApiUrl("", "https://explorer.tari.com"), null);
    assert.equal(parseApiUrl("   ", "https://explorer.tari.com"), null);
    assert.equal(parseApiUrl("//evil.example/api", "https://explorer.tari.com"), null);
    assert.equal(parseApiUrl("javascript:alert(1)", "https://explorer.tari.com"), null);
    assert.equal(parseApiUrl("ftp://indexer.tari.com", "https://explorer.tari.com"), null);
    assert.equal(parseApiUrl("<!doctype html><html></html>", "https://explorer.tari.com"), null);
    assert.equal(parseApiUrl("not a url", "https://explorer.tari.com"), null);
    assert.equal(parseApiUrl("/api"), null);
  });
});

describe("resolveDefaultApiUrl", () => {
  it("resolves relative configured addresses without throwing at module load", () => {
    const resolved = resolveDefaultApiUrl("/api", "https://explorer.tari.com");
    assert.equal(resolved.toString(), "https://explorer.tari.com/api");
  });

  it("falls back to localhost:9000 when unset or invalid", () => {
    assert.equal(resolveDefaultApiUrl(undefined, "https://explorer.tari.com").toString(), `${FALLBACK_API_ADDRESS}/`);
    assert.equal(
      resolveDefaultApiUrl("not-a-valid-url", "https://explorer.tari.com").toString(),
      `${FALLBACK_API_ADDRESS}/`,
    );
  });
});
