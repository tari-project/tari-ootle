// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import { decodeOotleAddressOrNull, encodeOotleAddress } from "@tari-project/ootle-ts-bindings";
import { describe, expect, it } from "vitest";
import { formatAddressBookAddError, formatDestinationTag, parseSenderAddress } from "./senderAddressHelpers";

describe("senderAddressHelpers", () => {
  it("formats string and binary destination tags", () => {
    expect(formatDestinationTag(null)).toBeNull();
    expect(formatDestinationTag("")).toBeNull();
    expect(formatDestinationTag("invoice-42")).toBe("invoice-42");
    expect(formatDestinationTag(new Uint8Array())).toBeNull();
    expect(formatDestinationTag(new Uint8Array([0x0a, 0xff]))).toBe("0aff");
  });

  it("returns null fields when address cannot be decoded", () => {
    expect(parseSenderAddress("not-an-ootle-address")).toEqual({
      identityKey: null,
      destinationTagText: null,
      bareAddress: null,
    });
  });

  it("strips UTF-8 and binary destination tags into bareAddress while preserving identity", () => {
    const accountPublicKey = "11".repeat(32);
    const viewOnlyKey = "22".repeat(32);
    const bare = encodeOotleAddress({
      network: "localnet",
      accountPublicKey,
      viewOnlyKey,
      destinationTag: null,
    });
    const withUtf8Tag = encodeOotleAddress({
      network: "localnet",
      accountPublicKey,
      viewOnlyKey,
      destinationTag: "invoice-42",
    });
    const withBinaryTag = encodeOotleAddress({
      network: "localnet",
      accountPublicKey,
      viewOnlyKey,
      destinationTag: new Uint8Array([0x0a, 0xff]),
    });

    expect(parseSenderAddress(bare)).toEqual({
      identityKey: `${accountPublicKey}:${viewOnlyKey}`,
      destinationTagText: null,
      bareAddress: bare,
    });

    const parsedUtf8 = parseSenderAddress(withUtf8Tag);
    expect(parsedUtf8.destinationTagText).toBe("invoice-42");
    expect(parsedUtf8.bareAddress).toBe(bare);
    expect(decodeOotleAddressOrNull(parsedUtf8.bareAddress!)?.destinationTag).toBeNull();

    const parsedBinary = parseSenderAddress(withBinaryTag);
    expect(parsedBinary.destinationTagText).toBe("0aff");
    expect(parsedBinary.bareAddress).toBe(bare);
    expect(decodeOotleAddressOrNull(parsedBinary.bareAddress!)?.destinationTag).toBeNull();
  });

  it("formats DuplicateName, nested cause, and non-object errors safely", () => {
    expect(formatAddressBookAddError({ cause: { message: "DuplicateName: Alice" } })).toBe(
      "An entry with this name already exists",
    );
    expect(formatAddressBookAddError(new Error("Network error"))).toBe("Network error");
    expect(formatAddressBookAddError(null)).toBe("Failed to add contact");
    expect(formatAddressBookAddError(undefined)).toBe("Failed to add contact");
  });
});
