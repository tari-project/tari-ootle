//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  formatNonJsonResponseError,
  serializeJsonRpcRequest,
  toJsonRpcError,
} from "../src/utils/jsonRpcHelpers.ts";

describe("jsonRpcHelpers", () => {
  it("serializes JSON-RPC requests with BigInt parameters as unquoted JSON numbers", () => {
    const body = serializeJsonRpcRequest("get_committee", 7, {
      epoch: 42n,
      large: 18446744073709551615n,
      nested: [1n, null, undefined],
      omitted: undefined,
    });
    assert.equal(
      body,
      '{"method":"get_committee","jsonrpc":"2.0","id":7,' +
        '"params":{"epoch":42,"large":18446744073709551615,"nested":[1,null,null]}}',
    );
  });

  it("wraps JSON-RPC error objects into Error instances preserving message, code, and cause", () => {
    const raw = { code: -32603, message: "Committee not found", data: { epoch: 5 } };
    const err = toJsonRpcError("get_committee", raw);
    assert.equal(err instanceof Error, true);
    assert.equal(err.message, "Committee not found");
    assert.equal(err.code, -32603);
    assert.deepEqual(err.cause, raw);
  });

  it("handles string, empty-message, and null RPC errors safely", () => {
    const strErr = toJsonRpcError("get_identity", "node shutting down");
    assert.equal(strErr instanceof Error, true);
    assert.equal(strErr.message, "node shutting down");

    const emptyErr = toJsonRpcError("get_identity", { code: 500, message: "   " });
    assert.equal(emptyErr instanceof Error, true);
    assert.equal(emptyErr.code, 500);
    assert.ok(emptyErr.message.length > 0);

    const nullErr = toJsonRpcError("get_identity", null);
    assert.equal(nullErr instanceof Error, true);
    assert.equal(nullErr.message, "JSON-RPC get_identity failed");
  });

  it("formats non-JSON response errors with trimmed HTTP status", () => {
    assert.equal(
      formatNonJsonResponseError("get_identity", 200, "OK").message,
      "JSON-RPC get_identity returned invalid JSON (HTTP 200 OK)",
    );
    assert.equal(
      formatNonJsonResponseError("get_identity", 200, "").message,
      "JSON-RPC get_identity returned invalid JSON (HTTP 200)",
    );
  });
});
