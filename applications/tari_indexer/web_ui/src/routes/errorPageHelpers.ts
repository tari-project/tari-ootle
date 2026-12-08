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

export interface IndexerErrorDisplay {
  subtitle: string;
  heading: string;
  detail: string;
}

function formatRouteErrorDetail(error: unknown): string {
  if (typeof error !== "object" || error === null) {
    return "";
  }
  const candidate = error as { status?: unknown; statusText?: unknown; data?: unknown };
  const status = typeof candidate.status === "number" ? String(candidate.status) : "";
  const statusText = typeof candidate.statusText === "string" ? candidate.statusText.trim() : "";
  if (status && statusText) {
    return `${status} ${statusText}`;
  }
  if (statusText) {
    return statusText;
  }
  if (typeof candidate.data === "string" && candidate.data.trim()) {
    return candidate.data.trim();
  }
  return status;
}

function formatUnknownErrorDetail(error: unknown): string {
  if (error instanceof Error && error.message.trim()) {
    return error.message.trim();
  }
  if (typeof error === "string") {
    return error.trim();
  }
  if (typeof error === "object" && error !== null) {
    const candidate = error as { statusText?: unknown; message?: unknown };
    if (typeof candidate.statusText === "string" && candidate.statusText.trim()) {
      return candidate.statusText.trim();
    }
    if (typeof candidate.message === "string" && candidate.message.trim()) {
      return candidate.message.trim();
    }
    try {
      const serialized = JSON.stringify(error);
      if (serialized && serialized !== "{}") {
        return serialized;
      }
    } catch {
      // Fall through to String conversion for circular or non-serializable objects.
    }
  }
  return String(error);
}

export function resolveIndexerErrorDisplay(error: unknown, isRouteError: boolean): IndexerErrorDisplay {
  if (error == null) {
    return {
      subtitle: "The page you requested could not be found.",
      heading: "Page not found",
      detail: "",
    };
  }
  if (isRouteError) {
    return {
      subtitle: "The page you requested could not be found.",
      heading: "Invalid page",
      detail: formatRouteErrorDetail(error),
    };
  }
  return {
    subtitle: "Sorry, an unexpected error has occurred.",
    heading: "Unexpected Error:",
    detail: formatUnknownErrorDetail(error),
  };
}
