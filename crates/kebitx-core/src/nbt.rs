//! NBT: little-endian as Bedrock stores it in `level.dat`, big-endian as Java does.
//!
//! `level.dat` = 8-byte header (u32 storage version, u32 payload length) then
//! one named compound tag. The bytes are untrusted like every other input:
//! every length is checked against the bytes that remain BEFORE anything is
//! allocated, nesting is bounded, and a malformed file is an `Err`.
//!
//! Bedrock also has a third form, for what it sends and for some of its data files:
//! little-endian with lengths and numbers in varints.

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Nbt {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<u8>),
    String(String),
    List(Vec<Nbt>),
    Compound(BTreeMap<String, Nbt>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Nbt {
    pub fn get(&self, key: &str) -> Option<&Nbt> {
        match self {
            Nbt::Compound(m) => m.get(key),
            _ => None,
        }
    }
    /// Any integer tag, widened. Flags in `level.dat` are bytes.
    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Nbt::Byte(v) => Some(v.into()),
            Nbt::Short(v) => Some(v.into()),
            Nbt::Int(v) => Some(v.into()),
            Nbt::Long(v) => Some(v),
            _ => None,
        }
    }
    /// A number or a string, as text: how a block state is compared.
    pub fn as_text(&self) -> Option<String> {
        match self {
            Nbt::String(s) => Some(s.clone()),
            other => other.as_i64().map(|n| n.to_string()),
        }
    }
}

const MAX_DEPTH: usize = 64;

/// Parse a whole `level.dat`: header, then the root compound.
pub fn parse_level_dat(bytes: &[u8]) -> Result<Nbt, &'static str> {
    let body = bytes.get(8..).ok_or("truncated level.dat header")?;
    let mut r = Reader {
        b: body,
        i: 0,
        big: false,
        network: false,
    };
    let tag = r.u8()?;
    if tag != 10 {
        return Err("level.dat root is not a compound");
    }
    r.string()?; // root name, empty in practice
    r.payload(10, 0)
}

/// One named compound at the start of `bytes`, with no file header, and how many
/// bytes it took: how the game saves things inside a world's database.
pub fn read_compound(bytes: &[u8]) -> Result<(Nbt, usize), &'static str> {
    compound_in(bytes, false)
}

/// The same in Java's byte order: a chunk, or a `level.dat` once uncompressed.
pub fn read_compound_big(bytes: &[u8]) -> Result<(Nbt, usize), &'static str> {
    compound_in(bytes, true)
}

/// The same in Bedrock's network form: lengths and numbers in varints.
pub fn read_compound_network(bytes: &[u8]) -> Result<(Nbt, usize), &'static str> {
    compound_with(bytes, false, true)
}

/// Where a compound like those `read_compound` reads ends, with nothing of it kept. For one that
/// reads, it is the same end; for damage it may be any, or none.
pub fn compound_end(bytes: &[u8]) -> Option<usize> {
    fn number(b: &[u8], at: usize, size: usize) -> Option<usize> {
        let mut n = [0u8; 4];
        n[..size].copy_from_slice(b.get(at..at + size)?);
        Some(u32::from_le_bytes(n) as usize)
    }
    fn value(b: &[u8], tag: u8, at: usize, depth: usize) -> Option<usize> {
        let list = |size: usize| {
            at.checked_add(4)?
                .checked_add(number(b, at, 4)?.checked_mul(size)?)
        };
        let end = match tag {
            1 => at + 1,
            2 => at + 2,
            3 | 5 => at + 4,
            4 | 6 => at + 8,
            7 => list(1)?,
            8 => at + 2 + number(b, at, 2)?,
            11 => list(4)?,
            12 => list(8)?,
            10 if depth < MAX_DEPTH => {
                let mut at = at;
                loop {
                    let tag = *b.get(at)?;
                    at += 1;
                    if tag == 0 {
                        break at;
                    }
                    at = value(b, tag, at + 2 + number(b, at, 2)?, depth + 1)?;
                }
            }
            9 if depth < MAX_DEPTH => {
                let (tag, count) = (*b.get(at)?, number(b, at + 1, 4)?);
                let mut at = at + 5;
                for _ in 0..if tag == 0 { 0 } else { count } {
                    at = value(b, tag, at, depth + 1)?;
                }
                at
            }
            _ => return None,
        };
        (end <= b.len()).then_some(end)
    }
    if bytes.first() != Some(&10) {
        return None;
    }
    value(bytes, 10, 3 + number(bytes, 1, 2)?, 0)
}

fn compound_in(bytes: &[u8], big: bool) -> Result<(Nbt, usize), &'static str> {
    compound_with(bytes, big, false)
}

fn compound_with(bytes: &[u8], big: bool, network: bool) -> Result<(Nbt, usize), &'static str> {
    let mut r = Reader {
        b: bytes,
        i: 0,
        big,
        network,
    };
    if r.u8()? != 10 {
        return Err("not a compound");
    }
    r.string()?;
    let nbt = r.payload(10, 0)?;
    Ok((nbt, r.i))
}

/// A value of a kind, with no name, in Java's order.
pub(crate) fn read_value_big(bytes: &[u8], tag: u8) -> Option<Nbt> {
    let mut r = Reader {
        b: bytes,
        i: 0,
        big: true,
        network: false,
    };
    r.payload(tag, 0).ok()
}

/// The same, written.
pub(crate) fn write_value_big(nbt: &Nbt, out: &mut Vec<u8>) {
    write_payload(nbt, out, true);
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
    /// Numbers are big-endian: `arr` hands them over little-endian all the same.
    big: bool,
    /// Lengths and integers are varints.
    network: bool,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        let end = self.i.checked_add(n).ok_or("length overflow")?;
        let s = self.b.get(self.i..end).ok_or("truncated NBT")?;
        self.i = end;
        Ok(s)
    }
    fn remaining(&self) -> usize {
        self.b.len().saturating_sub(self.i)
    }
    fn u8(&mut self) -> Result<u8, &'static str> {
        Ok(self.take(1)?[0])
    }
    fn arr<const N: usize>(&mut self) -> Result<[u8; N], &'static str> {
        let mut a = [0u8; N];
        a.copy_from_slice(self.take(N)?);
        if self.big {
            a.reverse();
        }
        Ok(a)
    }
    /// A count, refused if `count * elem` bytes cannot possibly remain: a
    /// hostile file must not make us allocate gigabytes up front.
    fn count(&mut self, elem: usize) -> Result<usize, &'static str> {
        let n = if self.network {
            self.int()?
        } else {
            i32::from_le_bytes(self.arr()?)
        };
        let n = usize::try_from(n).map_err(|_| "negative length")?;
        if n.checked_mul(elem)
            .is_none_or(|bytes| bytes > self.remaining())
        {
            return Err("length larger than the file");
        }
        Ok(n)
    }
    fn varint(&mut self) -> Result<u64, &'static str> {
        let (mut value, mut shift) = (0u64, 0u32);
        loop {
            let byte = self.u8()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
            if shift >= 64 {
                return Err("varint too long");
            }
        }
    }
    /// An `Int` in the network form: zigzag.
    fn int(&mut self) -> Result<i32, &'static str> {
        let v = self.varint()?;
        Ok(((v >> 1) as i64 ^ -((v & 1) as i64)) as i32)
    }
    fn long(&mut self) -> Result<i64, &'static str> {
        let v = self.varint()?;
        Ok((v >> 1) as i64 ^ -((v & 1) as i64))
    }
    fn string(&mut self) -> Result<String, &'static str> {
        let n = if self.network {
            usize::try_from(self.varint()?).map_err(|_| "length overflow")?
        } else {
            u16::from_le_bytes(self.arr()?) as usize
        };
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }

    fn payload(&mut self, tag: u8, depth: usize) -> Result<Nbt, &'static str> {
        if depth > MAX_DEPTH {
            return Err("NBT nested too deep");
        }
        Ok(match tag {
            1 => Nbt::Byte(i8::from_le_bytes(self.arr()?)),
            2 => Nbt::Short(i16::from_le_bytes(self.arr()?)),
            3 if self.network => Nbt::Int(self.int()?),
            4 if self.network => Nbt::Long(self.long()?),
            3 => Nbt::Int(i32::from_le_bytes(self.arr()?)),
            4 => Nbt::Long(i64::from_le_bytes(self.arr()?)),
            5 => Nbt::Float(f32::from_le_bytes(self.arr()?)),
            6 => Nbt::Double(f64::from_le_bytes(self.arr()?)),
            7 => {
                let n = self.count(1)?;
                Nbt::ByteArray(self.take(n)?.to_vec())
            }
            8 => Nbt::String(self.string()?),
            9 => {
                let elem = self.u8()?;
                // every element takes at least one byte, except in an empty list
                let n = self.count(if elem == 0 { 0 } else { 1 })?;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    v.push(self.payload(elem, depth + 1)?);
                }
                Nbt::List(v)
            }
            10 => {
                let mut m = BTreeMap::new();
                loop {
                    let t = self.u8()?;
                    if t == 0 {
                        break;
                    }
                    let name = self.string()?;
                    m.insert(name, self.payload(t, depth + 1)?);
                }
                Nbt::Compound(m)
            }
            11 => {
                let n = self.count(if self.network { 1 } else { 4 })?;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    v.push(if self.network {
                        self.int()?
                    } else {
                        i32::from_le_bytes(self.arr()?)
                    });
                }
                Nbt::IntArray(v)
            }
            12 => {
                let n = self.count(if self.network { 1 } else { 8 })?;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    v.push(if self.network {
                        self.long()?
                    } else {
                        i64::from_le_bytes(self.arr()?)
                    });
                }
                Nbt::LongArray(v)
            }
            0 if depth > 0 => return Err("end tag outside a compound"),
            _ => return Err("unknown NBT tag"),
        })
    }
}

/// One named compound, with no name, in Java's byte order: what `read_compound_big` reads.
pub fn write_compound_big(nbt: &Nbt) -> Vec<u8> {
    let mut out = vec![10, 0, 0];
    write_payload(nbt, &mut out, true);
    out
}

/// The same in Bedrock's byte order: what `read_compound` reads, as a world's database
/// keeps a block's name and states.
pub fn write_compound(nbt: &Nbt) -> Vec<u8> {
    let mut out = vec![10, 0, 0];
    write_payload(nbt, &mut out, false);
    out
}

/// A number's bytes, in the order asked for.
fn put<const N: usize>(out: &mut Vec<u8>, big: [u8; N], little: [u8; N], is_big: bool) {
    out.extend(if is_big { big } else { little });
}

fn tag_of(nbt: &Nbt) -> u8 {
    match nbt {
        Nbt::Byte(_) => 1,
        Nbt::Short(_) => 2,
        Nbt::Int(_) => 3,
        Nbt::Long(_) => 4,
        Nbt::Float(_) => 5,
        Nbt::Double(_) => 6,
        Nbt::ByteArray(_) => 7,
        Nbt::String(_) => 8,
        Nbt::List(_) => 9,
        Nbt::Compound(_) => 10,
        Nbt::IntArray(_) => 11,
        Nbt::LongArray(_) => 12,
    }
}

fn write_string(text: &str, out: &mut Vec<u8>, big: bool) {
    // the format has room for 65535 bytes: longer is cut, on a whole character
    let mut end = text.len().min(usize::from(u16::MAX));
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let n = end as u16;
    put(out, n.to_be_bytes(), n.to_le_bytes(), big);
    out.extend_from_slice(&text.as_bytes()[..end]);
}

fn write_payload(nbt: &Nbt, out: &mut Vec<u8>, big: bool) {
    match nbt {
        Nbt::Byte(v) => out.push(*v as u8),
        Nbt::Short(v) => put(out, v.to_be_bytes(), v.to_le_bytes(), big),
        Nbt::Int(v) => put(out, v.to_be_bytes(), v.to_le_bytes(), big),
        Nbt::Long(v) => put(out, v.to_be_bytes(), v.to_le_bytes(), big),
        Nbt::Float(v) => put(out, v.to_be_bytes(), v.to_le_bytes(), big),
        Nbt::Double(v) => put(out, v.to_be_bytes(), v.to_le_bytes(), big),
        Nbt::ByteArray(v) => {
            let n = v.len() as i32;
            put(out, n.to_be_bytes(), n.to_le_bytes(), big);
            out.extend_from_slice(v);
        }
        Nbt::String(v) => write_string(v, out, big),
        Nbt::List(v) => {
            out.push(v.first().map_or(0, tag_of));
            let n = v.len() as i32;
            put(out, n.to_be_bytes(), n.to_le_bytes(), big);
            for item in v {
                write_payload(item, out, big);
            }
        }
        Nbt::Compound(m) => {
            for (key, value) in m {
                out.push(tag_of(value));
                write_string(key, out, big);
                write_payload(value, out, big);
            }
            out.push(0);
        }
        Nbt::IntArray(v) => {
            let n = v.len() as i32;
            put(out, n.to_be_bytes(), n.to_le_bytes(), big);
            for x in v {
                put(out, x.to_be_bytes(), x.to_le_bytes(), big);
            }
        }
        Nbt::LongArray(v) => {
            let n = v.len() as i32;
            put(out, n.to_be_bytes(), n.to_le_bytes(), big);
            for x in v {
                put(out, x.to_be_bytes(), x.to_le_bytes(), big);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// header + root compound { experiments: { gametest: 1b }, LevelName: "w" }
    fn sample() -> Vec<u8> {
        let mut body = vec![10, 0, 0];
        body.extend([10]);
        body.extend(11u16.to_le_bytes());
        body.extend(b"experiments");
        body.extend([1]);
        body.extend(8u16.to_le_bytes());
        body.extend(b"gametest");
        body.extend([1, 0]); // value 1, end of experiments
        body.extend([8]);
        body.extend(9u16.to_le_bytes());
        body.extend(b"LevelName");
        body.extend(1u16.to_le_bytes());
        body.extend(b"w");
        body.extend([0]); // end of root
        let mut b = 10u32.to_le_bytes().to_vec();
        b.extend((body.len() as u32).to_le_bytes());
        b.extend(body);
        b
    }

    #[test]
    fn reads_experiments() {
        let root = parse_level_dat(&sample()).unwrap();
        let flag = root
            .get("experiments")
            .and_then(|e| e.get("gametest"))
            .and_then(Nbt::as_i64);
        assert_eq!(flag, Some(1));
        assert_eq!(root.get("LevelName"), Some(&Nbt::String("w".into())));
    }

    #[test]
    fn what_is_written_in_javas_order_reads_back_the_same() {
        let value = Nbt::Compound(BTreeMap::from([
            ("byte".to_string(), Nbt::Byte(-3)),
            ("short".to_string(), Nbt::Short(-300)),
            ("int".to_string(), Nbt::Int(-70000)),
            ("long".to_string(), Nbt::Long(i64::MIN)),
            ("float".to_string(), Nbt::Float(1.5)),
            ("double".to_string(), Nbt::Double(-2.25)),
            ("bytes".to_string(), Nbt::ByteArray(vec![1, 2, 255])),
            ("text".to_string(), Nbt::String("año".to_string())),
            ("none".to_string(), Nbt::List(Vec::new())),
            (
                "list".to_string(),
                Nbt::List(vec![Nbt::Int(1), Nbt::Int(2)]),
            ),
            ("ints".to_string(), Nbt::IntArray(vec![-1, 7])),
            ("longs".to_string(), Nbt::LongArray(vec![-1, i64::MAX])),
            (
                "inner".to_string(),
                Nbt::Compound(BTreeMap::from([("a".to_string(), Nbt::Byte(1))])),
            ),
        ]));
        let bytes = write_compound_big(&value);
        let (back, used) = read_compound_big(&bytes).unwrap();
        assert_eq!(back, value);
        assert_eq!(used, bytes.len());
        // and in Bedrock's order, which is another file
        let little = write_compound(&value);
        assert_ne!(little, bytes);
        let (back, used) = read_compound(&little).unwrap();
        assert_eq!(back, value);
        assert_eq!(used, little.len());
    }

    #[test]
    fn the_network_form() {
        // { name: "a:b", states: { n: -3 (zigzag 5), big: 300 (zigzag 600), s: "x" } }
        let mut b = vec![10, 0, 8, 4];
        b.extend(b"name");
        b.extend([3]);
        b.extend(b"a:b");
        b.extend([10, 6]);
        b.extend(b"states");
        b.extend([3, 1, b'n', 5]);
        b.extend([3, 3]);
        b.extend(b"big");
        b.extend([0xd8, 0x04]);
        b.extend([8, 1, b's', 1, b'x']);
        b.extend([0, 0]);
        let (nbt, used) = read_compound_network(&b).unwrap();
        assert_eq!(used, b.len());
        let states = nbt.get("states").unwrap();
        assert_eq!(states.get("n").and_then(Nbt::as_i64), Some(-3));
        assert_eq!(states.get("big").and_then(Nbt::as_text), Some("300".into()));
        assert_eq!(states.get("s").and_then(Nbt::as_text), Some("x".into()));
        for cut in 0..b.len() {
            assert!(read_compound_network(&b[..cut]).is_err());
        }
        // a varint that never ends, and a length far past the file
        assert!(read_compound_network(&[
            10, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff
        ])
        .is_err());
        assert!(read_compound_network(&[10, 0, 8, 0xff, 0xff, 0xff, 0x7f]).is_err());
        assert!(
            read_compound_network(&[10, 0, 9, 1, b'x', 1, 0xfe, 0xff, 0xff, 0xff, 0x0f]).is_err()
        );
    }

    #[test]
    fn hostile_input_is_an_error_not_a_crash() {
        let full = sample();
        for cut in 0..full.len() {
            let _ = parse_level_dat(&full[..cut]);
        }
        // a list claiming two billion elements in a few bytes
        let mut b = vec![0u8; 8];
        b.extend([10, 0, 0, 9, 1, 0, b'x', 1]);
        b.extend(i32::MAX.to_le_bytes());
        assert!(parse_level_dat(&b).is_err());
        // nesting far past the limit
        let mut deep = vec![0u8; 8];
        deep.extend([10, 0, 0]);
        for _ in 0..1000 {
            deep.extend([10, 1, 0, b'a']);
        }
        assert!(parse_level_dat(&deep).is_err());
    }
}
