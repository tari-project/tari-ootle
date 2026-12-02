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

import { useAccountsCreate, useAccountsList, useAccountsSetDefault } from "@api/hooks/useAccounts";
import CopyAddress from "@components/CopyAddress";
import FetchStatusCheck from "@components/FetchStatusCheck";
import { BoxHeading2, DataTableCell } from "@components/StyledComponents";
import { ChevronRight, Star, StarBorder } from "@mui/icons-material";
import AddIcon from "@mui/icons-material/Add";
import Button from "@mui/material/Button";
import Fade from "@mui/material/Fade";
import IconButton from "@mui/material/IconButton";
import Table from "@mui/material/Table";
import TableBody from "@mui/material/TableBody";
import TableCell from "@mui/material/TableCell";
import TableContainer from "@mui/material/TableContainer";
import TableHead from "@mui/material/TableHead";
import TablePagination from "@mui/material/TablePagination";
import TableRow from "@mui/material/TableRow";
import TextField from "@mui/material/TextField";
import Tooltip from "@mui/material/Tooltip";
import { AccountInfo, shortenSubstateId, substateIdToString } from "@tari-project/ootle-ts-bindings";
import { type FormEvent, useEffect, useState } from "react";
import { Form, Link } from "react-router-dom";
import { useErrorNotification } from "../../../contexts/ErrorNotificationContext";

function Account({
  account,
  onSetDefault,
  isSettingDefault,
}: {
  account: AccountInfo;
  onSetDefault: (account: AccountInfo) => void;
  isSettingDefault: boolean;
}) {
  const {
    account: { name, component_address, is_default },
    address,
  } = account;
  return (
    <TableRow>
      <DataTableCell>
        <Link
          to={`/accounts/${substateIdToString(component_address)}`}
          style={{
            textDecoration: "none",
            color: "inherit",
          }}
        >
          {name || shortenSubstateId(component_address)}
        </Link>
      </DataTableCell>
      <DataTableCell>
        <CopyAddress address={substateIdToString(component_address)} />
      </DataTableCell>
      <DataTableCell>
        {account.account.owner_key_id && "Derived" in account.account.owner_key_id
          ? account.account.owner_key_id.Derived.index.toString()
          : "imported"}
      </DataTableCell>
      <DataTableCell>
        <CopyAddress address={address} />
      </DataTableCell>
      <DataTableCell>
        {is_default ? (
          <Tooltip title="Default account">
            <Star color="primary" fontSize="small" data-testid="default-account-indicator" />
          </Tooltip>
        ) : (
          <Tooltip title="Set as default">
            <span>
              <IconButton
                aria-label="Set as default account"
                size="small"
                disabled={isSettingDefault}
                onClick={() => onSetDefault(account)}
              >
                <StarBorder fontSize="small" />
              </IconButton>
            </span>
          </Tooltip>
        )}
      </DataTableCell>
      <DataTableCell>
        <IconButton component={Link} to={`/accounts/${substateIdToString(component_address)}`}>
          <ChevronRight />
        </IconButton>
      </DataTableCell>
    </TableRow>
  );
}

export function clampAccountPage(page: number, total: bigint | number, rowsPerPage: number): number {
  if (rowsPerPage <= 0) {
    return 0;
  }
  const totalCount = typeof total === "bigint" ? Number(total) : total;
  if (!Number.isFinite(totalCount) || totalCount <= 0) {
    return 0;
  }
  const maxPage = Math.max(0, Math.ceil(totalCount / rowsPerPage) - 1);
  return Math.min(Math.max(0, page), maxPage);
}

function Accounts() {
  const [page, setPage] = useState(0);
  const [rowsPerPage, setRowsPerPage] = useState(10);
  const [showAccountDialog, setShowAddAccountDialog] = useState(false);
  const [accountFormState, setAccountFormState] = useState({
    accountName: "",
    signingKeyIndex: "",
    fee: "",
  });
  const {
    data: dataAccountsList,
    isLoading: isLoadingAccountsList,
    isError: isErrorAccountsList,
    error: errorAccountsList,
  } = useAccountsList(page * rowsPerPage, rowsPerPage);

  const totalAccounts = Number(dataAccountsList?.total ?? 0n);
  const effectivePage = dataAccountsList ? clampAccountPage(page, dataAccountsList.total, rowsPerPage) : page;

  useEffect(() => {
    if (dataAccountsList && page !== effectivePage) {
      setPage(effectivePage);
    }
  }, [dataAccountsList, page, effectivePage]);

  const handleChangePage = (_event: unknown, newPage: number) => {
    setPage(newPage);
  };

  const handleChangeRowsPerPage = (event: React.ChangeEvent<HTMLInputElement>) => {
    setRowsPerPage(parseInt(event.target.value, 10));
    setPage(0);
  };

  const { mutateAsync: mutateAddAccount, isPending: isCreatingAccount } = useAccountsCreate();
  const { showError, showSuccess } = useErrorNotification();
  const { mutate: setDefaultAccount, isPending: isSettingDefault } = useAccountsSetDefault();

  const onSetDefault = (account: AccountInfo) => {
    setDefaultAccount(
      { account: account.account.component_address },
      {
        onSuccess: () => showSuccess("Default account updated"),
        onError: (error: unknown) =>
          showError(error instanceof Error ? error.message : "Failed to set default account"),
      },
    );
  };

  const showAddAccountDialog = (setElseToggle: boolean = !showAccountDialog) => {
    setShowAddAccountDialog(setElseToggle);
    setAccountFormState({
      accountName: "",
      signingKeyIndex: "",
      fee: "",
    });
  };

  const onSubmitAddAccount = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const accountName = accountFormState.accountName.trim();
    if (isCreatingAccount || !accountName) {
      return;
    }
    try {
      await mutateAddAccount({ accountName });
      setAccountFormState({
        accountName: "",
        signingKeyIndex: "",
        fee: "",
      });
      setShowAddAccountDialog(false);
      showSuccess("Account created");
    } catch (error: unknown) {
      showError(error instanceof Error ? error.message : "Failed to create account");
    }
  };

  const onAccountChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    e.preventDefault();
    setAccountFormState({
      ...accountFormState,
      [e.target.name]: e.target.value,
    });
  };

  return (
    <>
      <BoxHeading2
        style={{
          display: "flex",
          flexDirection: "column",
          gap: "0.5rem",
        }}
      >
        {showAccountDialog && (
          <Fade in={showAccountDialog}>
            <Form onSubmit={onSubmitAddAccount} className="flex-container">
              <TextField
                name="accountName"
                label="Account Name"
                value={accountFormState.accountName}
                onChange={onAccountChange}
                style={{ flexGrow: 1 }}
                disabled={isCreatingAccount}
              />
              <Button
                variant="contained"
                type="submit"
                disabled={isCreatingAccount || !accountFormState.accountName.trim()}
              >
                Add Account
              </Button>
              <Button variant="outlined" onClick={() => showAddAccountDialog(false)} disabled={isCreatingAccount}>
                Cancel
              </Button>
            </Form>
          </Fade>
        )}
        {!showAccountDialog && (
          <Fade in={!showAccountDialog}>
            <div className="flex-container">
              <Button variant="outlined" startIcon={<AddIcon />} onClick={() => showAddAccountDialog()}>
                Add Account
              </Button>
            </div>
          </Fade>
        )}
      </BoxHeading2>
      <FetchStatusCheck
        isLoading={isLoadingAccountsList}
        isError={isErrorAccountsList}
        errorMessage={errorAccountsList?.message || "Error fetching data"}
      >
        <Fade in={!isLoadingAccountsList && !isErrorAccountsList}>
          <TableContainer>
            <Table>
              <TableHead>
                <TableRow>
                  <TableCell>Name</TableCell>
                  <TableCell>Component</TableCell>
                  <TableCell>Key index</TableCell>
                  <TableCell>Address</TableCell>
                  <TableCell>Default</TableCell>
                  <TableCell>Details</TableCell>
                </TableRow>
              </TableHead>
              <TableBody>
                {dataAccountsList &&
                  dataAccountsList.accounts.map((account: AccountInfo) => (
                    <Account
                      account={account}
                      key={substateIdToString(account.account.component_address)}
                      onSetDefault={onSetDefault}
                      isSettingDefault={isSettingDefault}
                    />
                  ))}
              </TableBody>
            </Table>
            {dataAccountsList && (
              <TablePagination
                rowsPerPageOptions={[10, 25, 50]}
                component="div"
                count={totalAccounts}
                rowsPerPage={rowsPerPage}
                page={effectivePage}
                onPageChange={handleChangePage}
                onRowsPerPageChange={handleChangeRowsPerPage}
              />
            )}
          </TableContainer>
        </Fade>
      </FetchStatusCheck>
    </>
  );
}

export default Accounts;
