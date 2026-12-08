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
import { computeIndexerFeeReceiptFigures } from "../src/routes/Transaction/components/feeReceiptHelpers.ts";

describe("computeIndexerFeeReceiptFigures", () => {
  it("skips undefined and null breakdown entries without throwing", () => {
    const figures = computeIndexerFeeReceiptFigures({
      total_fee_payment: 1000n,
      total_fees_paid: 400n,
      total_fee_overcharge: 0n,
      exhaust_burn: 20n,
      cost_breakdown: {
        breakdown: {
          Initial: 100n,
          Storage: undefined,
          RuntimeCall: null,
          WasmExecution: "300",
        },
      },
    });

    assert.equal(figures.totalFeesCharged, 400n);
    assert.equal(figures.totalRefunded, 600n);
    assert.equal(figures.overcharge, 0n);
    assert.equal(figures.burnPercent, 5);
    assert.deepEqual(figures.breakdownEntries, [
      ["Initial", 100n],
      ["WasmExecution", 300n],
    ]);
  });

  it("handles stealth overcharge, underpaid receipts, and missing optional fields cleanly", () => {
    const overcharged = computeIndexerFeeReceiptFigures({
      total_fee_payment: 500,
      total_fees_paid: 500,
      total_fee_overcharge: 200,
      exhaust_burn: 50,
      cost_breakdown: { breakdown: { Initial: 300 } },
    });
    assert.equal(overcharged.totalRefunded, 0n);
    assert.equal(overcharged.overcharge, 200n);
    assert.equal(overcharged.burnPercent, 10);

    const underpaid = computeIndexerFeeReceiptFigures({
      total_fee_payment: 100n,
      total_fees_paid: 100n,
      total_fee_overcharge: 50n,
      cost_breakdown: { breakdown: { Initial: 250n } },
    });
    assert.equal(underpaid.totalRefunded, 0n);
    assert.equal(underpaid.overcharge, 0n);
    assert.equal(underpaid.exhaustBurn, 0n);
    assert.equal(underpaid.burnPercent, null);

    const sparse = computeIndexerFeeReceiptFigures({});
    assert.equal(sparse.totalFeePayment, 0n);
    assert.equal(sparse.totalFeesCharged, 0n);
    assert.deepEqual(sparse.breakdownEntries, []);
  });
});
