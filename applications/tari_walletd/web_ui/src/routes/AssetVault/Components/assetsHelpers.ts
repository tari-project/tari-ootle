//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export function clampNftPage(page: number, totalCount: number, rowsPerPage: number): number {
  if (totalCount <= 0 || rowsPerPage <= 0 || page <= 0) {
    return 0;
  }
  const maxPage = Math.ceil(totalCount / rowsPerPage) - 1;
  return Math.min(page, maxPage);
}
export function paginateNfts<T>(
  items: readonly T[] | undefined,
  page: number,
  rowsPerPage: number,
): { currentPage: number; totalCount: number; pageItems: T[] } {
  const totalCount = items?.length ?? 0;
  const currentPage = clampNftPage(page, totalCount, rowsPerPage);
  const startIndex = currentPage * rowsPerPage;
  const pageItems = items ? items.slice(startIndex, startIndex + rowsPerPage) : [];
  return { currentPage, totalCount, pageItems };
}

export function shouldSyncNftPage(hasData: boolean, page: number, clampedPage: number): boolean {
  return hasData && clampedPage !== page;
}
