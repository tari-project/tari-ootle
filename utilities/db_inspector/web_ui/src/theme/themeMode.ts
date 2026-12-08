//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export type ThemeMode = "light" | "dark" | "auto";
export type ResolvedThemeMode = "light" | "dark";

export function resolveThemeMode(mode: ThemeMode, prefersDark: boolean): ResolvedThemeMode {
  if (mode === "auto") {
    return prefersDark ? "dark" : "light";
  }
  return mode;
}

export function getToggledThemeMode(mode: ThemeMode, prefersDark: boolean): ResolvedThemeMode {
  return resolveThemeMode(mode, prefersDark) === "light" ? "dark" : "light";
}
