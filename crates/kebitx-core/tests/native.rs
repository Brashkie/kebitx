//! Every path through the codecs against the others, on the same input.
//!
//! `fixtures/deflate/streams.bin` holds 150 DEFLATE and zlib streams made by
//! another compressor (Zig's, with dynamic Huffman codes, as real files have),
//! each with its size and the CRC-32 of its data. The decoder's fast loop must
//! answer exactly what its careful path answers: the same bytes, the same
//! input used and the same error, on valid streams, on every truncation, on
//! corrupted bytes and on random data. PNG unfiltering by whole pixels must give
//! the bytes of the one a byte at a time; with `--features native`, the checksums
//! and the compressor in C must give those of the Rust.

use kebitx_core::codec::inflate::{inflate_careful, zlib_decompress_careful};
use kebitx_core::codec::png::{unfilter, unfilter_plain};
use kebitx_core::codec::{crc32, inflate, zlib_decompress};

struct Stream {
    zlib: bool,
    size: usize,
    crc: u32,
    packed: Vec<u8>,
}

fn streams() -> Vec<Stream> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/deflate/streams.bin"
    );
    let b = std::fs::read(path).expect("fixtures/deflate/streams.bin");
    let le = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let mut out = Vec::new();
    let mut at = 4;
    for _ in 0..le(0) {
        let (zlib, size, crc, len) = (
            b[at] == 1,
            le(at + 1) as usize,
            le(at + 5),
            le(at + 9) as usize,
        );
        out.push(Stream {
            zlib,
            size,
            crc,
            packed: b[at + 13..at + 13 + len].to_vec(),
        });
        at += 13 + len;
    }
    out
}

/// Both paths give the very same answer, and it is returned.
fn agree(s: &Stream, data: &[u8], limit: usize, what: &str) -> Result<Vec<u8>, String> {
    if s.zlib {
        let fast = zlib_decompress(data, limit);
        assert_eq!(fast, zlib_decompress_careful(data, limit), "{what}");
        fast.map_err(|e| e.to_string())
    } else {
        let fast = inflate(data, limit);
        assert_eq!(fast, inflate_careful(data, limit), "{what}");
        fast.map(|(o, _)| o).map_err(|e| e.to_string())
    }
}

#[test]
fn every_stream_decodes_to_its_data_on_both_paths() {
    let all = streams();
    assert_eq!(all.len(), 150);
    for (i, s) in all.iter().enumerate() {
        let what = format!("stream {i}");
        let out = agree(s, &s.packed, s.size, &what).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!((out.len(), crc32(&out)), (s.size, s.crc), "{what}");
        // room for less than the data needs is refused, at every small margin
        for short in 1..=s.size.min(300) {
            if short < 8 || short % 37 == 0 {
                assert!(
                    agree(s, &s.packed, s.size - short, &what).is_err(),
                    "{what}"
                );
            }
        }
        // room for more changes nothing
        assert_eq!(agree(s, &s.packed, s.size + 1000, &what).unwrap(), out);
    }
}

/// Damaged input: prefixes of the streams, and bytes changed across them.
#[test]
fn damaged_streams_get_the_same_answer_on_both_paths() {
    let all = streams();
    let (mut decoded, mut refused) = (0, 0);
    for (i, s) in all.iter().enumerate().filter(|(i, _)| i % 7 == 0) {
        let mut cases: Vec<Vec<u8>> = (0..s.packed.len())
            .step_by((s.packed.len() / 40).max(1))
            .map(|n| s.packed[..n].to_vec())
            .collect();
        for at in (0..s.packed.len()).step_by((s.packed.len() / 25).max(1)) {
            for v in [0x00, 0xff, s.packed[at] ^ 0x10] {
                let mut d = s.packed.clone();
                d[at] = v;
                cases.push(d);
            }
        }
        for d in cases {
            for limit in [s.size + 64, s.size / 2] {
                match agree(s, &d, limit, &format!("stream {i}")) {
                    Ok(_) => decoded += 1,
                    Err(_) => refused += 1,
                }
            }
        }
    }
    eprintln!("{decoded} damaged inputs decoded, {refused} refused, always the same way");
    assert!(decoded > 0 && refused > 0);
}

/// Random data is mostly invalid, in every way a stream can be. A plain
/// generator: the same cases on every run.
#[test]
fn random_data_gets_the_same_answer_on_both_paths() {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let s = Stream {
        zlib: false,
        size: 0,
        crc: 0,
        packed: Vec::new(),
    };
    for case in 0..20_000 {
        let len = (next() % 400) as usize;
        let mut d: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        // a fixed-code block gets much further than random block types do
        if case % 2 == 0 && !d.is_empty() {
            d[0] = d[0] & !0b110 | 0b010;
        }
        let limit = (next() % 2000) as usize;
        let _ = agree(&s, &d, limit, &format!("case {case}"));
    }
}

#[test]
fn unfiltering_is_the_same_on_both_paths() {
    // a small deterministic generator: every filter, 1 to 8 bytes a pixel,
    // widths that are not multiples of anything
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for bpp in 1..=8usize {
        for w in [1usize, 2, 3, 5, 16, 17, 33, 64, 127] {
            let stride = w * bpp;
            let h = 9;
            let mut raw = vec![0u8; (stride + 1) * h];
            for (k, b) in raw.iter_mut().enumerate() {
                *b = next() as u8;
                if k % (stride + 1) == 0 {
                    *b = (next() % 5) as u8;
                }
            }
            let plain = unfilter_plain(&raw, stride, h, bpp).unwrap();
            let used = unfilter(&raw, stride, h, bpp).unwrap();
            assert_eq!(used, plain, "bpp {bpp}, width {w}");
        }
    }
    // the same errors
    let bad = [5u8, 1, 2, 3, 4];
    assert!(unfilter(&bad, 4, 1, 4).is_err() && unfilter_plain(&bad, 4, 1, 4).is_err());
    assert!(unfilter(&bad, 3, 1, 3).is_err() && unfilter_plain(&bad, 3, 1, 3).is_err());
}

/// Both checksums, with the native kernel if it is built in, against plain Rust: every length
/// around the sizes their steps have, from every place in a word.
#[test]
fn the_checksums_are_the_same_every_way() {
    use kebitx_core::codec::{adler32, adler32_rust, crc32c, crc32c_rust};
    assert_eq!(crc32c(&[b"123456789"]), 0xe306_9283);
    assert_eq!(crc32c(&[b"1234", b"", b"56789"]), 0xe306_9283);
    let mut x = 1u32;
    let data: Vec<u8> = (0..70_000)
        .map(|i| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            // the highest bytes too, where a sum would overflow first
            if i % 30_000 < 12_000 {
                255
            } else {
                (x >> 24) as u8
            }
        })
        .collect();
    let lengths = (0..100).chain([5535, 5536, 5537, 5552, 11_072, 12_000, 69_990]);
    for n in lengths {
        for from in 0..9 {
            let piece = &data[from..from + n];
            assert_eq!(
                adler32(piece),
                adler32_rust(piece),
                "adler, {n} from {from}"
            );
            assert_eq!(
                crc32c(&[piece]),
                !crc32c_rust(!0, piece),
                "crc, {n} from {from}"
            );
        }
    }
}

/// The compressor, with the native kernel if it is built in, against plain Rust: the very same bytes,
/// which give back the input. Inputs of every kind one after another, as a thread compresses them,
/// and written after what the output already has.
#[test]
fn the_compressor_writes_the_same_bytes_every_way() {
    use kebitx_core::codec::{deflate_into, deflate_into_rust, Effort};
    let mut x = 7u32;
    let mut noise = |n: usize, values: u32| -> Vec<u8> {
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((x >> 16) % values) as u8
            })
            .collect()
    };
    let text: Vec<u8> = b"a chunk of a world, and the blocks in it; "
        .iter()
        .copied()
        .cycle()
        .take(90_000)
        .collect();
    let mut inputs: Vec<Vec<u8>> = vec![
        vec![],
        vec![42],
        vec![0; 3],
        vec![0; 100_000],
        noise(70_000, 256),
        noise(300_000, 4),
        noise(5_000, 17),
        text,
    ];
    // matches longer than the longest, and some broken up by noise
    let mut long = vec![9u8; 600];
    long.extend(noise(40, 256));
    long.extend(vec![9u8; 2_000]);
    inputs.push(long);
    for s in streams().into_iter().filter(|s| !s.zlib) {
        inputs.push(inflate(&s.packed, s.size).unwrap().0);
    }
    for effort in [Effort::FAST, Effort::SMALL] {
        for (i, input) in inputs.iter().enumerate() {
            let (mut one, mut other) = (b"before".to_vec(), b"before".to_vec());
            deflate_into(input, effort, &mut one);
            deflate_into_rust(input, effort, &mut other);
            assert!(
                one == other,
                "input {i} of {} bytes, {effort:?}",
                input.len()
            );
            let back = inflate(&one[6..], input.len()).unwrap().0;
            assert!(back == *input, "input {i} back");
        }
    }
}
