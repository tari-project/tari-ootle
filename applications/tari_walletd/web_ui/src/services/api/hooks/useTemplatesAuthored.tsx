// Copyright 2025 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import { useQuery } from "@tanstack/react-query";
import { TemplatesListAuthoredRequest } from "@tari-project/ootle-ts-bindings";
import { templatesListAuthored } from "@utils/json_rpc";

export const TEMPLATES_LIST_AUTHORED_QUERY_KEY = ["templates_list_authored"] as const;

export function buildListTemplatesAuthoredQueryOptions(
  request: TemplatesListAuthoredRequest,
  options?: { enabled?: boolean },
) {
  return {
    queryKey: [...TEMPLATES_LIST_AUTHORED_QUERY_KEY, request] as const,
    queryFn: () => {
      return templatesListAuthored(request);
    },
    enabled: options?.enabled,
    refetchInterval: false as const,
    retryOnMount: false,
    retry: false,
  };
}

export const useListTemplatesAuthored = (request: TemplatesListAuthoredRequest, options?: { enabled?: boolean }) => {
  return useQuery(buildListTemplatesAuthoredQueryOptions(request, options));
};
