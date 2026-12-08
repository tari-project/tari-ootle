// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import type { AdvancedUiFeatures } from "@tari-project/ootle-ts-bindings";

export function formatSettingsError(error: unknown, fallback: string): string {
  if (error instanceof Error) {
    const message = error.message.trim();
    return message || fallback;
  }
  return fallback;
}

export async function persistAdvancedFeatureToggle(params: {
  current: AdvancedUiFeatures;
  feature: keyof AdvancedUiFeatures;
  enabled: boolean;
  apply: (features: AdvancedUiFeatures) => void;
  persist: (features: AdvancedUiFeatures) => Promise<unknown>;
}): Promise<{ ok: true; features: AdvancedUiFeatures } | { ok: false; error: string }> {
  const { current, feature, enabled, apply, persist } = params;
  const updated: AdvancedUiFeatures = { ...current, [feature]: enabled };
  apply(updated);
  try {
    await persist(updated);
    return { ok: true, features: updated };
  } catch (err) {
    apply(current);
    return {
      ok: false,
      error: formatSettingsError(err, "Failed to save advanced feature setting."),
    };
  }
}

export function shouldApplyInitialSettingsResult(cancelled: boolean, userToggled: boolean): boolean {
  return !cancelled && !userToggled;
}

export async function runGuardedFeatureToggle(
  inFlightRef: { current: boolean },
  params: {
    current: AdvancedUiFeatures;
    feature: keyof AdvancedUiFeatures;
    enabled: boolean;
    apply: (features: AdvancedUiFeatures) => void;
    persist: (features: AdvancedUiFeatures) => Promise<unknown>;
  },
): Promise<
  | { status: "ignored" }
  | { status: "completed"; ok: true; features: AdvancedUiFeatures }
  | { status: "completed"; ok: false; error: string }
> {
  if (inFlightRef.current) {
    return { status: "ignored" };
  }
  inFlightRef.current = true;
  try {
    const result = await persistAdvancedFeatureToggle(params);
    return { status: "completed", ...result };
  } finally {
    inFlightRef.current = false;
  }
}
