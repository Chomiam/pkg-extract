//! Lecture de param.sfo.

use anyhow::{Result, bail};

use crate::bytes::{u16le, u32le};

#[derive(Clone, Debug)]
pub enum SfoValue {
    Str(String),
    Int(u32),
    Bin(Vec<u8>),
}

#[derive(Clone, Debug, Default)]
pub struct Sfo {
    pub entries: Vec<(String, SfoValue)>,
}

impl Sfo {
    pub fn parse(b: &[u8]) -> Result<Self> {
        if b.len() < 0x14 || &b[0..4] != b"\0PSF" {
            bail!("param.sfo invalide");
        }
        let key_table = u32le(b, 0x08) as usize;
        let data_table = u32le(b, 0x0C) as usize;
        let count = u32le(b, 0x10) as usize;
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let e = 0x14 + i * 16;
            if e + 16 > b.len() {
                break;
            }
            let key_off = key_table + u16le(b, e) as usize;
            let fmt = u16le(b, e + 2);
            let len = u32le(b, e + 4) as usize;
            let data_off = data_table + u32le(b, e + 12) as usize;
            let Some(key_bytes) = b.get(key_off..) else { continue };
            let key = crate::bytes::cstr(key_bytes);
            let Some(raw) = b.get(data_off..data_off + len) else { continue };
            let value = match fmt {
                0x0404 if len >= 4 => SfoValue::Int(u32le(raw, 0)),
                0x0004 | 0x0204 => SfoValue::Str(crate::bytes::cstr(raw)),
                _ => SfoValue::Bin(raw.to_vec()),
            };
            entries.push((key, value));
        }
        Ok(Self { entries })
    }

    pub fn get(&self, key: &str) -> Option<&SfoValue> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            SfoValue::Str(s) if !s.is_empty() => Some(s),
            _ => None,
        }
    }

    pub fn int(&self, key: &str) -> Option<u32> {
        match self.get(key)? {
            SfoValue::Int(v) => Some(*v),
            _ => None,
        }
    }
}
