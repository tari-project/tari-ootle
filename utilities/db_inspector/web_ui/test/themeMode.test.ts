//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { getToggledThemeMode, resolveThemeMode } from "../src/theme/themeMode.ts";

describe("themeMode", () => {
  it("resolves auto against prefers-color-scheme and preserves explicit modes", () => {
    assert.equal(resolveThemeMode("auto", false), "light");
    assert.equal(resolveThemeMode("auto", true), "dark");
    assert.equal(resolveThemeMode("light", true), "light");
    assert.equal(resolveThemeMode("dark", false), "dark");
  });

  it("toggles relative to the resolved theme mode", () => {
    assert.equal(getToggledThemeMode("auto", false), "dark");
    assert.equal(getToggledThemeMode("auto", true), "light");
    assert.equal(getToggledThemeMode("light", true), "dark");
    assert.equal(getToggledThemeMode("dark", false), "light");
  });
});
