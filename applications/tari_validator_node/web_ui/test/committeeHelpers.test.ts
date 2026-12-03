//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { loadCommitteeMembers, parseCommitteeRange } from "../src/routes/Committees/committeeHelpers.ts";

describe("parseCommitteeRange", () => {
  it("parses a two-part comma-separated range and trims whitespace", () => {
    assert.deepEqual(parseCommitteeRange("0000,ffff"), { begin: "0000", end: "ffff" });
    assert.deepEqual(parseCommitteeRange(" 0000 , ffff "), { begin: "0000", end: "ffff" });
  });

  it("rejects missing, empty, or extra segments", () => {
    assert.equal(parseCommitteeRange(undefined), null);
    assert.equal(parseCommitteeRange(""), null);
    assert.equal(parseCommitteeRange("0000"), null);
    assert.equal(parseCommitteeRange("0000,"), null);
    assert.equal(parseCommitteeRange(",ffff"), null);
    assert.equal(parseCommitteeRange("0000,1111,ffff"), null);
  });
});

describe("loadCommitteeMembers", () => {
  it("queries get_committee using the route range begin address", async () => {
    const calls: Array<{ epoch: number; substate_address: string }> = [];
    const members = await loadCommitteeMembers(7, { begin: "1000", end: "1fff" }, async (req) => {
      calls.push(req);
      return { committee: { members: [{ public_key: "pk1" }] } };
    });
    assert.deepEqual(calls, [{ epoch: 7, substate_address: "1000" }]);
    assert.deepEqual(members, [{ public_key: "pk1" }]);
  });

  it("skips RPC calls when epoch or range is missing", async () => {
    let called = false;
    const fetchCommittee = async () => {
      called = true;
      return { committee: { members: [{ public_key: "pk1" }] } };
    };
    assert.equal(await loadCommitteeMembers(undefined, { begin: "1000", end: "1fff" }, fetchCommittee), null);
    assert.equal(await loadCommitteeMembers(7, null, fetchCommittee), null);
    assert.equal(called, false);
  });

  it("throws when the committee response has no members", async () => {
    await assert.rejects(
      () => loadCommitteeMembers(7, { begin: "1000", end: "1fff" }, async () => ({ committee: { members: [] } })),
      /Committee members not found/,
    );
  });
});
