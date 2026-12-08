//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

export interface ScheduledBurnRateLike {
  activation_epoch: bigint | number;
  rate_bps: number;
}

export interface NormalizedBurnRateChange {
  activation: number;
  rateBps: number;
  remaining: number;
}

export interface NormalizedBurnRateOutlook {
  items: NormalizedBurnRateChange[];
  retiredFromEpoch: number | null;
}

export function toBigIntOrZero(amount: bigint | number | string | null | undefined): bigint {
  if (amount == null) {
    return 0n;
  }
  if (typeof amount === "bigint") {
    return amount;
  }
  if (typeof amount === "number") {
    return Number.isFinite(amount) ? BigInt(Math.trunc(amount)) : 0n;
  }
  const trimmed = amount.trim();
  if (!/^-?\d+$/.test(trimmed)) {
    return 0n;
  }
  return BigInt(trimmed);
}

export function computeAchievedBps(receiptBurn: bigint, feeVolume: bigint): number | null {
  return feeVolume > 0n ? Number((receiptBurn * 10000n) / feeVolume) : null;
}

export function normalizeBurnRateOutlook(
  currentEpoch: number,
  scheduled: readonly ScheduledBurnRateLike[] | null | undefined,
  retiredFrom: bigint | number | null | undefined,
): NormalizedBurnRateOutlook {
  const items = (scheduled ?? []).map((change) => {
    const activation = Number(change.activation_epoch);
    return {
      activation,
      rateBps: change.rate_bps,
      remaining: activation - currentEpoch,
    };
  });
  const retiredFromEpoch =
    retiredFrom != null && Number.isFinite(Number(retiredFrom)) ? Number(retiredFrom) : null;
  return { items, retiredFromEpoch };
}
