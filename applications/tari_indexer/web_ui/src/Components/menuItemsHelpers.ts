//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export function normalizeMenuLink(link: string): string {
  const trimmed = link.trim();
  if (!trimmed || trimmed === "/") {
    return "/";
  }
  return trimmed.startsWith("/") ? trimmed : `/${trimmed}`;
}

export function shouldMatchEnd(link: string): boolean {
  return normalizeMenuLink(link) === "/";
}

export function isMenuItemActive(link: string, pathname: string): boolean {
  const target = normalizeMenuLink(link);
  const current = normalizeMenuLink(pathname);
  if (shouldMatchEnd(target)) {
    return current === "/";
  }
  return current === target || current.startsWith(`${target}/`);
}
