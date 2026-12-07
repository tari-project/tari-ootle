//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export interface PollingTimers {
  setTimeout: (callback: () => void, ms: number) => number;
  clearTimeout: (id: number) => void;
}

const defaultTimers: PollingTimers = {
  setTimeout: (callback, delay) => window.setTimeout(callback, delay),
  clearTimeout: (id) => window.clearTimeout(id),
};

export function startAsyncPolling(
  fn: (isCancelled: () => boolean) => Promise<unknown>,
  ms: number,
  timers: PollingTimers = defaultTimers,
  onError: (err: unknown) => void = (err) => console.error("Polling callback failed:", err),
): () => void {
  let cancelled = false;
  let timeoutId: number | undefined;

  const isCancelled = () => cancelled;

  const run = async () => {
    try {
      await fn(isCancelled);
    } catch (err) {
      onError(err);
    } finally {
      if (!cancelled) {
        timeoutId = timers.setTimeout(() => {
          void run();
        }, ms);
      }
    }
  };

  void run();

  return () => {
    cancelled = true;
    if (timeoutId !== undefined) {
      timers.clearTimeout(timeoutId);
      timeoutId = undefined;
    }
  };
}
