//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

// Ordering column indices match `blocks_get_paginated` in `crates/state_store_rocksdb/src/reader.rs`.
export function orderingColumnNameToId(column: string): number {
  switch (column) {
    case "id":
      return 0;
    case "epoch":
      return 1;
    case "height":
      return 2;
    case "transactions_cnt":
      return 4;
    case "total_leader_fee":
      return 5;
    case "block_time":
      return 6;
    case "stored_at":
      return 7;
    case "proposed_by":
      return 8;
    default:
      return 0;
  }
}

// Filter column indices match `block_matches_filter` in `crates/state_store_rocksdb/src/reader.rs`.
export function filterColumnNameToId(column: string): number {
  switch (column) {
    case "id":
      return 0;
    case "epoch":
      return 1;
    case "height":
      return 2;
    case "transactions_cnt":
      return 4;
    case "total_leader_fee":
      return 5;
    case "proposed_by":
      return 7;
    default:
      return 0;
  }
}
