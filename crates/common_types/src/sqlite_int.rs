//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

/// The SQLite column value for a `u64`.
///
/// SQLite integers are `i64`, so a `u64` is stored as its 64 bits unchanged and [`sql_to_u64`] returns the exact value
/// for every input. Values above `i64::MAX` are negative in the table, so SQL orders them before zero.
pub const fn u64_to_sql(value: u64) -> i64 {
    value.cast_signed()
}

/// The `u64` that [`u64_to_sql`] stored. A negative column value is a `u64` above `i64::MAX`.
pub const fn sql_to_u64(value: i64) -> u64 {
    value.cast_unsigned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_u64_round_trips_through_its_column_value() {
        let above_i64_max = i64::MAX.cast_unsigned() + 1;
        for (value, column) in [
            (0, 0),
            (i64::MAX.cast_unsigned(), i64::MAX),
            (above_i64_max, i64::MIN),
            (u64::MAX, -1),
        ] {
            assert_eq!(u64_to_sql(value), column);
            assert_eq!(sql_to_u64(column), value);
        }
    }
}
