//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import { resolveClaimNftsAccountAddress } from "./claimNftsHelpers";

describe("resolveClaimNftsAccountAddress", () => {
  it("prefers the /accounts/:id route parameter over the global store account", () => {
    expect(resolveClaimNftsAccountAddress("component_bbbb", "component_aaaa")).toBe("component_bbbb");
  });

  it("uses the route parameter even when the global store account is null or undefined", () => {
    expect(resolveClaimNftsAccountAddress("component_bbbb", null)).toBe("component_bbbb");
    expect(resolveClaimNftsAccountAddress("component_bbbb", undefined)).toBe("component_bbbb");
  });

  it("falls back to the global store account on the home route or when route id is blank", () => {
    expect(resolveClaimNftsAccountAddress(undefined, "component_aaaa")).toBe("component_aaaa");
    expect(resolveClaimNftsAccountAddress("   ", "component_aaaa")).toBe("component_aaaa");
  });

  it("trims whitespace around the route account id", () => {
    expect(resolveClaimNftsAccountAddress("  component_bbbb  ", "component_aaaa")).toBe("component_bbbb");
  });

  it("returns null when neither route id nor store account is available", () => {
    expect(resolveClaimNftsAccountAddress(undefined, null)).toBeNull();
    expect(resolveClaimNftsAccountAddress("  ", undefined)).toBeNull();
  });
});
