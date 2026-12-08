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

import HelpOutlineIcon from "@mui/icons-material/HelpOutline";
import { Box, Chip, Table, TableBody, TableContainer, TableRow, Tooltip, Typography } from "@mui/material";
import type { FeeReceipt as FeeReceiptType } from "@tari-project/ootle-ts-bindings";
import { DataTableCell } from "../../../Components/StyledComponents";
import { CURRENCY } from "../../../utils/constants";
import { formatCurrency } from "../../../utils/helpers";
import { computeIndexerFeeReceiptFigures } from "./feeReceiptHelpers";

const FEE_SOURCE_LABELS: Record<string, string> = {
  Initial: "Initial",
  RuntimeCall: "Runtime calls",
  Storage: "Storage",
  TransactionWeight: "Transaction weight",
  TemplateLoad: "Template load",
  SubstateCreate: "Substate creation",
  WasmExecution: "WASM execution",
  TemplatePublish: "Template publish",
};

export default function FeeReceipt({ data }: { data: FeeReceiptType }) {
  if (!data) {
    return (
      <Box sx={{ p: 3, textAlign: "center" }}>
        <Typography variant="body2" color="text.secondary">
          No fee receipt available
        </Typography>
      </Box>
    );
  }

  const {
    totalFeePayment,
    totalFeesPaid,
    totalFeesCharged,
    totalRefunded,
    overcharge,
    exhaustBurn,
    burnPercent,
    breakdownEntries,
  } = computeIndexerFeeReceiptFigures(data);

  const feeItems: { label: string; value: string; help?: string }[] = [
    { label: "Total Fee Payment", value: formatCurrency(totalFeePayment, CURRENCY.DECIMALS, CURRENCY.SYMBOL) },
    { label: "Total Fees Paid", value: formatCurrency(totalFeesPaid, CURRENCY.DECIMALS, CURRENCY.SYMBOL) },
    { label: "Total Fees Charged", value: formatCurrency(totalFeesCharged, CURRENCY.DECIMALS, CURRENCY.SYMBOL) },
    {
      label: "Exhaust Burn",
      value: `${formatCurrency(exhaustBurn, CURRENCY.DECIMALS, CURRENCY.SYMBOL)}${
        burnPercent !== null ? ` (~${burnPercent}%)` : ""
      }`,
      help:
        "The share of the fees paid that is permanently burned, reducing the total supply. " +
        "Validators receive the remainder.",
    },
    {
      label: "Fees Refunded",
      value: formatCurrency(totalRefunded, CURRENCY.DECIMALS, CURRENCY.SYMBOL),
    },
    {
      label: "Fees Overcharge",
      value: formatCurrency(overcharge, CURRENCY.DECIMALS, CURRENCY.SYMBOL),
      help:
        "An overcharge occurs when paying more fees than required using stealth transfers. To preserve privacy, " +
        "there is no vault to refund excess fees, therefore the fees are given to validators in their entirety.",
    },
  ];

  return (
    <TableContainer>
      <Table>
        <TableBody>
          {feeItems.map((item, index) => (
            <TableRow key={index}>
              <DataTableCell>
                <Box sx={{ display: "flex", alignItems: "center", gap: 0.5 }}>
                  <Typography variant="body2">{item.label}</Typography>
                  {item.help && (
                    <Tooltip title={item.help} arrow>
                      <HelpOutlineIcon sx={{ fontSize: 16, color: "text.secondary" }} />
                    </Tooltip>
                  )}
                </Box>
              </DataTableCell>
              <DataTableCell>{item.value}</DataTableCell>
            </TableRow>
          ))}
          {breakdownEntries.length > 0 && (
            <TableRow>
              <DataTableCell>
                <Typography variant="body2">Cost Breakdown</Typography>
              </DataTableCell>
              <DataTableCell>
                <Box sx={{ display: "flex", flexWrap: "wrap", gap: 1 }}>
                  {breakdownEntries.map(([key, value]) => (
                    <Chip
                      key={key}
                      label={`${FEE_SOURCE_LABELS[key] ?? key}: ${value}`}
                      size="small"
                      color="default"
                      variant="outlined"
                    />
                  ))}
                </Box>
              </DataTableCell>
            </TableRow>
          )}
        </TableBody>
      </Table>
    </TableContainer>
  );
}
