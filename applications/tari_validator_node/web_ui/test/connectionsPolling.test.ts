//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { startAsyncPolling, type PollingTimers } from "../src/routes/VN/Components/connectionsPolling.ts";

interface Deferred {
  promise: Promise<void>;
  resolve: () => void;
  reject: (err: unknown) => void;
}

function createDeferred(): Deferred {
  let resolve!: () => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<void>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function createFakeTimers() {
  let nextId = 1;
  const scheduled = new Map<number, { callback: () => void; ms: number }>();

  const timers: PollingTimers = {
    setTimeout(callback, ms) {
      const id = nextId++;
      scheduled.set(id, { callback, ms });
      return id;
    },
    clearTimeout(id) {
      scheduled.delete(id);
    },
  };

  return { timers, scheduled };
}

async function flushMicrotasks() {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
}

describe("startAsyncPolling", () => {
  it("does not leak a duplicate timer across StrictMode double-mount", async () => {
    const { timers, scheduled } = createFakeTimers();
    const first = createDeferred();
    const second = createDeferred();
    const observedCancelled: boolean[] = [];

    let callCount = 0;
    const fn = async (isCancelled: () => boolean) => {
      const current = ++callCount === 1 ? first : second;
      await current.promise;
      observedCancelled.push(isCancelled());
    };

    const stop1 = startAsyncPolling(fn, 5000, timers);
    stop1();
    const stop2 = startAsyncPolling(fn, 5000, timers);

    first.resolve();
    await flushMicrotasks();
    assert.deepEqual(observedCancelled, [true]);
    assert.equal(scheduled.size, 0);

    second.resolve();
    await flushMicrotasks();
    assert.deepEqual(observedCancelled, [true, false]);
    assert.equal(scheduled.size, 1);

    stop2();
    assert.equal(scheduled.size, 0);
  });

  it("cancels scheduling when stopped while a request is in flight", async () => {
    const { timers, scheduled } = createFakeTimers();
    const pending = createDeferred();
    let cancelledOnResolve = false;

    const stop = startAsyncPolling(
      async (isCancelled) => {
        await pending.promise;
        cancelledOnResolve = isCancelled();
      },
      5000,
      timers,
    );

    stop();
    pending.resolve();
    await flushMicrotasks();

    assert.equal(cancelledOnResolve, true);
    assert.equal(scheduled.size, 0);
  });

  it("keeps polling after callback rejections and clears the timer on stop", async () => {
    const { timers, scheduled } = createFakeTimers();
    const errors: unknown[] = [];

    const stop = startAsyncPolling(
      async () => {
        throw new Error("boom");
      },
      5000,
      timers,
      (err) => errors.push(err),
    );

    await flushMicrotasks();
    assert.equal(errors.length, 1);
    assert.equal(scheduled.size, 1);

    stop();
    assert.equal(scheduled.size, 0);
  });
});
