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
import { resolveIndexerErrorDisplay } from "../src/routes/errorPageHelpers.ts";

describe("resolveIndexerErrorDisplay", () => {
  it("renders Page not found for wildcard routes with no router error", () => {
    assert.deepEqual(resolveIndexerErrorDisplay(undefined, false), {
      subtitle: "The page you requested could not be found.",
      heading: "Page not found",
      detail: "",
    });
    assert.deepEqual(resolveIndexerErrorDisplay(null, false), {
      subtitle: "The page you requested could not be found.",
      heading: "Page not found",
      detail: "",
    });
  });

  it("serializes plain error objects to strings instead of returning raw objects", () => {
    const result = resolveIndexerErrorDisplay({ code: 500, detail: "db down" }, false);
    assert.equal(result.heading, "Unexpected Error:");
    assert.equal(typeof result.detail, "string");
    assert.match(result.detail, /db down/);
  });

  it("handles circular objects safely without throwing", () => {
    const circular: Record<string, unknown> = {};
    circular.self = circular;
    const result = resolveIndexerErrorDisplay(circular, false);
    assert.equal(result.heading, "Unexpected Error:");
    assert.equal(typeof result.detail, "string");
  });

  it("formats standard Error instances and route error responses", () => {
    assert.deepEqual(resolveIndexerErrorDisplay(new Error("Network down"), false), {
      subtitle: "Sorry, an unexpected error has occurred.",
      heading: "Unexpected Error:",
      detail: "Network down",
    });
    assert.deepEqual(resolveIndexerErrorDisplay({ status: 404, statusText: "Not Found" }, true), {
      subtitle: "The page you requested could not be found.",
      heading: "Invalid page",
      detail: "404 Not Found",
    });
  });
});
