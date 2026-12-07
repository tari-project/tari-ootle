//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { buildTimeChipDisplay } from "../src/routes/RecentTransactions/components/timeChipHelpers.ts";

describe("buildTimeChipDisplay", () => {
  it("returns null when timeAgo is empty so no blank chip is rendered", () => {
    assert.equal(buildTimeChipDisplay("", ""), null);
    assert.equal(buildTimeChipDisplay("", "Dec 7, 2026, 10:00:00 AM"), null);
  });

  it("formats the Created at tooltip when formattedTimestamp is present", () => {
    assert.deepEqual(buildTimeChipDisplay("5 mins ago", "Dec 7, 2026, 10:00:00 AM"), {
      label: "5 mins ago",
      tooltip: "Created at: Dec 7, 2026, 10:00:00 AM",
    });
  });

  it("omits the Created at prefix when formattedTimestamp is empty", () => {
    assert.deepEqual(buildTimeChipDisplay("5 mins ago", ""), {
      label: "5 mins ago",
      tooltip: "",
    });
  });
});
