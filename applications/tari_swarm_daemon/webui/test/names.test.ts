//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { distinguish } from "../src/names.ts";

describe("distinguish", () => {
  it("preserves # for 2-10 zero-padded validator names", () => {
    const names = ["Validator node-#00", "Validator node-#06"];
    const shorten = distinguish(names);
    assert.deepEqual(names.map(shorten), ["#00", "#06"]);
  });

  it("preserves # when 11+ zero-padded validators share a prefix ending on #", () => {
    const names = ["Validator node-#00", "Validator node-#09", "Validator node-#10"];
    const shorten = distinguish(names);
    assert.deepEqual(names.map(shorten), ["#00", "#09", "#10"]);
  });

  it("preserves # and still shortens single-digit unpadded names", () => {
    const names = ["Validator node-#1", "Validator node-#2"];
    const shorten = distinguish(names);
    assert.deepEqual(names.map(shorten), ["#1", "#2"]);
  });

  it("cuts back mid-word without # and refuses to over-shorten short prefixes", () => {
    const words = ["validator-alpha", "validator-alps"];
    assert.deepEqual(words.map(distinguish(words)), ["alpha", "alps"]);

    const shortPrefix = ["vn#1", "vn#2"];
    assert.deepEqual(shortPrefix.map(distinguish(shortPrefix)), ["vn#1", "vn#2"]);
  });

  it("returns identity for empty or single-element lists", () => {
    assert.equal(distinguish([])("Validator node-#00"), "Validator node-#00");
    assert.equal(distinguish(["Validator node-#00"])("Validator node-#00"), "Validator node-#00");
  });
});
