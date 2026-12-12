//! Protobuf without a schema: enough to read Meet's answers by field number and to write its small requests.
//!
//! Meet's messages are known only from what its page sends and is sent, so there is no `.proto` for them: a
//! message is read as its fields in order, and written field by field.

/// A field's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
  /// A number.
  Varint(u64),
  /// A string, bytes, or a message.
  Bytes(Vec<u8>),
  /// A 32- or 64-bit fixed value, which nothing here reads.
  Fixed,
}

/// The fields of a message, each with its number, in the order they came.
pub type Fields = Vec<(u32, Value)>;

fn read_varint(data: &[u8], at: &mut usize) -> Option<u64> {
  let mut value = 0_u64;
  for shift in (0..64).step_by(7) {
    let byte = *data.get(*at)?;
    *at += 1;
    value |= u64::from(byte & 0x7f) << shift;
    if byte < 0x80 {
      return Some(value);
    }
  }
  None
}

/// The fields of a message, or `None` when the bytes are not one.
pub fn parse(data: &[u8]) -> Option<Fields> {
  let mut fields = Vec::new();
  let mut at = 0;
  while at < data.len() {
    let key = read_varint(data, &mut at)?;
    let number = u32::try_from(key >> 3).ok().filter(|number| *number > 0)?;
    let value = match key & 7 {
      0 => Value::Varint(read_varint(data, &mut at)?),
      1 => {
        at = at.checked_add(8).filter(|end| *end <= data.len())?;
        Value::Fixed
      },
      5 => {
        at = at.checked_add(4).filter(|end| *end <= data.len())?;
        Value::Fixed
      },
      2 => {
        let length = usize::try_from(read_varint(data, &mut at)?).ok()?;
        let end = at.checked_add(length).filter(|end| *end <= data.len())?;
        let bytes = data.get(at..end)?.to_vec();
        at = end;
        Value::Bytes(bytes)
      },
      _ => return None,
    };
    fields.push((number, value));
  }
  Some(fields)
}

/// The text of the first field `number`, when it is a string.
pub fn text(fields: &[(u32, Value)], number: u32) -> Option<String> {
  fields.iter().find_map(|(found, value)| match value {
    Value::Bytes(bytes) if *found == number => String::from_utf8(bytes.clone()).ok(),
    _ => None,
  })
}

/// The first field `number` as a number, 0 when there is none.
pub fn number(fields: &[(u32, Value)], number: u32) -> u64 {
  fields
    .iter()
    .find_map(|(found, value)| match value {
      Value::Varint(value) if *found == number => Some(*value),
      _ => None,
    })
    .unwrap_or(0)
}

/// The first field `number` as a message.
pub fn message(fields: &[(u32, Value)], number: u32) -> Option<Fields> {
  fields.iter().find_map(|(found, value)| match value {
    Value::Bytes(bytes) if *found == number => parse(bytes),
    _ => None,
  })
}

/// Every field `number` that is a message.
pub fn messages(fields: &[(u32, Value)], number: u32) -> Vec<Fields> {
  fields
    .iter()
    .filter_map(|(found, value)| match value {
      Value::Bytes(bytes) if *found == number => parse(bytes),
      _ => None,
    })
    .collect()
}

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
  while value >= 0x80 {
    out.push(u8::try_from(value & 0x7f).unwrap_or(0) | 0x80);
    value >>= 7;
  }
  out.push(u8::try_from(value).unwrap_or(0));
}

/// A number field.
pub fn varint(number: u32, value: u64) -> Vec<u8> {
  let mut out = Vec::new();
  write_varint(&mut out, u64::from(number) << 3);
  write_varint(&mut out, value);
  out
}

/// A length-delimited field: a string, bytes, or a message.
pub fn bytes(number: u32, bytes: &[u8]) -> Vec<u8> {
  let mut out = Vec::new();
  write_varint(&mut out, u64::from(number) << 3 | 2);
  write_varint(&mut out, u64::try_from(bytes.len()).unwrap_or(0));
  out.extend_from_slice(bytes);
  out
}

/// A 32-bit float field.
pub fn float(number: u32, value: f32) -> Vec<u8> {
  let mut out = Vec::new();
  write_varint(&mut out, u64::from(number) << 3 | 5);
  out.extend_from_slice(&value.to_le_bytes());
  out
}

#[cfg(test)]
mod tests {
  use super::{Value, bytes, float, message, number, parse, text, varint};

  #[test]
  fn fields_come_back_as_written() {
    let inner = [varint(1, 300), bytes(2, b"spaces/abc")].concat();
    let outer = [bytes(4, &inner), varint(9, 0), float(3, 1.0)].concat();
    let fields = parse(&outer).unwrap_or_default();
    assert_eq!(fields.len(), 3);
    let inner = message(&fields, 4).unwrap_or_default();
    assert_eq!(number(&inner, 1), 300);
    assert_eq!(text(&inner, 2).as_deref(), Some("spaces/abc"));
    assert_eq!(fields.last(), Some(&(3, Value::Fixed)));
  }

  #[test]
  fn a_float_is_its_four_bytes() {
    assert_eq!(float(1, 1.0), [0x0d, 0x00, 0x00, 0x80, 0x3f]);
  }

  #[test]
  fn cut_bytes_are_no_message() {
    let whole = bytes(2, b"hello");
    assert!(parse(whole.get(..4).unwrap_or_default()).is_none());
    assert!(parse(&[0x07]).is_none());
  }
}
