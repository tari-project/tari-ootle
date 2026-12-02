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

import {
  shortenString as bindingsShortenString,
  shortenSubstateId as bindingsShortenSubstateId,
  type Amount,
  type Blobs,
  type NonFungibleId,
  type SubstateId,
} from "@tari-project/ootle-ts-bindings";
import { Currency } from "@utils/currency";
import { ChangeEvent } from "react";

function isByteArray32(arr: unknown[]): arr is number[] {
  return (
    arr.length === 32 &&
    arr.every((item) => typeof item === "number" && Number.isInteger(item) && item >= 0 && item <= 255)
  );
}

export const renderJson = (json: any) => {
  if (Array.isArray(json)) {
    if (isByteArray32(json)) {
      return <span className="string">"{toHexString(json)}"</span>;
    }
    return (
      <>
        [
        <ol>
          {json.map((val, index) => (
            <li key={index}>{renderJson(val)},</li>
          ))}
        </ol>
        ],
      </>
    );
  }

  if (json && typeof json === "object") {
    return (
      <>
        {"{"}
        <ul>
          {Object.keys(json).map((key, index) => (
            <li key={index}>
              <b>"{key}"</b>:{renderJson(json[key])}
            </li>
          ))}
        </ul>
        {"}"}
      </>
    );
  }

  if (typeof json === "string") return <span className="string">"{json}"</span>;
  if (typeof json === "number") return <span className="number">{json}</span>;
  if (typeof json === "boolean") return <span className="number">{String(json)}</span>;
  return <span className="other">{json || "null"}</span>;
};

export function toHexString(byteArray: any): string {
  if (Array.isArray(byteArray)) {
    return Array.from(byteArray, function (byte) {
      return ("0" + (byte & 0xff).toString(16)).slice(-2);
    }).join("");
  }
  // if a uint8array
  if (byteArray instanceof Uint8Array) {
    return Array.prototype.map.call(byteArray, (x) => x.toString(16).padStart(2, "0")).join("");
  }

  if (byteArray === undefined) {
    return "undefined";
  }
  if (typeof byteArray === "string") {
    return byteArray;
  }
  // object might be a tagged object
  if (byteArray["@@TAGGED@@"] !== undefined) {
    return toHexString(byteArray["@@TAGGED@@"][1]);
  }
  return "Unsupported type " + typeof byteArray;
}

export function fromHexString(hexString: string) {
  let res = [];
  for (let i = 0; i < hexString.length; i += 2) {
    res.push(Number("0x" + hexString.substring(i, i + 2)));
  }
  return res;
}

/// The bytes of a transaction's blob `index`, or `undefined` when the
/// transaction does not carry it.
export function blobBytes(blobs: Blobs | undefined, index: number): Uint8Array | undefined {
  const encoded = blobs?.[index];
  if (encoded == null) {
    return undefined;
  }
  try {
    return Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0));
  } catch {
    return undefined;
  }
}

export function substateIdToString(substateId: SubstateId | string | null | undefined) {
  if (substateId === null || substateId === undefined) {
    return "";
  }
  if (typeof substateId === "string") {
    return substateId;
  }
  const key = Object.keys(substateId)[0] as keyof SubstateId;
  return substateId[key];
}

export function shortenSubstateId(
  substateId: SubstateId | string | null | undefined,
  start: number = 4,
  end: number = 4,
) {
  if (substateId === null || substateId === undefined) {
    return "";
  }
  return bindingsShortenSubstateId(substateIdToString(substateId), start, end);
}

export function isSubstateIdString(substateId: SubstateId | string | null | undefined): boolean {
  if (substateId === null || substateId === undefined) {
    return false;
  }
  const string = substateIdToString(substateId);
  const SUBSTATE_PREFIXES = [
    "component_",
    "vault_",
    "resource_",
    "nft_",
    "commitment_",
    "tombstone_",
    "txreceipt_",
    "template_",
    "vnfp_",
    "utxo_",
    "coutput_",
  ];

  return SUBSTATE_PREFIXES.some((prefix) => string.startsWith(prefix));
}

export function shortenString(string: string | null | undefined, start: number = 8, end: number = 8) {
  if (string === null || string === undefined) {
    return "";
  }
  return bindingsShortenString(string, start, end);
}

export function emptyRows(page: number, rowsPerPage: number, array: Array<any> | undefined) {
  if (array === undefined) {
    return 0;
  }
  return page > 0 ? Math.max(0, (1 + page) * rowsPerPage - array.length) : 0;
}

export function clampPageIndex(page: number, rowsPerPage: number, totalItems: number): number {
  if (totalItems <= 0 || rowsPerPage <= 0 || page <= 0) {
    return 0;
  }
  const maxPage = Math.ceil(totalItems / rowsPerPage) - 1;
  return Math.min(page, maxPage);
}

export function handleChangePage(
  _event: unknown,
  newPage: number,
  setPage: React.Dispatch<React.SetStateAction<number>>,
) {
  setPage(newPage);
}

export function handleChangeRowsPerPage(
  event: ChangeEvent<HTMLInputElement | HTMLTextAreaElement>,
  setRowsPerPage: React.Dispatch<React.SetStateAction<number>>,
  setPage: React.Dispatch<React.SetStateAction<number>>,
) {
  setRowsPerPage(parseInt(event.target.value, 10));
  setPage(0);
}

// Converts an ArrayBuffer directly to base64, without any intermediate 'convert to string then
// use window.btoa' step. According to my tests, this appears to be a faster approach:
// http://jsperf.com/encoding-xhr-image-data/5

/*
MIT LICENSE
Copyright 2011 Jon Leighton
Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:
The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.
THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
*/

export function base64FromArrayBuffer(arrayBuffer: ArrayBuffer) {
  let base64 = "";
  const ENCODINGS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

  const bytes = new Uint8Array(arrayBuffer);
  const byteLength = bytes.byteLength;
  const byteRemainder = byteLength % 3;
  const mainLength = byteLength - byteRemainder;

  let a, b, c, d;
  let chunk;

  // Main loop deals with bytes in chunks of 3
  for (let i = 0; i < mainLength; i = i + 3) {
    // Combine the three bytes into a single integer
    chunk = (bytes[i] << 16) | (bytes[i + 1] << 8) | bytes[i + 2];

    // Use bitmasks to extract 6-bit segments from the triplet
    a = (chunk & 16515072) >> 18; // 16515072 = (2^6 - 1) << 18
    b = (chunk & 258048) >> 12; // 258048   = (2^6 - 1) << 12
    c = (chunk & 4032) >> 6; // 4032     = (2^6 - 1) << 6
    d = chunk & 63; // 63       = 2^6 - 1

    // Convert the raw binary segments to the appropriate ASCII encoding
    base64 += ENCODINGS[a] + ENCODINGS[b] + ENCODINGS[c] + ENCODINGS[d];
  }

  // Deal with the remaining bytes and padding
  if (byteRemainder == 1) {
    chunk = bytes[mainLength];

    a = (chunk & 252) >> 2; // 252 = (2^6 - 1) << 2

    // Set the 4 least significant bits to zero
    b = (chunk & 3) << 4; // 3   = 2^2 - 1

    base64 += ENCODINGS[a] + ENCODINGS[b] + "==";
  } else if (byteRemainder == 2) {
    chunk = (bytes[mainLength] << 8) | bytes[mainLength + 1];

    a = (chunk & 64512) >> 10; // 64512 = (2^6 - 1) << 10
    b = (chunk & 1008) >> 4; // 1008  = (2^6 - 1) << 4

    // Set the 2 least significant bits to zero
    c = (chunk & 15) << 2; // 15    = 2^4 - 1

    base64 += ENCODINGS[a] + ENCODINGS[b] + ENCODINGS[c] + "=";
  }

  return base64;
}

export function bigintToDecimalString(int: bigint | Amount, decimalPlaces: number, locale: string = "en-US"): string {
  const number = typeof int === "bigint" ? int : BigInt(int);

  const noDigitFormatter = new Intl.NumberFormat(locale, {
    minimumFractionDigits: 0,
    maximumFractionDigits: 0,
  });

  if (decimalPlaces == 0) {
    return noDigitFormatter.format(number);
  }

  if (number === 0n) {
    return "0";
  }

  const isNegative = number < 0n;
  const absNumber = isNegative ? -number : number;
  const divisor = 10n ** BigInt(decimalPlaces);
  const wholePart = absNumber / divisor;
  const fractionalPart = absNumber % divisor;
  const sign = isNegative ? "-" : "";
  const wholeValues = noDigitFormatter.format(wholePart);

  if (fractionalPart === 0n) {
    return `${sign}${wholeValues}`;
  }

  const fractionalValues = fractionalPart.toString().padStart(decimalPlaces, "0");
  return `${sign}${wholeValues}.${fractionalValues}`;
}

export const formatCurrency = (amount: bigint | Amount, currency: Currency): string => {
  const currencySymbol = currency.symbol ?? "";
  try {
    return `${bigintToDecimalString(amount, currency.decimals)} ${currencySymbol}`;
  } catch (error) {
    console.error("Failed to parse Amount:", amount, error);
    return `-- ${currencySymbol}`;
  }
};

// Helper function for formatting currency amounts
export const formatDisplayCurrency = (
  amount: number,
  divisibility: number,
  tokenSymbol: string | undefined,
): string => {
  const currencySymbol = tokenSymbol ?? "";
  try {
    return `${bigintToDecimalString(amount, divisibility)} ${currencySymbol}`;
  } catch (error) {
    console.error("Failed to parse Amount:", amount, error);
    return `-- ${currencySymbol}`;
  }
};

export function validateHash(hash: string): boolean {
  const regex = /^[a-fA-F0-9]{64}$/;
  return regex.test(hash);
}

const normalizeTimestamp = (rawTimestamp: string | null | undefined): Date | null => {
  if (!rawTimestamp) return null;

  let formatted = rawTimestamp.trim();
  if (!formatted) return null;

  if (!formatted.includes("T")) {
    formatted = formatted.replace(" ", "T");
  }

  if (formatted.endsWith(".0")) {
    formatted = formatted.slice(0, -2);
  }

  if (!/(?:Z|[+\-]\d{2}:?\d{2})$/.test(formatted)) {
    formatted += "Z";
  }

  const date = new Date(formatted);
  return isNaN(date.getTime()) ? null : date;
};

export const formatTimestamp = (rawTimestamp: string | null | undefined): string => {
  const date = normalizeTimestamp(rawTimestamp);

  if (!date) return "";

  return date.toLocaleString(undefined, {
    year: "numeric",
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
};

export const parseTimestamp = (rawTimestamp: string | null | undefined): Date | null => {
  return normalizeTimestamp(rawTimestamp);
};

export function nftIdToString(nftId: NonFungibleId) {
  if ("U256" in nftId) {
    return `U256:${toHexString(nftId.U256)}`;
  }
  if ("Uint64" in nftId) {
    return `Uint64:${nftId.Uint64}`;
  }
  if ("Uint32" in nftId) {
    return `Uint32:${nftId.Uint32}`;
  }
  if ("String" in nftId) {
    return `String:${nftId.String}`;
  }

  console.warn("Unknown nft id ", nftId);
  return JSON.stringify(nftId);
}

export function displayNftId(nftId: NonFungibleId): string {
  if ("U256" in nftId) {
    return `NFT #${shortenString(toHexString(nftId.U256))}`;
  }
  if ("Uint64" in nftId) {
    return `NFT #${nftId.Uint64}`;
  }
  if ("Uint32" in nftId) {
    return `NFT #${nftId.Uint32}`;
  }
  if ("String" in nftId) {
    return `NFT: ${nftId.String}`;
  }

  return `NFT ${JSON.stringify(nftId)}`;
}

/** Divisibility 0 is whole tokens. Only a missing value takes `fallback`. */
export function divisibilityOrDefault(value: number | null | undefined, fallback: number): number {
  return value ?? fallback;
}

/**
 * Converts a decimal string amount to base units using BigInt arithmetic.
 * e.g. "1000.5" with divisibility=6 → 1_000_500_000n
 */
export function parseAmountToBaseUnits(amount: string, divisibility: number): bigint {
  const [intPart, fracPart = ""] = amount.split(".");

  // Truncate (not round) fractional digits beyond divisibility
  const scaledFrac = fracPart.slice(0, divisibility).padEnd(divisibility, "0");

  return BigInt(intPart) * 10n ** BigInt(divisibility) + BigInt(scaledFrac);
}

export type ParsedFeeInput = { kind: "empty" } | { kind: "valid"; value: bigint } | { kind: "invalid" };

/**
 * Parse an optional Max Fee input string (in base units / micro-TARI) without throwing.
 * Empty/whitespace input returns `{ kind: "empty" }`; otherwise a positive base-10 integer is required.
 */
export function parseFeeInput(raw: string): ParsedFeeInput {
  const trimmed = raw.trim();
  if (trimmed === "") {
    return { kind: "empty" };
  }
  if (!/^\d+$/.test(trimmed)) {
    return { kind: "invalid" };
  }
  const value = BigInt(trimmed);
  if (value <= 0n) {
    return { kind: "invalid" };
  }
  return { kind: "valid", value };
}
