// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import { decodeOotleAddressOrNull, TemplatesListAuthoredRequest } from "@tari-project/ootle-ts-bindings";

export function extractAuthorPublicKey(ootleAddress: string | null | undefined): string | null {
  if (!ootleAddress) {
    return null;
  }
  return decodeOotleAddressOrNull(ootleAddress)?.accountPublicKey ?? null;
}

export function buildAuthoredTemplatesQuery(
  authorPublicKey: string | null,
  page: number,
  pageSize: number,
): { request: TemplatesListAuthoredRequest; enabled: boolean } {
  return {
    request: {
      author_public_key: authorPublicKey,
      page,
      page_size: pageSize,
    },
    enabled: authorPublicKey !== null,
  };
}

export function resolveTemplatePagination(
  page: number,
  rowsPerPage: number,
  totalTemplates: bigint | number | null | undefined,
): { count: number; currentPage: number } {
  const numericTotal = totalTemplates == null ? 0 : Number(totalTemplates);
  const count = Number.isFinite(numericTotal) && numericTotal > 0 ? Math.floor(numericTotal) : 0;
  if (count <= 0 || rowsPerPage <= 0 || page <= 0) {
    return { count, currentPage: 0 };
  }
  const maxPage = Math.max(0, Math.ceil(count / rowsPerPage) - 1);
  return { count, currentPage: Math.min(page, maxPage) };
}
