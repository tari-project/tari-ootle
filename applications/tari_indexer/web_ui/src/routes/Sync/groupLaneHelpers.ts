//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

/**
 * Elapsed seconds since a shard group entered its current phase, or `null` when the indexer has not yet
 * recorded a phase timestamp (serialized as `0` before the group's sync worker starts).
 */
export function getPhaseElapsedSeconds(phaseSinceUnixS: number, nowSec: number): number | null {
  if (!Number.isFinite(phaseSinceUnixS) || phaseSinceUnixS <= 0 || !Number.isFinite(nowSec)) {
    return null;
  }
  return Math.max(0, Math.round(nowSec - phaseSinceUnixS));
}
