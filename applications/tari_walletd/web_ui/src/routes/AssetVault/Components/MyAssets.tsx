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

import { useErrorNotification } from "@/contexts/ErrorNotificationContext";
import { refreshAccountsBalances, useAccountsGetDefault } from "@api/hooks/useAccounts";
import queryClient from "@api/queryClient";
import Loading from "@components/Loading";
import PageHeader from "@components/PageHeader";
import { InnerHeading, StyledPaper } from "@components/StyledComponents";
import { Refresh } from "@mui/icons-material";
import Alert from "@mui/material/Alert";
import Button from "@mui/material/Button";
import Grid from "@mui/material/Grid";
import IconButton from "@mui/material/IconButton";
import { useTheme } from "@mui/material/styles";
import Transactions from "@routes/Transactions/Transactions";
import useAccountStore, { setAccount, setOotleAddress } from "@store/accountStore";
import { substateIdToString } from "@tari-project/ootle-ts-bindings";
import { useEffect } from "react";
import { Navigate } from "react-router-dom";
import AccountDetails from "./AccountDetails";
import ActionMenu from "./ActionMenu";
import Assets from "./Assets";
import { formatWalletActionError, resolveMyAssetsView } from "./myAssetsHelpers";

function MyAssets() {
  const theme = useTheme();
  const { showError } = useErrorNotification();

  const account = useAccountStore((s) => s.account);
  const { data: defaultAccount, error, refetch } = useAccountsGetDefault(!account);
  const refreshBalances = refreshAccountsBalances();

  useEffect(() => {
    if (!account && defaultAccount) {
      setAccount(defaultAccount.account);
      setOotleAddress(defaultAccount.address);
    }
  }, [account, defaultAccount]);

  const view = resolveMyAssetsView({ account, error });

  if (view.kind === "redirect-onboarding") {
    return <Navigate replace to={"/onboarding"} />;
  }

  if (view.kind === "error") {
    return (
      <Grid size={12}>
        <Alert
          severity="error"
          variant="standard"
          action={
            <Button color="inherit" size="small" onClick={() => void refetch()}>
              Retry
            </Button>
          }
        >
          {view.message}
        </Alert>
      </Grid>
    );
  }

  if (view.kind === "loading") {
    return <Loading />;
  }

  const activeAccount = view.account;
  const handleRefreshClicked = () => {
    refreshBalances.mutate(substateIdToString(activeAccount.component_address), {
      onError: (refreshError) => {
        showError(formatWalletActionError(refreshError, "Failed to refresh account balances."));
      },
    });
    queryClient.invalidateQueries({
      predicate: (query) => {
        const key = query.queryKey[0];
        return typeof key === "string" && (key === "nfts" || key === "list_nfts" || key === "nfts_list");
      },
    });
  };

  return (
    <>
      <PageHeader title="My Assets" rightComponent={<ActionMenu />} />

      <Grid size={12}>
        <StyledPaper>
          <InnerHeading>Account Details</InnerHeading>
          <AccountDetails />
        </StyledPaper>
      </Grid>
      <Grid size={12}>
        <StyledPaper>
          <InnerHeading>
            Assets
            <IconButton
              title="Refresh all accounts"
              color="primary"
              disabled={refreshBalances.isPending}
              onClick={handleRefreshClicked}
              size="small"
              sx={{
                marginLeft: theme.spacing(1),
              }}
            >
              <Refresh />
            </IconButton>
          </InnerHeading>
          <Assets account={activeAccount} />
        </StyledPaper>
      </Grid>
      <Grid size={12}>
        <StyledPaper>
          <InnerHeading>Transactions</InnerHeading>
          <Transactions account={activeAccount} />
        </StyledPaper>
      </Grid>
    </>
  );
}

export default MyAssets;
