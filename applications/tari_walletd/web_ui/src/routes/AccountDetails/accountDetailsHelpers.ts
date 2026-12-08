//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export interface PaginatedNfts<T> {
  displayedNfts: T[];
  hasMore: boolean;
  estimatedTotal: number;
}

/**
 * Slices a `rowsPerPage + 1` lookahead NFT fetch down to the current page and computes
 * an accurate pagination total without enabling a phantom next page on exact multiples.
 */
export function paginateNfts<T>(fetchedNfts: T[] | undefined, page: number, rowsPerPage: number): PaginatedNfts<T> {
  const items = fetchedNfts ?? [];
  const hasMore = rowsPerPage > 0 && items.length > rowsPerPage;
  const displayedNfts = hasMore ? items.slice(0, rowsPerPage) : items;
  const estimatedTotal = hasMore ? (page + 1) * rowsPerPage + 1 : page * rowsPerPage + displayedNfts.length;

  return { displayedNfts, hasMore, estimatedTotal };
}

/**
 * Returns true when a settled NFT query on a page past page 0 returned no items,
 * meaning the view should step back to the previous page instead of staying trapped.
 */
export function shouldStepBackNftPage(
  page: number,
  displayedCount: number,
  isFetching: boolean,
  isError: boolean,
  hasData: boolean,
): boolean {
  return !isFetching && !isError && hasData && page > 0 && displayedCount === 0;
}
