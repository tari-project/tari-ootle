//  Copyright 2025. The Tari Project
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

import type { KeyBranch, KeyId } from "@tari-project/ootle-ts-bindings";
import { create } from "zustand";
import { persist } from "zustand/middleware";

const DEFAULT_CODE = `
// use template_xxx as TemplateName;

fn main() {
   // TemplateName::call_something();
   // let account = var!["account"];
   // let bucket = account.withdraw(1000);
}`;

export interface ManifestTab {
  id: string;
  name: string;
  code: string;
  variables: Record<string, string>;
  signingKeys: KeyId[];
  /**
   * Blob payloads referenced from the manifest via `blob!(name)`. Keys are blob names; values
   * are base64-encoded byte payloads (matching the Blob TS binding).
   */
  blobs: Record<string, string>;
}

interface Store {
  tabs: ManifestTab[];
  activeTabId: string;

  // Active tab convenience accessors
  code: string;
  variables: Record<string, string>;
  signingKeys: KeyId[];
  blobs: Record<string, string>;

  // Tab management
  addTab: () => void;
  removeTab: (id: string) => void;
  setActiveTab: (id: string) => void;
  renameTab: (id: string, name: string) => void;

  // Active tab code/variable operations
  setCode: (code: string) => void;
  addVariable: (key: string, value: string) => void;
  removeVariable: (key: string) => void;
  renameVariable: (oldKey: string, newKey: string) => boolean;
  addSigningKey: (key: KeyId) => void;
  removeSigningKey: (index: number) => void;
  /** Add or update a blob payload under `name`. `base64` is base64-encoded bytes. */
  setBlob: (name: string, base64: string) => void;
  removeBlob: (name: string) => void;
  loadTabs: (tabs: ManifestTab[]) => void;
}

let nextId = 1;
function generateId(): string {
  return `tab_${Date.now()}_${nextId++}`;
}

function createTab(name: string): ManifestTab {
  return { id: generateId(), name, code: DEFAULT_CODE, variables: {}, signingKeys: [], blobs: {} };
}

function nextTabName(tabs: ManifestTab[]): string {
  let i = 1;
  const names = new Set(tabs.map((t) => t.name));
  while (names.has(`Manifest ${i}`)) i++;
  return `Manifest ${i}`;
}

const VALID_KEY_BRANCHES = new Set<string>([
  "account",
  "transaction",
  "elgamal_encryption_view_key",
  "stealth_mask",
  "confidential_mask",
  "nonce",
  "view_only_key",
]);

const MAX_U64 = 18446744073709551615n;
const MAX_SAFE_INTEGER_BIGINT = BigInt(Number.MAX_SAFE_INTEGER);

function isKeyBranch(value: unknown): value is KeyBranch {
  return typeof value === "string" && VALID_KEY_BRANCHES.has(value);
}

function normalizeKeyIndex(value: unknown): number | string | null {
  if (typeof value === "number") {
    return Number.isSafeInteger(value) && value >= 0 ? value : null;
  }
  if (typeof value === "bigint") {
    if (value < 0n || value > MAX_U64) {
      return null;
    }
    return value <= MAX_SAFE_INTEGER_BIGINT ? Number(value) : value.toString();
  }
  if (typeof value === "string" && /^\d+$/.test(value)) {
    const parsed = BigInt(value);
    if (parsed > MAX_U64) {
      return null;
    }
    return parsed <= MAX_SAFE_INTEGER_BIGINT ? Number(parsed) : parsed.toString();
  }
  return null;
}

export function normalizeKeyId(value: unknown): KeyId | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return null;
  }
  const record = value as Record<string, unknown>;
  const hasDerived = "Derived" in record;
  const hasImported = "Imported" in record;
  if (hasDerived === hasImported) {
    return null;
  }
  if (hasDerived) {
    const rawDerived = record.Derived;
    if (!rawDerived || typeof rawDerived !== "object" || Array.isArray(rawDerived)) {
      return null;
    }
    const derived = rawDerived as Record<string, unknown>;
    const index = normalizeKeyIndex(derived.index);
    if (isKeyBranch(derived.key_branch) && index !== null) {
      return { Derived: { key_branch: derived.key_branch, index } };
    }
    return null;
  }
  const rawImported = record.Imported;
  if (!rawImported || typeof rawImported !== "object" || Array.isArray(rawImported)) {
    return null;
  }
  const imported = rawImported as Record<string, unknown>;
  const localKeyId = normalizeKeyIndex(imported.local_key_id);
  if (localKeyId !== null) {
    return { Imported: { local_key_id: localKeyId } };
  }
  return null;
}

export function isSameKeyId(a: KeyId, b: KeyId): boolean {
  const left = normalizeKeyId(a);
  const right = normalizeKeyId(b);
  if (!left || !right) {
    return false;
  }
  if ("Derived" in left && "Derived" in right) {
    return (
      left.Derived.key_branch === right.Derived.key_branch && String(left.Derived.index) === String(right.Derived.index)
    );
  }
  if ("Imported" in left && "Imported" in right) {
    return String(left.Imported.local_key_id) === String(right.Imported.local_key_id);
  }
  return false;
}

export function normalizeSigningKeys(value: unknown): KeyId[] {
  if (!Array.isArray(value)) {
    return [];
  }
  const result: KeyId[] = [];
  for (const entry of value) {
    const normalized = normalizeKeyId(entry);
    if (normalized && !result.some((existing) => isSameKeyId(existing, normalized))) {
      result.push(normalized);
    }
  }
  return result;
}

export function normalizeStringRecord(value: unknown): Record<string, string> {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return {};
  }
  const result: Record<string, string> = {};
  for (const [k, v] of Object.entries(value)) {
    if (typeof v === "string") {
      result[k] = v;
    }
  }
  return result;
}

function updateActiveTab(state: Store, patch: Partial<ManifestTab>): Partial<Store> {
  const tabs = state.tabs.map((t) => (t.id === state.activeTabId ? { ...t, ...patch } : t));
  const active = tabs.find((t) => t.id === state.activeTabId)!;
  return {
    tabs,
    code: active.code,
    variables: active.variables,
    signingKeys: active.signingKeys,
    blobs: active.blobs,
  };
}

const defaultTab = createTab("Manifest 1");

const useManifestCodeStore = create<Store>()(
  persist<Store>(
    (set) => ({
      tabs: [defaultTab],
      activeTabId: defaultTab.id,
      code: defaultTab.code,
      variables: defaultTab.variables,
      signingKeys: defaultTab.signingKeys,
      blobs: defaultTab.blobs,

      addTab: () =>
        set((state) => {
          const tab = createTab(nextTabName(state.tabs));
          return {
            tabs: [...state.tabs, tab],
            activeTabId: tab.id,
            code: tab.code,
            variables: tab.variables,
            signingKeys: tab.signingKeys,
            blobs: tab.blobs,
          };
        }),

      removeTab: (id: string) =>
        set((state) => {
          if (state.tabs.length <= 1) return state;
          const idx = state.tabs.findIndex((t) => t.id === id);
          const tabs = state.tabs.filter((t) => t.id !== id);
          let activeTabId = state.activeTabId;
          if (activeTabId === id) {
            const newIdx = Math.min(idx, tabs.length - 1);
            activeTabId = tabs[newIdx].id;
          }
          const active = tabs.find((t) => t.id === activeTabId)!;
          return {
            tabs,
            activeTabId,
            code: active.code,
            variables: active.variables,
            signingKeys: active.signingKeys,
            blobs: active.blobs,
          };
        }),

      setActiveTab: (id: string) =>
        set((state) => {
          const tab = state.tabs.find((t) => t.id === id);
          if (!tab) return state;
          return {
            activeTabId: id,
            code: tab.code,
            variables: tab.variables,
            signingKeys: tab.signingKeys,
            blobs: tab.blobs,
          };
        }),

      renameTab: (id: string, name: string) =>
        set((state) => ({
          tabs: state.tabs.map((t) => (t.id === id ? { ...t, name } : t)),
        })),

      setCode: (code: string) => set((state) => updateActiveTab(state, { code })),

      addVariable: (key: string, value: string) =>
        set((state) => {
          const active = state.tabs.find((t) => t.id === state.activeTabId)!;
          return updateActiveTab(state, { variables: { ...active.variables, [key]: value } });
        }),

      removeVariable: (key: string) =>
        set((state) => {
          const active = state.tabs.find((t) => t.id === state.activeTabId)!;
          const { [key]: _, ...rest } = active.variables;
          return updateActiveTab(state, { variables: rest });
        }),

      renameVariable: (oldKey: string, newKey: string) => {
        let renamed = false;
        set((state) => {
          const active = state.tabs.find((t) => t.id === state.activeTabId)!;
          if (
            oldKey === newKey ||
            !Object.prototype.hasOwnProperty.call(active.variables, oldKey) ||
            Object.prototype.hasOwnProperty.call(active.variables, newKey)
          ) {
            return state;
          }
          renamed = true;
          const entries = Object.entries(active.variables).map(([k, v]) => (k === oldKey ? [newKey, v] : [k, v]));
          return updateActiveTab(state, { variables: Object.fromEntries(entries) });
        });
        return renamed;
      },

      addSigningKey: (key: KeyId) =>
        set((state) => {
          const normalized = normalizeKeyId(key);
          if (!normalized) return state;
          const active = state.tabs.find((t) => t.id === state.activeTabId)!;
          const isDuplicate = active.signingKeys.some((k) => isSameKeyId(k, normalized));
          if (isDuplicate) return state;
          return updateActiveTab(state, { signingKeys: [...active.signingKeys, normalized] });
        }),

      removeSigningKey: (index: number) =>
        set((state) => {
          const active = state.tabs.find((t) => t.id === state.activeTabId)!;
          return updateActiveTab(state, { signingKeys: active.signingKeys.filter((_, i) => i !== index) });
        }),

      setBlob: (name: string, base64: string) =>
        set((state) => {
          const active = state.tabs.find((t) => t.id === state.activeTabId)!;
          return updateActiveTab(state, { blobs: { ...active.blobs, [name]: base64 } });
        }),

      removeBlob: (name: string) =>
        set((state) => {
          const active = state.tabs.find((t) => t.id === state.activeTabId)!;
          const { [name]: _removed, ...rest } = active.blobs;
          return updateActiveTab(state, { blobs: rest });
        }),

      loadTabs: (loaded: ManifestTab[]) =>
        set((state) => {
          if (loaded.length === 0) {
            return state;
          }
          // Assign fresh IDs to avoid collisions with existing tabs and default missing/invalid maps
          const tabs = loaded.map((t) => ({
            id: generateId(),
            name: t.name,
            code: t.code,
            variables: normalizeStringRecord(t.variables),
            signingKeys: normalizeSigningKeys(t.signingKeys),
            blobs: normalizeStringRecord(t.blobs),
          }));
          const first = tabs[0];
          return {
            tabs,
            activeTabId: first.id,
            code: first.code,
            variables: first.variables,
            signingKeys: first.signingKeys,
            blobs: first.blobs,
          };
        }),
    }),
    {
      name: "manifest-code",
      version: 3,
      merge: (persistedState, currentState) => {
        if (!persistedState || typeof persistedState !== "object") {
          return currentState;
        }
        const persisted = persistedState as Partial<Store>;
        if (!Array.isArray(persisted.tabs) || persisted.tabs.length === 0) {
          return currentState;
        }
        const tabs = persisted.tabs.map((t) => ({
          ...t,
          variables: normalizeStringRecord(t.variables),
          signingKeys: normalizeSigningKeys(t.signingKeys),
          blobs: normalizeStringRecord(t.blobs),
        }));
        const active = tabs.find((t) => t.id === persisted.activeTabId) ?? tabs[0];
        return {
          ...currentState,
          ...persisted,
          tabs,
          activeTabId: active.id,
          code: active.code,
          variables: active.variables,
          signingKeys: active.signingKeys,
          blobs: active.blobs,
        };
      },
    },
  ),
);

export default useManifestCodeStore;
