//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export function isExactNavLink(link: string): boolean {
  const normalized = link.trim();
  return normalized === "/" || normalized === "";
}
