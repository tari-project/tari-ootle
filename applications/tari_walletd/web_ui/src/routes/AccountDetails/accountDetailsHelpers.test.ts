//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import { paginateNfts, shouldStepBackNftPage } from "./accountDetailsHelpers";

describe("accountDetailsHelpers", () => {
  describe("paginateNfts", () => {
    it("does not enable a phantom next page when count is an exact multiple of rowsPerPage", () => {
      const exactPage = Array.from({ length: 12 }, (_, i) => i);
      const result = paginateNfts(exactPage, 0, 12);

      expect(result.hasMore).toBe(false);
      expect(result.displayedNfts).toHaveLength(12);
      expect(result.estimatedTotal).toBe(12);
    });

    it("slices lookahead item and signals another page when rowsPerPage + 1 items are returned", () => {
      const lookahead = Array.from({ length: 13 }, (_, i) => i);
      const result = paginateNfts(lookahead, 0, 12);

      expect(result.hasMore).toBe(true);
      expect(result.displayedNfts).toHaveLength(12);
      expect(result.displayedNfts[11]).toBe(11);
      expect(result.estimatedTotal).toBe(13);
    });

    it("computes total accurately on a partial later page", () => {
      const pageOne = [12, 13, 14];
      const result = paginateNfts(pageOne, 1, 12);

      expect(result.hasMore).toBe(false);
      expect(result.displayedNfts).toEqual([12, 13, 14]);
      expect(result.estimatedTotal).toBe(15);
    });

    it("handles undefined or empty responses cleanly", () => {
      expect(paginateNfts(undefined, 0, 12)).toEqual({
        displayedNfts: [],
        hasMore: false,
        estimatedTotal: 0,
      });
    });
  });

  describe("shouldStepBackNftPage", () => {
    it("returns true when a settled page > 0 has no items", () => {
      expect(shouldStepBackNftPage(1, 0, false, false, true)).toBe(true);
      expect(shouldStepBackNftPage(2, 0, false, false, true)).toBe(true);
    });

    it("returns false on page 0, while fetching, on error, without data, or when items exist", () => {
      expect(shouldStepBackNftPage(0, 0, false, false, true)).toBe(false);
      expect(shouldStepBackNftPage(1, 0, true, false, true)).toBe(false);
      expect(shouldStepBackNftPage(1, 0, false, true, true)).toBe(false);
      expect(shouldStepBackNftPage(1, 0, false, false, false)).toBe(false);
      expect(shouldStepBackNftPage(1, 3, false, false, true)).toBe(false);
    });
  });
});
