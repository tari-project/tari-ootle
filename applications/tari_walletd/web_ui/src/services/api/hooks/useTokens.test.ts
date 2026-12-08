// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import { beforeEach, describe, expect, it, vi } from "vitest";

const { useMutationMock, invalidateQueriesMock } = vi.hoisted(() => ({
  useMutationMock: vi.fn((options: unknown) => options),
  invalidateQueriesMock: vi.fn(),
}));

vi.mock("@tanstack/react-query", () => ({
  useMutation: useMutationMock,
  useQuery: vi.fn((options: unknown) => options),
}));

vi.mock("@api/queryClient", () => ({
  default: {
    invalidateQueries: invalidateQueriesMock,
  },
}));

vi.mock("@utils/json_rpc", () => ({
  authGetAllJwt: vi.fn(),
  authRevoke: vi.fn(),
}));

import { JWTS_LIST_QUERY_KEY, useAuthRevokeToken } from "./useTokens";

describe("useAuthRevokeToken", () => {
  beforeEach(() => {
    useMutationMock.mockClear();
    invalidateQueriesMock.mockClear();
  });

  it("returns the invalidateQueries promise from onSettled", async () => {
    let resolveInvalidation!: () => void;
    const pendingInvalidation = new Promise<void>((resolve) => {
      resolveInvalidation = resolve;
    });
    invalidateQueriesMock.mockReturnValue(pendingInvalidation);

    const options = useAuthRevokeToken() as unknown as {
      onSettled: () => Promise<void>;
    };

    const settledPromise = options.onSettled();
    expect(invalidateQueriesMock).toHaveBeenCalledWith({ queryKey: JWTS_LIST_QUERY_KEY });
    expect(settledPromise).toBe(pendingInvalidation);

    resolveInvalidation();
    await expect(settledPromise).resolves.toBeUndefined();
  });
});
