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

export interface BreadcrumbMatchLike {
  pathname?: string;
  route?: {
    label?: string;
    path?: string;
    dynamic?: boolean;
  };
}

export function extractDynamicSegment(pathname: string): string | null {
  const segments = pathname.split("/").filter(Boolean);
  if (segments.length === 0) {
    return null;
  }
  const raw = segments[segments.length - 1];
  try {
    return decodeURIComponent(raw);
  } catch {
    return raw;
  }
}

export function resolveBreadcrumbDisplayLabel(match: BreadcrumbMatchLike, breadcrumbText: string | null): string {
  const { label, dynamic } = match.route ?? {};
  if (dynamic) {
    const rawSegment = match.pathname ? extractDynamicSegment(match.pathname) : null;
    if (rawSegment) {
      return rawSegment;
    }
    if (breadcrumbText) {
      return breadcrumbText.toLowerCase();
    }
    return label ?? match.pathname ?? "/";
  }
  return label ?? breadcrumbText ?? match.pathname ?? "/";
}

export function resolveBreadcrumbPath(match: BreadcrumbMatchLike): string {
  return match.pathname || match.route?.path || "/";
}
