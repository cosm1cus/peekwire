//! Protobuf without its schema: numbers instead of names, and a guess at the types.

use std::fmt::Write;

/// Deeper messages are shown as bytes.
const MAX_DEPTH: usize = 40;
const MAX_FIELD: u64 = (1 << 29) - 1;
const MAX_BYTES_SHOWN: usize = 64;

/// How much of a message to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    Values,
    /// Only what kind of values there are. Without names, nobody can tell which
    /// of them are secret.
    Kinds,
}

enum Value<'a> {
    Varint(u64),
    Fixed64(u64),
    Fixed32(u32),
    Bytes(&'a [u8]),
    Group(Vec<Field<'a>>),
}

struct Field<'a> {
    number: u64,
    value: Value<'a>,
}

/// Like `protoc --decode_raw`. `None` if this is not a Protobuf message.
pub fn describe(data: &[u8], detail: Detail) -> Option<String> {
    let mut reader = Reader(data);
    let fields = reader.fields(None, 0)?;
    let mut out = String::new();
    write_fields(&mut out, &fields, detail, 0);
    Some(out)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (data, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(data)
    }

    fn varint(&mut self) -> Option<u64> {
        let mut value = 0_u64;
        for shift in (0..70).step_by(7) {
            let byte = self.take(1)?[0];
            value |= u64::from(byte & 0x7f).checked_shl(shift).unwrap_or(0);
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    /// Up to the end of the data, or of the group with this number.
    fn fields(&mut self, group: Option<u64>, depth: usize) -> Option<Vec<Field<'a>>> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut fields = Vec::new();
        while !self.0.is_empty() {
            let key = self.varint()?;
            let number = key >> 3;
            if !(1..=MAX_FIELD).contains(&number) {
                return None;
            }
            let value = match key & 7 {
                0 => Value::Varint(self.varint()?),
                1 => Value::Fixed64(u64::from_le_bytes(self.take(8)?.try_into().ok()?)),
                2 => {
                    let length = usize::try_from(self.varint()?).ok()?;
                    Value::Bytes(self.take(length)?)
                }
                3 => Value::Group(self.fields(Some(number), depth + 1)?),
                4 if group == Some(number) => return Some(fields),
                5 => Value::Fixed32(u32::from_le_bytes(self.take(4)?.try_into().ok()?)),
                _ => return None,
            };
            fields.push(Field { number, value });
        }
        group.is_none().then_some(fields)
    }
}

fn write_fields(out: &mut String, fields: &[Field<'_>], detail: Detail, depth: usize) {
    let indent = "  ".repeat(depth);
    let hidden = detail == Detail::Kinds;
    for Field { number, value } in fields {
        // Writing to a string cannot fail.
        let _ = match value {
            Value::Varint(_) | Value::Fixed32(_) | Value::Fixed64(_) if hidden => {
                writeln!(out, "{indent}{number}: number")
            }
            // Negative numbers take up all 64 bits.
            Value::Varint(value) if *value > i64::MAX as u64 => {
                writeln!(out, "{indent}{number}: {}", *value as i64)
            }
            Value::Varint(value) => writeln!(out, "{indent}{number}: {value}"),
            Value::Fixed64(bits) => {
                let float = f64::from_bits(*bits);
                writeln!(out, "{indent}{number}: {bits}  # or {float:?}")
            }
            Value::Fixed32(bits) => {
                let float = f32::from_bits(*bits);
                writeln!(out, "{indent}{number}: {bits}  # or {float:?}")
            }
            Value::Group(fields) => {
                let _ = writeln!(out, "{indent}{number} {{");
                write_fields(out, fields, detail, depth + 1);
                writeln!(out, "{indent}}}")
            }
            Value::Bytes(data) => match guess(data, depth) {
                Guess::Message(fields) => {
                    let _ = writeln!(out, "{indent}{number} {{");
                    write_fields(out, &fields, detail, depth + 1);
                    writeln!(out, "{indent}}}")
                }
                Guess::Text(text) if hidden => {
                    let length = text.chars().count();
                    writeln!(out, "{indent}{number}: text of {length} characters")
                }
                Guess::Text(text) => writeln!(out, "{indent}{number}: {text:?}"),
                Guess::Bytes if hidden => {
                    writeln!(out, "{indent}{number}: {} bytes", data.len())
                }
                Guess::Bytes => {
                    let _ = write!(out, "{indent}{number}: {} bytes  #", data.len());
                    for byte in data.iter().take(MAX_BYTES_SHOWN) {
                        let _ = write!(out, " {byte:02x}");
                    }
                    let cut = data.len() > MAX_BYTES_SHOWN;
                    writeln!(out, "{}", if cut { " …" } else { "" })
                }
            },
        };
    }
}

enum Guess<'a> {
    Text(&'a str),
    Message(Vec<Field<'a>>),
    Bytes,
}

fn guess(data: &[u8], depth: usize) -> Guess<'_> {
    let text = std::str::from_utf8(data).ok().filter(|text| {
        let is_odd = |c: char| c.is_control() && !matches!(c, '\n' | '\r' | '\t');
        !text.contains(is_odd)
    });
    match text {
        // The first field of a message often looks like a line break.
        Some(text) if !text.starts_with(['\n', '\r', '\t']) => return Guess::Text(text),
        _ => {}
    }
    match Reader(data).fields(None, depth + 1) {
        Some(fields) => Guess::Message(fields),
        None => text.map_or(Guess::Bytes, Guess::Text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_described_without_a_schema() {
        let mut message = vec![0x08, 0x96, 0x01]; // 1: 150
        message.extend(b"\x12\x07testing"); // 2: "testing"
        message.extend(b"\x1a\x07\x0a\x05hello"); // 3 { 1: "hello" }
        message.extend(b"\x22\x02\xff\x00"); // 4: bytes
        message.extend([0x2d, 0, 0, 0x80, 0x3f]); // 5: 1.0
        message.extend([
            0x30, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
        ]); // 6: -1
        message.extend([0x3b, 0x08, 0x01, 0x3c]); // 7, a group
        let expected = "1: 150\n2: \"testing\"\n3 {\n  1: \"hello\"\n}\n4: 2 bytes  # ff 00\n\
            5: 1065353216  # or 1.0\n6: -1\n7 {\n  1: 1\n}\n";
        assert_eq!(describe(&message, Detail::Values).unwrap(), expected);

        let kinds = describe(&message, Detail::Kinds).unwrap();
        assert!(kinds.starts_with("1: number\n2: text of 7 characters\n3 {\n  1: text of 5"));
        assert!(!kinds.contains("testing") && !kinds.contains("ff"));
        assert_eq!(describe(b"", Detail::Values).as_deref(), Some(""));
    }

    #[test]
    fn other_data_is_not_taken_for_a_message() {
        for data in [
            &b"{\"a\":1}"[..],
            b"\x08",
            b"\x12\x05ab",
            b"\x00\x01",
            b"\x3c",
            b"\x3b\x08\x01",
        ] {
            assert_eq!(describe(data, Detail::Values), None, "{data:?}");
        }
        // Each level needs two bytes, so depth is limited by us and not by the size.
        let deep = vec![0x0b; 100_000];
        assert_eq!(describe(&deep, Detail::Values), None);
    }
}
