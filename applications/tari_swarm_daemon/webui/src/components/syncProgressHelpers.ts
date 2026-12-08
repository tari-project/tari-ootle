//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export interface ProgressBarState {
  indeterminate: boolean;
  width: string | undefined;
}

export interface CatchUpLike {
  from: number;
  behind: number;
}

export interface ShardSyncLike {
  state: string;
  snapshot?: { fraction: number } | null;
  verified?: { state_version: number } | null;
  tip_leaf?: { state_version: number } | null;
}

export function clampUnit(value: number): number {
  if (!Number.isFinite(value)) {
    return 0;
  }
  return Math.min(1, Math.max(0, value));
}

export function progressBarState(fraction: number | null): ProgressBarState {
  if (fraction === null || !Number.isFinite(fraction)) {
    return { indeterminate: true, width: undefined };
  }
  return {
    indeterminate: false,
    width: `${Math.round(clampUnit(fraction) * 100)}%`,
  };
}

export function formatCatchUpProgress(catchUp: CatchUpLike): { fraction: number | null; label: string } {
  const from = Number.isFinite(catchUp.from) ? Math.max(0, catchUp.from) : 0;
  const behind = Number.isFinite(catchUp.behind) ? Math.max(0, catchUp.behind) : 0;
  const done = Math.max(0, from - behind);
  const fraction = from > 0 ? clampUnit(done / from) : null;
  const label = `caught up ${done} of ${from} blocks · ${behind} behind`;
  return { fraction, label };
}

export function shardCompletion(shard: ShardSyncLike): number {
  if (shard.state === "Following") {
    return 1;
  }
  if (shard.snapshot) {
    return clampUnit(shard.snapshot.fraction);
  }
  if (!shard.tip_leaf) {
    return 0;
  }
  const tip = shard.tip_leaf.state_version;
  if (!Number.isFinite(tip) || tip < 0) {
    return 0;
  }
  if (tip === 0) {
    return shard.verified ? 1 : 0;
  }
  const verified = shard.verified?.state_version ?? 0;
  return clampUnit(verified / tip);
}

export function indexerSyncFraction(shards: readonly ShardSyncLike[]): number | null {
  if (shards.length === 0) {
    return null;
  }
  const sum = shards.reduce((acc, shard) => acc + shardCompletion(shard), 0);
  return clampUnit(sum / shards.length);
}
