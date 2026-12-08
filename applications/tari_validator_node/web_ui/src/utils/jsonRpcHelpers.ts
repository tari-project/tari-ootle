//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

function serializeJsonValue(value: unknown): string | undefined {
  if (value === null) {
    return "null";
  }
  if (typeof value === "bigint") {
    return value.toString();
  }
  if (typeof value === "boolean" || typeof value === "string") {
    return JSON.stringify(value);
  }
  if (typeof value === "number") {
    return Number.isFinite(value) ? String(value) : "null";
  }
  if (typeof value === "undefined" || typeof value === "function" || typeof value === "symbol") {
    return undefined;
  }
  if (typeof value === "object") {
    const maybeToJson = value as { toJSON?: unknown };
    if (typeof maybeToJson.toJSON === "function") {
      return serializeJsonValue((maybeToJson.toJSON as () => unknown)());
    }
    if (Array.isArray(value)) {
      return `[${value.map((item) => serializeJsonValue(item) ?? "null").join(",")}]`;
    }
    const entries: string[] = [];
    for (const [k, v] of Object.entries(value)) {
      const serialized = serializeJsonValue(v);
      if (serialized !== undefined) {
        entries.push(`${JSON.stringify(k)}:${serialized}`);
      }
    }
    return `{${entries.join(",")}}`;
  }
  return undefined;
}

export function serializeJsonRpcRequest(method: string, id: number, params: unknown): string {
  return (
    serializeJsonValue({
      method,
      jsonrpc: "2.0",
      id,
      params,
    }) ?? "{}"
  );
}

export interface JsonRpcClientError extends Error {
  code?: number;
}

export function toJsonRpcError(method: string, rpcError: unknown): JsonRpcClientError {
  let message: string | undefined;
  let code: number | undefined;

  if (typeof rpcError === "string" && rpcError.trim()) {
    message = rpcError;
  } else if (rpcError && typeof rpcError === "object") {
    const record = rpcError as { message?: unknown; code?: unknown };
    if (typeof record.message === "string" && record.message.trim()) {
      message = record.message;
    }
    if (typeof record.code === "number") {
      code = record.code;
    }
  }

  if (!message) {
    try {
      const serialized = serializeJsonValue(rpcError);
      message = serialized && serialized !== "null" ? serialized : `JSON-RPC ${method} failed`;
    } catch {
      message = `JSON-RPC ${method} failed`;
    }
  }

  const err: JsonRpcClientError = new Error(message, { cause: rpcError });
  if (code !== undefined) {
    err.code = code;
  }
  return err;
}

export function formatNonJsonResponseError(method: string, status: number, statusText: string): Error {
  const statusPart = `HTTP ${status} ${statusText}`.trim();
  return new Error(`JSON-RPC ${method} returned invalid JSON (${statusPart})`);
}
