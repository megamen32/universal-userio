//! MessagePack value transport without JSON integer coercion or string-only
//! map keys. The bounded prototype preserves standard scalar and container
//! values and the actual MAX numeric extension 1.
use super::{WireError, MAX_PAYLOAD};
use rmp::{encode as msg, Marker};

const MAX_COLLECTION: usize = 100_000;
// Bound aggregate declared child capacities as well as serialized bytes.
// One maximum-size map plus its root still fits.
pub(super) const MAX_NODES: usize = 200_001;
// Conservative prototype recursion cap; broader compatibility needs an
// iterative decoder before this codec can replace the existing session.
const MAX_DEPTH: usize = 128;

#[derive(Clone, Debug, PartialEq)]
pub enum WireValue {
    Nil,
    Bool(bool),
    Integer(i128),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    Array(Vec<WireValue>),
    Map(Vec<(WireValue, WireValue)>),
}

fn bounded(depth: usize, size: usize) -> Result<(), WireError> {
    if depth > MAX_DEPTH || size > MAX_PAYLOAD {
        Err(WireError::Budget)
    } else {
        Ok(())
    }
}

fn collection(size: usize) -> Result<u32, WireError> {
    if size > MAX_COLLECTION {
        return Err(WireError::Budget);
    }
    Ok(size as u32)
}

fn reserve_nodes(nodes_left: &mut usize, size: usize) -> Result<(), WireError> {
    *nodes_left = nodes_left.checked_sub(size).ok_or(WireError::Budget)?;
    Ok(())
}

fn scalar_key(value: &WireValue) -> bool {
    !matches!(value, WireValue::Array(_) | WireValue::Map(_))
}

pub(super) fn encode_value(
    value: &WireValue,
    out: &mut Vec<u8>,
    depth: usize,
    nodes_left: &mut usize,
) -> Result<(), WireError> {
    bounded(depth, out.len())?;
    match value {
        WireValue::Nil => msg::write_nil(out).map_err(|_| WireError::MessagePack)?,
        WireValue::Bool(value) => {
            msg::write_bool(out, *value).map_err(|_| WireError::MessagePack)?
        }
        WireValue::Integer(value) if *value >= 0 => {
            let value = u64::try_from(*value).map_err(|_| WireError::Unsupported)?;
            msg::write_uint(out, value).map_err(|_| WireError::MessagePack)?;
        }
        WireValue::Integer(value) => {
            let value = i64::try_from(*value).map_err(|_| WireError::Unsupported)?;
            msg::write_sint(out, value).map_err(|_| WireError::MessagePack)?;
        }
        WireValue::Float(value) => {
            msg::write_f64(out, *value).map_err(|_| WireError::MessagePack)?
        }
        WireValue::Text(value) => {
            bounded(depth, out.len().saturating_add(value.len()))?;
            msg::write_str(out, value).map_err(|_| WireError::MessagePack)?;
        }
        WireValue::Bytes(value) => {
            bounded(depth, out.len().saturating_add(value.len()))?;
            msg::write_bin(out, value).map_err(|_| WireError::MessagePack)?;
        }
        WireValue::Array(items) => {
            reserve_nodes(nodes_left, items.len())?;
            msg::write_array_len(out, collection(items.len())?)
                .map_err(|_| WireError::MessagePack)?;
            for item in items {
                encode_value(item, out, depth + 1, nodes_left)?;
            }
        }
        WireValue::Map(items) => {
            reserve_nodes(nodes_left, items.len().saturating_mul(2))?;
            msg::write_map_len(out, collection(items.len())?)
                .map_err(|_| WireError::MessagePack)?;
            for (key, value) in items {
                if !scalar_key(key) {
                    return Err(WireError::Unsupported);
                }
                encode_value(key, out, depth + 1, nodes_left)?;
                encode_value(value, out, depth + 1, nodes_left)?;
            }
        }
    }
    bounded(depth, out.len())
}

struct Cursor<'a> {
    rest: &'a [u8],
    nodes_left: usize,
}

impl<'a> Cursor<'a> {
    fn reserve_nodes(&mut self, size: usize) -> Result<(), WireError> {
        reserve_nodes(&mut self.nodes_left, size)
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], WireError> {
        if length > self.rest.len() {
            return Err(WireError::MessagePack);
        }
        let (part, rest) = self.rest.split_at(length);
        self.rest = rest;
        Ok(part)
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], WireError> {
        self.take(N)?.try_into().map_err(|_| WireError::MessagePack)
    }

    fn u8(&mut self) -> Result<u8, WireError> {
        Ok(self.bytes::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16, WireError> {
        Ok(u16::from_be_bytes(self.bytes()?))
    }
    fn u32(&mut self) -> Result<u32, WireError> {
        Ok(u32::from_be_bytes(self.bytes()?))
    }
    fn u64(&mut self) -> Result<u64, WireError> {
        Ok(u64::from_be_bytes(self.bytes()?))
    }

    fn text(&mut self, size: usize) -> Result<WireValue, WireError> {
        bounded(0, size)?;
        let value = std::str::from_utf8(self.take(size)?).map_err(|_| WireError::MessagePack)?;
        Ok(WireValue::Text(value.to_owned()))
    }

    fn binary(&mut self, size: usize) -> Result<WireValue, WireError> {
        bounded(0, size)?;
        Ok(WireValue::Bytes(self.take(size)?.to_vec()))
    }

    fn array(&mut self, size: usize, depth: usize) -> Result<WireValue, WireError> {
        collection(size)?;
        if size > self.rest.len() {
            return Err(WireError::MessagePack);
        }
        self.reserve_nodes(size)?;
        let mut values = Vec::with_capacity(size);
        for _ in 0..size {
            values.push(self.value(depth + 1)?);
        }
        Ok(WireValue::Array(values))
    }

    fn map(&mut self, size: usize, depth: usize) -> Result<WireValue, WireError> {
        collection(size)?;
        if size.saturating_mul(2) > self.rest.len() {
            return Err(WireError::MessagePack);
        }
        self.reserve_nodes(size * 2)?;
        let mut entries = Vec::with_capacity(size);
        for _ in 0..size {
            let key = self.value(depth + 1)?;
            if !scalar_key(&key) {
                return Err(WireError::Unsupported);
            }
            entries.push((key, self.value(depth + 1)?));
        }
        Ok(WireValue::Map(entries))
    }

    fn extension(&mut self, size: usize, depth: usize) -> Result<WireValue, WireError> {
        if size > 16 || self.u8()? != 1 {
            return Err(WireError::Unsupported);
        }
        let raw = self.take(size)?;
        let first = *raw.first().ok_or(WireError::Unsupported)?;
        if !matches!(
            Marker::from_u8(first),
            Marker::FixPos(_)
                | Marker::FixNeg(_)
                | Marker::U8
                | Marker::U16
                | Marker::U32
                | Marker::U64
                | Marker::I8
                | Marker::I16
                | Marker::I32
                | Marker::I64
        ) {
            return Err(WireError::Unsupported);
        }
        let mut inner = Cursor {
            rest: raw,
            nodes_left: 0,
        };
        let value = inner.value(depth + 1)?;
        if !inner.rest.is_empty() || !matches!(value, WireValue::Integer(_)) {
            return Err(WireError::Unsupported);
        }
        Ok(value)
    }

    fn value(&mut self, depth: usize) -> Result<WireValue, WireError> {
        bounded(depth, self.rest.len())?;
        let marker = Marker::from_u8(self.u8()?);
        Ok(match marker {
            Marker::Null => WireValue::Nil,
            Marker::False => WireValue::Bool(false),
            Marker::True => WireValue::Bool(true),
            Marker::FixPos(v) => WireValue::Integer(i128::from(v)),
            Marker::FixNeg(v) => WireValue::Integer(i128::from(v)),
            Marker::U8 => WireValue::Integer(i128::from(self.u8()?)),
            Marker::U16 => WireValue::Integer(i128::from(self.u16()?)),
            Marker::U32 => WireValue::Integer(i128::from(self.u32()?)),
            Marker::U64 => WireValue::Integer(i128::from(self.u64()?)),
            Marker::I8 => WireValue::Integer(i128::from(self.u8()? as i8)),
            Marker::I16 => WireValue::Integer(i128::from(i16::from_be_bytes(self.bytes()?))),
            Marker::I32 => WireValue::Integer(i128::from(i32::from_be_bytes(self.bytes()?))),
            Marker::I64 => WireValue::Integer(i128::from(i64::from_be_bytes(self.bytes()?))),
            Marker::F32 => WireValue::Float(f64::from(f32::from_bits(self.u32()?))),
            Marker::F64 => WireValue::Float(f64::from_bits(self.u64()?)),
            Marker::FixStr(n) => self.text(usize::from(n))?,
            Marker::Str8 => {
                let n = usize::from(self.u8()?);
                self.text(n)?
            }
            Marker::Str16 => {
                let n = usize::from(self.u16()?);
                self.text(n)?
            }
            Marker::Str32 => {
                let n = self.u32()? as usize;
                self.text(n)?
            }
            Marker::Bin8 => {
                let n = usize::from(self.u8()?);
                self.binary(n)?
            }
            Marker::Bin16 => {
                let n = usize::from(self.u16()?);
                self.binary(n)?
            }
            Marker::Bin32 => {
                let n = self.u32()? as usize;
                self.binary(n)?
            }
            Marker::FixArray(n) => self.array(usize::from(n), depth)?,
            Marker::Array16 => {
                let n = usize::from(self.u16()?);
                self.array(n, depth)?
            }
            Marker::Array32 => {
                let n = self.u32()? as usize;
                self.array(n, depth)?
            }
            Marker::FixMap(n) => self.map(usize::from(n), depth)?,
            Marker::Map16 => {
                let n = usize::from(self.u16()?);
                self.map(n, depth)?
            }
            Marker::Map32 => {
                let n = self.u32()? as usize;
                self.map(n, depth)?
            }
            Marker::FixExt1 => self.extension(1, depth)?,
            Marker::FixExt2 => self.extension(2, depth)?,
            Marker::FixExt4 => self.extension(4, depth)?,
            Marker::FixExt8 => self.extension(8, depth)?,
            Marker::FixExt16 => self.extension(16, depth)?,
            Marker::Ext8 => {
                let n = usize::from(self.u8()?);
                self.extension(n, depth)?
            }
            Marker::Ext16 => {
                let n = usize::from(self.u16()?);
                self.extension(n, depth)?
            }
            Marker::Ext32 => {
                let n = self.u32()? as usize;
                self.extension(n, depth)?
            }
            Marker::Reserved => return Err(WireError::MessagePack),
        })
    }
}

pub(super) fn decode_value(raw: &[u8]) -> Result<WireValue, WireError> {
    let mut cursor = Cursor {
        rest: raw,
        nodes_left: MAX_NODES - 1,
    };
    let value = cursor.value(0)?;
    if !cursor.rest.is_empty() {
        return Err(WireError::MessagePack);
    }
    Ok(value)
}
