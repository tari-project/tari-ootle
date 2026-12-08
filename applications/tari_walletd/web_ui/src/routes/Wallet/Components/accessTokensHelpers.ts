// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

export interface SingleFlightRef {
  current: boolean;
}

export type RevokeAction = () => Promise<boolean>;

export async function runSingleFlightRevoke(inFlightRef: SingleFlightRef, action: RevokeAction): Promise<boolean> {
  if (inFlightRef.current) {
    return false;
  }
  inFlightRef.current = true;
  try {
    return await action();
  } finally {
    inFlightRef.current = false;
  }
}
