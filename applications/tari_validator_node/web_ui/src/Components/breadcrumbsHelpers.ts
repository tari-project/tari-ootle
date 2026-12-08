//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export interface BreadcrumbRouteConfig {
  label: string;
  path: string;
  dynamic: boolean;
  navigable?: boolean;
}

export interface BreadcrumbMatchLike {
  pathname: string;
  route?: Partial<BreadcrumbRouteConfig>;
}

export type ResolvedBreadcrumbItem =
  | { key: string; label: string; isLink: false }
  | { key: string; label: string; to: string; isLink: true };

export function resolveValidatorBreadcrumbItem(
  match: BreadcrumbMatchLike,
  breadcrumbLabel: unknown,
  index: number,
  total: number,
): ResolvedBreadcrumbItem {
  const { label, path, dynamic, navigable } = match.route ?? {};
  const resolvedPath = match.pathname || path || "/";
  const displayLabel = dynamic
    ? typeof breadcrumbLabel === "string"
      ? breadcrumbLabel.toLowerCase()
      : String(breadcrumbLabel ?? label ?? resolvedPath)
    : String(label ?? breadcrumbLabel ?? resolvedPath);
  const key = `${resolvedPath}-${index}`;

  const isLast = index === total - 1;
  const isRoutable = match.route !== undefined && navigable !== false;
  if (isLast || !isRoutable) {
    return { key, label: displayLabel, isLink: false };
  }

  return { key, label: displayLabel, to: resolvedPath, isLink: true };
}
