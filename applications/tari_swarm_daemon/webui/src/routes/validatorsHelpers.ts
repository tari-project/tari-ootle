//  Copyright 2024 The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export interface ValidatorRegistrationControls {
  registerDisabled: boolean;
  registerTitle: string;
  exitDisabled: boolean;
  exitTitle: string;
}

export function parseValidatorRouteId(id: string | undefined, fallbackId: number | undefined): number | undefined {
  if (id === undefined) {
    return fallbackId;
  }
  if (!/^\d+$/.test(id)) {
    return undefined;
  }
  const parsed = Number(id);
  return Number.isSafeInteger(parsed) ? parsed : undefined;
}

export function resolveValidatorRegistrationControls({
  isRunning,
  epochIsValid,
  hasError,
}: {
  isRunning: boolean;
  epochIsValid: boolean | null | undefined;
  hasError: boolean;
}): ValidatorRegistrationControls {
  if (!isRunning) {
    return {
      registerDisabled: true,
      registerTitle: "Start the validator to submit a registration",
      exitDisabled: true,
      exitTitle: "Start the validator to submit an exit",
    };
  }
  if (epochIsValid === undefined || epochIsValid === null) {
    const statusTitle = hasError ? "Epoch status unavailable" : "Waiting for validator epoch status";
    return {
      registerDisabled: true,
      registerTitle: statusTitle,
      exitDisabled: true,
      exitTitle: statusTitle,
    };
  }
  if (epochIsValid) {
    return {
      registerDisabled: true,
      registerTitle: "This validator is already in the active set",
      exitDisabled: false,
      exitTitle: "Submit an exit for this validator. Mine a block to confirm it.",
    };
  }
  return {
    registerDisabled: false,
    registerTitle: "Submit a registration for this validator. Mine a block to confirm it.",
    exitDisabled: true,
    exitTitle: "This validator is not in the active set",
  };
}
