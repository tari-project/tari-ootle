//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

import type { Metadata } from "@tari-project/ootle-ts-bindings";

export function getResourceSymbol(metadata: Metadata | null | undefined): string | null {
  const raw: unknown = metadata?.SYMBOL;
  if (typeof raw !== "string") {
    return null;
  }
  const trimmed = raw.trim();
  return trimmed.length > 0 ? trimmed : null;
}
