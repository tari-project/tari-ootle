// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import { QueryClient } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";

const { useQueryMock, setQueryDataMock, invalidateQueriesMock } = vi.hoisted(() => ({
  useQueryMock: vi.fn((options: unknown) => options),
  setQueryDataMock: vi.fn(),
  invalidateQueriesMock: vi.fn(),
}));

vi.mock("@tanstack/react-query", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@tanstack/react-query")>();
  return {
    ...actual,
    useQuery: useQueryMock,
    useMutation: vi.fn((options: unknown) => options),
  };
});

vi.mock("@api/queryClient", () => ({
  default: {
    setQueryData: setQueryDataMock,
    invalidateQueries: invalidateQueriesMock,
  },
}));

vi.mock("@utils/json_rpc", () => ({
  webauthnAlreadyRegistered: vi.fn(),
  webauthnListPasskeys: vi.fn(),
  webauthnRemovePasskey: vi.fn(),
  webauthnRenamePasskey: vi.fn(),
}));

import {
  WEBAUTHN_ALREADY_REGISTERED_QUERY_KEY,
  markWebauthnRegistered,
  shouldRefetchWebauthnRegistrationStatus,
  useWebauthnAlreadyRegistered,
} from "./useWebauthn";

describe("useWebauthnAlreadyRegistered", () => {
  beforeEach(() => {
    useQueryMock.mockClear();
    setQueryDataMock.mockClear();
  });

  it("refetches on window focus or reconnect only when the query is in an error state", () => {
    expect(shouldRefetchWebauthnRegistrationStatus("error")).toBe(true);
    expect(shouldRefetchWebauthnRegistrationStatus("success")).toBe(false);
    expect(shouldRefetchWebauthnRegistrationStatus("pending")).toBe(false);

    const options = useWebauthnAlreadyRegistered() as unknown as {
      refetchOnWindowFocus: (query: { state: { status: string } }) => boolean;
      refetchOnReconnect: (query: { state: { status: string } }) => boolean;
    };

    expect(options.refetchOnWindowFocus({ state: { status: "success" } })).toBe(false);
    expect(options.refetchOnWindowFocus({ state: { status: "error" } })).toBe(true);
    expect(options.refetchOnReconnect({ state: { status: "success" } })).toBe(false);
    expect(options.refetchOnReconnect({ state: { status: "error" } })).toBe(true);
  });

  it("updates cached registration status to registered once registration finishes", () => {
    const client = new QueryClient();
    client.setQueryData(WEBAUTHN_ALREADY_REGISTERED_QUERY_KEY, { registered: false });

    markWebauthnRegistered(client);

    expect(client.getQueryData(WEBAUTHN_ALREADY_REGISTERED_QUERY_KEY)).toEqual({ registered: true });
  });
});
