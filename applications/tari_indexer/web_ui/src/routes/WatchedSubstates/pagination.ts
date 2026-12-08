//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export const WATCHED_SUBSTATES_PAGE_SIZE = 20;
export const MAX_WATCHED_SUBSTATES_OFFSET = 10_000;

export function buildWatchedSubstatesQuery(templateAddress: string, page: number) {
  return {
    template_address: templateAddress,
    limit: BigInt(WATCHED_SUBSTATES_PAGE_SIZE + 1),
    offset: BigInt(page * WATCHED_SUBSTATES_PAGE_SIZE),
  };
}

export function parseWatchedSubstatesPage<T>(
  items: readonly T[],
  page: number,
): { items: T[]; hasNextPage: boolean } {
  const nextOffset = (page + 1) * WATCHED_SUBSTATES_PAGE_SIZE;
  return {
    items: items.slice(0, WATCHED_SUBSTATES_PAGE_SIZE),
    hasNextPage: items.length > WATCHED_SUBSTATES_PAGE_SIZE && nextOffset <= MAX_WATCHED_SUBSTATES_OFFSET,
  };
}
