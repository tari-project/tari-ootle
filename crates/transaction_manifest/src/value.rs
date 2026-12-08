//   Copyright 2022 The Tari Project
//   SPDX-License-Identifier: BSD-3-clause

use std::str::FromStr;

use proc_macro2::{TokenStream, TokenTree};
use syn::{Lit, parse2};
use tari_bor::{BorError, Serialize};
use tari_engine_types::substate::SubstateId;
use tari_ootle_transaction::{args::InstructionArg, call_arg};
use tari_template_lib_types::{NonFungibleId, hex::bytes_from_hex};

use crate::{cbor_literal::negative_int_value, error::ManifestError};

#[derive(Debug, Clone)]
pub enum ManifestValue {
    SubstateId(SubstateId),
    Literal(Lit),
    NonFungibleId(NonFungibleId),
    Value(tari_bor::Value),
}

impl ManifestValue {
    pub fn new_value<T: Serialize + tari_bor::Encode<()>>(value: &T) -> Result<Self, BorError> {
        Ok(Self::Value(tari_bor::to_value(value)?))
    }

    pub fn as_address(&self) -> Option<&SubstateId> {
        match self {
            Self::SubstateId(addr) => Some(addr),
            _ => None,
        }
    }

    pub fn to_arg(&self) -> Result<InstructionArg, ManifestError> {
        match self {
            ManifestValue::SubstateId(addr) => Ok(InstructionArg::literal(address_value(addr)?)?),
            ManifestValue::Literal(lit) => lit_to_arg(lit),
            ManifestValue::NonFungibleId(id) => Ok(call_arg!(id.clone())),
            ManifestValue::Value(blob) => Ok(InstructionArg::literal(blob.clone())?),
        }
    }

    /// The CBOR value this passes as an argument, so that it can be an element of a list.
    pub fn to_value(&self) -> Result<tari_bor::Value, ManifestError> {
        match self {
            ManifestValue::Value(value) => Ok(value.clone()),
            _ => arg_to_value(self.to_arg()?),
        }
    }
}

/// The CBOR value a literal argument holds.
pub(crate) fn arg_to_value(arg: InstructionArg) -> Result<tari_bor::Value, ManifestError> {
    let bytes = arg
        .as_literal_bytes()
        .ok_or_else(|| ManifestError::InvalidInstruction {
            reason: format!("{arg:?} is not a literal"),
        })?;
    Ok(tari_bor::decode_exact(bytes)?)
}

/// The CBOR value `address!` writes for `id`: the typed address it holds, which is what a template
/// parameter of that address type decodes. A template parameter takes a `TemplateAddress`, which is plain
/// `Hash32` bytes, so a template address is written untagged.
pub(crate) fn address_value(id: &SubstateId) -> Result<tari_bor::Value, BorError> {
    match id {
        SubstateId::Component(addr) => tari_bor::to_value(addr),
        SubstateId::Resource(addr) => tari_bor::to_value(addr),
        SubstateId::TransactionReceipt(addr) => tari_bor::to_value(addr),
        SubstateId::Vault(addr) => tari_bor::to_value(addr),
        SubstateId::NonFungible(addr) => tari_bor::to_value(addr),
        SubstateId::ClaimedOutputTombstone(addr) => tari_bor::to_value(addr),
        SubstateId::Template(addr) => tari_bor::to_value(&addr.as_template_address()),
        SubstateId::ValidatorFeePool(addr) => tari_bor::to_value(addr),
        SubstateId::Utxo(addr) => tari_bor::to_value(addr),
        SubstateId::ConfidentialOutput(addr) => tari_bor::to_value(addr),
    }
}

impl<T: Into<SubstateId>> From<T> for ManifestValue {
    fn from(addr: T) -> Self {
        ManifestValue::SubstateId(addr.into())
    }
}

pub fn lit_to_arg(lit: &Lit) -> Result<InstructionArg, ManifestError> {
    match lit {
        Lit::Str(s) => Ok(call_arg!(s.value())),
        Lit::Int(i) => match i.suffix() {
            "u8" => Ok(call_arg!(i.base10_parse::<u8>()?)),
            "u16" => Ok(call_arg!(i.base10_parse::<u16>()?)),
            "u32" => Ok(call_arg!(i.base10_parse::<u32>()?)),
            "u64" => Ok(call_arg!(i.base10_parse::<u64>()?)),
            "i8" => Ok(call_arg!(i.base10_parse::<i8>()?)),
            "i16" => Ok(call_arg!(i.base10_parse::<i16>()?)),
            "i32" => Ok(call_arg!(i.base10_parse::<i32>()?)),
            "i64" => Ok(call_arg!(i.base10_parse::<i64>()?)),
            "" => Ok(call_arg!(i.base10_parse::<i64>()?)),
            // 128-bit integer literals are emitted as `tari_bor::Value::Integer(i128)` and on the
            // wire become a CBOR integer (Value's encoder accepts the i64::MIN..=u64::MAX range
            // and errors at submission time for anything wider). Templates taking native `u128` /
            // `i128` parameters decode that form too, so both they and templates whose arg type is
            // `tari_bor::Value` (read back via `Value::as_integer()`) accept these literals.
            "u128" => {
                let parsed = i.base10_parse::<u128>()?;
                let as_i128 = i128::try_from(parsed).map_err(|_| {
                    ManifestError::UnsupportedExpr(format!(
                        "u128 literal {} exceeds i128 (tari_bor::Value::Integer) range",
                        i.base10_digits()
                    ))
                })?;
                Ok(InstructionArg::literal(tari_bor::Value::Integer(as_i128))?)
            },
            "i128" => {
                let parsed = i.base10_parse::<i128>()?;
                Ok(InstructionArg::literal(tari_bor::Value::Integer(parsed))?)
            },
            _ => Err(ManifestError::UnsupportedExpr(format!(
                r#"Unsupported integer suffix "{}""#,
                i.suffix()
            ))),
        },
        Lit::Bool(b) => Ok(call_arg!(b.value())),
        Lit::ByteStr(v) => Ok(call_arg!(v.value())),
        Lit::Byte(v) => Ok(call_arg!(v.value())),
        Lit::Char(v) => Ok(call_arg!(v.value().to_string())),
        Lit::Float(v) => Err(ManifestError::UnsupportedExpr(format!(
            "Float literals not supported ({})",
            v
        ))),
        Lit::Verbatim(v) => Err(ManifestError::UnsupportedExpr(format!(
            "Raw token literals not supported ({})",
            v
        ))),
        _ => Err(ManifestError::UnsupportedExpr(format!(
            "Unsupported literal type ({:?})",
            lit
        ))),
    }
}

// https://github.com/rust-lang/rfcs/issues/2758 :/
// impl From<NonFungibleId> for ManifestValue {
//     fn from(id: NonFungibleId) -> Self {
//         ManifestValue::NonFungibleId(id)
//     }
// }

impl FromStr for ManifestValue {
    type Err = ManifestParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        parse_value(s, 0)
    }
}

/// Bounds how deeply a list nests, whether written in a manifest or passed as a variable. The engine
/// decodes nothing deeper, and the bound keeps parsing an untrusted variable off a deep native stack.
pub(crate) const MAX_LIST_DEPTH: usize = tari_bor::MAX_DECODE_DEPTH;

/// Parses `raw` as a value nested `depth` lists deep.
fn parse_value(raw: &str, depth: usize) -> Result<ManifestValue, ManifestParseError> {
    let s = raw.trim();
    if let Some(inner) = s.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        if depth >= MAX_LIST_DEPTH {
            return Err(ManifestParseError(format!(
                "list nested deeper than {MAX_LIST_DEPTH} levels"
            )));
        }
        return split_list(inner)
            .ok_or_else(|| ManifestParseError(raw.to_string()))?
            .into_iter()
            .map(|elem| {
                parse_value(elem, depth + 1)?
                    .to_value()
                    .map_err(|_| ManifestParseError(elem.to_string()))
            })
            .collect::<Result<_, _>>()
            .map(|items| ManifestValue::Value(tari_bor::Value::Array(items)));
    }

    if let Ok(id) = SubstateId::from_str(s) {
        return Ok(ManifestValue::SubstateId(id));
    }
    if let Ok(id) = NonFungibleId::try_from_canonical_string(s) {
        return Ok(ManifestValue::NonFungibleId(id));
    }

    // A 64-character hex string is always a 32-byte key or hash, even when every hex digit happens
    // to be `0..=9` and its decimal value fits in `i64` (such as `0000...0000` or `0000...0001`).
    let is_64_hex_digits = s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if !is_64_hex_digits &&
        let Ok(tokens) = s.parse::<TokenStream>() &&
        // A literal holds no group. Rejecting groups first keeps `syn` from recursing into them.
        !tokens.clone().into_iter().any(|tt| matches!(tt, TokenTree::Group(_)))
    {
        let mut iter = tokens.clone().into_iter();
        if matches!(iter.next(), Some(TokenTree::Punct(ref p)) if p.as_char() == '-') {
            let rest: TokenStream = iter.collect();
            let lit = parse2::<syn::LitInt>(rest).map_err(|_| ManifestParseError(raw.to_string()))?;
            let value = negative_int_value(&lit).map_err(|_| ManifestParseError(raw.to_string()))?;
            return Ok(ManifestValue::Value(value));
        }
        if let Ok(lit) = parse2::<Lit>(tokens) {
            if lit_to_arg(&lit).is_ok() {
                return Ok(ManifestValue::Literal(lit));
            }
            // An integer literal that overflows its target range is an error. Tokens that start with
            // digits followed by hex letters (`044bcc...`) have a non-integer suffix in `syn` and fall
            // through to `bytes_from_hex`.
            if let Lit::Int(ref int_lit) = lit {
                let is_int_suffix = matches!(
                    int_lit.suffix(),
                    "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128" | "isize"
                );
                if is_int_suffix || int_lit.suffix().is_empty() {
                    return Err(ManifestParseError(raw.to_string()));
                }
            }
        }
    }

    // Try parsing as hex bytes (e.g. public keys)
    let bytes = bytes_from_hex(s).map_err(|_| ManifestParseError(raw.to_string()))?;
    Ok(ManifestValue::Value(tari_bor::Value::Bytes(bytes)))
}

/// The comma-separated elements of a list's contents, split at the commas outside any nested list
/// or quoted literal. A trailing comma is allowed; an empty element is not.
fn split_list(inner: &str) -> Option<Vec<&str>> {
    let mut elems = Vec::new();
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    let mut start = 0;
    for (i, c) in inner.char_indices() {
        if let Some(q) = quote {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                _ if c == q => quote = None,
                _ => {},
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '[' => depth += 1,
            ']' => depth = depth.checked_sub(1)?,
            ',' if depth == 0 => {
                elems.push(inner[start..i].trim());
                start = i + 1;
            },
            _ => {},
        }
    }
    if depth != 0 || quote.is_some() {
        return None;
    }
    let last = inner[start..].trim();
    if !last.is_empty() {
        elems.push(last);
    }
    if elems.iter().any(|e| e.is_empty()) {
        return None;
    }
    Some(elems)
}

#[derive(Debug, thiserror::Error)]
#[error("Invalid manifest value '{0}'")]
pub struct ManifestParseError(String);

#[cfg(test)]
mod tests {
    use tari_template_lib_types::{ComponentAddress, ResourceAddress, TemplateAddress, VaultId};

    use super::*;

    #[test]
    fn it_parses_hex_bytes() {
        let val = "044bccd4d01ceb41816bc9106a836806e6f9412646ecda4c2d726d8372b2c843"
            .parse::<ManifestValue>()
            .unwrap();
        assert!(matches!(val, ManifestValue::Value(tari_bor::Value::Bytes(_))));

        // Hex string that looks like a float literal (contains 'e')
        let val = "1e2345".parse::<ManifestValue>().unwrap();
        assert!(matches!(val, ManifestValue::Value(tari_bor::Value::Bytes(_))));
    }

    #[test]
    fn it_parses_lists() {
        let pk = "044bccd4d01ceb41816bc9106a836806e6f9412646ecda4c2d726d8372b2c843";
        let pk_bytes = tari_bor::Value::Bytes(bytes_from_hex(pk).unwrap());
        let list = |s: &str| match s.parse::<ManifestValue>().unwrap() {
            ManifestValue::Value(tari_bor::Value::Array(items)) => items,
            v => panic!("{s} parsed as {v:?}"),
        };

        assert_eq!(list(&format!("[{pk}, {pk}]")), vec![pk_bytes.clone(), pk_bytes.clone()]);
        assert_eq!(list(&format!(" [ {pk} ,] ")), vec![pk_bytes]);
        assert_eq!(list("[]"), vec![]);
        assert_eq!(list(r#"["a,]b", 'c', 1u8]"#), vec![
            tari_bor::Value::Text("a,]b".to_string()),
            tari_bor::Value::Text("c".to_string()),
            tari_bor::Value::Integer(1),
        ]);
        assert_eq!(list("[[1], []]"), vec![
            tari_bor::Value::Array(vec![tari_bor::Value::Integer(1)]),
            tari_bor::Value::Array(vec![]),
        ]);
        let component = "component_0000000000000000000000000000000000000000000000000000000000000000";
        assert_eq!(list(&format!("[{component}]")), vec![
            ManifestValue::from_str(component).unwrap().to_value().unwrap()
        ]);

        let deep = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
        assert!(deep(MAX_LIST_DEPTH).parse::<ManifestValue>().is_ok());
        assert!(deep(MAX_LIST_DEPTH + 1).parse::<ManifestValue>().is_err());
        assert!(deep(1_000_000).parse::<ManifestValue>().is_err());

        for invalid in ["[1,,2]", "[,]", "[1", "[[1]", "[\"a]", "[1]]", "[nope]"] {
            assert!(invalid.parse::<ManifestValue>().is_err(), "{invalid} parsed");
        }
    }

    #[test]
    fn deeply_grouped_variable_is_rejected() {
        let depth = 1_000_000;
        let s = format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
        let parsed = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || s.parse::<ManifestValue>().is_ok())
            .unwrap()
            .join()
            .unwrap();
        assert!(!parsed);
    }

    /// A template parameter takes a `TemplateAddress`, so a template address passed by `address!` or by a variable
    /// must decode as one.
    #[test]
    fn a_template_address_decodes_as_a_template_address() {
        let hex = "0101010101010101010101010101010101010101010101010101010101010101";
        let template_address = TemplateAddress::from_hex(hex).unwrap();
        let id = format!("template_{hex}").parse::<SubstateId>().unwrap();

        let from_macro = address_value(&id).unwrap();
        assert_eq!(
            tari_bor::from_value::<TemplateAddress>(&from_macro).unwrap(),
            template_address
        );

        let from_variable = ManifestValue::from(id).to_value().unwrap();
        assert_eq!(from_variable, from_macro);
    }

    #[test]
    fn it_parses_address_strings() {
        let addr = "component_0000000000000000000000000000000000000000000000000000000000000000"
            .parse::<ManifestValue>()
            .unwrap();
        assert_eq!(
            *addr.as_address().unwrap(),
            SubstateId::Component(
                ComponentAddress::from_hex("0000000000000000000000000000000000000000000000000000000000000000").unwrap()
            )
        );

        let addr = "resource_0000000000000000000000000000000000000000000000000000000000000000"
            .parse::<ManifestValue>()
            .unwrap();
        assert_eq!(
            *addr.as_address().unwrap(),
            SubstateId::Resource(
                ResourceAddress::from_hex("0000000000000000000000000000000000000000000000000000000000000000").unwrap()
            )
        );

        let addr = "vault_0000000000000000000000000000000000000000000000000000000000000000"
            .parse::<ManifestValue>()
            .unwrap();
        assert_eq!(
            *addr.as_address().unwrap(),
            SubstateId::Vault(
                VaultId::from_hex("0000000000000000000000000000000000000000000000000000000000000000").unwrap()
            )
        );
    }

    #[test]
    fn arg_to_value_rejects_trailing_bytes() {
        let mut bytes = tari_bor::encode(&"valid_value").unwrap();
        bytes.extend_from_slice(b"trailing_garbage");
        let arg = InstructionArg::raw_literal_bytes(bytes);
        let err = arg_to_value(arg).unwrap_err();
        match err {
            ManifestError::CborSerializationError(bor_err) => {
                assert!(bor_err.to_string().contains("remaining on input"));
            },
            other => panic!("expected CborSerializationError, got: {other:?}"),
        }
    }

    #[test]
    fn it_parses_digit_only_hex_bytes_and_rejects_overflowing_int_literals() {
        let digit_only_pk = "1234567890123456789012345678901234567890123456789012345678901234";
        let expected_bytes = tari_bor::Value::Bytes(bytes_from_hex(digit_only_pk).unwrap());

        let parsed = digit_only_pk.parse::<ManifestValue>().unwrap();
        assert_eq!(parsed.to_value().unwrap(), expected_bytes);

        let parsed_list = format!("[{digit_only_pk}]").parse::<ManifestValue>().unwrap();
        assert_eq!(
            parsed_list.to_value().unwrap(),
            tari_bor::Value::Array(vec![expected_bytes])
        );

        for overflowing in [
            "12345678901234567890",
            "9223372036854775808",
            "256u8",
            "65536u16",
            "18446744073709551616u64",
            "18446744073709551616u128",
        ] {
            assert!(
                overflowing.parse::<ManifestValue>().is_err(),
                "expected {overflowing} to be rejected by FromStr"
            );
        }
    }

    #[test]
    fn leading_zero_64_digit_hex_parses_as_bytes_and_empty_input_remains_empty_bytes() {
        let zero_pk = "0".repeat(64);
        let one_pk = format!("{}1", "0".repeat(63));
        let max_i64_padded = format!("{}{}", "0".repeat(45), i64::MAX);

        for hex_str in [&zero_pk, &one_pk, &max_i64_padded] {
            let expected = tari_bor::Value::Bytes(bytes_from_hex(hex_str).unwrap());

            let parsed = hex_str.parse::<ManifestValue>().unwrap();
            assert_eq!(parsed.to_value().unwrap(), expected, "misparsed {hex_str}");

            let padded = format!("  {hex_str}  ").parse::<ManifestValue>().unwrap();
            assert_eq!(padded.to_value().unwrap(), expected, "misparsed padded {hex_str}");

            let in_list = format!("[{hex_str}]").parse::<ManifestValue>().unwrap();
            assert_eq!(
                in_list.to_value().unwrap(),
                tari_bor::Value::Array(vec![expected.clone()])
            );

            let globals = std::collections::HashMap::from([("pk".to_string(), parsed)]);
            crate::parse_manifest(
                "fn main() { create_account!(pk); }",
                globals,
                Default::default(),
                Default::default(),
            )
            .unwrap();
        }

        // Surrounding whitespace on standalone hex and substate IDs matches list element trimming.
        let spaced_hex = "  044bccd4d01ceb41816bc9106a836806e6f9412646ecda4c2d726d8372b2c843  "
            .parse::<ManifestValue>()
            .unwrap();
        assert!(matches!(spaced_hex, ManifestValue::Value(tari_bor::Value::Bytes(_))));

        let spaced_addr = "  component_0000000000000000000000000000000000000000000000000000000000000000  "
            .parse::<ManifestValue>()
            .unwrap();
        assert!(spaced_addr.as_address().is_some());

        for empty in ["", "   ", "\t\n"] {
            let parsed = empty.parse::<ManifestValue>().unwrap();
            assert_eq!(
                parsed.to_value().unwrap(),
                tari_bor::Value::Bytes(vec![]),
                "expected {empty:?} to decode as empty bytes"
            );
        }
    }

    #[test]
    fn it_parses_negative_integer_variables_and_rejects_invalid_ones() {
        let cases: &[(&str, i128)] = &[
            ("-1", -1),
            ("-0", 0),
            ("-42i64", -42),
            ("-128i8", i128::from(i8::MIN)),
            ("-32768i16", i128::from(i16::MIN)),
            ("-2147483648i32", i128::from(i32::MIN)),
            ("-9223372036854775808", i128::from(i64::MIN)),
            ("-18446744073709551616", -i128::from(u64::MAX) - 1),
        ];
        for &(input, expected) in cases {
            let parsed = input.parse::<ManifestValue>().unwrap_or_else(|e| panic!("{input}: {e}"));
            assert_eq!(parsed.to_value().unwrap(), tari_bor::Value::Integer(expected), "{input}");
        }

        let list = "[-1, -42i64, 5]".parse::<ManifestValue>().unwrap();
        assert_eq!(
            list.to_value().unwrap(),
            tari_bor::Value::Array(vec![
                tari_bor::Value::Integer(-1),
                tari_bor::Value::Integer(-42),
                tari_bor::Value::Integer(5),
            ])
        );

        let globals = std::collections::HashMap::from([("x".to_string(), "-42i64".parse::<ManifestValue>().unwrap())]);
        let template_hex = "0000000000000000000000000000000000000000000000000000000000000001";
        let manifest = crate::parse_manifest(
            &format!("use template_{template_hex} as T; fn main() {{ T::foo(var!(\"x\")); }}"),
            globals,
            Default::default(),
            Default::default(),
        )
        .unwrap();
        let tari_ootle_transaction::Instruction::CallFunction { args, .. } = &manifest.instructions[0] else {
            panic!("expected CallFunction instruction");
        };
        assert_eq!(arg_to_value(args[0].clone()).unwrap(), tari_bor::Value::Integer(-42));

        for invalid in [
            "-1u8",
            "-0u64",
            "-129i8",
            "-9223372036854775809i64",
            "-18446744073709551617",
            "-",
            "--1",
            "-abc",
            "-1.5",
        ] {
            assert!(
                invalid.parse::<ManifestValue>().is_err(),
                "expected {invalid:?} to fail"
            );
        }
    }
}
