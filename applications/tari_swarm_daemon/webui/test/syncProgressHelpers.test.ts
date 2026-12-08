//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  formatCatchUpProgress,
  indexerSyncFraction,
  progressBarState,
  shardCompletion,
} from "../src/components/syncProgressHelpers.ts";

describe("progressBarState", () => {
  it("treats null and non-finite fractions as indeterminate instead of NaN%", () => {
    assert.deepEqual(progressBarState(null), { indeterminate: true, width: undefined });
    assert.deepEqual(progressBarState(Number.NaN), { indeterminate: true, width: undefined });
    assert.deepEqual(progressBarState(Number.POSITIVE_INFINITY), { indeterminate: true, width: undefined });
    assert.deepEqual(progressBarState(Number.NEGATIVE_INFINITY), { indeterminate: true, width: undefined });
  });

  it("clamps finite fractions to [0%, 100%]", () => {
    assert.deepEqual(progressBarState(-0.2), { indeterminate: false, width: "0%" });
    assert.deepEqual(progressBarState(0), { indeterminate: false, width: "0%" });
    assert.deepEqual(progressBarState(0.504), { indeterminate: false, width: "50%" });
    assert.deepEqual(progressBarState(1.5), { indeterminate: false, width: "100%" });
  });
});

describe("formatCatchUpProgress", () => {
  it("computes normal catch-up progress and handles zero/overshoot bounds cleanly", () => {
    assert.deepEqual(formatCatchUpProgress({ from: 10, behind: 4 }), {
      fraction: 0.6,
      label: "caught up 6 of 10 blocks · 4 behind",
    });
    assert.deepEqual(formatCatchUpProgress({ from: 0, behind: 0 }), {
      fraction: null,
      label: "caught up 0 of 0 blocks · 0 behind",
    });
    assert.deepEqual(formatCatchUpProgress({ from: 5, behind: 7 }), {
      fraction: 0,
      label: "caught up 0 of 5 blocks · 7 behind",
    });
  });
});

describe("shardCompletion and indexerSyncFraction", () => {
  it("clamps and sanitizes snapshot fractions before averaging across shards", () => {
    assert.equal(shardCompletion({ state: "Syncing", snapshot: { fraction: 1.5 } }), 1);
    assert.equal(shardCompletion({ state: "Syncing", snapshot: { fraction: -0.5 } }), 0);
    assert.equal(shardCompletion({ state: "Syncing", snapshot: { fraction: Number.NaN } }), 0);

    const avg = indexerSyncFraction([
      { state: "Syncing", snapshot: { fraction: 2.0 } },
      { state: "Syncing", snapshot: { fraction: 0.0 } },
    ]);
    assert.equal(avg, 0.5);

    const withNaN = indexerSyncFraction([
      { state: "Following" },
      { state: "Syncing", snapshot: { fraction: Number.NaN } },
    ]);
    assert.equal(withNaN, 0.5);
  });

  it("distinguishes verified genesis version 0 from unverified shards at tip 0", () => {
    assert.equal(
      shardCompletion({ state: "Syncing", verified: { state_version: 0 }, tip_leaf: { state_version: 0 } }),
      1,
    );
    assert.equal(shardCompletion({ state: "Syncing", verified: null, tip_leaf: { state_version: 0 } }), 0);
    assert.equal(shardCompletion({ state: "Syncing", verified: { state_version: 0 }, tip_leaf: null }), 0);
    assert.equal(indexerSyncFraction([]), null);
  });
});
