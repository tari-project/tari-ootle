//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import { clampNftPage, paginateNfts, shouldSyncNftPage } from "./assetsHelpers";

describe("assetsHelpers", () => {
  describe("clampNftPage", () => {
    it("resets page to 0 when totalCount drops to 0", () => {
      expect(clampNftPage(2, 0, 12)).toBe(0);
      expect(clampNftPage(1, 0, 12)).toBe(0);
    });

    it("clamps page to the last valid page when items shrink", () => {
      expect(clampNftPage(3, 24, 12)).toBe(1);
      expect(clampNftPage(2, 12, 12)).toBe(0);
      expect(clampNftPage(2, 13, 12)).toBe(1);
    });

    it("preserves page when already within valid bounds", () => {
      expect(clampNftPage(0, 25, 12)).toBe(0);
      expect(clampNftPage(1, 25, 12)).toBe(1);
      expect(clampNftPage(2, 25, 12)).toBe(2);
    });

    it("returns 0 for negative pages or non-positive rowsPerPage", () => {
      expect(clampNftPage(-1, 25, 12)).toBe(0);
      expect(clampNftPage(2, 25, 0)).toBe(0);
    });
  });

  describe("paginateNfts", () => {
    it("clamps out-of-range pages during render so shrunk lists never flash empty", () => {
      const items = Array.from({ length: 12 }, (_, idx) => `nft-${idx}`);
      expect(paginateNfts(items, 1, 12)).toEqual({
        currentPage: 0,
        totalCount: 12,
        pageItems: items,
      });
    });

    it("returns an empty page safely when data is undefined", () => {
      expect(paginateNfts(undefined, 2, 12)).toEqual({
        currentPage: 0,
        totalCount: 0,
        pageItems: [],
      });
    });

    it("slices the requested valid page", () => {
      const items = Array.from({ length: 15 }, (_, idx) => `nft-${idx}`);
      expect(paginateNfts(items, 1, 12)).toEqual({
        currentPage: 1,
        totalCount: 15,
        pageItems: ["nft-12", "nft-13", "nft-14"],
      });
    });
  });

  describe("shouldSyncNftPage", () => {
    it("does not reset page while data is still undefined", () => {
      expect(shouldSyncNftPage(false, 2, 0)).toBe(false);
    });

    it("syncs page only when loaded data clamps the current page", () => {
      expect(shouldSyncNftPage(true, 2, 0)).toBe(true);
      expect(shouldSyncNftPage(true, 1, 1)).toBe(false);
    });
  });
});
