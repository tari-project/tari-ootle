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
import Stack from "@mui/material/Stack";
import Table from "@mui/material/Table";
import TableBody from "@mui/material/TableBody";
import TableCell from "@mui/material/TableCell";
import TableContainer from "@mui/material/TableContainer";
import TableHead from "@mui/material/TableHead";
import TableRow from "@mui/material/TableRow";
import type { IndexerConnection } from "@tari-project/ootle-ts-bindings";
import { useEffect, useState } from "react";
import CopyToClipboard from "../../../Components/CopyToClipboard";
import { DataTableCell } from "../../../Components/StyledComponents";
import { getConnections } from "../../../utils/api";
import { displayDuration } from "../../../utils/helpers";
import { startConnectionsPoller } from "./connectionsPolling";
import { shortenString } from "./helpers";

function Connections() {
  const [connections, setConnections] = useState<Array<IndexerConnection>>([]);
  const [fetchError, setFetchError] = useState<string | null>(null);

  useEffect(() => {
    return startConnectionsPoller({
      fetchConnections: getConnections,
      onSuccess: (resp) => {
        setConnections(resp.connections);
        setFetchError(null);
      },
      onError: (message) => {
        setFetchError(message);
      },
      intervalMs: 5000,
    });
  }, []);

  return (
    <>
      {fetchError && (
        <Alert severity="error" sx={{ mb: 2 }}>
          {fetchError}
        </Alert>
      )}
      <TableContainer>
        <Table>
          <TableHead>
            <TableRow>
              <TableCell>Peer ID</TableCell>
              <TableCell>Age</TableCell>
              <TableCell>Direction</TableCell>
              <TableCell>Latency</TableCell>
              <TableCell>User Agent</TableCell>
            </TableRow>
          </TableHead>
          <TableBody>
            {connections &&
              connections.map(({ connection_id, age, direction, peer_id, ping_latency, user_agent }) => (
                <TableRow key={connection_id}>
                  <DataTableCell>
                    <Stack direction="row" alignItems="center">
                      {peer_id ? shortenString(peer_id) : "--"}
                      {peer_id && <CopyToClipboard copy={peer_id} />}
                    </Stack>
                  </DataTableCell>
                  <DataTableCell>{displayDuration(age)}</DataTableCell>
                  <DataTableCell>{direction}</DataTableCell>
                  <DataTableCell>{ping_latency ? displayDuration(ping_latency) : "--"}</DataTableCell>
                  <DataTableCell>{user_agent ? user_agent.replace(/^\/tari\//, "") : "--"}</DataTableCell>
                </TableRow>
              ))}
          </TableBody>
        </Table>
      </TableContainer>
    </>
  );
}

export default Connections;
