//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export const TEMPLATE_ADDRESS_ERROR =
  "Template address must be a 64-character hex string, optionally prefixed with 'template_'.";

export function stripTemplatePrefix(id: string): string {
  return id.startsWith("template_") ? id.slice("template_".length) : id;
}

export function validateTemplateAddress(id: string): string | null {
  if (!id) return null;
  const hex = stripTemplatePrefix(id);
  if (!/^[a-fA-F0-9]{64}$/.test(hex)) {
    return TEMPLATE_ADDRESS_ERROR;
  }
  return null;
}

export type TemplateFetchSubmission =
  | { kind: "ignore" }
  | { kind: "invalid"; error: string }
  | { kind: "fetch"; hex: string };

export function resolveTemplateFetchSubmission(input: string, isLoading: boolean): TemplateFetchSubmission {
  if (isLoading) {
    return { kind: "ignore" };
  }
  const trimmed = input.trim();
  if (!trimmed) {
    return { kind: "ignore" };
  }
  const error = validateTemplateAddress(trimmed);
  if (error) {
    return { kind: "invalid", error };
  }
  return { kind: "fetch", hex: stripTemplatePrefix(trimmed) };
}
