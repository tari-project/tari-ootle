//  Copyright 2026 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import type { EffectiveStatus } from "@tari-project/ootle-ts-bindings";

export interface RequestCardErrors<TError> {
  approveError: TError | null | undefined;
  rejectError: TError | null | undefined;
  submitError: TError | null | undefined;
}

/**
 * Selects the mutation error applicable to a transaction request's current status.
 *
 * While `Pending`, any action's error is relevant. Once `Approved`, only `submitError` applies so
 * a prior failed approve/reject attempt cannot shadow a submission error. Terminal states hide
 * stale mutation errors.
 */
export function resolveRequestCardError<TError>(
  status: EffectiveStatus,
  errors: RequestCardErrors<TError>,
): TError | null {
  if (status === "Pending") {
    return errors.approveError ?? errors.rejectError ?? errors.submitError ?? null;
  }
  if (status === "Approved") {
    return errors.submitError ?? null;
  }
  return null;
}
