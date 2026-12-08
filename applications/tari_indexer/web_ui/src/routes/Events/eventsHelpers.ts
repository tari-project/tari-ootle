//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export function decodeEventPayload(payload: unknown, decodeValue: (value: unknown) => unknown): unknown {
  if (payload === null || payload === undefined) {
    return payload;
  }
  if (Array.isArray(payload) || typeof payload !== "object") {
    return decodeValue(payload);
  }
  return Object.fromEntries(Object.entries(payload).map(([key, value]) => [key, decodeValue(value)]));
}

export function serializeEventPayload(payload: unknown): string {
  return (
    JSON.stringify(payload, (_key, value) => (typeof value === "bigint" ? value.toString() : value), 2) ?? "null"
  );
}

export function formatEventPageNumber(pageIndex: number): number {
  return Math.max(0, Math.trunc(pageIndex)) + 1;
}
