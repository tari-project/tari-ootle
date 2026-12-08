//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

const SECOND_MS = 1_000;
const MINUTE_MS = 60 * SECOND_MS;
const HOUR_MS = 60 * MINUTE_MS;
const WEEK_MS = 7 * 24 * HOUR_MS;

export interface TimeAgoTimers {
  now: () => number;
  setTimeout: (callback: () => void, ms: number) => number;
  clearTimeout: (id: number) => void;
}

const defaultTimers: TimeAgoTimers = {
  now: () => Date.now(),
  setTimeout: (callback, delay) => window.setTimeout(callback, delay),
  clearTimeout: (id) => window.clearTimeout(id),
};

export function getNextTimeAgoRefreshMs(timestampMs: number | null, nowMs: number = Date.now()): number | null {
  if (timestampMs === null || !Number.isFinite(timestampMs)) {
    return null;
  }

  const rawDiffMs = nowMs - timestampMs;
  if (rawDiffMs < 0) {
    return Math.min(MINUTE_MS, Math.max(SECOND_MS, -rawDiffMs));
  }
  if (rawDiffMs < MINUTE_MS) {
    return SECOND_MS - (rawDiffMs % SECOND_MS);
  }
  if (rawDiffMs < HOUR_MS) {
    return MINUTE_MS - (rawDiffMs % MINUTE_MS);
  }
  if (rawDiffMs < WEEK_MS) {
    return HOUR_MS - (rawDiffMs % HOUR_MS);
  }
  return null;
}

export function scheduleTimeAgoUpdates(
  timestampMs: number | null,
  onTick: (nowMs: number) => void,
  timers: TimeAgoTimers = defaultTimers,
): () => void {
  let cancelled = false;
  let timeoutId: number | undefined;

  const tick = () => {
    if (cancelled) {
      return;
    }
    const nowMs = timers.now();
    onTick(nowMs);

    const nextDelay = getNextTimeAgoRefreshMs(timestampMs, nowMs);
    if (nextDelay !== null && !cancelled) {
      timeoutId = timers.setTimeout(tick, nextDelay);
    }
  };

  tick();

  return () => {
    cancelled = true;
    if (timeoutId !== undefined) {
      timers.clearTimeout(timeoutId);
      timeoutId = undefined;
    }
  };
}
