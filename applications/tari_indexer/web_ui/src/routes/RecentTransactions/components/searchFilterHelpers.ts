//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export interface FilterItemOption {
  title: string;
  value: string;
}

export function resolveFilterLabel(selected: string, filterItems: readonly FilterItemOption[]): string {
  return filterItems.find((item) => item.value === selected)?.title ?? selected;
}
