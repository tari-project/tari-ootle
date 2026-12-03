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

import { Alert, Grid } from "@mui/material";
import { CommitteeMember } from "@tari-project/ootle-ts-bindings";
import { useContext, useEffect, useMemo, useState } from "react";
import { useParams } from "react-router-dom";
import { VNContext } from "../../App";
import PageHeading from "../../Components/PageHeading";
import { StyledPaper } from "../../Components/StyledComponents";
import { getCommittee } from "../../utils/json_rpc";
import { loadCommitteeMembers, parseCommitteeRange } from "./committeeHelpers";
import Committee from "./CommitteeSingle";

export default function CommitteeMembers() {
  const [members, setMembers] = useState<CommitteeMember<string>[]>([]);
  const [error, setError] = useState<string | null>(null);
  const { epoch, identity } = useContext(VNContext);
  const { address } = useParams();
  const range = useMemo(() => parseCommitteeRange(address), [address]);
  const currentEpoch = epoch?.current_epoch;

  useEffect(() => {
    let cancelled = false;
    setMembers([]);
    setError(null);
    if (!range || currentEpoch === undefined) {
      return;
    }
    const fetchMembers = async () => {
      try {
        const committeeMembers = await loadCommitteeMembers(currentEpoch, range, getCommittee);
        if (!cancelled && committeeMembers) {
          setMembers(committeeMembers);
          setError(null);
        }
      } catch (err) {
        if (!cancelled) {
          setMembers([]);
          setError(err instanceof Error ? err.message : "Error fetching committee members");
        }
      }
    };
    fetchMembers();
    return () => {
      cancelled = true;
    };
  }, [currentEpoch, range]);

  if (epoch === undefined || identity === undefined) return <div>Loading</div>;

  return (
    <>
      <Grid size={12}>
        <PageHeading>Committee Members</PageHeading>
      </Grid>
      <Grid size={12}>
        <StyledPaper>
          {error && (
            <Alert severity="error" sx={{ mb: 2 }}>
              {error}
            </Alert>
          )}
          {range ? (
            <Committee
              key={`${range.begin}-${range.end}`}
              begin={range.begin}
              end={range.end}
              members={members}
              publicKey={identity.public_key}
            />
          ) : (
            <Alert severity="warning">Invalid committee address range</Alert>
          )}
        </StyledPaper>
      </Grid>
    </>
  );
}
