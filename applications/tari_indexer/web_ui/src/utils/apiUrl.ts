//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export const FALLBACK_API_ADDRESS = "http://localhost:9000";

const ABSOLUTE_HTTP_RE = /^https?:\/\//i;

/**
 * Parses an absolute HTTP(S) URL or a same-origin root-relative path (e.g. `/api`), resolving
 * relative paths against `origin`. Returns `null` for empty, malformed, HTML, or non-HTTP(S) inputs.
 */
export function parseApiUrl(raw: string | null | undefined, origin?: string): URL | null {
  const trimmed = raw?.trim();
  if (!trimmed) {
    return null;
  }

  const isAbsoluteHttp = ABSOLUTE_HTTP_RE.test(trimmed);
  const isRootRelative = trimmed.startsWith("/") && !trimmed.startsWith("//");
  if (!isAbsoluteHttp && !isRootRelative) {
    return null;
  }

  try {
    const parsed = isRootRelative ? (origin ? new URL(trimmed, origin) : null) : new URL(trimmed);
    if (!parsed || (parsed.protocol !== "http:" && parsed.protocol !== "https:")) {
      return null;
    }
    return parsed;
  } catch {
    return null;
  }
}

export function resolveDefaultApiUrl(configuredAddress: string | null | undefined, origin?: string): URL {
  return parseApiUrl(configuredAddress, origin) ?? new URL(FALLBACK_API_ADDRESS);
}
