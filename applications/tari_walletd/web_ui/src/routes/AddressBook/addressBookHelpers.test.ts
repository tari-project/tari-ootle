// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import {
  buildAddressBookUpdatePayload,
  extractAddressBookErrorMessage,
  formatAddressBookSaveError,
} from "./addressBookHelpers";

describe("buildAddressBookUpdatePayload", () => {
  const existing = {
    name: "Alice",
    address: "otl_loc_alice",
    note: "friend",
  };

  it("returns null when no fields changed or only surrounding whitespace changed", () => {
    expect(
      buildAddressBookUpdatePayload(existing, { name: "Alice", address: "otl_loc_alice", note: "friend" }),
    ).toBeNull();
    expect(
      buildAddressBookUpdatePayload(existing, { name: "  Alice  ", address: " otl_loc_alice ", note: " friend " }),
    ).toBeNull();
    expect(
      buildAddressBookUpdatePayload({ name: "Bob", address: "otl_loc_bob", note: null }, {
        name: "Bob",
        address: "otl_loc_bob",
        note: "   ",
      }),
    ).toBeNull();
  });

  it("sends empty string when clearing a non-empty note and includes only changed fields", () => {
    expect(buildAddressBookUpdatePayload(existing, { name: "Alice", address: "otl_loc_alice", note: "   " })).toEqual({
      name: "Alice",
      new_name: null,
      address: null,
      note: "",
    });
    expect(
      buildAddressBookUpdatePayload(existing, { name: "Alice 2", address: "otl_loc_alice", note: "friend" }),
    ).toEqual({
      name: "Alice",
      new_name: "Alice 2",
      address: null,
      note: null,
    });
  });
});

describe("formatAddressBookSaveError", () => {
  it("maps DuplicateName errors and falls back cleanly on non-Error values", () => {
    const withCause = new Error("rpc failed", { cause: { message: "DuplicateName: Alice" } });
    expect(formatAddressBookSaveError(withCause)).toBe("An entry with this name already exists");
    expect(formatAddressBookSaveError(new Error("DuplicateName"))).toBe("An entry with this name already exists");
    expect(formatAddressBookSaveError(new Error("Network error"))).toBe("Network error");
    expect(extractAddressBookErrorMessage(null, "Failed to save entry")).toBe("Failed to save entry");
  });
});
