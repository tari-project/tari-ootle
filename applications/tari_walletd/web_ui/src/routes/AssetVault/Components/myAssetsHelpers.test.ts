// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import { formatWalletActionError, resolveMyAssetsView } from "./myAssetsHelpers";

describe("resolveMyAssetsView", () => {
  it("returns ready with the narrowed account when an account is loaded", () => {
    const account = { name: "Default" };
    const stale404 = new Error("Default account not found", { cause: { code: 404 } });
    expect(resolveMyAssetsView({ account, error: stale404 })).toEqual({ kind: "ready", account });
  });

  it("redirects to onboarding when no account is loaded and default-account lookup returns 404", () => {
    const notFound = new Error("Default account not found", { cause: { code: 404 } });
    expect(resolveMyAssetsView({ account: null, error: notFound })).toEqual({ kind: "redirect-onboarding" });
  });

  it("shows an error instead of infinite loading for non-404 errors when no account is loaded", () => {
    const err = new Error("Daemon unreachable", { cause: { code: 503 } });
    expect(resolveMyAssetsView({ account: null, error: err })).toEqual({
      kind: "error",
      message: "Daemon unreachable",
    });

    const emptyErr = new Error("   ");
    expect(resolveMyAssetsView({ account: null, error: emptyErr })).toEqual({
      kind: "error",
      message: "Failed to load default account.",
    });
  });

  it("shows loading when no account is loaded and no error has occurred", () => {
    expect(resolveMyAssetsView({ account: null, error: null })).toEqual({ kind: "loading" });
  });
});

describe("formatWalletActionError", () => {
  it("extracts trimmed messages from Error, ApiError objects, and strings", () => {
    expect(formatWalletActionError(new Error("Indexer connection refused"), "fallback")).toBe(
      "Indexer connection refused",
    );
    expect(formatWalletActionError({ message: "  RPC timeout  " }, "fallback")).toBe("RPC timeout");
    expect(formatWalletActionError({ message: "", description: "Gateway unavailable" }, "fallback")).toBe(
      "Gateway unavailable",
    );
    expect(formatWalletActionError("  Network error  ", "fallback")).toBe("Network error");
  });

  it("returns the fallback when the error payload has no non-empty message", () => {
    expect(formatWalletActionError(null, "Failed to refresh account balances.")).toBe(
      "Failed to refresh account balances.",
    );
    expect(formatWalletActionError(undefined, "Failed to refresh account balances.")).toBe(
      "Failed to refresh account balances.",
    );
    expect(formatWalletActionError({ message: "   " }, "Failed to refresh account balances.")).toBe(
      "Failed to refresh account balances.",
    );
  });
});
