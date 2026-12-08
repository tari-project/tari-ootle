//  Copyright 2022. The Tari Project
//
//  Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//  following conditions are met:
//
//  1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//  disclaimer.
//
//  2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//  following disclaimer in the documentation and/or other materials provided with the distribution.
//
//  3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//  products derived from this software without specific prior written permission.
//
//  THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//  INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//  DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//  SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//  SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//  WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//  USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { describeRouteError } from "../src/routes/errorPageHelpers.ts";

describe("describeRouteError", () => {
  it("reports page not found for undefined and null wildcard route errors", () => {
    assert.deepEqual(describeRouteError(undefined), {
      subtitle: "The requested page could not be found.",
      detail: null,
    });
    assert.deepEqual(describeRouteError(null), {
      subtitle: "The requested page could not be found.",
      detail: null,
    });
  });

  it("formats Error instances and thrown strings", () => {
    assert.deepEqual(describeRouteError(new Error("boom")), {
      subtitle: "Sorry, an unexpected error has occurred.",
      detail: "boom",
    });
    assert.deepEqual(describeRouteError("RPC failed"), {
      subtitle: "Sorry, an unexpected error has occurred.",
      detail: "RPC failed",
    });
  });

  it("formats React Router ErrorResponse objects even when statusText is empty", () => {
    assert.deepEqual(describeRouteError({ status: 404, statusText: "Not Found" }), {
      subtitle: "The requested page could not be found.",
      detail: "404 Not Found",
    });
    assert.deepEqual(describeRouteError({ status: 404, statusText: "", data: "Block not found" }), {
      subtitle: "The requested page could not be found.",
      detail: "HTTP 404: Block not found",
    });
    assert.deepEqual(describeRouteError({ status: 500, statusText: "", data: { message: "DB error" } }), {
      subtitle: "Sorry, an unexpected error has occurred.",
      detail: "HTTP 500: DB error",
    });
  });

  it("serializes objects with non-string message, BigInt, or circular refs safely", () => {
    const wrapped = describeRouteError({ message: { code: -32603, reason: "internal" } });
    assert.equal(typeof wrapped.detail, "string");
    assert.match(wrapped.detail!, /-32603/);

    const withBigInt = describeRouteError({ height: 42n });
    assert.equal(typeof withBigInt.detail, "string");
    assert.match(withBigInt.detail!, /42/);

    const circular: Record<string, unknown> = {};
    circular.self = circular;
    const circResult = describeRouteError(circular);
    assert.equal(typeof circResult.detail, "string");
  });
});
