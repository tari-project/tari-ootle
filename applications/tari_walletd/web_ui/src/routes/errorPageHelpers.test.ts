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

import { describe, expect, it } from "vitest";
import { resolveErrorPageContent } from "./errorPageHelpers";

describe("resolveErrorPageContent", () => {
  it("returns page not found for wildcard routes without a router error", () => {
    expect(resolveErrorPageContent(undefined, false)).toEqual({
      heading: "Page not found",
      detail: "The requested page does not exist.",
    });
    expect(resolveErrorPageContent(null, false)).toEqual({
      heading: "Page not found",
      detail: "The requested page does not exist.",
    });
  });

  it("classifies route error responses as Invalid page instead of Unexpected Error", () => {
    expect(resolveErrorPageContent({ status: 404, statusText: "Not Found" }, true)).toEqual({
      heading: "Invalid page",
      detail: "404 Not Found",
    });
  });

  it("classifies thrown Error instances as Unexpected Error instead of Invalid page", () => {
    expect(resolveErrorPageContent(new Error("Boom"), false)).toEqual({
      heading: "Unexpected Error",
      detail: "Boom",
    });
  });

  it("extracts thrown string details and falls back safely for plain objects", () => {
    expect(resolveErrorPageContent("RPC timeout", false)).toEqual({
      heading: "Unexpected Error",
      detail: "RPC timeout",
    });
    expect(resolveErrorPageContent({ code: 500 }, false)).toEqual({
      heading: "Unexpected Error",
      detail: "An unexpected error occurred.",
    });
  });
});
