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
        other => Err(CodecError::InvalidFormat(format!("unknown NBT tag {other}"))),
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
        "bold"
            | "italic"
            | "underlined"
            | "strikethrough"
            | "obfuscated"
            | "interpret"
            | "hat"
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
