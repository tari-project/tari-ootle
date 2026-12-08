//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  decodeEventPayload,
  formatEventPageNumber,
  serializeEventPayload,
} from "../src/routes/Events/eventsHelpers.ts";

describe("eventsHelpers", () => {
  it("decodes each entry of an event payload without mutating the input", () => {
    const raw = {
      vault: { "@cbor": "tag", tag: 132, value: "deadbeef" },
      amount: { "@cbor": "int", value: "100" },
    };
    const decoded = decodeEventPayload(raw, (v) =>
      v && typeof v === "object" && "@cbor" in v ? `decoded:${(v as { "@cbor": string })["@cbor"]}` : v,
    );
    assert.deepEqual(decoded, {
      vault: "decoded:tag",
      amount: "decoded:int",
    });
    assert.deepEqual(raw.vault, { "@cbor": "tag", tag: 132, value: "deadbeef" });
  });

  it("handles null, undefined, and non-object payloads gracefully", () => {
    assert.equal(decodeEventPayload(null, (v) => v), null);
    assert.equal(decodeEventPayload(undefined, (v) => v), undefined);
    assert.deepEqual(
      decodeEventPayload([1, 2], (v) => v),
      [1, 2],
    );
  });

  it("serializes decoded payloads containing BigInt values without throwing", () => {
    const json = serializeEventPayload({
      amount: 12345678901234567890123456n,
      nested: { zero: 0n },
    });
    assert.deepEqual(JSON.parse(json), {
      amount: "12345678901234567890123456",
      nested: { zero: "0" },
    });
  });

  it("formats 0-based page indices as 1-based page numbers", () => {
    assert.equal(formatEventPageNumber(0), 1);
    assert.equal(formatEventPageNumber(1), 2);
    assert.equal(formatEventPageNumber(-3), 1);
  });
});
