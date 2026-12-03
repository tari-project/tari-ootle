//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import { describe, expect, it } from "vitest";
import {
  ACCOUNT_TEMPLATE_ADDRESS,
  TARI_TOKEN,
  TARI_TOKEN_RESOURCE_ADDRESS,
  TESTNET_NFT_FAUCET_ADDRESS,
  TESTNET_TARI_FAUCET_ADDRESS,
} from "../src/helpers/consts";

describe("genesis address constants", () => {
  it("match the canonical Rust template_lib_types genesis addresses", () => {
    expect(ACCOUNT_TEMPLATE_ADDRESS).toBe("0000000000000000000000000000000000000000000000000000000000000000");
    expect(TESTNET_NFT_FAUCET_ADDRESS).toBe(
      "component_ff00000000000000000000000000000000000000000000000000000000000000",
    );
    expect(TESTNET_TARI_FAUCET_ADDRESS).toBe(
      "component_0102030000000000000000000000000000000000000000000000000000000000",
    );
    expect(TARI_TOKEN_RESOURCE_ADDRESS).toBe(
      "resource_0101010101010101010101010101010101010101010101010101010101010101",
    );
    expect(TARI_TOKEN).toBe(TARI_TOKEN_RESOURCE_ADDRESS);
  });
});
