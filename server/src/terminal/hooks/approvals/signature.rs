//! Match Python's compact, key-sorted json.dumps([tool, input], ensure_ascii=True).
use super::super::digest;
use anyhow::Result;
use serde_json::{Value, value::RawValue};
use std::collections::BTreeMap;

struct ApprovalJson;

impl serde_json::ser::Formatter for ApprovalJson {
    fn write_f64<W: std::io::Write + ?Sized>(
        &mut self,
        out: &mut W,
        value: f64,
    ) -> std::io::Result<()> {
        // Keep the shortest round-tripping digits. Python switches to
        // scientific notation one decade earlier and pads short exponents.
        let repr = serde_json::to_string(&value)?;
        if let Some((mantissa, exponent)) = repr.split_once('e') {
            let exponent = exponent.parse::<i32>().expect("serialized exponent");
            write!(out, "{mantissa}e{exponent:+03}")
        } else if let Some(digits) = repr.trim_start_matches('-').strip_prefix("0.0000")
            && !digits.is_empty()
        {
            if value.is_sign_negative() {
                out.write_all(b"-")?;
            }
            out.write_all(&digits.as_bytes()[..1])?;
            if digits.len() > 1 {
                write!(out, ".{}", &digits[1..])?;
            }
            out.write_all(b"e-05")
        } else {
            out.write_all(repr.as_bytes())
        }
    }
}

// Value rounds integers outside i64/u64 to f64 and treats integer -0 as
// negative floating point zero. Consult the original tokens only when a
// number could have lost that distinction. Codex command signatures use
// just the command string, so unrelated numeric metadata never participates.
fn ambiguous(input: &Value) -> bool {
    match input {
        Value::Number(n) if n.is_f64() => {
            let f = n.as_f64().unwrap();
            f.abs() >= (1_u64 << 63) as f64 || f.to_bits() == (-0.0_f64).to_bits()
        }
        Value::Object(o) => o.values().any(ambiguous),
        Value::Array(a) => a.iter().any(ambiguous),
        _ => false,
    }
}

type Fields<'a> = BTreeMap<String, &'a RawValue>;

// The hook already parsed the complete payload with serde_json's recursion
// limit. Walk that tree for structure and ordering, borrowing original
// values by decoded key (including the last occurrence of duplicate keys).
fn write_input(out: &mut Vec<u8>, input: &Value, raw: &RawValue) -> Result<()> {
    match input {
        Value::Object(map) => {
            let fields: Fields = serde_json::from_str(raw.get())?;
            out.push(b'{');
            for (index, (key, value)) in map.iter().enumerate() {
                if index != 0 {
                    out.push(b',');
                }
                serde_json::to_writer(&mut *out, key)?;
                out.push(b':');
                write_input(out, value, fields[key])?;
            }
            out.push(b'}');
        }
        Value::Array(items) => {
            let values: Vec<&RawValue> = serde_json::from_str(raw.get())?;
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index != 0 {
                    out.push(b',');
                }
                write_input(out, item, values[index])?;
            }
            out.push(b']');
        }
        Value::Number(_) if !raw.get().contains(['.', 'e', 'E']) => {
            let token = raw.get();
            out.extend_from_slice(if token == "-0" {
                b"0"
            } else {
                token.as_bytes()
            });
        }
        _ => serde::Serialize::serialize(
            input,
            &mut serde_json::Serializer::with_formatter(out, ApprovalJson),
        )?,
    }
    Ok(())
}

pub(super) fn signature(tool: &str, input: &Value, raw: &[u8]) -> Result<String> {
    let mut compact = Vec::new();
    if ambiguous(input) {
        let payload: Fields = serde_json::from_slice(raw)?;
        compact.push(b'[');
        serde_json::to_writer(&mut compact, tool)?;
        compact.push(b',');
        write_input(&mut compact, input, payload["tool_input"])?;
        compact.push(b']');
    } else {
        let mut encoder = serde_json::Serializer::with_formatter(&mut compact, ApprovalJson);
        serde::Serialize::serialize(&(tool, input), &mut encoder)?;
    }
    Ok(digest(&crate::host::ascii_json(std::str::from_utf8(
        &compact,
    )?)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_identity_survives_float_rounding() {
        for (literal, expected) in [
            ("-0", "0"),
            ("-0.0", "-0.0"),
            ("-9223372036854775808", "-9223372036854775808"),
            ("-9223372036854775809", "-9223372036854775809"),
            ("18446744073709551615", "18446744073709551615"),
            ("18446744073709551616", "18446744073709551616"),
            ("18446744073709551617", "18446744073709551617"),
            ("1.8446744073709552E19", "1.8446744073709552e+19"),
        ] {
            let raw = format!(r#"{{"tool_input":[{{"amount":3,"\u0061mount":{literal}}}]}}"#);
            let payload: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(
                signature("tool", &payload["tool_input"], raw.as_bytes()).unwrap(),
                digest(&format!(r#"["tool",[{{"amount":{expected}}}]]"#)),
                "{literal}"
            );
        }
    }
}
