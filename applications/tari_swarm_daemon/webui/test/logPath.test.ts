//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { decodeLogPath, encodeLogPath, shortLogPath } from "../src/routes/logPath.ts";

describe("logPath", () => {
  it("round-trips ASCII, Windows, Latin-1, and non-Latin-1 Unicode paths as URL-safe base64url", () => {
    const samples = [
      "/var/log/swarm/vn-1/node.log",
      "C:\\Users\\太郎\\swarm\\vn-1\\node.log",
      "/home/łukasz/café/walletd/stdout.log",
      "/tmp/тест/🚀/indexer.log",
    ];
    for (const sample of samples) {
      const encoded = encodeLogPath(sample);
      assert.doesNotMatch(encoded, /[+/=]/, `encoded path must be URL-safe: ${encoded}`);
      assert.equal(decodeLogPath(encoded), sample);
    }
  });

  it("decodes legacy standard base64 links from btoa", () => {
    const asciiPath = "/tmp/swarm/vn-0/stdout.log";
    assert.equal(decodeLogPath(btoa(asciiPath)), asciiPath);
  });

  it("returns null for empty, malformed base64, or invalid UTF-8 inputs", () => {
    assert.equal(decodeLogPath(undefined), null);
    assert.equal(decodeLogPath(""), null);
    assert.equal(decodeLogPath("a"), null);
    assert.equal(decodeLogPath("not!valid!base64"), null);
    assert.equal(decodeLogPath(btoa("\xff\xfe")), null);
  });

  it("shortens both POSIX and Windows paths to their last two segments", () => {
    assert.equal(shortLogPath("/var/log/swarm/vn-1/node.log"), "vn-1/node.log");
    assert.equal(shortLogPath("C:\\Users\\太郎\\swarm\\vn-1\\node.log"), "vn-1/node.log");
    assert.equal(shortLogPath("node.log"), "node.log");
  });
});
