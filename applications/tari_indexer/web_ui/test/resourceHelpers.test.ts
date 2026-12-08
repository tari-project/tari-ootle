//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { getResourceSymbol } from "../src/routes/VN/Components/resourceHelpers.ts";

describe("getResourceSymbol", () => {
  it("returns trimmed string symbols", () => {
    assert.equal(getResourceSymbol({ SYMBOL: "XTR" }), "XTR");
    assert.equal(getResourceSymbol({ SYMBOL: "  tTARI  " }), "tTARI");
  });

  it("returns null for missing or empty symbols", () => {
    assert.equal(getResourceSymbol(undefined), null);
    assert.equal(getResourceSymbol(null), null);
    assert.equal(getResourceSymbol({}), null);
    assert.equal(getResourceSymbol({ SYMBOL: "" }), null);
    assert.equal(getResourceSymbol({ SYMBOL: "   " }), null);
  });

  it("returns null for non-string CBOR metadata values instead of objects or primitives", () => {
    assert.equal(getResourceSymbol({ SYMBOL: { "@cbor": "bytes", hex: "585452" } } as never), null);
    assert.equal(getResourceSymbol({ SYMBOL: { "@cbor": "tag", tag: 130, value: [] } } as never), null);
    assert.equal(getResourceSymbol({ SYMBOL: 42 } as never), null);
    assert.equal(getResourceSymbol({ SYMBOL: true } as never), null);
    assert.equal(getResourceSymbol({ SYMBOL: ["XTR"] } as never), null);
  });
});
