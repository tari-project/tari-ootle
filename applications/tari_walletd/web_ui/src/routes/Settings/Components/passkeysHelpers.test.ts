// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import {
  canConfirmPasskeyRemoval,
  canSubmitAddPasskey,
  extractPasskeyError,
  validatePasskeyRename,
} from "./passkeysHelpers";

describe("passkeysHelpers", () => {
  it("blocks duplicate add passkey submissions while in flight", () => {
    expect(canSubmitAddPasskey(false)).toBe(true);
    expect(canSubmitAddPasskey(true)).toBe(false);
  });

  it("validates passkey rename input and blocks concurrent submits", () => {
    expect(validatePasskeyRename("My Key", true)).toEqual({ ok: false, reason: "pending" });
    expect(validatePasskeyRename("   ", false)).toEqual({
      ok: false,
      reason: "empty",
      error: "Passkey label must not be empty",
    });
    expect(validatePasskeyRename("  Hardware Key  ", false)).toEqual({
      ok: true,
      label: "Hardware Key",
    });
  });

  it("prevents removing the last passkey or submitting while pending", () => {
    expect(canConfirmPasskeyRemoval({ hasTarget: false, isPending: false, passkeyCount: 2 })).toEqual({ ok: false });
    expect(canConfirmPasskeyRemoval({ hasTarget: true, isPending: true, passkeyCount: 2 })).toEqual({ ok: false });
    expect(canConfirmPasskeyRemoval({ hasTarget: true, isPending: false, passkeyCount: 1 })).toEqual({
      ok: false,
      error: "Cannot remove the last passkey from the wallet",
    });
    expect(canConfirmPasskeyRemoval({ hasTarget: true, isPending: false, passkeyCount: 2 })).toEqual({ ok: true });
  });

  it("extracts Error messages with a fallback", () => {
    expect(extractPasskeyError(new Error("WebAuthn cancelled"), "fallback")).toBe("WebAuthn cancelled");
    expect(extractPasskeyError(new Error(""), "fallback")).toBe("fallback");
    expect(extractPasskeyError("raw", "fallback")).toBe("fallback");
  });
});
