//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! Structural scans of untrusted input that run before any typed decode: the codec-wide nesting
//! bound, and the item count a decode's cost is priced by.

#[cfg(not(feature = "std"))]
use alloc::vec::Vec;

use minicbor::{Decoder, data::Type, decode};

/// Rejects input nested deeper than `max_depth`.
///
/// The walk is iterative and reads only item heads, so it costs a fraction of the decode it guards
/// and is itself immune to the recursion it rejects.
pub fn check_nesting_depth(input: &[u8], max_depth: usize) -> Result<(), decode::Error> {
    // Malformed input passes: the decode that follows produces a parse error far more specific than
    // anything this walk could say.
    if !matches!(
        walk(&mut Decoder::new(input), max_depth, u64::MAX, &mut 0),
        Ok(Walk::TooDeep)
    ) {
        return Ok(());
    }
    Err(too_deep())
}

/// Counts the data items making up the first item in `input`: that item and every item nested in
/// it. Each chunk of an indefinite-length byte or text string counts as an item of its own.
///
/// Decoding into a [`crate::Value`] does a roughly fixed amount of work per item on top of copying
/// its bytes, so this count, rather than the input's length, is what prices that decode. Like
/// [`check_nesting_depth`] it is iterative and reads only item heads.
pub fn count_data_items(input: &[u8]) -> Result<u64, decode::Error> {
    // A walk bounded at `usize::MAX` is never cut short for depth, nor at `u64::MAX` for items.
    let mut items = 0u64;
    match walk(&mut Decoder::new(input), usize::MAX, u64::MAX, &mut items)? {
        Walk::Items => Ok(items),
        Walk::TooDeep | Walk::TooMany => Ok(u64::MAX),
    }
}

/// Counts the data items making up the first item in `input`, as [`count_data_items`] does, reading
/// no more than `max_items` of them, and rejects it as [`check_nesting_depth`] does: one walk that
/// both prices a decode and guards it, and whose own cost a caller can bound before it runs.
///
/// Returns `None` once the input holds more than `max_items` items. Input nested deeper than
/// `max_depth`, and input the walk cannot read, fail, since there is no count to give for either;
/// the error carries the items the walk read before it stopped, so a caller pricing the walk can
/// charge for them.
pub fn count_data_items_bounded(input: &[u8], max_depth: usize, max_items: u64) -> Result<Option<u64>, ItemCountError> {
    let mut items = 0u64;
    let fail = |items_read, error| ItemCountError { items_read, error };
    match walk(&mut Decoder::new(input), max_depth, max_items, &mut items) {
        Ok(Walk::Items) => Ok(Some(items)),
        Ok(Walk::TooMany) => Ok(None),
        Ok(Walk::TooDeep) => Err(fail(items, too_deep())),
        Err(error) => Err(fail(items, error)),
    }
}

/// A [`count_data_items_bounded`] walk that stopped on input it rejects.
#[derive(Debug)]
pub struct ItemCountError {
    /// Items the walk read before stopping, never more than the walk's item bound.
    pub items_read: u64,
    /// Why the walk stopped.
    pub error: decode::Error,
}

impl core::fmt::Display for ItemCountError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{} after reading {} CBOR items", self.error, self.items_read)
    }
}

fn too_deep() -> decode::Error {
    decode::Error::message("maximum CBOR nesting depth exceeded")
}

/// Skips one well-formed CBOR data item in `d` iteratively.
///
/// Rejects stray break bytes (`0xff`) and indefinite-length maps with an odd number of items.
pub(crate) fn skip_item(d: &mut Decoder<'_>) -> Result<(), decode::Error> {
    let mut items = 0u64;
    match walk(d, usize::MAX, u64::MAX, &mut items)? {
        Walk::Items => Ok(()),
        Walk::TooDeep => Err(too_deep()),
        Walk::TooMany => Err(decode::Error::message("maximum CBOR item count exceeded")),
    }
}

/// How a [`walk`] ended.
enum Walk {
    /// The first item was read in full, holding the items counted.
    Items,
    /// An item nested deeper than the depth bound.
    TooDeep,
    /// The input holds more items than the item bound.
    TooMany,
}

#[derive(Clone, Copy)]
enum Frame {
    /// A definite-length container or tag with `n` items still to read.
    Remaining(u64),
    /// An indefinite-length array, closed by a break byte before any element.
    ArrayIndef,
    /// An indefinite-length map, closed by a break byte only between key-value pairs.
    MapIndef { expecting_value: bool },
}

/// Walks the heads of the first item in `d`, stopping once an item nests deeper than `max_depth` or
/// once more than `max_items` items have been read. `items` counts the items read however the walk
/// ends, an error included.
fn walk(d: &mut Decoder<'_>, max_depth: usize, max_items: u64, items: &mut u64) -> Result<Walk, decode::Error> {
    // Fast path for a top-level scalar or stray break so skipping or counting one never allocates a frame stack.
    match d.datatype()? {
        Type::Array | Type::ArrayIndef | Type::Map | Type::MapIndef => {},
        Type::Tag | Type::BytesIndef | Type::StringIndef => {},
        Type::Break => {
            *items = items.saturating_add(1);
            if *items > max_items {
                return Ok(Walk::TooMany);
            }
            return Err(decode::Error::type_mismatch(Type::Break)
                .with_message("unexpected break")
                .at(d.position()));
        },
        _ => {
            *items = items.saturating_add(1);
            if *items > max_items {
                return Ok(Walk::TooMany);
            }
            d.skip()?;
            return Ok(Walk::Items);
        },
    }

    // Open containers, innermost last. The outermost frame is the single top-level item, so an
    // item's nesting depth is `stack.len() - 1`.
    let mut stack: Vec<Frame> = Vec::with_capacity(16);
    stack.push(Frame::Remaining(1));

    loop {
        let Some(frame) = stack.last().copied() else {
            return Ok(Walk::Items);
        };
        match frame {
            Frame::Remaining(0) => {
                stack.pop();
                continue;
            },
            Frame::Remaining(_) => {},
            Frame::ArrayIndef => {
                if matches!(d.datatype()?, Type::Break) {
                    d.skip()?;
                    stack.pop();
                    continue;
                }
            },
            Frame::MapIndef { expecting_value } => {
                if !expecting_value && matches!(d.datatype()?, Type::Break) {
                    d.skip()?;
                    stack.pop();
                    continue;
                }
            },
        }

        // An item is about to be read, and the frames open around it are its nesting. Checked here
        // rather than where a container is opened, so an empty container at the bound is accepted
        // exactly as a scalar there is.
        if stack.len() - 1 > max_depth {
            return Ok(Walk::TooDeep);
        }

        match stack.last_mut() {
            Some(Frame::Remaining(n)) => *n -= 1,
            Some(Frame::MapIndef { expecting_value }) => *expecting_value = !*expecting_value,
            Some(Frame::ArrayIndef) | None => {},
        }
        *items = items.saturating_add(1);
        if *items > max_items {
            return Ok(Walk::TooMany);
        }

        let next = match d.datatype()? {
            Type::Array | Type::ArrayIndef => match d.array()? {
                Some(n) => Frame::Remaining(n),
                None => Frame::ArrayIndef,
            },
            // A map's key and value each nest at the same depth, so one frame covers both.
            Type::Map | Type::MapIndef => match d.map()? {
                Some(n) => Frame::Remaining(n.saturating_mul(2)),
                None => Frame::MapIndef { expecting_value: false },
            },
            Type::Tag => {
                d.tag()?;
                Frame::Remaining(1)
            },
            // An indefinite-length string's chunks do not nest, but each is decoded separately.
            Type::BytesIndef => {
                for chunk in d.bytes_iter()? {
                    chunk?;
                    *items = items.saturating_add(1);
                    if *items > max_items {
                        return Ok(Walk::TooMany);
                    }
                }
                continue;
            },
            Type::StringIndef => {
                for chunk in d.str_iter()? {
                    chunk?;
                    *items = items.saturating_add(1);
                    if *items > max_items {
                        return Ok(Walk::TooMany);
                    }
                }
                continue;
            },
            Type::Break => {
                return Err(decode::Error::type_mismatch(Type::Break)
                    .with_message("unexpected break")
                    .at(d.position()));
            },
            _ => {
                d.skip()?;
                continue;
            },
        };

        stack.push(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Any bound will do for exercising the walk; the real one is the caller's.
    const MAX: usize = 256;

    #[test]
    fn scalars_and_flat_containers_pass() {
        for input in [
            &[0x00][..],                                                 // 0
            &[0x3b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff][..], // a 64-bit negative
            &[0x80][..],                                                 // []
            &[0xa0][..],                                                 // {}
            &[0x83, 0x01, 0x02, 0x03][..],                               // [1, 2, 3]
            &[0xa1, 0x01, 0x02][..],                                     // {1: 2}
            &[0x9f, 0x01, 0xff][..],                                     // [_ 1]
            &[0xbf, 0x01, 0x02, 0xff][..],                               // {_ 1: 2}
            &[0x43, 0x01, 0x02, 0x03][..],                               // h'010203'
            &[0x5f, 0x41, 0x01, 0x41, 0x02, 0xff][..],                   // (_ h'01', h'02')
            &[0xc0, 0x01][..],                                           // 0(1)
        ] {
            assert!(check_nesting_depth(input, MAX).is_ok(), "rejected {input:x?}");
        }
    }

    #[test]
    fn trailing_bytes_after_the_first_item_are_not_walked() {
        // A flat item followed by a nesting bomb: only the first item is this walk's business.
        let mut input = vec![0x00];
        input.extend(core::iter::repeat_n(0x81u8, 10_000));
        assert!(check_nesting_depth(&input, MAX).is_ok());
    }

    #[test]
    fn nesting_at_the_bound_passes_and_one_level_deeper_is_rejected() {
        for head in [
            0x81u8, // array of 1
            0xa1,   // map of 1
            0x9f,   // indefinite array
            0xc0,   // tag
        ] {
            let at_bound: Vec<u8> = core::iter::repeat_n(head, MAX).chain(core::iter::once(0x00)).collect();
            assert!(check_nesting_depth(&at_bound, MAX).is_ok(), "head {head:#x} at bound");

            let over_bound: Vec<u8> = core::iter::repeat_n(head, MAX + 1)
                .chain(core::iter::once(0x00))
                .collect();
            assert!(
                check_nesting_depth(&over_bound, MAX).is_err(),
                "head {head:#x} over bound"
            );
        }
    }

    #[test]
    fn an_empty_container_at_the_bound_is_accepted_as_a_scalar_there_is() {
        let containers: Vec<u8> = core::iter::repeat_n(0x81u8, MAX).collect();
        for innermost in [0x00u8, 0x80, 0xa0] {
            let mut input = containers.clone();
            input.push(innermost);
            assert!(check_nesting_depth(&input, MAX).is_ok(), "innermost {innermost:#x}");
        }
    }

    #[test]
    fn a_nesting_bomb_is_rejected_without_recursing() {
        let bomb = vec![0x81u8; 1_000_000];
        assert!(check_nesting_depth(&bomb, MAX).is_err());
    }

    #[test]
    fn malformed_input_is_left_for_the_decoder_to_reject() {
        for input in [
            &[][..],     // no input at all
            &[0x81][..], // array of 1 with no element
            &[0xff][..], // a stray break
            &[0x1c][..], // a reserved additional-information value
        ] {
            assert!(check_nesting_depth(input, MAX).is_ok(), "claimed {input:x?} for itself");
        }
    }

    #[test]
    fn every_nested_item_is_counted() {
        for (input, expected) in [
            (&[0x00][..], 1),                               // 0
            (&[0x80][..], 1),                               // []
            (&[0x83, 0x01, 0x02, 0x03][..], 4),             // [1, 2, 3]
            (&[0xa1, 0x01, 0x02][..], 3),                   // {1: 2}
            (&[0x9f, 0x01, 0xff][..], 2),                   // [_ 1]
            (&[0xbf, 0x01, 0x02, 0xff][..], 3),             // {_ 1: 2}
            (&[0x43, 0x01, 0x02, 0x03][..], 1),             // h'010203'
            (&[0x5f, 0x41, 0x01, 0x41, 0x02, 0xff][..], 3), // (_ h'01', h'02')
            (&[0x7f, 0x61, 0x61, 0x60, 0xff][..], 3),       // (_ "a", "")
            (&[0xc0, 0x01][..], 2),                         // 0(1)
            (&[0x82, 0x81, 0x00, 0xa1, 0x00, 0x80][..], 6), // [[0], {0: []}]
            (&[0x00, 0x83, 0x01, 0x02, 0x03][..], 1),       // 0, then trailing bytes
        ] {
            assert_eq!(count_data_items(input).unwrap(), expected, "counted {input:x?}");
        }
    }

    #[test]
    fn counting_is_not_bounded_by_nesting() {
        let mut deep = vec![0x81u8; 10_000];
        deep.push(0x00);
        assert_eq!(count_data_items(&deep).unwrap(), 10_001);
    }

    #[test]
    fn a_bounded_count_rejects_input_nested_beyond_the_depth_bound() {
        let mut at_bound = vec![0x81u8; MAX];
        at_bound.push(0x00);
        assert_eq!(
            count_data_items_bounded(&at_bound, MAX, u64::MAX).unwrap(),
            Some(MAX as u64 + 1)
        );

        let mut over_bound = vec![0x81u8; MAX + 1];
        over_bound.push(0x00);
        assert!(count_data_items_bounded(&over_bound, MAX, u64::MAX).is_err());

        for input in [&[][..], &[0x81][..], &[0x1c][..]] {
            assert!(
                count_data_items_bounded(input, MAX, u64::MAX).is_err(),
                "counted {input:x?}"
            );
        }
    }

    #[test]
    fn a_bounded_count_stops_once_the_input_holds_more_items_than_the_item_bound() {
        for (input, items) in [
            (&[0x83, 0x01, 0x02, 0x03][..], 4),             // [1, 2, 3]
            (&[0x5f, 0x41, 0x01, 0x41, 0x02, 0xff][..], 3), // (_ h'01', h'02')
            (&[0x7f, 0x61, 0x61, 0x60, 0xff][..], 3),       // (_ "a", "")
        ] {
            assert_eq!(count_data_items_bounded(input, MAX, items).unwrap(), Some(items));
            assert_eq!(count_data_items_bounded(input, MAX, items - 1).unwrap(), None);
        }

        // The walk stops at the bound rather than reading to the end: the rest is never parsed.
        let mut truncated = vec![0x9a, 0x00, 0x01, 0x00, 0x00];
        truncated.extend([0x00; 10]);
        assert_eq!(count_data_items_bounded(&truncated, MAX, 10).unwrap(), None);
    }

    #[test]
    fn a_failed_bounded_count_reports_the_items_it_read() {
        // [0, 0, 0, <reserved head>]: the array and its three elements are read before the bad head.
        let malformed = [0x84, 0x00, 0x00, 0x00, 0x1c];
        let err = count_data_items_bounded(&malformed, MAX, u64::MAX).unwrap_err();
        assert_eq!(err.items_read, 5);

        // An array of three, the last of which is cut short.
        let truncated = [0x83, 0x00, 0x00, 0x19, 0x01];
        let err = count_data_items_bounded(&truncated, MAX, u64::MAX).unwrap_err();
        assert_eq!(err.items_read, 4);

        // Every container up to the bound is read before the one past it is rejected.
        let mut over_bound = vec![0x81u8; MAX + 1];
        over_bound.push(0x00);
        let err = count_data_items_bounded(&over_bound, MAX, u64::MAX).unwrap_err();
        assert_eq!(err.items_read, MAX as u64 + 1);

        // The count never exceeds the item bound.
        let err = count_data_items_bounded(&malformed, MAX, 5).unwrap_err();
        assert_eq!(err.items_read, 5);
        assert_eq!(count_data_items_bounded(&malformed, MAX, 4).unwrap(), None);
    }

    #[test]
    fn counting_malformed_input_fails() {
        for input in [&[][..], &[0x81][..], &[0x1c][..]] {
            assert!(count_data_items(input).is_err(), "counted {input:x?}");
        }
    }

    #[test]
    fn stray_breaks_and_odd_indef_maps_are_rejected() {
        for input in [
            &[0xff][..],                                     // bare break
            &[0x81, 0xff][..],                               // definite array holding a break
            &[0xa1, 0x01, 0xff][..],                         // definite map with break as value
            &[0xc0, 0xff][..],                               // tag wrapping a break
            &[0xbf, 0x01, 0xff][..],                         // indefinite map missing a value
            &[0xbf, 0x01, 0x02, 0x03, 0xff][..],             // indefinite map with 3 items
            &[0xbf, 0x01, 0x9f, 0x02, 0xff, 0x03, 0xff][..], // nested indef array then unpaired key
            &[0xbf, 0x01, 0x81, 0xff, 0xff][..],             // break inside definite value container
        ] {
            assert!(count_data_items(input).is_err(), "count_data_items accepted {input:x?}");
            assert!(
                count_data_items_bounded(input, MAX, u64::MAX).is_err(),
                "count_data_items_bounded accepted {input:x?}"
            );
            assert!(
                skip_item(&mut Decoder::new(input)).is_err(),
                "skip_item accepted {input:x?}"
            );
        }

        // Valid nested indefinite map with an indefinite array value still succeeds.
        let valid = [0xbf, 0x01, 0x9f, 0x02, 0xff, 0xff];
        assert_eq!(count_data_items(&valid).unwrap(), 4);
        let mut d = Decoder::new(&valid);
        skip_item(&mut d).unwrap();
        assert_eq!(d.position(), valid.len());
    }
}
