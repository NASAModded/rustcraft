//! Low-level wire primitives for the Minecraft Java Edition protocol (1.21.1, protocol 767).

use anyhow::{anyhow, bail, Result};

pub const PROTOCOL_VERSION: i32 = 767;
pub const MC_VERSION: &str = "1.21.1";

#[derive(Debug, Clone)]
pub struct Reader<'a> {
    pub data: &'a [u8],
    pub pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }
    pub fn rest(&mut self) -> &'a [u8] {
        let s = &self.data[self.pos..];
        self.pos = self.data.len();
        s
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.pos + n > self.data.len() {
            bail!(
                "unexpected end of packet: need {} bytes at offset {}, have {}",
                n,
                self.pos,
                self.data.len()
            );
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn i8(&mut self) -> Result<i8> {
        Ok(self.u8()? as i8)
    }
    pub fn bool(&mut self) -> Result<bool> {
        Ok(self.u8()? != 0)
    }
    pub fn u16(&mut self) -> Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    pub fn i16(&mut self) -> Result<i16> {
        Ok(self.u16()? as i16)
    }
    pub fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }
    pub fn i64(&mut self) -> Result<i64> {
        let b = self.take(8)?;
        Ok(i64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }
    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }
    pub fn f64(&mut self) -> Result<f64> {
        Ok(f64::from_bits(self.i64()? as u64))
    }
    pub fn varint(&mut self) -> Result<i32> {
        let mut val: u32 = 0;
        for i in 0..5 {
            let b = self.u8()?;
            val |= ((b & 0x7f) as u32) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(val as i32);
            }
        }
        bail!("varint too long")
    }
    pub fn varlong(&mut self) -> Result<i64> {
        let mut val: u64 = 0;
        for i in 0..10 {
            let b = self.u8()?;
            val |= ((b & 0x7f) as u64) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(val as i64);
            }
        }
        bail!("varlong too long")
    }
    pub fn string(&mut self) -> Result<String> {
        let len = self.varint()?;
        if len < 0 || len > 2_097_152 {
            bail!("invalid string length {len}");
        }
        let bytes = self.take(len as usize)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
    pub fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        self.take(len)
    }
    pub fn byte_array(&mut self) -> Result<Vec<u8>> {
        let len = self.varint()?;
        if len < 0 || len > 64 * 1024 * 1024 {
            bail!("invalid byte array length {len}");
        }
        Ok(self.take(len as usize)?.to_vec())
    }
    pub fn uuid(&mut self) -> Result<u128> {
        let b = self.take(16)?;
        let mut arr = [0u8; 16];
        arr.copy_from_slice(b);
        Ok(u128::from_be_bytes(arr))
    }
    pub fn position(&mut self) -> Result<(i32, i32, i32)> {
        Ok(unpack_block_pos(self.i64()?))
    }
    pub fn varint_array(&mut self) -> Result<Vec<i32>> {
        let n = self.varint()?;
        if n < 0 || n > 1_000_000 {
            bail!("invalid varint array length {n}");
        }
        let mut v = Vec::with_capacity(n as usize);
        for _ in 0..n {
            v.push(self.varint()?);
        }
        Ok(v)
    }
    pub fn long_array(&mut self) -> Result<Vec<i64>> {
        let n = self.varint()?;
        if n < 0 || n > 1_000_000 {
            bail!("invalid long array length {n}");
        }
        let mut v = Vec::with_capacity(n as usize);
        for _ in 0..n {
            v.push(self.i64()?);
        }
        Ok(v)
    }
}

#[derive(Debug, Default, Clone)]
pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_id(id: i32) -> Self {
        let mut w = Self::new();
        w.varint(id);
        w
    }
    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.buf.push(v);
        self
    }
    pub fn i8(&mut self, v: i8) -> &mut Self {
        self.buf.push(v as u8);
        self
    }
    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.buf.push(v as u8);
        self
    }
    pub fn u16(&mut self, v: u16) -> &mut Self {
        self.buf.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn i16(&mut self, v: i16) -> &mut Self {
        self.u16(v as u16)
    }
    pub fn i32(&mut self, v: i32) -> &mut Self {
        self.buf.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn i64(&mut self, v: i64) -> &mut Self {
        self.buf.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn f32(&mut self, v: f32) -> &mut Self {
        self.buf.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn f64(&mut self, v: f64) -> &mut Self {
        self.buf.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn varint(&mut self, v: i32) -> &mut Self {
        write_varint(&mut self.buf, v);
        self
    }
    pub fn varlong(&mut self, mut v: i64) -> &mut Self {
        loop {
            let b = (v as u8) & 0x7f;
            v = ((v as u64) >> 7) as i64;
            if v == 0 {
                self.buf.push(b);
                break;
            }
            self.buf.push(b | 0x80);
        }
        self
    }
    pub fn string(&mut self, s: &str) -> &mut Self {
        self.varint(s.len() as i32);
        self.buf.extend_from_slice(s.as_bytes());
        self
    }
    pub fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.buf.extend_from_slice(b);
        self
    }
    pub fn uuid(&mut self, u: u128) -> &mut Self {
        self.buf.extend_from_slice(&u.to_be_bytes());
        self
    }
    pub fn position(&mut self, x: i32, y: i32, z: i32) -> &mut Self {
        self.i64(pack_block_pos(x, y, z))
    }
    pub fn into_inner(self) -> Vec<u8> {
        self.buf
    }
}

pub fn write_varint(out: &mut Vec<u8>, v: i32) {
    let mut v = v as u32;
    loop {
        if v & !0x7f == 0 {
            out.push(v as u8);
            return;
        }
        out.push(((v & 0x7f) | 0x80) as u8);
        v >>= 7;
    }
}

pub fn read_varint_from_slice(data: &[u8]) -> Option<(i32, usize)> {
    let mut val: u32 = 0;
    for (i, &b) in data.iter().take(5).enumerate() {
        val |= ((b & 0x7f) as u32) << (7 * i);
        if b & 0x80 == 0 {
            return Some((val as i32, i + 1));
        }
    }
    None
}

pub fn pack_block_pos(x: i32, y: i32, z: i32) -> i64 {
    (((x as i64) & 0x3FF_FFFF) << 38)
        | (((z as i64) & 0x3FF_FFFF) << 12)
        | ((y as i64) & 0xFFF)
}

pub fn unpack_block_pos(v: i64) -> (i32, i32, i32) {
    let x = (v >> 38) as i32;
    let y = ((v << 52) >> 52) as i32;
    let z = ((v << 26) >> 38) as i32;
    (x, y, z)
}

pub fn f32_from_angle(angle: i8) -> f32 {
    angle as f32 * 360.0 / 256.0
}

pub fn read_uuid_string(u: u128) -> String {
    let b = u.to_be_bytes();
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub fn uuid_from_str(s: &str) -> Result<u128> {
    let clean: String = s.chars().filter(|c| *c != '-').collect();
    if clean.len() != 32 {
        bail!("invalid uuid {s}");
    }
    u128::from_str_radix(&clean, 16).map_err(|e| anyhow!("invalid uuid {s}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn varint_roundtrip() {
        for v in [0, 1, 127, 128, 255, 2147483647, -1, -2147483648] {
            let mut b = Vec::new();
            write_varint(&mut b, v);
            let (x, n) = read_varint_from_slice(&b).unwrap();
            assert_eq!(x, v);
            assert_eq!(n, b.len());
        }
    }
    #[test]
    fn position_roundtrip() {
        for (x, y, z) in [(0, 0, 0), (1234, 64, -5678), (-30000000, -64, 29999999)] {
            assert_eq!(unpack_block_pos(pack_block_pos(x, y, z)), (x, y, z));
        }
    }
}
