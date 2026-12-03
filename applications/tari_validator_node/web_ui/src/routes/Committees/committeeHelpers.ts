//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export interface CommitteeRange {
  begin: string;
  end: string;
}

export function parseCommitteeRange(address: string | undefined): CommitteeRange | null {
  if (!address) {
    return null;
  }
  const parts = address.split(",").map((part) => part.trim());
  if (parts.length !== 2 || !parts[0] || !parts[1]) {
    return null;
  }
  return { begin: parts[0], end: parts[1] };
}

export async function loadCommitteeMembers<TMember>(
  currentEpoch: number | undefined,
  range: CommitteeRange | null,
  fetchCommittee: (request: {
    epoch: number;
    substate_address: string;
  }) => Promise<{ committee?: { members?: TMember[] } }>,
): Promise<TMember[] | null> {
  if (currentEpoch === undefined || !range) {
    return null;
  }
  const committee = await fetchCommittee({ epoch: currentEpoch, substate_address: range.begin });
  const committeeMembers = committee?.committee?.members;
  if (!committeeMembers || committeeMembers.length === 0) {
    throw new Error("Committee members not found");
  }
  return committeeMembers;
}
