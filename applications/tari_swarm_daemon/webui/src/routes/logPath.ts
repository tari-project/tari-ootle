//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

/** Encodes a filesystem log path as URL-safe UTF-8 base64url for `/log/:name/:format`. */
export function encodeLogPath(path: string): string {
  const bytes = new TextEncoder().encode(path);
  let binary = "";
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

/** Decodes a base64url (or legacy standard base64) UTF-8 log path, returning `null` if malformed. */
export function decodeLogPath(encoded: string | undefined): string | null {
  if (!encoded) {
    return null;
  }
  try {
    const normalized = encoded.replace(/-/g, "+").replace(/_/g, "/");
    if (normalized.length % 4 === 1) {
      return null;
    }
    const padded = normalized.padEnd(normalized.length + ((4 - (normalized.length % 4)) % 4), "=");
    const binary = atob(padded);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) {
      bytes[i] = binary.charCodeAt(i);
    }
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
}

/** Returns the last two path segments across both POSIX and Windows separators. */
export function shortLogPath(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts.slice(-2).join("/") || path;
}
