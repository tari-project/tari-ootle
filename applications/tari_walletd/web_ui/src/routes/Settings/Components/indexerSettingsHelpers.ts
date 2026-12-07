//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

function normalizeUrl(raw: string): string | null {
  try {
    return new URL(raw).href;
  } catch {
    return null;
  }
}

export function validateIndexerUrl(value: string, existingUrls: readonly string[] = []): string | null {
  let url: URL;
  try {
    url = new URL(value);
    if (url.protocol !== "http:" && url.protocol !== "https:") {
      return "URL must use http or https";
    }
  } catch {
    return "Invalid URL";
  }
  if (url.username || url.password) {
    return "URL must not include credentials";
  }
  const normalizedExisting = existingUrls.map((existing) => normalizeUrl(existing) ?? existing.trim());
  if (normalizedExisting.includes(url.href)) {
    return "This indexer is already configured";
  }
  return null;
}
