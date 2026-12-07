//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { formatIntegerInput, isValidPositiveSafeInt, parseIntegerDraft } from "../src/routes/baseLayerInput.ts";

describe("baseLayerInput", () => {
  it("preserves empty and whitespace drafts as NaN instead of snapping to 1", () => {
    assert.equal(Number.isNaN(parseIntegerDraft("")), true);
    assert.equal(Number.isNaN(parseIntegerDraft("   ")), true);
    assert.equal(formatIntegerInput(Number.NaN), "");
  });

  it("parses valid positive integer drafts and floors decimals", () => {
    assert.equal(parseIntegerDraft("30"), 30);
    assert.equal(parseIntegerDraft("12.9"), 12);
    assert.equal(isValidPositiveSafeInt(parseIntegerDraft("30")), true);
    assert.equal(isValidPositiveSafeInt(parseIntegerDraft("12.9")), true);
    assert.equal(formatIntegerInput(120), 120);
  });

  it("rejects zero, negative, non-finite, and unsafe integers", () => {
    assert.equal(isValidPositiveSafeInt(parseIntegerDraft("0")), false);
    assert.equal(isValidPositiveSafeInt(parseIntegerDraft("-5")), false);
    assert.equal(isValidPositiveSafeInt(Number.NaN), false);
    assert.equal(isValidPositiveSafeInt(Number.POSITIVE_INFINITY), false);
    assert.equal(isValidPositiveSafeInt(Number.MAX_SAFE_INTEGER + 1), false);
    assert.equal(isValidPositiveSafeInt(Number.MAX_SAFE_INTEGER), true);
  });
});
