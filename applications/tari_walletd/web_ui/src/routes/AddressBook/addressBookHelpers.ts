// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import type { AddressBookEntry, AddressBookUpdateRequest } from "@tari-project/ootle-ts-bindings";

export interface AddressBookFormState {
  name: string;
  address: string;
  note: string;
}

export function extractAddressBookErrorMessage(err: unknown, fallback: string): string {
  if (err instanceof Error) {
    const cause = err.cause;
    if (
      typeof cause === "object" &&
      cause !== null &&
      "message" in cause &&
      typeof cause.message === "string" &&
      cause.message
    ) {
      return cause.message;
    }
    if (err.message) {
      return err.message;
    }
  }
  return fallback;
}

export function formatAddressBookSaveError(err: unknown): string {
  const msg = extractAddressBookErrorMessage(err, "Failed to save entry");
  if (msg.includes("DuplicateName")) {
    return "An entry with this name already exists";
  }
  return msg;
}

export function buildAddressBookUpdatePayload(
  editingEntry: Pick<AddressBookEntry, "name" | "address" | "note">,
  form: AddressBookFormState,
): AddressBookUpdateRequest | null {
  const trimmedName = form.name.trim();
  const trimmedAddress = form.address.trim();
  const trimmedNote = form.note.trim();
  const currentNote = editingEntry.note ?? "";

  const newName = trimmedName !== editingEntry.name ? trimmedName : null;
  const newAddress = trimmedAddress !== editingEntry.address ? trimmedAddress : null;
  const newNote = trimmedNote !== currentNote ? trimmedNote : null;

  if (newName === null && newAddress === null && newNote === null) {
    return null;
  }

  return {
    name: editingEntry.name,
    new_name: newName,
    address: newAddress,
    note: newNote,
  };
}
