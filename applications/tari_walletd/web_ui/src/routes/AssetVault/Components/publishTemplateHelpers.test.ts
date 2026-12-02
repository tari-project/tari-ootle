//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import {
  isCborMetadataFile,
  isWasmFile,
  PublishAccountCandidate,
  resolveInitialPublishAccount,
} from "./publishTemplateHelpers";

function makeAccount(componentAddress: string, isDefault: boolean): PublishAccountCandidate {
  return {
    account: {
      component_address: componentAddress,
      is_default: isDefault,
    },
  };
}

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

  describe("resolveInitialPublishAccount", () => {
    const accounts = [makeAccount("component_0001", false), makeAccount("component_0002", true)];

    it("prefers the selected store account when available", () => {
      expect(resolveInitialPublishAccount("component_0001", accounts)).toBe("component_0001");
    });

    it("falls back to the default account when the store account is null", () => {
      expect(resolveInitialPublishAccount(null, accounts)).toBe("component_0002");
    });

    it("returns null when neither store account nor default account exists", () => {
      expect(resolveInitialPublishAccount(null, [makeAccount("component_0001", false)])).toBeNull();
      expect(resolveInitialPublishAccount(null, undefined)).toBeNull();
    });
  });
});
