//  Copyright 2022. The Tari Project
//
//  Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//  following conditions are met:
//
//  1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//  disclaimer.
//
//  2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//  following disclaimer in the documentation and/or other materials provided with the distribution.
//
//  3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//  products derived from this software without specific prior written permission.
//
//  THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//  INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//  DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//  SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//  SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//  WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//  USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

import { ApiError } from "@api/helpers/types";
import { TEMPLATES_LIST_AUTHORED_QUERY_KEY } from "@api/hooks/useTemplatesAuthored";
import queryClient from "@api/queryClient";
import { type QueryClient, useMutation, useQuery } from "@tanstack/react-query";
import type { TransactionGetAllRequest } from "@tari-project/ootle-ts-bindings";
import {
  transactionsGet,
  transactionsGetAll,
  transactionsPublishTemplate,
  transactionsSubmitManifest,
} from "@utils/json_rpc";

export const useTransactionDetails = (hash: string) => {
  return useQuery({
    queryKey: ["transaction_details", hash],
    queryFn: () => {
      return transactionsGet({ transaction_id: hash });
    },
  });
};

export const useGetAllTransactions = (req: TransactionGetAllRequest) => {
  return useQuery({
    queryKey: ["transactions", req.status, req.account],
    queryFn: () => transactionsGetAll(req),
    refetchInterval: 5000,
    placeholderData: (previousData) => previousData,
  });
};

export function invalidateAfterTemplatePublish(client: Pick<QueryClient, "invalidateQueries"> = queryClient) {
  client.invalidateQueries({ queryKey: ["transactions"] });
  client.invalidateQueries({ queryKey: ["accounts_balances"] });
  client.invalidateQueries({ queryKey: TEMPLATES_LIST_AUTHORED_QUERY_KEY });
}

export const usePublishTemplate = () => {
  return useMutation({
    mutationFn: transactionsPublishTemplate,
    onError: (error: ApiError) => {
      console.error(error);
    },
    onSettled: () => {
      invalidateAfterTemplatePublish();
    },
  });
};
export const useSubmitManifest = () => {
  return useMutation({
    mutationFn: transactionsSubmitManifest,
    onError: (error: ApiError) => {
      console.error(error);
    },
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: ["transactions"] });
      queryClient.invalidateQueries({ queryKey: ["accounts_balances"] });
    },
  });
};
