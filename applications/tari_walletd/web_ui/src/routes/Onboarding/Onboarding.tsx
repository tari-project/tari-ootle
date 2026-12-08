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

import { useAccountsCreate, useAccountsGetDefault } from "@api/hooks/useAccounts";
import Loading from "@components/Loading";
import Alert from "@mui/material/Alert";
import Box from "@mui/material/Box";
import Button from "@mui/material/Button";
import Grid from "@mui/material/Grid";
import TextField from "@mui/material/TextField";
import Typography from "@mui/material/Typography";
import { useTheme } from "@mui/material/styles";
import useAccountStore, { setAccount, setOotleAddress } from "@store/accountStore";
import { FormEvent, useEffect, useState } from "react";
import { Form, Navigate } from "react-router-dom";
import {
  formatOnboardingCreateError,
  normalizeOnboardingAccountName,
  resolveOnboardingView,
} from "./onboardingHelpers";

function Onboarding() {
  const { mutate, isPending } = useAccountsCreate();
  const { account, setPopup } = useAccountStore();
  const theme = useTheme();
  const [accountFormState, setAccountFormState] = useState({
    accountName: "",
  });
  const [retrying, setRetrying] = useState(false);
  const { data: defaultAccount, error, refetch } = useAccountsGetDefault(!account);

  useEffect(() => {
    if (!account && defaultAccount) {
      setAccount(defaultAccount.account);
      setOotleAddress(defaultAccount.address);
    }
  }, [account, defaultAccount]);

  const handleRetry = () => {
    if (retrying) {
      return;
    }
    setRetrying(true);
    void refetch().finally(() => {
      setRetrying(false);
    });
  };

  const view = resolveOnboardingView({ account, defaultAccount, error });

  if (view.kind === "redirect-home") {
    return <Navigate replace to={"/"} />;
  }

  if (view.kind === "error") {
    console.error(error);
    return (
      <Grid size={12}>
        <Alert
          severity="error"
          variant="standard"
          action={
            <Button color="inherit" size="small" disabled={retrying} onClick={handleRetry}>
              {retrying ? "Retrying..." : "Retry"}
            </Button>
          }
        >
          Error loading account: {view.message}
        </Alert>
      </Grid>
    );
  }

  if (view.kind === "loading") {
    return <Loading />;
  }

  const trimmedAccountName = normalizeOnboardingAccountName(accountFormState.accountName);

  const handleCreateAccount = (e: FormEvent) => {
    e.preventDefault();
    if (isPending || !trimmedAccountName) {
      return;
    }
    mutate(
      {
        accountName: trimmedAccountName,
      },
      {
        onSuccess: (resp) => {
          setAccount(resp.account);
          setOotleAddress(resp.address);
        },
        onError: (err) => {
          setPopup({ title: "Account create failed: " + formatOnboardingCreateError(err), error: true });
        },
      },
    );
  };

  const onAccountChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    setAccountFormState({
      ...accountFormState,
      [e.target.name]: e.target.value,
    });
  };

  if (isPending) {
    return <Loading />;
  }

  return (
    <>
      <Grid size={12}>
        <Box
          style={{
            display: "flex",
            justifyContent: "center",
            alignItems: "center",
            flexDirection: "column",
            width: "100%",
            height: "calc(100vh - 200px)",
            minHeight: 400,
            gap: theme.spacing(3),
          }}
        >
          <Box
            style={{
              display: "flex",
              justifyContent: "center",
              alignItems: "center",
              flexDirection: "column",
              gap: 0,
              maxWidth: 600,
            }}
          >
            <Typography
              variant="h3"
              style={{
                textAlign: "center",
              }}
            >
              Welcome to the Tari Asset Vault
            </Typography>
            <Typography
              variant="h5"
              style={{
                textAlign: "center",
              }}
            >
              Give your account a friendly name to get started
            </Typography>
            <Form
              onSubmit={handleCreateAccount}
              className="flex-container"
              style={{
                flexDirection: "column",
                marginTop: theme.spacing(3),
              }}
            >
              <TextField
                name="accountName"
                label="Account Name"
                value={accountFormState.accountName}
                onChange={onAccountChange}
                style={{ flexGrow: 1 }}
              />
              <Button variant="contained" type="submit" disabled={isPending || !trimmedAccountName}>
                Create Account
              </Button>
            </Form>
          </Box>
        </Box>
      </Grid>
    </>
  );
}

export default Onboarding;
