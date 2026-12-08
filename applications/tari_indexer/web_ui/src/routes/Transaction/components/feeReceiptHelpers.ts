//  Copyright 2022. The Tari Project
//
//  Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//  following conditions are met:
//
//  1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//  disclaimer.
//
//  2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//  following disclaimer in the documentation and/or other materials provided with the distribution.
//
//  3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//  products derived from this software without specific prior written permission.
//
//  THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//  INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//  DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//  SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//  SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//  WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//  USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

type NumericLike = bigint | number | string | null | undefined;

export interface FeeReceiptLike {
  total_fee_payment?: NumericLike;
  total_fees_paid?: NumericLike;
  total_fee_overcharge?: NumericLike;
  exhaust_burn?: NumericLike;
  cost_breakdown?: {
    breakdown?: Record<string, NumericLike> | null;
  } | null;
}

export interface IndexerFeeReceiptFigures {
  totalFeePayment: bigint;
  totalFeesPaid: bigint;
  totalFeesCharged: bigint;
  totalRefunded: bigint;
  overcharge: bigint;
  exhaustBurn: bigint;
  burnPercent: number | null;
  breakdownEntries: Array<[string, bigint]>;
}

function toBigIntSafe(value: NumericLike): bigint {
  if (value == null) {
    return 0n;
  }
  if (typeof value === "bigint") {
    return value;
  }
  if (typeof value === "number") {
    return Number.isFinite(value) ? BigInt(Math.trunc(value)) : 0n;
  }
  const trimmed = value.trim();
  if (!/^-?\d+$/.test(trimmed)) {
    return 0n;
  }
  return BigInt(trimmed);
}

function saturatingNonNegative(value: bigint): bigint {
  return value < 0n ? 0n : value;
}

export function computeIndexerFeeReceiptFigures(data: FeeReceiptLike): IndexerFeeReceiptFigures {
  const breakdownEntries: Array<[string, bigint]> = [];
  let totalFeesCharged = 0n;

  for (const [key, rawValue] of Object.entries(data.cost_breakdown?.breakdown ?? {})) {
    if (rawValue == null) {
      continue;
    }
    const amount = toBigIntSafe(rawValue);
    breakdownEntries.push([key, amount]);
    totalFeesCharged += amount;
  }

  const totalFeePayment = toBigIntSafe(data.total_fee_payment);
  const totalFeesPaid = toBigIntSafe(data.total_fees_paid);
  const statedOvercharge = toBigIntSafe(data.total_fee_overcharge);
  const totalRefunded = saturatingNonNegative(totalFeePayment - totalFeesCharged - statedOvercharge);
  const overcharge = saturatingNonNegative(totalFeePayment - totalFeesCharged - totalRefunded);
  const exhaustBurn = toBigIntSafe(data.exhaust_burn);
  const burnPercent =
    exhaustBurn > 0n && totalFeesPaid > 0n ? Number((exhaustBurn * 1000n) / totalFeesPaid) / 10 : null;

  return {
    totalFeePayment,
    totalFeesPaid,
    totalFeesCharged,
    totalRefunded,
    overcharge,
    exhaustBurn,
    burnPercent,
    breakdownEntries,
  };
}
