//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import { isCborMetadataFile, isJsonMetadataFile, isWasmFile } from "./publishTemplateHelpers";

describe("publishTemplateHelpers", () => {
  describe("isWasmFile", () => {
    it("matches .wasm extension case-insensitively", () => {
      expect(isWasmFile("template.wasm")).toBe(true);
      expect(isWasmFile("TEMPLATE.WASM")).toBe(true);
      expect(isWasmFile("MyContract.Wasm")).toBe(true);
      expect(isWasmFile("template.wasm.txt")).toBe(false);
    });
  });

  describe("isCborMetadataFile", () => {
    it("matches .cbor extension case-insensitively", () => {
      expect(isCborMetadataFile("metadata.cbor")).toBe(true);
      expect(isCborMetadataFile("METADATA.CBOR")).toBe(true);
      expect(isCborMetadataFile("meta.Cbor")).toBe(true);
      expect(isCborMetadataFile("metadata.json")).toBe(false);
      expect(isCborMetadataFile(null)).toBe(false);
      expect(isCborMetadataFile(undefined)).toBe(false);
    });
  });

  describe("isJsonMetadataFile", () => {
    it("matches .json extension case-insensitively", () => {
      expect(isJsonMetadataFile("metadata.json")).toBe(true);
      expect(isJsonMetadataFile("METADATA.JSON")).toBe(true);
      expect(isJsonMetadataFile("metadata.cbor")).toBe(false);
      expect(isJsonMetadataFile(null)).toBe(false);
    });
  });
});
