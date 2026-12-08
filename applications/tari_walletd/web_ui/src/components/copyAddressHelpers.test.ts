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

import { describe, expect, it } from "vitest";
import { resolveCopyAddress } from "./copyAddressHelpers";

describe("resolveCopyAddress", () => {
  it("shortens substate IDs and plain addresses while enabling copy", () => {
    const component = "component_0123456789abcdef0123456789abcdef";
    const resolved = resolveCopyAddress(component);
    expect(resolved.copyValue).toBe(component);
    expect(resolved.displayText).toBe("component_0123...cdef");
    expect(resolved.canCopy).toBe(true);

    const ootle = "otl_loc_1234567890abcdefghijklmnop";
    const plain = resolveCopyAddress(ootle);
    expect(plain.copyValue).toBe(ootle);
    expect(plain.displayText).toBe("otl_loc_...ijklmnop");
    expect(plain.canCopy).toBe(true);
  });

  it("handles empty, null, undefined, and malformed object inputs without throwing", () => {
    expect(resolveCopyAddress("")).toEqual({ copyValue: "", displayText: "", canCopy: false });
    expect(resolveCopyAddress(null)).toEqual({ copyValue: "", displayText: "", canCopy: false });
    expect(resolveCopyAddress(undefined)).toEqual({ copyValue: "", displayText: "", canCopy: false });
    expect(resolveCopyAddress({})).toEqual({ copyValue: "", displayText: "", canCopy: false });
    expect(resolveCopyAddress({ Bad: { x: 1 } })).toEqual({ copyValue: "", displayText: "", canCopy: false });
  });

  it("unwraps tagged substate and plain string objects safely", () => {
    const tagged = { Component: "component_0123456789abcdef0123456789abcdef" };
    expect(resolveCopyAddress(tagged)).toEqual({
      copyValue: "component_0123456789abcdef0123456789abcdef",
      displayText: "component_0123...cdef",
      canCopy: true,
    });

    const nonSubstate = { Unknown: "0123456789abcdef0123456789" };
    expect(resolveCopyAddress(nonSubstate)).toEqual({
      copyValue: "0123456789abcdef0123456789",
      displayText: "01234567...23456789",
      canCopy: true,
    });
  });

  it("uses explicit display string or object and falls back to shortened address when empty", () => {
    const addr = "component_0123456789abcdef0123456789abcdef";
    expect(resolveCopyAddress(addr, "My Account").displayText).toBe("My Account");
    expect(resolveCopyAddress(addr, "").displayText).toBe("component_0123...cdef");
    expect(resolveCopyAddress(addr, { Resource: "resource_aaaabbbbccccdddd" }).displayText).toBe(
      "resource_aaaa...dddd",
    );
    expect(resolveCopyAddress(addr, { Bad: { nested: true } }).displayText).toBe("component_0123...cdef");
  });
});
