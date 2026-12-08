//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  resolveTemplateFetchSubmission,
  stripTemplatePrefix,
  TEMPLATE_ADDRESS_ERROR,
  validateTemplateAddress,
} from "../src/routes/Templates/templateLookupHelpers.ts";

describe("templateLookupHelpers", () => {
  const validHex = "a".repeat(64);

  it("ignores submissions while a fetch is already in flight", () => {
    assert.deepEqual(resolveTemplateFetchSubmission(validHex, true), { kind: "ignore" });
    assert.deepEqual(resolveTemplateFetchSubmission("invalid", true), { kind: "ignore" });
  });

  it("ignores empty or whitespace-only inputs", () => {
    assert.deepEqual(resolveTemplateFetchSubmission("", false), { kind: "ignore" });
    assert.deepEqual(resolveTemplateFetchSubmission("   ", false), { kind: "ignore" });
  });

  it("rejects malformed, short, or bare-prefix template addresses", () => {
    for (const bad of ["not-hex", "template_", "template_abcd", "g".repeat(64)]) {
      assert.deepEqual(resolveTemplateFetchSubmission(bad, false), {
        kind: "invalid",
        error: TEMPLATE_ADDRESS_ERROR,
      });
      assert.equal(validateTemplateAddress(bad), TEMPLATE_ADDRESS_ERROR);
    }
  });

  it("accepts valid 64-char hex addresses with or without template_ prefix and whitespace", () => {
    assert.equal(stripTemplatePrefix(`template_${validHex}`), validHex);
    assert.deepEqual(resolveTemplateFetchSubmission(`  ${validHex}  `, false), {
      kind: "fetch",
      hex: validHex,
    });
    assert.deepEqual(resolveTemplateFetchSubmission(`  template_${validHex} `, false), {
      kind: "fetch",
      hex: validHex,
    });
  });
});
