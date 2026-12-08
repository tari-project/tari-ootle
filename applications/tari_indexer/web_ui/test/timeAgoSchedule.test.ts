//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  getNextTimeAgoRefreshMs,
  scheduleTimeAgoUpdates,
  type TimeAgoTimers,
} from "../src/hooks/timeAgoSchedule.ts";

describe("getNextTimeAgoRefreshMs", () => {
  const base = 1_700_000_000_000;

  it("returns null for null, non-finite, or >= 7 day old timestamps", () => {
    assert.equal(getNextTimeAgoRefreshMs(null, base), null);
    assert.equal(getNextTimeAgoRefreshMs(Number.NaN, base), null);
    assert.equal(getNextTimeAgoRefreshMs(base - 7 * 24 * 60 * 60 * 1_000, base), null);
    assert.equal(getNextTimeAgoRefreshMs(base - 30 * 24 * 60 * 60 * 1_000, base), null);
  });

  it("aligns sub-minute, minute, and hour/day timestamps to the next unit boundary", () => {
    assert.equal(getNextTimeAgoRefreshMs(base - 12_300, base), 700);
    assert.equal(getNextTimeAgoRefreshMs(base - 45_000, base), 1_000);
    assert.equal(getNextTimeAgoRefreshMs(base - 90_000, base), 30_000);
    assert.equal(getNextTimeAgoRefreshMs(base - 3_720_000, base), 3_480_000);
  });

  it("clamps future timestamps (clock skew) between 1s and 60s", () => {
    assert.equal(getNextTimeAgoRefreshMs(base + 200, base), 1_000);
    assert.equal(getNextTimeAgoRefreshMs(base + 15_000, base), 15_000);
    assert.equal(getNextTimeAgoRefreshMs(base + 5 * 60 * 1_000, base), 60_000);
  });
});

describe("scheduleTimeAgoUpdates", () => {
  it("ticks immediately, reschedules adaptively, stops past 7 days, and cleans up on cancel", () => {
    let now = 1_700_000_000_000;
    let nextId = 1;
    const scheduled = new Map<number, { callback: () => void; ms: number }>();
    const timers: TimeAgoTimers = {
      now: () => now,
      setTimeout(callback, ms) {
        const id = nextId++;
        scheduled.set(id, { callback, ms });
        return id;
      },
      clearTimeout(id) {
        scheduled.delete(id);
      },
    };

    const ticks: number[] = [];
    const ts = now - 59_500;
    const stop = scheduleTimeAgoUpdates(ts, (t) => ticks.push(t), timers);

    assert.deepEqual(ticks, [now]);
    assert.equal(scheduled.size, 1);
    const first = Array.from(scheduled.entries())[0];
    assert.equal(first[1].ms, 500);

    // Advance past 1 minute: cadence switches to 60s
    scheduled.delete(first[0]);
    now += 500;
    first[1].callback();
    assert.equal(ticks.length, 2);
    const second = Array.from(scheduled.entries())[0];
    assert.equal(second[1].ms, 60_000);

    // Advance past 7 days: no further timer scheduled
    scheduled.delete(second[0]);
    now = ts + 7 * 24 * 60 * 60 * 1_000;
    second[1].callback();
    assert.equal(ticks.length, 3);
    assert.equal(scheduled.size, 0);

    stop();

    // Active timer is cleared on cleanup
    const stopActive = scheduleTimeAgoUpdates(now - 5_000, () => {}, timers);
    assert.equal(scheduled.size, 1);
    stopActive();
    assert.equal(scheduled.size, 0);
  });
});
