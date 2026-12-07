//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import { buildApiUrl, type Params, resolveApiBaseUrl } from "./clientUrl.ts";

export type { Params } from "./clientUrl.ts";

const BASE_URL = resolveApiBaseUrl(import.meta.env.VITE_API_ADDRESS, import.meta.env.DEV);

async function getRequest(path: string, params: Params = {}) {
  const headers = {
    "Content-Type": "application/json",
  };
  const response = await fetch(buildApiUrl(path, params, BASE_URL), {
    method: "GET",
    headers,
  });

  if (!response.ok) {
    let errorBody: { status?: unknown; message?: unknown } | null = null;
    try {
      errorBody = await response.json();
    } catch {
      errorBody = null;
    }
    if (errorBody && typeof errorBody.message === "string" && errorBody.message) {
      const status = errorBody.status ?? response.status;
      throw new Error(`${status}: ${errorBody.message}`);
    }
    throw new Error(`Error: ${response.status}: ${response.statusText}`);
  }

  return await response.json();
}

export function RestClient() {
  return {
    listDatabases: async () => {
      return await getRequest("databases");
    },
    listColumnFamilies: async (dbName: string) => {
      return await getRequest(`databases/${encodeURIComponent(dbName)}/column-families`);
    },

    listCfItems: async (dbName: string, cfName: string, params: Params = {}) => {
      return await getRequest(
        `databases/${encodeURIComponent(dbName)}/column-families/${encodeURIComponent(cfName)}`,
        params,
      );
    },
  };
}

RestClient.new = () => {
  return RestClient();
};
