//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import { clampAccountPage } from "./Accounts";

describe("clampAccountPage", () => {
  it("keeps valid pages unchanged for bigint and number totals", () => {
    expect(clampAccountPage(0, 25n, 10)).toBe(0);
    expect(clampAccountPage(2, 25n, 10)).toBe(2);
    expect(clampAccountPage(1, 20, 10)).toBe(1);
  });

  it("clamps pages beyond the last page", () => {
    expect(clampAccountPage(3, 25n, 10)).toBe(2);
    expect(clampAccountPage(5, 20n, 10)).toBe(1);
    expect(clampAccountPage(1, 10n, 10)).toBe(0);
  });

  it("returns 0 for empty totals, negative pages, or non-positive page sizes", () => {
    expect(clampAccountPage(2, 0n, 10)).toBe(0);
    expect(clampAccountPage(-1, 25n, 10)).toBe(0);
    expect(clampAccountPage(1, 25n, 0)).toBe(0);
  });
});
