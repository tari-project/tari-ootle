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
import {
  extractDynamicSegment,
  resolveBreadcrumbDisplayLabel,
  resolveBreadcrumbPath,
} from "../src/Components/breadcrumbsHelpers.ts";

describe("breadcrumbsHelpers", () => {
  it("preserves underscores in dynamic transaction receipt and resource addresses", () => {
    assert.equal(
      resolveBreadcrumbDisplayLabel(
        {
          pathname: "/transaction-receipts/txreceipt_01ab23cd",
          route: { label: "Receipt", dynamic: true },
        },
        "Txreceipt 01ab23cd",
      ),
      "txreceipt_01ab23cd",
    );
    assert.equal(
      resolveBreadcrumbDisplayLabel(
        {
          pathname: "/resource_010203040506",
          route: { label: "Resource", dynamic: true },
        },
        "Resource 010203040506",
      ),
      "resource_010203040506",
    );
  });

  it("decodes valid percent-encoded segments and keeps malformed sequences intact", () => {
    assert.equal(extractDynamicSegment("/transactions/foo%20bar"), "foo bar");
    assert.equal(extractDynamicSegment("/transactions/%E0%A4%A"), "%E0%A4%A");
    assert.equal(extractDynamicSegment("/resource_abcd/"), "resource_abcd");
    assert.equal(extractDynamicSegment("/"), null);
  });

  it("uses route labels for static routes and resolves fallback paths", () => {
    assert.equal(
      resolveBreadcrumbDisplayLabel(
        {
          pathname: "/transaction-receipts",
          route: { label: "Transaction Receipts", dynamic: false },
        },
        "Transaction Receipts",
      ),
      "Transaction Receipts",
    );
    assert.equal(resolveBreadcrumbPath({ pathname: "/transactions/123" }), "/transactions/123");
    assert.equal(resolveBreadcrumbPath({ route: { path: "/events" } }), "/events");
    assert.equal(resolveBreadcrumbPath({}), "/");
  });
});
