//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import { beforeEach, describe, expect, it } from "vitest";
import { useNftTransferStore } from "./nftTransferStore";

describe("useNftTransferStore", () => {
  beforeEach(() => {
    useNftTransferStore.getState().resetState();
  });

  it("tracks targetAccountAddress validity so isFormValid reflects valid transfers", () => {
    const store = useNftTransferStore.getState();
    store.initializeFormState({ String: "nft_1" }, "resource_01" as never, "component_01");

    expect(useNftTransferStore.getState().validity.targetAccountAddress).toBe(false);
    expect(useNftTransferStore.getState().isFormValid()).toBe(false);

    useNftTransferStore.getState().updateFormValue("targetAccountAddress", "otl_loc_valid", true);
    expect(useNftTransferStore.getState().validity.targetAccountAddress).toBe(true);
    expect(useNftTransferStore.getState().isFormValid()).toBe(true);

    useNftTransferStore.getState().updateFormValue("targetAccountAddress", "not-an-address", false);
    expect(useNftTransferStore.getState().validity.targetAccountAddress).toBe(false);
    expect(useNftTransferStore.getState().isFormValid()).toBe(false);
  });

  it("does not add non-validity form keys to validity", () => {
    useNftTransferStore.getState().initializeFormState({ String: "nft_1" }, "resource_01" as never, "component_01");
    useNftTransferStore.getState().updateFormValue("targetAccountAddress", "otl_loc_valid", true);
    useNftTransferStore.getState().updateFormValue("maxFee", "500", false);

    expect(useNftTransferStore.getState().isFormValid()).toBe(true);
    expect(Object.keys(useNftTransferStore.getState().validity).sort()).toEqual([
      "nfts",
      "payerAccount",
      "targetAccountAddress",
    ]);
  });
});
