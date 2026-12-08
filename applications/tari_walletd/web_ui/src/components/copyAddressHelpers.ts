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

import type { SubstateId } from "@tari-project/ootle-ts-bindings";
import { isSubstateIdString, shortenString, shortenSubstateId, substateIdToString } from "@utils/helpers";

export interface ResolvedCopyAddress {
  copyValue: string;
  displayText: string;
  canCopy: boolean;
}

function normalizeAddressString(value: unknown): string {
  if (typeof value === "string") {
    return value;
  }
  if (typeof value === "object" && value !== null) {
    const extracted: unknown = substateIdToString(value as SubstateId);
    if (typeof extracted === "string") {
      return extracted;
    }
  }
  return "";
}

export function resolveCopyAddress(address: unknown, display?: unknown): ResolvedCopyAddress {
  const copyValue = normalizeAddressString(address);
  const shortAddress = isSubstateIdString(copyValue) ? shortenSubstateId(copyValue) : shortenString(copyValue);

  let displayStr = "";
  if (typeof display === "string") {
    displayStr = display;
  } else if (typeof display === "object" && display !== null) {
    const extracted = normalizeAddressString(display);
    if (extracted) {
      displayStr = isSubstateIdString(extracted) ? shortenSubstateId(extracted) : shortenString(extracted);
    }
  }

  return {
    copyValue,
    displayText: displayStr || shortAddress,
    canCopy: copyValue.length > 0,
  };
}
