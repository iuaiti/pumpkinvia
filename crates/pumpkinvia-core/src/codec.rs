use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    UnexpectedEof,
    InvalidVarInt,
    InvalidVarLong,
    InvalidUtf8,
    NegativeLength(&'static str),
    InvalidFormat(String),
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof => f.write_str("unexpected end of packet buffer"),
            Self::InvalidVarInt => f.write_str("varint exceeds 5 bytes"),
            Self::InvalidVarLong => f.write_str("varlong exceeds 10 bytes"),
            Self::InvalidUtf8 => f.write_str("invalid UTF-8 string"),
            Self::NegativeLength(ctx) => write!(f, "negative length in {ctx}"),
            Self::InvalidFormat(msg) => write!(f, "invalid format: {msg}"),
        }
    }
}

impl std::error::Error for CodecError {}

pub struct BufReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> BufReader<'a> {
    #[must_use]
    pub const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    #[must_use]
    pub const fn position(&self) -> usize {
        self.pos
    }

    #[must_use]
    pub fn remaining_slice(&self) -> &'a [u8] {
        &self.buf[self.pos..]
    }

    pub fn skip(&mut self, n: usize) -> Result<(), CodecError> {
        let end = self.pos.checked_add(n).ok_or(CodecError::UnexpectedEof)?;
        if end > self.buf.len() {
            return Err(CodecError::UnexpectedEof);
        }
        self.pos = end;
        Ok(())
    }

    pub fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], CodecError> {
        let end = self.pos.checked_add(n).ok_or(CodecError::UnexpectedEof)?;
        if end > self.buf.len() {
            return Err(CodecError::UnexpectedEof);
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    pub fn read_remaining(&mut self) -> &'a [u8] {
        let slice = &self.buf[self.pos..];
        self.pos = self.buf.len();
        slice
    }

    pub fn read_u8(&mut self) -> Result<u8, CodecError> {
        if self.pos >= self.buf.len() {
            return Err(CodecError::UnexpectedEof);
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(b)
    }

    pub fn read_i8(&mut self) -> Result<i8, CodecError> {
        Ok(self.read_u8()? as i8)
    }

    pub fn read_bool(&mut self) -> Result<bool, CodecError> {
        Ok(self.read_u8()? != 0)
    }

    pub fn read_i16(&mut self) -> Result<i16, CodecError> {
        let bytes = self.read_bytes(2)?;
        Ok(i16::from_be_bytes([bytes[0], bytes[1]]))
    }

    pub fn read_u16(&mut self) -> Result<u16, CodecError> {
        let bytes = self.read_bytes(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    pub fn read_i32(&mut self) -> Result<i32, CodecError> {
        let bytes = self.read_bytes(4)?;
        Ok(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    pub fn read_u32(&mut self) -> Result<u32, CodecError> {
        let bytes = self.read_bytes(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    pub fn read_i64(&mut self) -> Result<i64, CodecError> {
        let bytes = self.read_bytes(8)?;
        Ok(i64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    pub fn read_f32(&mut self) -> Result<f32, CodecError> {
        Ok(f32::from_bits(self.read_u32()?))
    }

    pub fn read_f64(&mut self) -> Result<f64, CodecError> {
        let bytes = self.read_bytes(8)?;
        Ok(f64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    pub fn read_uuid(&mut self) -> Result<[u8; 16], CodecError> {
        let bytes = self.read_bytes(16)?;
        let mut out = [0u8; 16];
        out.copy_from_slice(bytes);
        Ok(out)
    }

    pub fn read_varint(&mut self) -> Result<i32, CodecError> {
        let mut val: u32 = 0;
        let mut shift = 0u32;
        loop {
            let b = self.read_u8()?;
            val |= u32::from(b & 0x7F) << shift;
            if (b & 0x80) == 0 {
                return Ok(val as i32);
            }
            shift += 7;
            if shift >= 35 {
                return Err(CodecError::InvalidVarInt);
            }
        }
    }

    pub fn read_varlong(&mut self) -> Result<i64, CodecError> {
        let mut val: u64 = 0;
        let mut shift = 0u32;
        loop {
            let b = self.read_u8()?;
            val |= u64::from(b & 0x7F) << shift;
            if (b & 0x80) == 0 {
                return Ok(val as i64);
            }
            shift += 7;
            if shift >= 70 {
                return Err(CodecError::InvalidVarLong);
            }
        }
    }

    pub fn read_varint_len(&mut self, ctx: &'static str) -> Result<usize, CodecError> {
        let v = self.read_varint()?;
        if v < 0 {
            return Err(CodecError::NegativeLength(ctx));
        }
        Ok(v as usize)
    }

    pub fn read_string(&mut self) -> Result<String, CodecError> {
        let len = self.read_varint_len("string")?;
        let bytes = self.read_bytes(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| CodecError::InvalidUtf8)
    }

    pub fn read_byte_array(&mut self) -> Result<Vec<u8>, CodecError> {
        let len = self.read_varint_len("byte_array")?;
        Ok(self.read_bytes(len)?.to_vec())
    }

    pub fn read_lp_vec3(&mut self) -> Result<[f64; 3], CodecError> {
        let b0 = self.read_u8()?;
        if b0 == 0 {
            return Ok([0.0, 0.0, 0.0]);
        }
        let b1 = self.read_u8()?;
        let mid = self.read_u32()?;
        let packed = (u64::from(mid) << 16) | (u64::from(b1) << 8) | u64::from(b0);
        let mut scale = u64::from(b0 & 3);
        if (b0 & 4) != 0 {
            let ext = self.read_varint()? as u32;
            scale |= u64::from(ext) << 2;
        }
        let unpack = |shift: u32| -> f64 {
            let q = ((packed >> shift) & 0x7FFF).min(32766);
            ((q as f64) * 2.0 / 32766.0 - 1.0) * (scale as f64)
        };
        Ok([unpack(3), unpack(18), unpack(33)])
    }
}

#[derive(Default, Clone)]
pub struct BufWriter {
    buf: Vec<u8>,
}

impl BufWriter {
    #[must_use]
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    #[must_use]
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
        }
    }

    #[must_use]
    pub fn into_vec(self) -> Vec<u8> {
        self.buf
    }

    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.buf
    }

    pub fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub fn write_i8(&mut self, v: i8) {
        self.buf.push(v as u8);
    }

    pub fn write_bool(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }

    pub fn write_i16(&mut self, v: i16) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    pub fn write_varint(&mut self, v: i32) {
        let mut u = v as u32;
        loop {
            let mut b = (u & 0x7F) as u8;
            u >>= 7;
            if u != 0 {
                b |= 0x80;
            }
            self.buf.push(b);
            if u == 0 {
                break;
            }
        }
    }

    pub fn write_varlong(&mut self, v: i64) {
        let mut u = v as u64;
        loop {
            let mut b = (u & 0x7F) as u8;
            u >>= 7;
            if u != 0 {
                b |= 0x80;
            }
            self.buf.push(b);
            if u == 0 {
                break;
            }
        }
    }

    pub fn write_string(&mut self, s: &str) {
        self.write_varint(s.len() as i32);
        self.buf.extend_from_slice(s.as_bytes());
    }

    pub fn write_byte_array(&mut self, bytes: &[u8]) {
        self.write_varint(bytes.len() as i32);
        self.buf.extend_from_slice(bytes);
    }

    pub fn write_lp_vec3(&mut self, vec: [f64; 3]) {
        let [x, y, z] = vec;
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            self.write_u8(0);
            return;
        }
        const MAX_COORD: f64 = 1.717_986_918_3e10;
        let cx = x.clamp(-MAX_COORD, MAX_COORD);
        let cy = y.clamp(-MAX_COORD, MAX_COORD);
        let cz = z.clamp(-MAX_COORD, MAX_COORD);
        let max_abs = cx.abs().max(cy.abs()).max(cz.abs());
        if max_abs < (1.0 / 32766.0) {
            self.write_u8(0);
            return;
        }
        let scale = max_abs.ceil() as u64;
        let header = if scale > 3 { (scale & 3) | 4 } else { scale };
        let quant = |v: f64| -> u64 {
            let norm = (v / (scale as f64)) * 0.5 + 0.5;
            ((norm * 32766.0).round() as u64) & 0x7FFF
        };
        let packed = header | (quant(cx) << 3) | (quant(cy) << 18) | (quant(cz) << 33);
        self.write_u8((packed & 0xFF) as u8);
        self.write_u8(((packed >> 8) & 0xFF) as u8);
        self.write_u32((packed >> 16) as u32);
        if (header & 4) != 0 {
            self.write_varint((scale >> 2) as i32);
        }
    }
}

#[must_use]
pub fn vel_to_legacy_i16(v: f64) -> i16 {
    if !v.is_finite() {
        return 0;
    }
    (v * 8000.0).round().clamp(-32768.0, 32767.0) as i16
}

#[must_use]
pub fn legacy_i16_to_vel(v: i16) -> f64 {
    f64::from(v) / 8000.0
}

#[must_use]
pub const fn ceil_log2(n: usize) -> u8 {
    if n <= 1 {
        return 0;
    }
    (usize::BITS - (n - 1).leading_zeros()) as u8
}

/// Converts a 26.3+ little-endian trimmed byte-array BitSet into a <=26.2 LongArray BitSet.
pub fn convert_bitset_26_3_to_legacy(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
) -> Result<(), CodecError> {
    let byte_len = r.read_varint_len("bitset_bytes")?;
    let bytes = r.read_bytes(byte_len)?;
    if bytes.is_empty() {
        w.write_varint(0);
        return Ok(());
    }
    let long_count = bytes.len().div_ceil(8);
    w.write_varint(long_count as i32);
    for chunk in bytes.chunks(8) {
        let mut arr = [0u8; 8];
        arr[..chunk.len()].copy_from_slice(chunk);
        w.write_i64(i64::from_le_bytes(arr));
    }
    Ok(())
}

/// Decodes a packed Minecraft block position (`x: 26b, z: 26b, y: 12b`).
#[must_use]
pub const fn decode_block_pos(packed: i64) -> (i32, i32, i32) {
    let x = (packed >> 38) as i32;
    let z = ((packed << 26) >> 38) as i32;
    let y = ((packed << 52) >> 52) as i32;
    (x, y, z)
}

/// Encodes `(x, y, z)` into a 1.14+ packed Minecraft block position.
#[must_use]
pub const fn encode_block_pos(x: i32, y: i32, z: i32) -> i64 {
    (((x as i64) & 0x03FF_FFFF) << 38) | (((z as i64) & 0x03FF_FFFF) << 12) | ((y as i64) & 0xFFF)
}
