// Copyright 2025 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import queryClient from "@api/queryClient";
import { type QueryClient, useMutation, useQuery } from "@tanstack/react-query";
import type { WebauthnAlreadyRegisteredResponse } from "@tari-project/ootle-ts-bindings";
import {
  webauthnAlreadyRegistered,
  webauthnListPasskeys,
  webauthnRemovePasskey,
  webauthnRenamePasskey,
} from "@utils/json_rpc";

export const WEBAUTHN_ALREADY_REGISTERED_QUERY_KEY = ["webauthn_already_registered"] as const;
export const WEBAUTHN_PASSKEYS_QUERY_KEY = ["webauthn_passkeys"] as const;

export const shouldRefetchWebauthnRegistrationStatus = (status: string): boolean => status === "error";

export const markWebauthnRegistered = (client: Pick<QueryClient, "setQueryData"> = queryClient): void => {
  client.setQueryData<WebauthnAlreadyRegisteredResponse>(WEBAUTHN_ALREADY_REGISTERED_QUERY_KEY, {
    registered: true,
  });
};

const refetchPasskeys = () => queryClient.invalidateQueries({ queryKey: WEBAUTHN_PASSKEYS_QUERY_KEY });

export const useWebauthnAlreadyRegistered = () => {
  return useQuery({
    queryKey: WEBAUTHN_ALREADY_REGISTERED_QUERY_KEY,
    queryFn: () => {
      return webauthnAlreadyRegistered();
    },
    refetchInterval: false,
    refetchOnWindowFocus: (query) => shouldRefetchWebauthnRegistrationStatus(query.state.status),
    refetchOnReconnect: (query) => shouldRefetchWebauthnRegistrationStatus(query.state.status),
    notifyOnChangeProps: ["data", "error"],
    retryOnMount: false,
    retry: false,
  });
};

export const useWebauthnListPasskeys = () => {
  return useQuery({
    queryKey: WEBAUTHN_PASSKEYS_QUERY_KEY,
    queryFn: () => webauthnListPasskeys({}),
  });
};

export const useWebauthnRenamePasskey = () => {
  return useMutation({
    mutationFn: ({ id, label }: { id: number; label: string }) => webauthnRenamePasskey({ id, label }),
    onSettled: refetchPasskeys,
  });
};

export const useWebauthnRemovePasskey = () => {
  return useMutation({
    mutationFn: (id: number) => webauthnRemovePasskey({ id }),
    onSettled: refetchPasskeys,
  });
};
