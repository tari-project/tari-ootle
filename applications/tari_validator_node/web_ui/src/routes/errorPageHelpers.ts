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

export interface RouteErrorDescription {
  subtitle: string;
  detail: string | null;
}

function nonEmptyString(value: unknown): string | null {
  if (typeof value !== "string") {
    return null;
  }
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function safeSerialize(value: unknown): string {
  try {
    const serialized = JSON.stringify(value, (_key, v) => (typeof v === "bigint" ? v.toString() : v));
    if (serialized && serialized !== "{}") {
      return serialized;
    }
  } catch {
    // Fall back to String conversion for circular references.
  }
  return String(value);
}

export function describeRouteError(error: unknown): RouteErrorDescription {
  if (error === undefined || error === null) {
    return {
      subtitle: "The requested page could not be found.",
      detail: null,
    };
  }

  const unexpectedSubtitle = "Sorry, an unexpected error has occurred.";

  if (typeof error === "string") {
    return {
      subtitle: unexpectedSubtitle,
      detail: nonEmptyString(error),
    };
  }

  if (error instanceof Error) {
    return {
      subtitle: unexpectedSubtitle,
      detail: nonEmptyString(error.message) ?? error.name,
    };
  }

  if (typeof error === "object") {
    const candidate = error as {
      status?: unknown;
      statusText?: unknown;
      message?: unknown;
      data?: unknown;
    };
    const status = typeof candidate.status === "number" ? candidate.status : null;
    const statusText = nonEmptyString(candidate.statusText);
    const dataText =
      nonEmptyString(candidate.data) ??
      (typeof candidate.data === "object" && candidate.data !== null
        ? nonEmptyString((candidate.data as { message?: unknown }).message)
        : null);

    if (status !== null) {
      const detail = statusText
        ? `${status} ${statusText}`
        : dataText
          ? `HTTP ${status}: ${dataText}`
          : `HTTP ${status}`;
      return {
        subtitle: status === 404 ? "The requested page could not be found." : unexpectedSubtitle,
        detail,
      };
    }

    const messageText = statusText ?? nonEmptyString(candidate.message);
    if (messageText) {
      return {
        subtitle: unexpectedSubtitle,
        detail: messageText,
      };
    }

    return {
      subtitle: unexpectedSubtitle,
      detail: safeSerialize(error),
    };
  }

  return {
    subtitle: unexpectedSubtitle,
    detail: String(error),
  };
}
