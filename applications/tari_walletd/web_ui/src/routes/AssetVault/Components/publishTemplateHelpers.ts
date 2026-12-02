//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export function isWasmFile(fileName: string): boolean {
  return fileName.toLowerCase().endsWith(".wasm");
}

export function isCborMetadataFile(fileName: string | null | undefined): boolean {
  return Boolean(fileName?.toLowerCase().endsWith(".cbor"));
}

export function isJsonMetadataFile(fileName: string | null | undefined): boolean {
  return Boolean(fileName?.toLowerCase().endsWith(".json"));
}
