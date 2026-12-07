//! A minimal ZIP writer for the EPUB: stored or deflated entries with their sizes in the local
//! headers (no data descriptors and no extra fields, as the EPUB container format prefers).

use crate::time::{Micros, civil};

static CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

pub fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |c, &b| CRC_TABLE[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Method {
    Store,
    /// Deflate at the given level (0–10).
    Deflate(u8),
}

struct Entry {
    name: String,
    method: u16,
    crc: u32,
    size: u32,
    csize: u32,
    offset: u32,
}

pub struct Writer {
    buf: Vec<u8>,
    entries: Vec<Entry>,
    time: u16,
    date: u16,
}

fn u16le(b: &mut Vec<u8>, v: u16) {
    b.extend_from_slice(&v.to_le_bytes());
}

fn u32le(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}

impl Writer {
    /// All entries get the modification time `modified` (MS-DOS time, UTC, at least 1980).
    pub fn new(modified: Micros) -> Writer {
        let c = civil(modified);
        let (time, date) = if c.year < 1980 {
            (0, (1 << 5) | 1)
        } else {
            (
                ((c.hour << 11) | (c.minute << 5) | (c.second / 2)) as u16,
                (((c.year - 1980).min(127) << 9) | (c.month << 5) | c.day) as u16,
            )
        };
        Writer { buf: Vec::new(), entries: Vec::new(), time, date }
    }

    pub fn add(&mut self, name: &str, method: Method, data: &[u8]) {
        let compressed;
        let (code, body): (u16, &[u8]) = match method {
            Method::Store => (0, data),
            Method::Deflate(level) => {
                compressed = miniz_oxide::deflate::compress_to_vec(data, level);
                (8, &compressed)
            }
        };
        let e = Entry {
            name: name.to_string(),
            method: code,
            crc: crc32(data),
            size: data.len() as u32,
            csize: body.len() as u32,
            offset: self.buf.len() as u32,
        };
        let b = &mut self.buf;
        u32le(b, 0x0403_4b50);
        u16le(b, 20); // version needed
        u16le(b, 0); // flags
        u16le(b, e.method);
        u16le(b, self.time);
        u16le(b, self.date);
        u32le(b, e.crc);
        u32le(b, e.csize);
        u32le(b, e.size);
        u16le(b, e.name.len() as u16);
        u16le(b, 0); // extra
        b.extend_from_slice(e.name.as_bytes());
        b.extend_from_slice(body);
        self.entries.push(e);
    }

    pub fn finish(mut self) -> Vec<u8> {
        let start = self.buf.len() as u32;
        let b = &mut self.buf;
        for e in &self.entries {
            u32le(b, 0x0201_4b50);
            u16le(b, 20); // made by
            u16le(b, 20); // version needed
            u16le(b, 0);
            u16le(b, e.method);
            u16le(b, self.time);
            u16le(b, self.date);
            u32le(b, e.crc);
            u32le(b, e.csize);
            u32le(b, e.size);
            u16le(b, e.name.len() as u16);
            u16le(b, 0); // extra
            u16le(b, 0); // comment
            u16le(b, 0); // disk
            u16le(b, 0); // internal attributes
            u32le(b, 0); // external attributes
            u32le(b, e.offset);
            b.extend_from_slice(e.name.as_bytes());
        }
        let size = b.len() as u32 - start;
        let n = self.entries.len() as u16;
        u32le(b, 0x0605_4b50);
        u16le(b, 0);
        u16le(b, 0);
        u16le(b, n);
        u16le(b, n);
        u32le(b, size);
        u32le(b, start);
        u16le(b, 0);
        self.buf
    }
}

/// Reads back a ZIP written by [`Writer`]: (name, stored, data) per entry. For tests.
#[cfg(test)]
pub fn read(zip: &[u8]) -> Vec<(String, bool, Vec<u8>)> {
    let le16 = |i: usize| u16::from_le_bytes([zip[i], zip[i + 1]]) as usize;
    let le32 = |i: usize| u32::from_le_bytes(zip[i..i + 4].try_into().unwrap()) as usize;
    let end = zip.len() - 22;
    assert_eq!(le32(end), 0x0605_4b50);
    let (n, mut p) = (le16(end + 10), le32(end + 16));
    let mut out = Vec::new();
    for _ in 0..n {
        assert_eq!(le32(p), 0x0201_4b50);
        let (method, crc, csize, nlen, off) = (le16(p + 10), le32(p + 16), le32(p + 20), le16(p + 28), le32(p + 42));
        let name = String::from_utf8(zip[p + 46..p + 46 + nlen].to_vec()).unwrap();
        let data_at = off + 30 + le16(off + 26) + le16(off + 28);
        let raw = &zip[data_at..data_at + csize];
        let data = if method == 0 { raw.to_vec() } else { miniz_oxide::inflate::decompress_to_vec(raw).unwrap() };
        assert_eq!(crc32(&data) as usize, crc, "{name}");
        out.push((name, method == 0, data));
        p += 46 + nlen;
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn crc() {
        assert_eq!(super::crc32(b"123456789"), 0xCBF4_3926);
    }
}
