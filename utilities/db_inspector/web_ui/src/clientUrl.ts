//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

export type Params = { [key: string]: string | number | boolean | null };

export const DEFAULT_DEV_API_BASE_URL = "http://localhost:9090/api";

export function resolveApiBaseUrl(configuredAddress?: string, isDev: boolean = false): string {
  const trimmed = configuredAddress?.trim();
  const fallback = isDev ? DEFAULT_DEV_API_BASE_URL : "/api";
  const raw = trimmed || fallback;
  return raw.replace(/\/+$/, "") || fallback;
}

export function buildApiUrl(entity: string, params: Params = {}, baseUrl: string = "/api"): string {
  const searchParams = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value !== null && value !== undefined) {
      searchParams.append(key, String(value));
    }
  }
  const queryString = searchParams.toString();
  const normalizedPath = entity.replace(/^\/+/, "");
  return `${baseUrl}/${normalizedPath}${queryString ? `?${queryString}` : ""}`;
}
