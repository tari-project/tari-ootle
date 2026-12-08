//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { buildSidebarNavItems } from "../src/components/menuItemsHelpers.ts";

describe("buildSidebarNavItems", () => {
  it("always includes Home with end: true even while databases are undefined or empty", () => {
    assert.deepEqual(buildSidebarNavItems(undefined), [
      { key: "home", title: "Home", link: "/", end: true, iconKind: "home" },
    ]);
    assert.deepEqual(buildSidebarNavItems([]), [
      { key: "home", title: "Home", link: "/", end: true, iconKind: "home" },
    ]);
  });

  it("builds URL-encoded database items with end: false, stable keys, and group icon kinds", () => {
    const items = buildSidebarNavItems([
      { name: "state_store", group: null },
      { name: "test db/1", group: "test" },
    ]);
    assert.deepEqual(items, [
      { key: "home", title: "Home", link: "/", end: true, iconKind: "home" },
      {
        key: "db:state_store",
        title: "state_store",
        link: "/databases/state_store",
        end: false,
        iconKind: "database",
      },
      {
        key: "db:test db/1",
        title: "test db/1",
        link: "/databases/test%20db%2F1",
        end: false,
        iconKind: "test",
      },
    ]);
  });
});
