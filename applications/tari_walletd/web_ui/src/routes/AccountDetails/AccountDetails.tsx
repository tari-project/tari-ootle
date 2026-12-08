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
import { accountBalancesQueryKey } from "@api/hooks/accountQueryKeys";
import { useNFTsList } from "@api/hooks/useNfts";
import queryClient from "@api/queryClient";
import AccountName from "@components/AccountName";
import CopyAddress from "@components/CopyAddress";
import FetchStatusCheck from "@components/FetchStatusCheck";
import Loading from "@components/Loading";
import PageHeading from "@components/PageHeading";
import { DataTableCell, InnerHeading, StyledPaper } from "@components/StyledComponents";
import { Box, Button, Collapse, TextField } from "@mui/material";
import Grid from "@mui/material/Grid";
import Table from "@mui/material/Table";
import TableBody from "@mui/material/TableBody";
import TableCell from "@mui/material/TableCell";
import TableContainer from "@mui/material/TableContainer";
import TableHead from "@mui/material/TableHead";
import TableRow from "@mui/material/TableRow";
import NftList from "@routes/AssetVault/NFTs/NFTList";
import {
  BalanceEntry,
  ComponentAddress,
  decodeOotleAddressOrNull,
  substateIdToString,
} from "@tari-project/ootle-ts-bindings";
import { Currency } from "@utils/currency";
import { formatCurrency, handleChangePage, handleChangeRowsPerPage } from "@utils/helpers";
import { accountsAssociateStealthResource } from "@utils/json_rpc";
import { useEffect, useMemo, useState } from "react";
import { IoAdd } from "react-icons/io5";
import { Form, useParams } from "react-router-dom";
import { useErrorNotification } from "../../contexts/ErrorNotificationContext";
import { useAccountsGet, useAccountsGetBalances } from "../../services/api/hooks/useAccounts";
import { paginateNfts, shouldStepBackNftPage } from "./accountDetailsHelpers";
import { BalanceChangeHistory, BalanceChangeHistoryAction } from "./BalanceChangeHistory";

function BalanceRow({ balance, accountAddress }: { balance: BalanceEntry; accountAddress: ComponentAddress }) {
  const currency = {
    symbol: balance.token_symbol || "",
    decimals: balance.divisibility,
  } as Currency;

  return (
    <TableRow key={balance.resource_address}>
      <DataTableCell>
        <CopyAddress address={balance.resource_address} display={balance.token_symbol || balance.resource_address} />
      </DataTableCell>
      <DataTableCell>{balance.resource_type}</DataTableCell>
      <DataTableCell>{formatCurrency(balance.balance, currency)}</DataTableCell>
      <DataTableCell>{formatCurrency(balance.confidential_balance, currency)}</DataTableCell>
      <DataTableCell>
        <BalanceChangeHistoryAction
          accountAddress={accountAddress}
          resourceAddress={balance.resource_address}
          resourceLabel={balance.token_symbol}
        />
      </DataTableCell>
    </TableRow>
  );
}

function AccountDetailsLayout() {
  const { id: accountAddr } = useParams();
  return <AccountDetailsContent key={accountAddr} accountAddr={accountAddr!} />;
}

function AccountDetailsContent({ accountAddr }: { accountAddr: string }) {
  const accountAddress = substateIdToString(accountAddr) as ComponentAddress;
  const [showAddStealth, setShowAddStealth] = useState(false);
  const [stealthResource, setStealthResource] = useState({ newResourceAddress: "" });
  const [isAddingStealth, setIsAddingStealth] = useState(false);
  const [nftPage, setNftPage] = useState(0);
  const [nftRowsPerPage, setNftRowsPerPage] = useState(12);
  const { showError, showSuccess } = useErrorNotification();

  const {
    data: balancesData,
    isLoading: balancesIsLoading,
    isError: balancesIsError,
    error: balancesError,
  } = useAccountsGetBalances(accountAddress);

  const {
    data: accountsData,
    isLoading: accountsIsLoading,
    isError: accountsIsError,
    error: accountsError,
  } = useAccountsGet(accountAddr);

  const offset = nftPage * nftRowsPerPage;
  const {
    data: nftsListData,
    isLoading: nftsListIsLoading,
    isFetching: nftsListIsFetching,
    isError: nftsListIsError,
    error: nftsListError,
    refetch: refetchNfts,
  } = useNFTsList(accountAddress, offset, nftRowsPerPage + 1);

  const { displayedNfts, estimatedTotal } = useMemo(
    () => paginateNfts(nftsListData?.nfts, nftPage, nftRowsPerPage),
    [nftsListData?.nfts, nftPage, nftRowsPerPage],
  );

  const slicedNftsListData = useMemo(
    () => (nftsListData ? { ...nftsListData, nfts: displayedNfts } : undefined),
    [nftsListData, displayedNfts],
  );

  useEffect(() => {
    if (
      shouldStepBackNftPage(nftPage, displayedNfts.length, nftsListIsFetching, nftsListIsError, Boolean(nftsListData))
    ) {
      setNftPage((prev) => Math.max(0, prev - 1));
    }
  }, [nftPage, displayedNfts.length, nftsListIsFetching, nftsListIsError, nftsListData]);

  const onStealthResourceChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    setStealthResource({ ...stealthResource, [event.target.name]: event.target.value });
  };

  const handleCancelAddStealth = () => {
    setStealthResource({ newResourceAddress: "" });
    setShowAddStealth(false);
  };

  const onSubmitAddStealthResource = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const resourceAddress = stealthResource.newResourceAddress.trim();
    if (isAddingStealth || !resourceAddress) {
      return;
    }
    setIsAddingStealth(true);
    try {
      await accountsAssociateStealthResource({
        account: { ComponentAddress: accountAddr },
        resource_address: resourceAddress,
      });
      setStealthResource({ newResourceAddress: "" });
      setShowAddStealth(false);
      showSuccess("Stealth resource associated with account");
      void queryClient.invalidateQueries({ queryKey: accountBalancesQueryKey(accountAddress) });
    } catch (error: unknown) {
      showError(error instanceof Error && error.message ? error.message : "Failed to associate stealth resource");
    } finally {
      setIsAddingStealth(false);
    }
  };

  if (accountsIsLoading) {
    return <Loading />;
  }

  return (
    <>
      {accountsIsError && <div>Error loading account: {accountsError?.message}</div>}
      {balancesIsError && <div>Error loading balances: {balancesError?.message}</div>}
      {nftsListIsError && <div>Error loading NFTs: {nftsListError?.message}</div>}

      <Grid size={12}>
        <PageHeading>Account Details</PageHeading>
      </Grid>
      <Grid size={12}>
        <StyledPaper>
          <Button
            variant="outlined"
            startIcon={<IoAdd />}
            title="Associates a stealth resource with this account. This will enable periodic scans for this resource"
            disabled={isAddingStealth}
            onClick={() => {
              if (showAddStealth) {
                handleCancelAddStealth();
              } else {
                setShowAddStealth(true);
              }
            }}
          >
            Add Stealth Resource
          </Button>
          <Collapse in={showAddStealth} unmountOnExit>
            <Box mt={2} mb={2}>
              <Form onSubmit={onSubmitAddStealthResource} className="flex-container">
                <TextField
                  name="newResourceAddress"
                  label="Resource Address"
                  value={stealthResource.newResourceAddress}
                  onChange={onStealthResourceChange}
                  disabled={isAddingStealth}
                  style={{ flexGrow: 1 }}
                />
                <Button
                  variant="contained"
                  type="submit"
                  disabled={isAddingStealth || !stealthResource.newResourceAddress.trim()}
                >
                  Add Stealth Resource
                </Button>
                <Button variant="outlined" onClick={handleCancelAddStealth} disabled={isAddingStealth}>
                  Cancel
                </Button>
              </Form>
            </Box>
          </Collapse>
          <TableContainer>
            <Table>
              <TableHead>
                <TableRow>
                  <TableCell>Name</TableCell>
                  <TableCell>Component</TableCell>
                  <TableCell>Address</TableCell>
                  <TableCell>Public Key</TableCell>
                </TableRow>
              </TableHead>
              <TableBody>
                <TableRow>
                  <DataTableCell>
                    <AccountName accountAddress={accountAddr!} currentName={accountsData?.account?.name} />
                  </DataTableCell>
                  <DataTableCell>
                    {accountsData?.account && (
                      <CopyAddress address={substateIdToString(accountsData.account.component_address)} />
                    )}
                  </DataTableCell>
                  <DataTableCell>
                    {" "}
                    {accountsData?.address && <CopyAddress address={accountsData?.address!} />}{" "}
                  </DataTableCell>
                  <DataTableCell>
                    {" "}
                    {accountsData?.address && (
                      <CopyAddress
                        address={decodeOotleAddressOrNull(accountsData?.address!)?.accountPublicKey || "<decode error>"}
                      />
                    )}{" "}
                  </DataTableCell>
                </TableRow>
              </TableBody>
            </Table>
          </TableContainer>
        </StyledPaper>
      </Grid>
      <Grid size={12}>
        <StyledPaper>
          <InnerHeading>Balances</InnerHeading>
          <FetchStatusCheck
            isError={balancesIsError}
            errorMessage={balancesError?.message || "Error fetching data"}
            isLoading={balancesIsLoading}
          >
            <TableContainer>
              <Table>
                <TableHead>
                  <TableRow>
                    <TableCell>Resource</TableCell>
                    <TableCell>Resource Type</TableCell>
                    <TableCell>Revealed Balance</TableCell>
                    <TableCell>Confidential Balance</TableCell>
                    <TableCell>History</TableCell>
                  </TableRow>
                </TableHead>
                <TableBody>
                  {balancesData?.balances.map((balance: BalanceEntry) => (
                    <BalanceRow key={balance.resource_address} balance={balance} accountAddress={accountAddress} />
                  ))}
                </TableBody>
              </Table>
            </TableContainer>
          </FetchStatusCheck>
        </StyledPaper>
      </Grid>
      <Grid size={12}>
        <StyledPaper>
          <InnerHeading>Balance Change History</InnerHeading>
          <BalanceChangeHistory accountAddress={accountAddress} />
        </StyledPaper>
      </Grid>
      <Grid size={12}>
        <StyledPaper>
          <InnerHeading>Account NFTs</InnerHeading>
          <NftList
            nftsListIsError={nftsListIsError}
            nftsListIsFetching={nftsListIsLoading}
            nftsListError={nftsListError as ApiError | null}
            nftsListData={slicedNftsListData}
            totalCount={estimatedTotal}
            page={nftPage}
            rowsPerPage={nftRowsPerPage}
            onPageChange={(event, newPage) => handleChangePage(event, newPage, setNftPage)}
            onRowsPerPageChange={(event) => handleChangeRowsPerPage(event, setNftRowsPerPage, setNftPage)}
            onManualRefresh={() => void refetchNfts()}
          />
        </StyledPaper>
      </Grid>
    </>
  );
}

export default AccountDetailsLayout;
