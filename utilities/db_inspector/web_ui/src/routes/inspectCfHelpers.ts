//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

export interface CfPagination {
  page: number;
  pageSize: number;
  query?: string;
}

export interface CfSortItem {
  field: string;
  sort?: "asc" | "desc" | null;
}

export interface NormalizedCfSortItem {
  field: string;
  sort: "asc" | "desc";
}

export type CfQueryParams = {
  limit: number;
  page: number;
  query: string;
  desc: boolean;
};

export const DEFAULT_CF_SORT_MODEL: NormalizedCfSortItem[] = [{ field: "id", sort: "desc" }];

export function normalizeCfSortModel(sortModel: readonly CfSortItem[]): NormalizedCfSortItem[] {
  const first = sortModel[0];
  const direction = first?.sort === "asc" ? "asc" : "desc";
  return [{ field: "id", sort: direction }];
}

export function isDescendingSort(sortModel: readonly CfSortItem[]): boolean {
  return sortModel[0]?.sort !== "asc";
}

export function buildCfQueryParams(pagination: CfPagination, sortModel: readonly CfSortItem[]): CfQueryParams {
  return {
    limit: pagination.pageSize,
    page: pagination.page,
    query: pagination.query || "",
    desc: isDescendingSort(sortModel),
  };
}
