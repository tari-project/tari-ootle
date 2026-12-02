//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import { parseCustomExpiryDate } from "./apiKeyHelpers";

describe("parseCustomExpiryDate", () => {
  const fixedNow = Math.floor(new Date(2026, 0, 1, 12, 0, 0).getTime() / 1000);

  it("rejects empty dates", () => {
    expect(parseCustomExpiryDate("", fixedNow)).toEqual({
      ok: false,
      error: "Pick an expiry date, or choose 'Never expires'.",
    });
  });

  it("rejects out-of-range years without throwing RangeError from BigInt(NaN)", () => {
    expect(parseCustomExpiryDate("999999-01-01", fixedNow)).toEqual({
      ok: false,
      error: "Expiry date must be a valid calendar date.",
    });
  });

  it("rejects impossible calendar dates that would silently roll over", () => {
    expect(parseCustomExpiryDate("2030-02-31", fixedNow)).toEqual({
      ok: false,
      error: "Expiry date must be a valid calendar date.",
    });
  });

  it("rejects dates that are not in the future", () => {
    expect(parseCustomExpiryDate("2025-12-31", fixedNow)).toEqual({
      ok: false,
      error: "Expiry must be in the future.",
    });
  });

  it("parses a valid future date into an end-of-day Unix timestamp bigint", () => {
    const result = parseCustomExpiryDate("2030-12-31", fixedNow);
    const expected = BigInt(Math.floor(new Date(2030, 11, 31, 23, 59, 59).getTime() / 1000));
    expect(result).toEqual({ ok: true, expiresAt: expected });
  });
});
