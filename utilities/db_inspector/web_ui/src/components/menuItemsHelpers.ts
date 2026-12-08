//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export interface DatabaseNavInput {
  name: string;
  group: string | null;
}

export interface SidebarNavItem {
  key: string;
  title: string;
  link: string;
  end: boolean;
  iconKind: "home" | "test" | "database";
}

export function buildSidebarNavItems(databases: readonly DatabaseNavInput[] | undefined): SidebarNavItem[] {
  const databaseItems: SidebarNavItem[] = (databases ?? []).map((db) => ({
    key: `db:${db.name}`,
    title: db.name,
    link: `/databases/${encodeURIComponent(db.name)}`,
    end: false,
    iconKind: db.group === "test" ? "test" : "database",
  }));

  return [
    {
      key: "home",
      title: "Home",
      link: "/",
      end: true,
      iconKind: "home",
    },
    ...databaseItems,
  ];
}
