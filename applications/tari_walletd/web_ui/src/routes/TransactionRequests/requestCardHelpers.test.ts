//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import type { EffectiveStatus } from "@tari-project/ootle-ts-bindings";
import { describe, expect, it } from "vitest";
import { resolveRequestCardError } from "./requestCardHelpers";

describe("resolveRequestCardError", () => {
  const approveErr = new Error("approve failed");
  const rejectErr = new Error("reject failed");
  const submitErr = new Error("submit failed");

  it("shows the active action error while Pending", () => {
    expect(
      resolveRequestCardError("Pending", {
        approveError: approveErr,
        rejectError: null,
        submitError: null,
      }),
    ).toBe(approveErr);
    expect(
      resolveRequestCardError("Pending", {
        approveError: null,
        rejectError: rejectErr,
        submitError: null,
      }),
    ).toBe(rejectErr);
    expect(
      resolveRequestCardError("Pending", {
        approveError: null,
        rejectError: null,
        submitError: submitErr,
      }),
    ).toBe(submitErr);
  });

  it("only shows submitError once Approved so stale reject/approve errors never shadow it", () => {
    expect(
      resolveRequestCardError("Approved", {
        approveError: approveErr,
        rejectError: rejectErr,
        submitError: submitErr,
      }),
    ).toBe(submitErr);
    expect(
      resolveRequestCardError("Approved", {
        approveError: approveErr,
        rejectError: rejectErr,
        submitError: null,
      }),
    ).toBeNull();
  });

  it("hides mutation errors for non-actionable request statuses", () => {
    const nonActionableStatuses: EffectiveStatus[] = ["Submitting", "Submitted", "Rejected", "Expired"];
    for (const status of nonActionableStatuses) {
      expect(
        resolveRequestCardError(status, {
          approveError: approveErr,
          rejectError: rejectErr,
          submitError: submitErr,
        }),
      ).toBeNull();
    }
  });
});
