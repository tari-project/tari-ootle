//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  computeAchievedBps,
  normalizeBurnRateOutlook,
  toBigIntOrZero,
} from "../src/routes/Economics/economicsHelpers.ts";

describe("toBigIntOrZero", () => {
  it("defaults nullish or invalid values to 0n instead of throwing", () => {
    assert.equal(toBigIntOrZero(undefined), 0n);
    assert.equal(toBigIntOrZero(null), 0n);
    assert.equal(toBigIntOrZero(""), 0n);
    assert.equal(toBigIntOrZero(Number.NaN), 0n);
  });

  it("parses bigint, number, and decimal string amounts", () => {
    assert.equal(toBigIntOrZero(42n), 42n);
    assert.equal(toBigIntOrZero(123), 123n);
    assert.equal(toBigIntOrZero("98765432109876543210"), 98765432109876543210n);
  });
});

describe("normalizeBurnRateOutlook", () => {
  it("handles omitted serde-default scheduled and retiredFrom fields without throwing or rendering NaN", () => {
    assert.deepEqual(normalizeBurnRateOutlook(10, undefined, undefined), {
      items: [],
      retiredFromEpoch: null,
    });
    assert.deepEqual(normalizeBurnRateOutlook(10, null, null), {
      items: [],
      retiredFromEpoch: null,
    });
  });

  it("computes remaining epochs and retiredFromEpoch for present values", () => {
    assert.deepEqual(
      normalizeBurnRateOutlook(
        10,
        [
          { activation_epoch: 11n, rate_bps: 750 },
          { activation_epoch: 15, rate_bps: 500 },
        ],
        20n,
      ),
      {
        items: [
          { activation: 11, rateBps: 750, remaining: 1 },
          { activation: 15, rateBps: 500, remaining: 5 },
        ],
        retiredFromEpoch: 20,
      },
    );
  });
});

describe("computeAchievedBps", () => {
  it("returns null when feeVolume is zero and exact basis points otherwise", () => {
    assert.equal(computeAchievedBps(100n, 0n), null);
    assert.equal(computeAchievedBps(50n, 1000n), 500);
  });
});
