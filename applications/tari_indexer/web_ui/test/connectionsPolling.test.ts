//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { formatConnectionsError, startConnectionsPoller } from "../src/routes/VN/Components/connectionsPolling.ts";

describe("formatConnectionsError", () => {
  it("extracts messages from Error instances and non-empty strings", () => {
    assert.equal(formatConnectionsError(new Error("HTTP 500")), "HTTP 500");
    assert.equal(formatConnectionsError("network unreachable"), "network unreachable");
  });

  it("falls back to a default message for empty or unknown errors", () => {
    assert.equal(formatConnectionsError(""), "Failed to fetch peer connections");
    assert.equal(formatConnectionsError("   "), "Failed to fetch peer connections");
    assert.equal(formatConnectionsError(null), "Failed to fetch peer connections");
    assert.equal(formatConnectionsError({}), "Failed to fetch peer connections");
  });
});

describe("startConnectionsPoller", () => {
  it("surfaces errors, schedules retries, and delivers subsequent successes", async () => {
    let scheduled: (() => void) | undefined;
    let attempt = 0;
    const errors: string[] = [];
    const results: Array<string[]> = [];

    const stop = startConnectionsPoller({
      fetchConnections: async () => {
        attempt += 1;
        if (attempt === 1) {
          throw new Error("indexer offline");
        }
        return ["peer-1"];
      },
      onSuccess: (data) => results.push(data),
      onError: (msg) => errors.push(msg),
      intervalMs: 5000,
      setTimeoutFn: (cb) => {
        scheduled = cb;
        return 1 as unknown as ReturnType<typeof setTimeout>;
      },
      clearTimeoutFn: () => {
        scheduled = undefined;
      },
    });

    await new Promise((r) => setImmediate(r));
    assert.deepEqual(errors, ["indexer offline"]);
    assert.deepEqual(results, []);
    assert.equal(typeof scheduled, "function");

    scheduled?.();
    await new Promise((r) => setImmediate(r));
    assert.deepEqual(results, [["peer-1"]]);

    stop();
  });

  it("suppresses state callbacks and timer scheduling when cancelled mid-flight", async () => {
    let resolveFetch!: (value: string[]) => void;
    let scheduledCount = 0;
    const results: Array<string[]> = [];
    const errors: string[] = [];

    const stop = startConnectionsPoller({
      fetchConnections: () =>
        new Promise<string[]>((resolve) => {
          resolveFetch = resolve;
        }),
      onSuccess: (data) => results.push(data),
      onError: (msg) => errors.push(msg),
      intervalMs: 5000,
      setTimeoutFn: () => {
        scheduledCount += 1;
        return 1 as unknown as ReturnType<typeof setTimeout>;
      },
      clearTimeoutFn: () => {},
    });

    stop();
    resolveFetch(["stale-peer"]);
    await new Promise((r) => setImmediate(r));

    assert.deepEqual(results, []);
    assert.deepEqual(errors, []);
    assert.equal(scheduledCount, 0);
  });

  it("clears the pending retry timer when stopped while idle", async () => {
    let clearedId: unknown = null;

    const stop = startConnectionsPoller({
      fetchConnections: async () => ["peer-1"],
      onSuccess: () => {},
      onError: () => {},
      intervalMs: 5000,
      setTimeoutFn: () => 42 as unknown as ReturnType<typeof setTimeout>,
      clearTimeoutFn: (id) => {
        clearedId = id;
      },
    });

    await new Promise((r) => setImmediate(r));
    stop();
    assert.equal(clearedId, 42);
  });
});
