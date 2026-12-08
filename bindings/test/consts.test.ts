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

describe("exported address constants", () => {
  it("pins TESTNET_NFT_FAUCET_ADDRESS to the genesis component address rather than the template hash", () => {
    const nftFaucetTemplateWithComponentPrefix =
      "component_0000000000000000000000000000000000000000000000000000000000000001";
    expect(TESTNET_NFT_FAUCET_ADDRESS).not.toBe(nftFaucetTemplateWithComponentPrefix);
    expect(TESTNET_NFT_FAUCET_ADDRESS).toBe(
      "component_ff00000000000000000000000000000000000000000000000000000000000000",
    );
  });

  it("pins the remaining exported genesis addresses and aliases", () => {
    expect(ACCOUNT_TEMPLATE_ADDRESS).toBe("0000000000000000000000000000000000000000000000000000000000000000");
    expect(TESTNET_TARI_FAUCET_ADDRESS).toBe(
      "component_0102030000000000000000000000000000000000000000000000000000000000",
    );
    expect(TARI_TOKEN_RESOURCE_ADDRESS).toBe(
      "resource_0101010101010101010101010101010101010101010101010101010101010101",
    );
    expect(TARI_TOKEN).toBe(TARI_TOKEN_RESOURCE_ADDRESS);
  });
});
