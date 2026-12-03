//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import type { GetEpochManagerStatsResponse } from "@tari-project/ootle-ts-bindings";

export type ValidatorNodesView =
  | { kind: "ready"; epoch: number }
  | { kind: "error"; message: string }
  | { kind: "loading" };

export function resolveValidatorNodesView(
  epoch: GetEpochManagerStatsResponse | undefined,
  error: string | undefined,
): ValidatorNodesView {
  if (epoch !== undefined) {
    return { kind: "ready", epoch: epoch.current_epoch };
  }
  if (error) {
    return { kind: "error", message: error };
  }
  return { kind: "loading" };
}
