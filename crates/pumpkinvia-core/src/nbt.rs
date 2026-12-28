use crate::codec::{BufReader, BufWriter, CodecError};

#[derive(Clone, Debug, PartialEq)]
pub enum NbtTag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    List(u8, Vec<NbtTag>),
    Compound(Vec<(String, NbtTag)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl NbtTag {
    #[must_use]
    pub const fn tag_id(&self) -> u8 {
        match self {
            Self::Byte(_) => 1,
            Self::Short(_) => 2,
            Self::Int(_) => 3,
            Self::Long(_) => 4,
            Self::Float(_) => 5,
            Self::Double(_) => 6,
            Self::ByteArray(_) => 7,
            Self::String(_) => 8,
            Self::List(_, _) => 9,
            Self::Compound(_) => 10,
            Self::IntArray(_) => 11,
            Self::LongArray(_) => 12,
        }
    }

    #[must_use]
    pub fn empty_compound() -> Self {
        Self::Compound(Vec::new())
    }

    #[must_use]
    pub fn as_compound(&self) -> Option<&[(String, Self)]> {
        if let Self::Compound(entries) = self {
            Some(entries)
        } else {
            None
        }
    }

    pub fn as_compound_mut(&mut self) -> Option<&mut Vec<(String, Self)>> {
        if let Self::Compound(entries) = self {
            Some(entries)
        } else {
            None
        }
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Self> {
        self.as_compound()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Self> {
        self.as_compound_mut()?
            .iter_mut()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    #[must_use]
    pub fn get_str(&self, key: &str) -> Option<&str> {
        if let Some(Self::String(s)) = self.get(key) {
            Some(s.as_str())
        } else {
            None
        }
    }

    #[must_use]
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            Self::Byte(b) => Some(*b != 0),
            Self::Int(i) => Some(*i != 0),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_i32(&self, key: &str) -> Option<i32> {
        match self.get(key)? {
            Self::Byte(v) => Some(i32::from(*v)),
            Self::Short(v) => Some(i32::from(*v)),
            Self::Int(v) => Some(*v),
            Self::Long(v) => Some(*v as i32),
            Self::Float(v) => Some(*v as i32),
            Self::Double(v) => Some(*v as i32),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_f64(&self, key: &str) -> Option<f64> {
        match self.get(key)? {
            Self::Byte(v) => Some(f64::from(*v)),
            Self::Short(v) => Some(f64::from(*v)),
            Self::Int(v) => Some(f64::from(*v)),
            Self::Long(v) => Some(*v as f64),
            Self::Float(v) => Some(f64::from(*v)),
            Self::Double(v) => Some(*v),
            _ => None,
        }
    }

    pub fn insert(&mut self, key: impl Into<String>, value: Self) {
        if let Some(entries) = self.as_compound_mut() {
            let key = key.into();
            if let Some((_, slot)) = entries.iter_mut().find(|(k, _)| k == &key) {
                *slot = value;
            } else {
                entries.push((key, value));
            }
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<Self> {
        let entries = self.as_compound_mut()?;
        let idx = entries.iter().position(|(k, _)| k == key)?;
        Some(entries.remove(idx).1)
    }

    pub fn rename_key(&mut self, from: &str, to: &str) -> bool {
        if let Some(val) = self.remove(from) {
            self.insert(to, val);
            true
        } else {
            false
        }
    }
}

fn read_nbt_string(r: &mut BufReader<'_>) -> Result<String, CodecError> {
    let len = usize::from(r.read_u16()?);
    let bytes = r.read_bytes(len)?;
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

fn write_nbt_string(w: &mut BufWriter, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len().min(u16::MAX as usize);
    w.write_u16(len as u16);
    w.write_bytes(&bytes[..len]);
}

pub fn read_payload(r: &mut BufReader<'_>, tag_id: u8, depth: usize) -> Result<NbtTag, CodecError> {
    if depth > 512 {
        return Err(CodecError::InvalidFormat("NBT recursion limit".into()));
    }
    match tag_id {
        1 => Ok(NbtTag::Byte(r.read_i8()?)),
        2 => Ok(NbtTag::Short(r.read_i16()?)),
        3 => Ok(NbtTag::Int(r.read_i32()?)),
        4 => Ok(NbtTag::Long(r.read_i64()?)),
        5 => Ok(NbtTag::Float(r.read_f32()?)),
        6 => Ok(NbtTag::Double(r.read_f64()?)),
        7 => {
            let len = r.read_i32()?;
            if len < 0 {
                return Err(CodecError::NegativeLength("nbt_byte_array"));
            }
            let bytes = r.read_bytes(len as usize)?;
            Ok(NbtTag::ByteArray(bytes.iter().map(|b| *b as i8).collect()))
        }
        8 => Ok(NbtTag::String(read_nbt_string(r)?)),
        9 => {
            let elem_type = r.read_u8()?;
            let len = r.read_i32()?;
            if len < 0 {
                return Err(CodecError::NegativeLength("nbt_list"));
            }
            let count = len as usize;
            if elem_type == 0 && count > 0 {
                return Err(CodecError::InvalidFormat(
                    "non-empty NBT list with TAG_End".into(),
                ));
            }
            let mut items = Vec::with_capacity(count.min(1024));
            for _ in 0..count {
                items.push(read_payload(r, elem_type, depth + 1)?);
            }
            Ok(NbtTag::List(elem_type, items))
        }
        10 => {
            let mut entries = Vec::new();
            loop {
                let child_id = r.read_u8()?;
                if child_id == 0 {
                    break;
                }
                let name = read_nbt_string(r)?;
                let val = read_payload(r, child_id, depth + 1)?;
                entries.push((name, val));
            }
            Ok(NbtTag::Compound(entries))
        }
        11 => {
            let len = r.read_i32()?;
            if len < 0 {
                return Err(CodecError::NegativeLength("nbt_int_array"));
            }
            let count = len as usize;
            let mut vals = Vec::with_capacity(count.min(1024));
            for _ in 0..count {
                vals.push(r.read_i32()?);
            }
            Ok(NbtTag::IntArray(vals))
        }
        12 => {
            let len = r.read_i32()?;
            if len < 0 {
                return Err(CodecError::NegativeLength("nbt_long_array"));
            }
            let count = len as usize;
            let mut vals = Vec::with_capacity(count.min(1024));
            for _ in 0..count {
                vals.push(r.read_i64()?);
            }
            Ok(NbtTag::LongArray(vals))
        }
        other => Err(CodecError::InvalidFormat(format!(
            "unknown NBT tag {other}"
        ))),
    }
}

pub fn write_payload(w: &mut BufWriter, tag: &NbtTag) {
    match tag {
        NbtTag::Byte(v) => w.write_i8(*v),
        NbtTag::Short(v) => w.write_i16(*v),
        NbtTag::Int(v) => w.write_i32(*v),
        NbtTag::Long(v) => w.write_i64(*v),
        NbtTag::Float(v) => w.write_f32(*v),
        NbtTag::Double(v) => w.write_f64(*v),
        NbtTag::ByteArray(vals) => {
            w.write_i32(vals.len() as i32);
            for v in vals {
                w.write_i8(*v);
            }
        }
        NbtTag::String(s) => write_nbt_string(w, s),
        NbtTag::List(elem_type, items) => {
            let effective_type = items.first().map_or(*elem_type, NbtTag::tag_id);
            w.write_u8(if items.is_empty() { 0 } else { effective_type });
            w.write_i32(items.len() as i32);
            for item in items {
                write_payload(w, item);
            }
        }
        NbtTag::Compound(entries) => {
            for (name, val) in entries {
                w.write_u8(val.tag_id());
                write_nbt_string(w, name);
                write_payload(w, val);
            }
            w.write_u8(0);
        }
        NbtTag::IntArray(vals) => {
            w.write_i32(vals.len() as i32);
            for v in vals {
                w.write_i32(*v);
            }
        }
        NbtTag::LongArray(vals) => {
            w.write_i32(vals.len() as i32);
            for v in vals {
                w.write_i64(*v);
            }
        }
    }
}

/// Reads 1.20.2+ network nameless NBT (`TAG_End` = `None`).
pub fn read_nameless(r: &mut BufReader<'_>) -> Result<Option<NbtTag>, CodecError> {
    let tag_id = r.read_u8()?;
    if tag_id == 0 {
        return Ok(None);
    }
    Ok(Some(read_payload(r, tag_id, 0)?))
}

/// Writes 1.20.2+ network nameless NBT (`None` = single `0x00` `TAG_End`).
pub fn write_nameless(w: &mut BufWriter, tag: Option<&NbtTag>) {
    match tag {
        None => w.write_u8(0),
        Some(t) => {
            w.write_u8(t.tag_id());
            write_payload(w, t);
        }
    }
}

fn push_json_escaped(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn is_text_bool_key(key: &str) -> bool {
    matches!(
        key,
        "bold" | "italic" | "underlined" | "strikethrough" | "obfuscated" | "interpret" | "hat"
    )
}

fn write_json_value(out: &mut String, key_hint: Option<&str>, tag: &NbtTag) {
    match tag {
        NbtTag::Byte(v) => {
            if key_hint.is_some_and(is_text_bool_key) {
                out.push_str(if *v != 0 { "true" } else { "false" });
            } else {
                use std::fmt::Write as _;
                let _ = write!(out, "{v}");
            }
        }
        NbtTag::Short(v) => {
            use std::fmt::Write as _;
            let _ = write!(out, "{v}");
        }
        NbtTag::Int(v) => {
            use std::fmt::Write as _;
            let _ = write!(out, "{v}");
        }
        NbtTag::Long(v) => {
            use std::fmt::Write as _;
            let _ = write!(out, "{v}");
        }
        NbtTag::Float(v) => {
            use std::fmt::Write as _;
            if v.is_finite() {
                let _ = write!(out, "{v}");
            } else {
                out.push('0');
            }
        }
        NbtTag::Double(v) => {
            use std::fmt::Write as _;
            if v.is_finite() {
                let _ = write!(out, "{v}");
            } else {
                out.push('0');
            }
        }
        NbtTag::String(s) => push_json_escaped(out, s),
        NbtTag::List(_, items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json_value(out, None, item);
            }
            out.push(']');
        }
        NbtTag::Compound(entries) => {
            out.push('{');
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                push_json_escaped(out, k);
                out.push(':');
                write_json_value(out, Some(k.as_str()), v);
            }
            out.push('}');
        }
        NbtTag::ByteArray(vals) => {
            out.push('[');
            for (i, v) in vals.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                use std::fmt::Write as _;
                let _ = write!(out, "{v}");
            }
            out.push(']');
        }
        NbtTag::IntArray(vals) => {
            out.push('[');
            for (i, v) in vals.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                use std::fmt::Write as _;
                let _ = write!(out, "{v}");
            }
            out.push(']');
        }
        NbtTag::LongArray(vals) => {
            out.push('[');
            for (i, v) in vals.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                use std::fmt::Write as _;
                let _ = write!(out, "{v}");
            }
            out.push(']');
        }
    }
}

/// Converts a text component NBT tag into a 1.21.4 JSON text component string.
#[must_use]
pub fn nbt_to_text_json(tag: &NbtTag) -> String {
    let mut out = String::new();
    match tag {
        NbtTag::String(s) => {
            out.push_str("{\"text\":");
            push_json_escaped(&mut out, s);
            out.push('}');
        }
        _ => write_json_value(&mut out, None, tag),
    }
    out
}

#[rustfmt::skip]
const CRC32C_STEP: [u32; 16] = [
    0x0000_0000, 0x105E_C76F, 0x20BD_8EDE, 0x30E3_49B1,
    0x417B_1DBC, 0x5125_DAD3, 0x61C6_9362, 0x7198_540D,
    0x82F6_3B78, 0x92A8_FC17, 0xA24B_B5A6, 0xB215_72C9,
    0xC38D_26C4, 0xD3D3_E1AB, 0xE330_A81A, 0xF36E_6F75,
];

struct Crc32c(u32);

impl Crc32c {
    const fn new() -> Self {
        Self(0xFFFF_FFFF)
    }

    #[inline]
    fn update_u8(&mut self, byte: u8) {
        let mut s = self.0 ^ u32::from(byte);
        s = (s >> 4) ^ CRC32C_STEP[(s & 0x0F) as usize];
        self.0 = (s >> 4) ^ CRC32C_STEP[(s & 0x0F) as usize];
    }

    #[inline]
    fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.update_u8(b);
        }
    }

    const fn finish(self) -> u32 {
        self.0 ^ 0xFFFF_FFFF
    }
}

/// Computes the standard Castagnoli CRC-32C checksum over `bytes`.
#[must_use]
pub fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = Crc32c::new();
    crc.update(bytes);
    crc.finish()
}

/// Computes vanilla Minecraft's `HashOps.CRC32C_INSTANCE` hash of a string.
#[must_use]
pub fn hash_ops_str(s: &str) -> u32 {
    let mut crc = Crc32c::new();
    crc.update_u8(12);
    let utf16_len = if s.is_ascii() {
        s.len()
    } else {
        s.encode_utf16().count()
    };
    crc.update(&(utf16_len as u32).to_le_bytes());
    for unit in s.encode_utf16() {
        crc.update(&unit.to_le_bytes());
    }
    crc.finish()
}

/// Computes vanilla Minecraft 1.21.5+ `HashOps.CRC32C_INSTANCE` hash of an `NbtTag`
/// (matching `NbtOps.convertTo(HashOps.CRC32C_INSTANCE, tag)` used by `HashedStack`).
#[must_use]
pub fn hash_ops_nbt(tag: &NbtTag) -> u32 {
    match tag {
        NbtTag::Byte(v) => {
            let mut crc = Crc32c::new();
            crc.update_u8(6);
            crc.update_u8(*v as u8);
            crc.finish()
        }
        NbtTag::Short(v) => {
            let mut crc = Crc32c::new();
            crc.update_u8(7);
            crc.update(&v.to_le_bytes());
            crc.finish()
        }
        NbtTag::Int(v) => {
            let mut crc = Crc32c::new();
            crc.update_u8(8);
            crc.update(&v.to_le_bytes());
            crc.finish()
        }
        NbtTag::Long(v) => {
            let mut crc = Crc32c::new();
            crc.update_u8(9);
            crc.update(&v.to_le_bytes());
            crc.finish()
        }
        NbtTag::Float(v) => {
            let mut crc = Crc32c::new();
            crc.update_u8(10);
            crc.update(&v.to_bits().to_le_bytes());
            crc.finish()
        }
        NbtTag::Double(v) => {
            let mut crc = Crc32c::new();
            crc.update_u8(11);
            crc.update(&v.to_bits().to_le_bytes());
            crc.finish()
        }
        NbtTag::String(s) => hash_ops_str(s),
        NbtTag::List(_, items) => {
            let mut crc = Crc32c::new();
            crc.update_u8(4);
            for item in items {
                crc.update(&hash_ops_nbt(item).to_le_bytes());
            }
            crc.update_u8(5);
            crc.finish()
        }
        NbtTag::Compound(entries) => {
            let mut hashed: Vec<(u32, u32)> = entries
                .iter()
                .map(|(k, v)| (hash_ops_str(k), hash_ops_nbt(v)))
                .collect();
            hashed.sort_unstable();
            let mut crc = Crc32c::new();
            crc.update_u8(2);
            for (k, v) in hashed {
                crc.update(&k.to_le_bytes());
                crc.update(&v.to_le_bytes());
            }
            crc.update_u8(3);
            crc.finish()
        }
        NbtTag::ByteArray(vals) => {
            let mut crc = Crc32c::new();
            crc.update_u8(14);
            for &v in vals {
                crc.update_u8(v as u8);
            }
            crc.update_u8(15);
            crc.finish()
        }
        NbtTag::IntArray(vals) => {
            let mut crc = Crc32c::new();
            crc.update_u8(16);
            for &v in vals {
                crc.update(&v.to_le_bytes());
            }
            crc.update_u8(17);
            crc.finish()
        }
        NbtTag::LongArray(vals) => {
            let mut crc = Crc32c::new();
            crc.update_u8(18);
            for &v in vals {
                crc.update(&v.to_le_bytes());
            }
            crc.update_u8(19);
            crc.finish()
        }
    }
}
