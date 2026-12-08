//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { initialValidatorsPollState, pollValidatorsOnce } from "../src/routes/Validators/validatorsPolling.ts";

describe("pollValidatorsOnce", () => {
  it("suppresses all state updates if unmounted while listValidators or getNetworkStats is in flight", async () => {
    let mounted = true;
    const emitted: unknown[] = [];

    let resolveValidators!: (value: { epoch: number; validators: string[] }) => void;
    const firstPromise = pollValidatorsOnce(initialValidatorsPollState<number, string, string>(), {
      listValidators: () =>
        new Promise((resolve) => {
          resolveValidators = resolve;
        }),
      getNetworkStats: async () => ({ validators: ["s1"] }),
      isMounted: () => mounted,
      onState: (next) => emitted.push(next),
    });

    mounted = false;
    resolveValidators({ epoch: 1, validators: ["v1"] });
    await firstPromise;
    assert.deepEqual(emitted, []);

    mounted = true;
    let resolveStats!: (value: { validators: string[] }) => void;
    const secondPromise = pollValidatorsOnce(initialValidatorsPollState<number, string, string>(), {
      listValidators: async () => ({ epoch: 2, validators: ["v2"] }),
      getNetworkStats: () =>
        new Promise((resolve) => {
          resolveStats = resolve;
        }),
      isMounted: () => mounted,
      onState: (next) => emitted.push(next),
    });

    await new Promise((r) => setImmediate(r));
    assert.equal(emitted.length, 1);

    mounted = false;
    resolveStats({ validators: ["s2"] });
    await secondPromise;
    assert.equal(emitted.length, 1);
  });

  it("preserves the loaded roster on transient listValidators failure and clears error on recovery", async () => {
    const states: Array<ReturnType<typeof initialValidatorsPollState<number, string, string>>> = [];
    const loaded = await pollValidatorsOnce(initialValidatorsPollState<number, string, string>(), {
      listValidators: async () => ({ epoch: 10, validators: ["v1", "v2"] }),
      getNetworkStats: async () => ({ validators: ["s1", "s2"] }),
      isMounted: () => true,
      onState: (next) => states.push(next),
    });

    const failed = await pollValidatorsOnce(loaded, {
      listValidators: async () => {
        throw new Error("timeout");
      },
      getNetworkStats: async () => ({ validators: [] }),
      isMounted: () => true,
      onState: (next) => states.push(next),
    });

    assert.equal(failed.error, "Failed to load validators");
    assert.deepEqual(failed.roster, ["v1", "v2"]);
    assert.equal(failed.epoch, 10);
    assert.deepEqual(failed.statuses, ["s1", "s2"]);

    const recovered = await pollValidatorsOnce(failed, {
      listValidators: async () => ({ epoch: 10, validators: ["v1", "v2", "v3"] }),
      getNetworkStats: async () => ({ validators: ["s1", "s2", "s3"] }),
      isMounted: () => true,
      onState: (next) => states.push(next),
    });

    assert.equal(recovered.error, null);
    assert.equal(recovered.statsError, null);
    assert.deepEqual(recovered.roster, ["v1", "v2", "v3"]);
    assert.deepEqual(recovered.statuses, ["s1", "s2", "s3"]);
  });

  it("clears stale statuses when epoch advances and getNetworkStats fails", async () => {
    const loaded = await pollValidatorsOnce(initialValidatorsPollState<number, string, string>(), {
      listValidators: async () => ({ epoch: 10, validators: ["v1"] }),
      getNetworkStats: async () => ({ validators: ["stale-epoch-10"] }),
      isMounted: () => true,
      onState: () => {},
    });

    const nextEpoch = await pollValidatorsOnce(loaded, {
      listValidators: async () => ({ epoch: 11, validators: ["v2"] }),
      getNetworkStats: async () => {
        throw new Error("stats 503");
      },
      isMounted: () => true,
      onState: () => {},
    });

    assert.equal(nextEpoch.epoch, 11);
    assert.deepEqual(nextEpoch.roster, ["v2"]);
    assert.deepEqual(nextEpoch.statuses, []);
    assert.equal(nextEpoch.error, null);
    assert.equal(nextEpoch.statsError, "Failed to refresh validator liveness stats");
  });
});
