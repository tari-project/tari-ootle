// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it, vi } from "vitest";
import { runSingleFlightRevoke } from "./accessTokensHelpers";

describe("runSingleFlightRevoke", () => {
  it("blocks overlapping revoke attempts while a request is in flight", async () => {
    const inFlightRef = { current: false };
    let resolveAction!: (value: boolean) => void;
    const action = vi.fn(
      () =>
        new Promise<boolean>((resolve) => {
          resolveAction = resolve;
        }),
    );

    const first = runSingleFlightRevoke(inFlightRef, action);
    const second = runSingleFlightRevoke(inFlightRef, action);

    expect(inFlightRef.current).toBe(true);
    expect(action).toHaveBeenCalledTimes(1);
    await expect(second).resolves.toBe(false);

    resolveAction(true);
    await expect(first).resolves.toBe(true);
    expect(inFlightRef.current).toBe(false);
  });

  it("allows subsequent revokes after completion or failure", async () => {
    const inFlightRef = { current: false };
    const failing = vi.fn(async () => {
      throw new Error("network error");
    });

    await expect(runSingleFlightRevoke(inFlightRef, failing)).rejects.toThrow("network error");
    expect(inFlightRef.current).toBe(false);

    const succeeding = vi.fn(async () => true);
    await expect(runSingleFlightRevoke(inFlightRef, succeeding)).resolves.toBe(true);
    expect(succeeding).toHaveBeenCalledTimes(1);
  });
});
