//! Reading and writing the binary formats packs are made of, std only:
//! DEFLATE/zlib (`inflate`), PNG and TGA pixels (`png`, `tga`), and ZIP
//! archives such as the Java game's `.jar` (`zip`).
//!
//! All of it reads untrusted files: sizes are checked before anything is
//! allocated, every limit is explicit, and a damaged file is an error.

mod deflate;
pub mod inflate;
pub use deflate::{deflate, deflate_into, deflate_into_rust, Effort};
pub mod jpeg;
pub mod png;
pub mod swift;
pub mod tga;
pub mod zip;

pub use inflate::{inflate, zlib_decompress, InflateError};

/// Whether the checksums and the compressor go through `kebitx-native` (C, built by Zig): the
/// `native` feature.
pub const NATIVE: bool = cfg!(feature = "native");

/// CRC-32 (IEEE), as PNG and ZIP use it.
pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

/// Continue a CRC-32 over more bytes. Eight bytes per step ("slicing by
/// 8", eight tables of 1 KB): measured at about 4x the byte-at-a-time loop
/// on the game's class files; the bytes after the last full eight go one
/// at a time.
pub fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    let t = &CRC_TABLES;
    let mut c = !crc;
    let (chunks, rest) = data.as_chunks::<8>();
    for b in chunks {
        let lo = c ^ u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let hi = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
        c = t[7][(lo & 0xff) as usize]
            ^ t[6][(lo >> 8 & 0xff) as usize]
            ^ t[5][(lo >> 16 & 0xff) as usize]
            ^ t[4][(lo >> 24) as usize]
            ^ t[3][(hi & 0xff) as usize]
            ^ t[2][(hi >> 8 & 0xff) as usize]
            ^ t[1][(hi >> 16 & 0xff) as usize]
            ^ t[0][(hi >> 24) as usize];
    }
    for &b in rest {
        c = t[0][((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

/// `CRC_TABLES[k][i]`: the CRC of byte `i` followed by `k` zero bytes, so
/// eight bytes combine in one step. Computed at compile time.
const CRC_TABLES: [[u32; 256]; 8] = {
    let mut t = [[0u32; 256]; 8];
    t[0] = CRC_TABLE;
    let mut k = 1;
    while k < 8 {
        let mut i = 0;
        while i < 256 {
            let prev = t[k - 1][i];
            t[k][i] = (prev >> 8) ^ t[0][(prev & 0xff) as usize];
            i += 1;
        }
        k += 1;
    }
    t
};

/// The CRC-32 table, computed at compile time.
const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

/// CRC-32C (Castagnoli), as LevelDB uses: of the pieces, one after the other. Eight bytes a step,
/// 4x the byte-at-a-time loop.
pub fn crc32c(parts: &[&[u8]]) -> u32 {
    !parts.iter().fold(!0, |state, part| {
        #[cfg(feature = "native")]
        if let Some(state) = kebitx_native::crc32c(state, part) {
            return state;
        }
        crc32c_rust(state, part)
    })
}

/// One piece without the native kernel, from the state the ones before left.
pub fn crc32c_rust(mut c: u32, data: &[u8]) -> u32 {
    let t = &CRC32C;
    let (words, rest) = data.as_chunks::<8>();
    for word in words {
        let v = u64::from_le_bytes(*word) ^ u64::from(c);
        let at = |table: usize, shift: u32| t[table][(v >> shift & 255) as usize];
        c = at(7, 0) ^ at(6, 8) ^ at(5, 16) ^ at(4, 24);
        c ^= at(3, 32) ^ at(2, 40) ^ at(1, 48) ^ at(0, 56);
    }
    for &b in rest {
        c = t[0][((c ^ u32::from(b)) & 255) as usize] ^ (c >> 8);
    }
    c
}

static CRC32C: [[u32; 256]; 8] = {
    let mut table = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 != 0 {
                0x82f6_3b78 ^ (c >> 1)
            } else {
                c >> 1
            };
            bit += 1;
        }
        table[0][i] = c;
        i += 1;
    }
    let mut k = 1;
    while k < 8 {
        let mut i = 0;
        while i < 256 {
            let before = table[k - 1][i];
            table[k][i] = table[0][(before & 255) as usize] ^ (before >> 8);
            i += 1;
        }
        k += 1;
    }
    table
};

/// Adler-32, the zlib checksum.
pub fn adler32(data: &[u8]) -> u32 {
    #[cfg(feature = "native")]
    if let Some(sum) = kebitx_native::adler32(data) {
        return sum;
    }
    adler32_rust(data)
}

/// The same without the native kernel, for the tests to compare.
pub fn adler32_rust(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

/// A zlib stream of `data`.
pub fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 4 + 64);
    zlib_into(data, Effort::SMALL, &mut out);
    out
}

/// The same, after what `out` has, with as much effort as is asked for.
pub fn zlib_into(data: &[u8], effort: Effort, out: &mut Vec<u8>) {
    out.extend_from_slice(&[0x78, 0x01]);
    deflate_into(data, effort, out);
    out.extend_from_slice(&adler32(data).to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_known_values() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32_update(crc32(b"1234"), b"56789"), 0xcbf4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    }

    #[test]
    fn compress_then_decompress_is_the_identity() {
        let mut cases: Vec<Vec<u8>> = vec![vec![], b"a".to_vec(), vec![0u8; 100_000]];
        cases.push(
            (0..70_000u32)
                .map(|i| (i.wrapping_mul(2_654_435_761u32) >> 24) as u8)
                .collect(),
        );
        cases.push(
            (0..50_000u32)
                .map(|i| b"the quick brown fox "[(i % 20) as usize])
                .collect(),
        );
        for c in cases {
            let z = zlib_compress(&c);
            assert_eq!(zlib_decompress(&z, c.len() + 1).unwrap(), c);
        }
    }
}
