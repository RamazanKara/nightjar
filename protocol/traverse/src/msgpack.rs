//! Minimal MessagePack codec for OpenDHT's UDP KRPC wire format.
//!
//! Encodes and decodes bounded MessagePack values with zero external dependencies so
//! `rubylight-traverse` cross-compiles cleanly to Windows, Linux, macOS, Android, iOS, tvOS
//! and LG webOS. Decoding enforces depth and item budgets so hostile UDP datagrams cannot
//! exhaust stack or heap memory.

/// Nesting deeper than this is refused: OpenDHT KRPC messages never exceed five levels.
const MAX_DEPTH: usize = 16;
/// Total decoded values per datagram, capping AST allocations on hostile UDP packets.
const MAX_ITEMS: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Nil,
    Bool(bool),
    Uint(u64),
    Int(i64),
    F32(u32),
    F64(u64),
    /// MessagePack `str` bytes (UTF-8 by convention; kept raw so legacy `raw` blobs still decode).
    Str(Vec<u8>),
    Bin(Vec<u8>),
    Array(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Ext(i8, Vec<u8>),
}

impl Value {
    pub fn str(s: &str) -> Self {
        Value::Str(s.as_bytes().to_vec())
    }

    pub fn bin(bytes: impl Into<Vec<u8>>) -> Self {
        Value::Bin(bytes.into())
    }

    pub fn map<'a>(entries: impl IntoIterator<Item = (&'a str, Value)>) -> Self {
        Value::Map(
            entries
                .into_iter()
                .map(|(k, v)| (Value::str(k), v))
                .collect(),
        )
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        let key = key.as_bytes();
        match self {
            Value::Map(entries) => entries.iter().find_map(|(k, v)| match k {
                Value::Str(bytes) if bytes.as_slice() == key => Some(v),
                _ => None,
            }),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(bytes) => std::str::from_utf8(bytes).ok(),
            _ => None,
        }
    }

    /// Returns raw bytes for `Bin` or `Str` (matching OpenDHT's `unpackBlob` flexibility).
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bin(bytes) | Value::Str(bytes) => Some(bytes),
            _ => None,
        }
    }

    /// Extracts a byte blob from `Bin`, `Str`, or an `Array` of `0..=255` integers (matching
    /// OpenDHT's `unpackBlob`).
    pub fn to_blob(&self) -> Option<Vec<u8>> {
        match self {
            Value::Bin(bytes) | Value::Str(bytes) => Some(bytes.clone()),
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let byte = u8::try_from(item.as_u64()?).ok()?;
                    out.push(byte);
                }
                Some(out)
            }
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Uint(n) => Some(*n),
            Value::Int(n) => u64::try_from(*n).ok(),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            Value::Uint(n) => i64::try_from(*n).ok(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&[(Value, Value)]> {
        match self {
            Value::Map(entries) => Some(entries),
            _ => None,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode_into(&mut out);
        out
    }

    pub fn encode_into(&self, out: &mut Vec<u8>) {
        match self {
            Value::Nil => out.push(0xc0),
            Value::Bool(false) => out.push(0xc2),
            Value::Bool(true) => out.push(0xc3),
            Value::Uint(n) => encode_uint(*n, out),
            Value::Int(n) => encode_int(*n, out),
            Value::F32(bits) => {
                out.push(0xca);
                out.extend_from_slice(&bits.to_be_bytes());
            }
            Value::F64(bits) => {
                out.push(0xcb);
                out.extend_from_slice(&bits.to_be_bytes());
            }
            Value::Str(bytes) => encode_str(bytes, out),
            Value::Bin(bytes) => encode_bin(bytes, out),
            Value::Array(items) => {
                encode_array_header(items.len(), out);
                for item in items {
                    item.encode_into(out);
                }
            }
            Value::Map(entries) => {
                encode_map_header(entries.len(), out);
                for (k, v) in entries {
                    k.encode_into(out);
                    v.encode_into(out);
                }
            }
            Value::Ext(kind, data) => encode_ext(*kind, data, out),
        }
    }
}

/// Whether `input` begins with a MessagePack map header (`fixmap`, `map16`, or `map32`).
/// Disjoint on byte 0 from `crate::wire` (`0xa7`) and `crate::stun` (`0x00..=0x3f`).
pub fn is_map(input: &[u8]) -> bool {
    matches!(input.first(), Some(0x80..=0x8f | 0xde | 0xdf))
}

fn encode_uint(n: u64, out: &mut Vec<u8>) {
    if n <= 0x7f {
        out.push(n as u8);
    } else if let Ok(v) = u8::try_from(n) {
        out.push(0xcc);
        out.push(v);
    } else if let Ok(v) = u16::try_from(n) {
        out.push(0xcd);
        out.extend_from_slice(&v.to_be_bytes());
    } else if let Ok(v) = u32::try_from(n) {
        out.push(0xce);
        out.extend_from_slice(&v.to_be_bytes());
    } else {
        out.push(0xcf);
        out.extend_from_slice(&n.to_be_bytes());
    }
}

fn encode_int(n: i64, out: &mut Vec<u8>) {
    if n >= 0 {
        encode_uint(n as u64, out);
    } else if n >= -32 {
        out.push(n as i8 as u8);
    } else if let Ok(v) = i8::try_from(n) {
        out.push(0xd0);
        out.push(v as u8);
    } else if let Ok(v) = i16::try_from(n) {
        out.push(0xd1);
        out.extend_from_slice(&v.to_be_bytes());
    } else if let Ok(v) = i32::try_from(n) {
        out.push(0xd2);
        out.extend_from_slice(&v.to_be_bytes());
    } else {
        out.push(0xd3);
        out.extend_from_slice(&n.to_be_bytes());
    }
}

fn encode_str(bytes: &[u8], out: &mut Vec<u8>) {
    let len = bytes.len();
    if len <= 31 {
        out.push(0xa0 | len as u8);
    } else if let Ok(v) = u8::try_from(len) {
        out.push(0xd9);
        out.push(v);
    } else if let Ok(v) = u16::try_from(len) {
        out.push(0xda);
        out.extend_from_slice(&v.to_be_bytes());
    } else {
        let v = u32::try_from(len).expect("msgpack str length fits u32");
        out.push(0xdb);
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(bytes);
}

fn encode_bin(bytes: &[u8], out: &mut Vec<u8>) {
    let len = bytes.len();
    if let Ok(v) = u8::try_from(len) {
        out.push(0xc4);
        out.push(v);
    } else if let Ok(v) = u16::try_from(len) {
        out.push(0xc5);
        out.extend_from_slice(&v.to_be_bytes());
    } else {
        let v = u32::try_from(len).expect("msgpack bin length fits u32");
        out.push(0xc6);
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(bytes);
}

fn encode_array_header(len: usize, out: &mut Vec<u8>) {
    if len <= 15 {
        out.push(0x90 | len as u8);
    } else if let Ok(v) = u16::try_from(len) {
        out.push(0xdc);
        out.extend_from_slice(&v.to_be_bytes());
    } else {
        let v = u32::try_from(len).expect("msgpack array length fits u32");
        out.push(0xdd);
        out.extend_from_slice(&v.to_be_bytes());
    }
}

fn encode_map_header(len: usize, out: &mut Vec<u8>) {
    if len <= 15 {
        out.push(0x80 | len as u8);
    } else if let Ok(v) = u16::try_from(len) {
        out.push(0xde);
        out.extend_from_slice(&v.to_be_bytes());
    } else {
        let v = u32::try_from(len).expect("msgpack map length fits u32");
        out.push(0xdf);
        out.extend_from_slice(&v.to_be_bytes());
    }
}

fn encode_ext(kind: i8, data: &[u8], out: &mut Vec<u8>) {
    match data.len() {
        1 => out.push(0xd4),
        2 => out.push(0xd5),
        4 => out.push(0xd6),
        8 => out.push(0xd7),
        16 => out.push(0xd8),
        len if len <= u8::MAX as usize => {
            out.push(0xc7);
            out.push(len as u8);
        }
        len if len <= u16::MAX as usize => {
            out.push(0xc8);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        }
        len => {
            let v = u32::try_from(len).expect("msgpack ext length fits u32");
            out.push(0xc9);
            out.extend_from_slice(&v.to_be_bytes());
        }
    }
    out.push(kind as u8);
    out.extend_from_slice(data);
}

/// Decodes one complete MessagePack value; trailing bytes are an error.
pub fn decode(input: &[u8]) -> Option<Value> {
    let mut at = 0;
    let mut budget = MAX_ITEMS;
    let value = decode_at(input, &mut at, 0, &mut budget)?;
    (at == input.len()).then_some(value)
}

fn take<'a>(input: &'a [u8], at: &mut usize, n: usize) -> Option<&'a [u8]> {
    let end = at.checked_add(n)?;
    let slice = input.get(*at..end)?;
    *at = end;
    Some(slice)
}

fn take_u8(input: &[u8], at: &mut usize) -> Option<u8> {
    take(input, at, 1).map(|b| b[0])
}

fn take_u16(input: &[u8], at: &mut usize) -> Option<u16> {
    let b = take(input, at, 2)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}

fn take_u32(input: &[u8], at: &mut usize) -> Option<u32> {
    let b = take(input, at, 4)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn take_u64(input: &[u8], at: &mut usize) -> Option<u64> {
    let b = take(input, at, 8)?;
    Some(u64::from_be_bytes(b.try_into().unwrap()))
}

fn decode_at(input: &[u8], at: &mut usize, depth: usize, budget: &mut usize) -> Option<Value> {
    if depth > MAX_DEPTH || *budget == 0 {
        return None;
    }
    *budget -= 1;
    let tag = take_u8(input, at)?;
    match tag {
        0x00..=0x7f => Some(Value::Uint(tag as u64)),
        0x80..=0x8f => decode_map(input, at, (tag & 0x0f) as usize, depth, budget),
        0x90..=0x9f => decode_array(input, at, (tag & 0x0f) as usize, depth, budget),
        0xa0..=0xbf => bytes_to_str(take(input, at, (tag & 0x1f) as usize)),
        0xc0 => Some(Value::Nil),
        0xc1 => None, // never used in MessagePack
        0xc2 => Some(Value::Bool(false)),
        0xc3 => Some(Value::Bool(true)),
        0xc4 => {
            let n = take_u8(input, at)? as usize;
            Some(Value::Bin(take(input, at, n)?.to_vec()))
        }
        0xc5 => {
            let n = take_u16(input, at)? as usize;
            Some(Value::Bin(take(input, at, n)?.to_vec()))
        }
        0xc6 => {
            let n = usize::try_from(take_u32(input, at)?).ok()?;
            Some(Value::Bin(take(input, at, n)?.to_vec()))
        }
        0xc7 => {
            let n = take_u8(input, at)? as usize;
            let kind = take_u8(input, at)? as i8;
            Some(Value::Ext(kind, take(input, at, n)?.to_vec()))
        }
        0xc8 => {
            let n = take_u16(input, at)? as usize;
            let kind = take_u8(input, at)? as i8;
            Some(Value::Ext(kind, take(input, at, n)?.to_vec()))
        }
        0xc9 => {
            let n = usize::try_from(take_u32(input, at)?).ok()?;
            let kind = take_u8(input, at)? as i8;
            Some(Value::Ext(kind, take(input, at, n)?.to_vec()))
        }
        0xca => Some(Value::F32(take_u32(input, at)?)),
        0xcb => Some(Value::F64(take_u64(input, at)?)),
        0xcc => Some(Value::Uint(take_u8(input, at)? as u64)),
        0xcd => Some(Value::Uint(take_u16(input, at)? as u64)),
        0xce => Some(Value::Uint(take_u32(input, at)? as u64)),
        0xcf => Some(Value::Uint(take_u64(input, at)?)),
        0xd0 => Some(Value::Int(take_u8(input, at)? as i8 as i64)),
        0xd1 => Some(Value::Int(take_u16(input, at)? as i16 as i64)),
        0xd2 => Some(Value::Int(take_u32(input, at)? as i32 as i64)),
        0xd3 => Some(Value::Int(take_u64(input, at)? as i64)),
        0xd4 => decode_fixext(input, at, 1),
        0xd5 => decode_fixext(input, at, 2),
        0xd6 => decode_fixext(input, at, 4),
        0xd7 => decode_fixext(input, at, 8),
        0xd8 => decode_fixext(input, at, 16),
        0xd9 => {
            let n = take_u8(input, at)? as usize;
            bytes_to_str(take(input, at, n))
        }
        0xda => {
            let n = take_u16(input, at)? as usize;
            bytes_to_str(take(input, at, n))
        }
        0xdb => {
            let n = usize::try_from(take_u32(input, at)?).ok()?;
            bytes_to_str(take(input, at, n))
        }
        0xdc => {
            let n = take_u16(input, at)? as usize;
            decode_array(input, at, n, depth, budget)
        }
        0xdd => {
            let n = usize::try_from(take_u32(input, at)?).ok()?;
            decode_array(input, at, n, depth, budget)
        }
        0xde => {
            let n = take_u16(input, at)? as usize;
            decode_map(input, at, n, depth, budget)
        }
        0xdf => {
            let n = usize::try_from(take_u32(input, at)?).ok()?;
            decode_map(input, at, n, depth, budget)
        }
        0xe0..=0xff => Some(Value::Int(tag as i8 as i64)),
    }
}

fn bytes_to_str(slice: Option<&[u8]>) -> Option<Value> {
    slice.map(|bytes| Value::Str(bytes.to_vec()))
}

fn decode_fixext(input: &[u8], at: &mut usize, len: usize) -> Option<Value> {
    let kind = take_u8(input, at)? as i8;
    Some(Value::Ext(kind, take(input, at, len)?.to_vec()))
}

fn decode_array(
    input: &[u8],
    at: &mut usize,
    len: usize,
    depth: usize,
    budget: &mut usize,
) -> Option<Value> {
    if len > *budget || len > input.len().saturating_sub(*at) {
        return None;
    }
    let mut items = Vec::with_capacity(len);
    for _ in 0..len {
        items.push(decode_at(input, at, depth + 1, budget)?);
    }
    Some(Value::Array(items))
}

fn decode_map(
    input: &[u8],
    at: &mut usize,
    len: usize,
    depth: usize,
    budget: &mut usize,
) -> Option<Value> {
    if len.saturating_mul(2) > *budget || len.saturating_mul(2) > input.len().saturating_sub(*at) {
        return None;
    }
    let mut entries = Vec::with_capacity(len);
    for _ in 0..len {
        let k = decode_at(input, at, depth + 1, budget)?;
        let v = decode_at(input, at, depth + 1, budget)?;
        entries.push((k, v));
    }
    Some(Value::Map(entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_types_round_trip() {
        let value = Value::map([
            ("nil", Value::Nil),
            ("t", Value::Bool(true)),
            ("f", Value::Bool(false)),
            ("u0", Value::Uint(0)),
            ("u7f", Value::Uint(127)),
            ("u8", Value::Uint(200)),
            ("u16", Value::Uint(40_000)),
            ("u32", Value::Uint(100_000)),
            ("u64", Value::Uint(u64::MAX)),
            ("neg_fix", Value::Int(-1)),
            ("neg_fix_min", Value::Int(-32)),
            ("i8", Value::Int(-100)),
            ("i16", Value::Int(-10_000)),
            ("i32", Value::Int(-100_000)),
            ("i64", Value::Int(i64::MIN)),
            ("f32", Value::F32(1.5f32.to_bits())),
            ("f64", Value::F64(2.25f64.to_bits())),
            ("str", Value::str("hello")),
            ("str_long", Value::str(&"a".repeat(300))),
            ("bin", Value::bin(vec![0, 1, 2, 255])),
            ("bin_long", Value::bin(vec![0x5a; 300])),
            (
                "arr",
                Value::Array(vec![Value::Uint(1), Value::str("two"), Value::bin([3, 4])]),
            ),
            (
                "int_map",
                Value::Map(vec![(
                    Value::Uint(0),
                    Value::map([("o", Value::Uint(0)), ("d", Value::bin(*b"chunk"))]),
                )]),
            ),
            ("ext", Value::Ext(7, vec![1, 2, 3])),
        ]);
        let encoded = value.encode();
        assert!(is_map(&encoded));
        assert_eq!(decode(&encoded), Some(value));
    }

    #[test]
    fn is_map_is_disjoint_from_wire_and_stun() {
        assert!(is_map(&[0x80]));
        assert!(is_map(&[0x8f]));
        assert!(is_map(&[0xde, 0, 0]));
        assert!(is_map(&[0xdf, 0, 0, 0, 0]));
        assert!(!is_map(&[]));
        assert!(!is_map(&crate::wire::MAGIC));
        assert!(!is_map(&crate::stun::binding_request(&[1; 12])));
    }

    #[test]
    fn malformed_and_oversized_inputs_are_refused() {
        for bad in [
            &[][..],
            &[0xc1],             // reserved tag
            &[0xc4, 5, 1, 2],    // truncated bin8
            &[0xa5, b'a', b'b'], // truncated fixstr
            &[0x81, 0xa1, b'a'], // map missing value
            &[0x01, 0x02],       // trailing byte
            &[0xde, 0xff, 0xff], // huge map header
            &[0xdd, 0x7f, 0xff, 0xff, 0xff],
        ] {
            assert_eq!(decode(bad), None, "{bad:02x?}");
        }
        // Excessive nesting depth is rejected.
        let mut deep = vec![0x91; MAX_DEPTH + 2];
        deep.push(0x00);
        assert_eq!(decode(&deep), None);

        // Item budget rejects oversized flat arrays.
        let mut at_limit = vec![0xdc];
        at_limit.extend_from_slice(&((MAX_ITEMS - 1) as u16).to_be_bytes());
        at_limit.resize(at_limit.len() + MAX_ITEMS - 1, 0);
        assert!(decode(&at_limit).is_some());

        let mut over_limit = vec![0xdc];
        over_limit.extend_from_slice(&(MAX_ITEMS as u16).to_be_bytes());
        over_limit.resize(over_limit.len() + MAX_ITEMS, 0);
        assert_eq!(decode(&over_limit), None);
    }

    #[test]
    fn to_blob_accepts_bin_str_and_byte_arrays() {
        assert_eq!(Value::bin([1, 2, 3]).to_blob(), Some(vec![1, 2, 3]));
        assert_eq!(Value::str("hi").to_blob(), Some(b"hi".to_vec()));
        assert_eq!(
            Value::Array(vec![Value::Uint(10), Value::Uint(255)]).to_blob(),
            Some(vec![10, 255])
        );
        assert_eq!(Value::Array(vec![Value::Uint(256)]).to_blob(), None);
        assert_eq!(Value::Uint(5).to_blob(), None);
    }
}
