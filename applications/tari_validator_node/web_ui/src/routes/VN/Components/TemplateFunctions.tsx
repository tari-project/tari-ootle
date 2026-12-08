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

import Alert from "@mui/material/Alert";
import Grid from "@mui/material/Grid";
import Table from "@mui/material/Table";
import TableBody from "@mui/material/TableBody";
import TableCell from "@mui/material/TableCell";
import TableContainer from "@mui/material/TableContainer";
import TableHead from "@mui/material/TableHead";
import TableRow from "@mui/material/TableRow";
import type { GetTemplateResponse, Type } from "@tari-project/ootle-ts-bindings";
import { useEffect, useState } from "react";
import { useParams } from "react-router-dom";
import PageHeading from "../../../Components/PageHeading";
import { BoxHeading, BoxHeading2, DataTableCell, StyledPaper } from "../../../Components/StyledComponents";
import { getTemplate } from "../../../utils/json_rpc";

function formatType(type: Type): string {
  if (typeof type === "string") return type;
  if ("Vec" in type) return `Vec<${formatType(type.Vec)}>`;
  if ("Option" in type) return `Option<${formatType(type.Option)}>`;
  if ("Tuple" in type) return `(${type.Tuple.map(formatType).join(", ")})`;
  if ("WellKnown" in type) return type.WellKnown;
  if ("Other" in type) return type.Other.name;
  return JSON.stringify(type);
}

function TemplateFunctions() {
  const { address } = useParams();
  const [info, setInfo] = useState<GetTemplateResponse>();
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setInfo(undefined);
    setError(null);
    const data = address ? address.replace(/^0x/i, "") : "";
    if (!data) {
      return;
    }

    let cancelled = false;
    getTemplate({ template_address: data })
      .then((response) => {
        if (!cancelled) {
          setInfo(response);
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          const message =
            err && typeof err === "object" && "message" in err && typeof err.message === "string"
              ? err.message
              : "Failed to load template details";
          setError(message);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [address]);

  const renderFunctions = (template: GetTemplateResponse) => {
    return (
      <TableContainer>
        <BoxHeading2>
          {template.abi.template_name} {template.abi.version}
        </BoxHeading2>
        <Table>
          <TableHead>
            <TableRow>
              <TableCell>Function</TableCell>
              <TableCell>Args</TableCell>
              <TableCell>Returns</TableCell>
            </TableRow>
          </TableHead>
          <TableBody>
            {template.abi.functions.map((fn) => (
              <TableRow key={fn.name}>
                <DataTableCell style={{ textAlign: "left" }}>{fn.name}</DataTableCell>
                <DataTableCell>
                  {[
                    ...(typeof fn.kind === "object" && "Method" in fn.kind
                      ? [fn.kind.Method === "RefMut" ? "&mut self" : "&self"]
                      : []),
                    ...(typeof fn.kind === "object" && "Migration" in fn.kind
                      ? ["from:" + formatType(fn.kind.Migration.from)]
                      : []),
                    ...fn.arguments.map((a) => a.name + ":" + formatType(a.arg_type)),
                  ].join(", ")}
                </DataTableCell>
                <DataTableCell>{formatType(fn.output)}</DataTableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </TableContainer>
    );
  };

  return (
    <>
      <Grid size={12}>
        <PageHeading>Template Functions</PageHeading>
      </Grid>
      <Grid size={12}>
        <StyledPaper>
          <BoxHeading>Address: {address}</BoxHeading>
          {error ? <Alert severity="error">{error}</Alert> : info ? renderFunctions(info) : ""}
        </StyledPaper>
      </Grid>
    </>
  );
}

export default TemplateFunctions;
