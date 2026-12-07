//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export interface BreadcrumbRoute {
  label: string;
  path: string;
  dynamic: boolean;
}

export const breadcrumbRoutes: BreadcrumbRoute[] = [
  {
    label: "Home",
    path: "/",
    dynamic: false,
  },
  {
    label: "Connections",
    path: "/connections",
    dynamic: false,
  },
  {
    label: "Economics",
    path: "/economics",
    dynamic: false,
  },
  {
    label: "Transactions",
    path: "/transactions",
    dynamic: false,
  },
  {
    label: "Transaction",
    path: "/transactions/:transaction_id",
    dynamic: true,
  },
  {
    label: "Events",
    path: "/events",
    dynamic: false,
  },
  {
    label: "Substates",
    path: "/substates",
    dynamic: false,
  },
  {
    label: "Templates",
    path: "/templates",
    dynamic: false,
  },
  {
    label: "Watched Substates",
    path: "/watched",
    dynamic: false,
  },
  {
    label: "Validators",
    path: "/validators",
    dynamic: false,
  },
  {
    label: "Sync",
    path: "/sync",
    dynamic: false,
  },
  {
    label: "Transaction Receipts",
    path: "/transaction-receipts",
    dynamic: false,
  },
  {
    label: "Transaction Receipt",
    path: "/transaction-receipts/:receipt_address",
    dynamic: true,
  },
  {
    label: "Resources",
    path: "/:resourceAddress",
    dynamic: true,
  },
  {
    label: "Error",
    path: "*",
    dynamic: false,
  },
];
