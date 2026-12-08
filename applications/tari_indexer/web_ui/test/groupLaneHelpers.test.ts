//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { getPhaseElapsedSeconds } from "../src/routes/Sync/groupLaneHelpers.ts";

describe("getPhaseElapsedSeconds", () => {
  it("returns null when phase_since_unix_s is 0 (unstarted shard group)", () => {
    assert.equal(getPhaseElapsedSeconds(0, 1_770_000_000), null);
  });

  it("returns null for negative or non-finite timestamps", () => {
    assert.equal(getPhaseElapsedSeconds(-10, 1_770_000_000), null);
    assert.equal(getPhaseElapsedSeconds(Number.NaN, 1_770_000_000), null);
    assert.equal(getPhaseElapsedSeconds(Number.POSITIVE_INFINITY, 1_770_000_000), null);
    assert.equal(getPhaseElapsedSeconds(1_770_000_000, Number.NaN), null);
  });

  it("clamps small forward clock skew to 0 seconds", () => {
    assert.equal(getPhaseElapsedSeconds(1_770_000_010, 1_770_000_000), 0);
  });

  it("returns rounded elapsed seconds for valid timestamps", () => {
    assert.equal(getPhaseElapsedSeconds(1_770_000_000, 1_770_000_125), 125);
    assert.equal(getPhaseElapsedSeconds(1_770_000_000, 1_770_000_000.6), 1);
  });
});
