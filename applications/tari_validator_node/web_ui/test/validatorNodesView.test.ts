//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { resolveValidatorNodesView } from "../src/routes/ValidatorNodes/validatorNodesView.ts";

describe("resolveValidatorNodesView", () => {
  it("returns ready with current_epoch including epoch 0", () => {
    assert.deepEqual(
      resolveValidatorNodesView(
        {
          current_epoch: 0,
          current_block_height: 0n,
          current_block_hash: "00".repeat(32),
          is_valid: true,
          is_initial_scanning_complete: true,
          start_epoch: 0,
          committee_info: null,
        },
        "",
      ),
      { kind: "ready", epoch: 0 },
    );
  });

  it("prefers ready when epoch is available even if an unrelated context error is set", () => {
    assert.deepEqual(
      resolveValidatorNodesView(
        {
          current_epoch: 12,
          current_block_height: 42n,
          current_block_hash: "aa".repeat(32),
          is_valid: true,
          is_initial_scanning_complete: true,
          start_epoch: 0,
          committee_info: null,
        },
        "Failed to fetch shard key",
      ),
      { kind: "ready", epoch: 12 },
    );
  });

  it("returns error when epoch is unavailable and an error message exists", () => {
    assert.deepEqual(resolveValidatorNodesView(undefined, "RPC unreachable"), {
      kind: "error",
      message: "RPC unreachable",
    });
  });

  it("returns loading when neither epoch nor error is set", () => {
    assert.deepEqual(resolveValidatorNodesView(undefined, ""), { kind: "loading" });
    assert.deepEqual(resolveValidatorNodesView(undefined, undefined), { kind: "loading" });
  });
});
