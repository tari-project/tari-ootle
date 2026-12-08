//  Copyright 2024 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { parseValidatorRouteId, resolveValidatorRegistrationControls } from "../src/routes/validatorsHelpers.ts";

describe("parseValidatorRouteId", () => {
  it("uses fallback when route id is omitted and parses strict non-negative integer ids", () => {
    assert.equal(parseValidatorRouteId(undefined, 7), 7);
    assert.equal(parseValidatorRouteId(undefined, undefined), undefined);
    assert.equal(parseValidatorRouteId("0", 7), 0);
    assert.equal(parseValidatorRouteId("12", 7), 12);
  });

  it("rejects whitespace, scientific notation, negative, fractional, and non-numeric ids", () => {
    for (const invalid of ["", " ", "  ", "1e0", "-1", "1.5", "abc", "99999999999999999999"]) {
      assert.equal(parseValidatorRouteId(invalid, 7), undefined, `expected ${JSON.stringify(invalid)} to be rejected`);
    }
  });
});

describe("resolveValidatorRegistrationControls", () => {
  it("disables both actions while stopped or when epoch status is loading or unavailable", () => {
    const stopped = resolveValidatorRegistrationControls({
      isRunning: false,
      epochIsValid: false,
      hasError: false,
    });
    assert.equal(stopped.registerDisabled, true);
    assert.equal(stopped.exitDisabled, true);

    const loading = resolveValidatorRegistrationControls({
      isRunning: true,
      epochIsValid: undefined,
      hasError: false,
    });
    assert.equal(loading.registerDisabled, true);
    assert.equal(loading.exitDisabled, true);
    assert.equal(loading.registerTitle, "Waiting for validator epoch status");

    const errored = resolveValidatorRegistrationControls({
      isRunning: true,
      epochIsValid: null,
      hasError: true,
    });
    assert.equal(errored.registerDisabled, true);
    assert.equal(errored.exitDisabled, true);
    assert.equal(errored.registerTitle, "Epoch status unavailable");
  });

  it("enables only exit when active and only register when confirmed inactive", () => {
    const active = resolveValidatorRegistrationControls({
      isRunning: true,
      epochIsValid: true,
      hasError: false,
    });
    assert.equal(active.registerDisabled, true);
    assert.equal(active.exitDisabled, false);

    const inactive = resolveValidatorRegistrationControls({
      isRunning: true,
      epochIsValid: false,
      hasError: false,
    });
    assert.equal(inactive.registerDisabled, false);
    assert.equal(inactive.exitDisabled, true);
  });
});
