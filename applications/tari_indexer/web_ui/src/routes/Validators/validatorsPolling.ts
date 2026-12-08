//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export interface ValidatorsPollState<TEpoch, TValidator, TStatus> {
  epoch: TEpoch | null;
  roster: TValidator[] | null;
  statuses: TStatus[];
  error: string | null;
  statsError: string | null;
}

export function initialValidatorsPollState<TEpoch, TValidator, TStatus>(): ValidatorsPollState<
  TEpoch,
  TValidator,
  TStatus
> {
  return {
    epoch: null,
    roster: null,
    statuses: [],
    error: null,
    statsError: null,
  };
}

export interface PollValidatorsDeps<TEpoch, TValidator, TStatus> {
  listValidators: () => Promise<{ epoch: TEpoch; validators: TValidator[] }>;
  getNetworkStats: () => Promise<{ validators: TStatus[] }>;
  isMounted: () => boolean;
  onState: (next: ValidatorsPollState<TEpoch, TValidator, TStatus>) => void;
  onErrorLog?: (err: unknown) => void;
}

export async function pollValidatorsOnce<TEpoch, TValidator, TStatus>(
  prev: ValidatorsPollState<TEpoch, TValidator, TStatus>,
  deps: PollValidatorsDeps<TEpoch, TValidator, TStatus>,
): Promise<ValidatorsPollState<TEpoch, TValidator, TStatus>> {
  let current = prev;
  try {
    const validatorsResp = await deps.listValidators();
    if (!deps.isMounted()) {
      return current;
    }
    const epochChanged = prev.epoch !== null && prev.epoch !== validatorsResp.epoch;
    current = {
      ...current,
      epoch: validatorsResp.epoch,
      roster: validatorsResp.validators,
      statuses: epochChanged ? [] : current.statuses,
      error: null,
    };
    deps.onState(current);
  } catch (err) {
    deps.onErrorLog?.(err);
    if (!deps.isMounted()) {
      return current;
    }
    current = {
      ...current,
      error: "Failed to load validators",
    };
    deps.onState(current);
    return current;
  }

  try {
    const statsResp = await deps.getNetworkStats();
    if (!deps.isMounted()) {
      return current;
    }
    current = {
      ...current,
      statuses: statsResp.validators,
      statsError: null,
    };
    deps.onState(current);
  } catch (err) {
    deps.onErrorLog?.(err);
    if (!deps.isMounted()) {
      return current;
    }
    current = {
      ...current,
      statsError: "Failed to refresh validator liveness stats",
    };
    deps.onState(current);
  }

  return current;
}
