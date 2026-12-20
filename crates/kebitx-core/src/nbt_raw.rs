//! NBT looked at where it lies, and written with no tree in between.
//!
//! [`crate::nbt`] makes a value of each thing, which is right for what is changed or kept. A world
//! has millions of sections, and of each one needs four fields: making all the rest took a third of
//! the time of reading it. [`Raw`] goes over the bytes and hands over parts of them; nothing is
//! copied. [`Writer`] puts fields one after another, for who knows which they are.
//!
//! The bytes are untrusted: every length is checked against those that are left, and nesting is
//! bounded.

use crate::nbt::Nbt;

const MAX_DEPTH: usize = 64;

pub const BYTE: u8 = 1;
pub const INT: u8 = 3;
pub const LONG: u8 = 4;
pub const STRING: u8 = 8;
pub const LIST: u8 = 9;
pub const COMPOUND: u8 = 10;
pub const LONGS: u8 = 12;

/// A value in some bytes, in Java's order.
#[derive(Debug, Clone, Copy)]
pub struct Raw<'a> {
    bytes: &'a [u8],
    at: usize,
    pub tag: u8,
}

fn count(b: &[u8], at: usize) -> Option<usize> {
    let four: [u8; 4] = b.get(at..at.checked_add(4)?)?.try_into().ok()?;
    usize::try_from(i32::from_be_bytes(four)).ok()
}

fn short(b: &[u8], at: usize) -> Option<usize> {
    let two: [u8; 2] = b.get(at..at.checked_add(2)?)?.try_into().ok()?;
    Some(usize::from(u16::from_be_bytes(two)))
}

/// Where a value ends.
fn end_of(b: &[u8], tag: u8, at: usize, depth: usize) -> Option<usize> {
    let some = |size: usize| {
        at.checked_add(4)?
            .checked_add(count(b, at)?.checked_mul(size)?)
    };
    let end = match tag {
        1 => at + 1,
        2 => at + 2,
        3 | 5 => at + 4,
        4 | 6 => at + 8,
        7 => some(1)?,
        8 => at + 2 + short(b, at)?,
        11 => some(4)?,
        12 => some(8)?,
        10 if depth < MAX_DEPTH => {
            let mut at = at;
            loop {
                let tag = *b.get(at)?;
                at += 1;
                if tag == 0 {
                    break at;
                }
                at = end_of(b, tag, at + 2 + short(b, at)?, depth + 1)?;
            }
        }
        9 if depth < MAX_DEPTH => {
            let (tag, n) = (*b.get(at)?, count(b, at + 1)?);
            let mut at = at + 5;
            for _ in 0..if tag == 0 { 0 } else { n } {
                at = end_of(b, tag, at, depth + 1)?;
            }
            at
        }
        _ => return None,
    };
    (end <= b.len()).then_some(end)
}

impl<'a> Raw<'a> {
    /// The named compound at the start of some bytes.
    pub fn root(bytes: &'a [u8]) -> Option<Raw<'a>> {
        if bytes.first() != Some(&COMPOUND) {
            return None;
        }
        Some(Raw {
            bytes,
            at: 3 + short(bytes, 1)?,
            tag: COMPOUND,
        })
    }

    /// Goes through a compound's fields, while `each` says so. `None` if it is no compound, or is
    /// damaged before that.
    pub fn fields(&self, mut each: impl FnMut(&'a [u8], Raw<'a>) -> bool) -> Option<()> {
        if self.tag != COMPOUND {
            return None;
        }
        let b = self.bytes;
        let mut at = self.at;
        loop {
            let tag = *b.get(at)?;
            if tag == 0 {
                return Some(());
            }
            let name = at + 3;
            let at_value = name + short(b, at + 1)?;
            let value = Raw {
                bytes: b,
                at: at_value,
                tag,
            };
            if !each(b.get(name..at_value)?, value) {
                return Some(());
            }
            at = end_of(b, tag, at_value, 0)?;
        }
    }

    pub fn get(&self, key: &str) -> Option<Raw<'a>> {
        let mut found = None;
        self.fields(|name, value| {
            if name == key.as_bytes() {
                found = Some(value);
            }
            found.is_none()
        })?;
        found
    }

    /// Goes through a list's values. `None` if it is no list, or is damaged.
    pub fn items(&self, mut each: impl FnMut(Raw<'a>)) -> Option<()> {
        if self.tag != LIST {
            return None;
        }
        let (tag, n) = (*self.bytes.get(self.at)?, count(self.bytes, self.at + 1)?);
        let mut at = self.at + 5;
        for _ in 0..if tag == 0 { 0 } else { n } {
            let end = end_of(self.bytes, tag, at, 0)?;
            each(Raw {
                bytes: self.bytes,
                at,
                tag,
            });
            at = end;
        }
        Some(())
    }

    /// Any whole number, widened.
    pub fn number(&self) -> Option<i64> {
        let b = self.bytes.get(self.at..)?;
        Some(match self.tag {
            1 => i64::from(*b.first()? as i8),
            2 => i64::from(i16::from_be_bytes(b.get(..2)?.try_into().ok()?)),
            3 => i64::from(i32::from_be_bytes(b.get(..4)?.try_into().ok()?)),
            4 => i64::from_be_bytes(b.get(..8)?.try_into().ok()?),
            _ => return None,
        })
    }

    pub fn text(&self) -> Option<&'a str> {
        if self.tag != STRING {
            return None;
        }
        let from = self.at + 2;
        let bytes = self.bytes.get(from..from + short(self.bytes, self.at)?)?;
        std::str::from_utf8(bytes).ok()
    }

    /// The numbers of a list of longs, as they are written: eight bytes each.
    pub fn longs(&self) -> Option<&'a [[u8; 8]]> {
        if self.tag != LONGS {
            return None;
        }
        let from = self.at + 4;
        let size = count(self.bytes, self.at)?.checked_mul(8)?;
        let bytes = self.bytes.get(from..from.checked_add(size)?)?;
        Some(bytes.as_chunks::<8>().0)
    }

    /// The bytes of the value, its kind not among them.
    pub fn bytes(&self) -> Option<&'a [u8]> {
        self.bytes
            .get(self.at..end_of(self.bytes, self.tag, self.at, 0)?)
    }

    /// As a value of its own.
    pub fn value(&self) -> Option<Nbt> {
        crate::nbt::read_value_big(self.bytes.get(self.at..)?, self.tag)
    }
}

/// Fields one after another, in Java's order. What is opened is closed by who opened it.
#[derive(Debug, Default)]
pub struct Writer {
    pub out: Vec<u8>,
}

impl Writer {
    /// A compound with no name, as a file has it.
    pub fn begin(&mut self) {
        self.out.extend_from_slice(&[COMPOUND, 0, 0]);
    }

    /// The name of what comes next, and its kind.
    pub fn field(&mut self, tag: u8, name: &str) {
        self.out.push(tag);
        self.text_value(name);
    }

    pub fn text_value(&mut self, text: &str) {
        debug_assert!(text.len() <= usize::from(u16::MAX));
        self.out
            .extend_from_slice(&(text.len() as u16).to_be_bytes());
        self.out.extend_from_slice(text.as_bytes());
    }

    pub fn byte(&mut self, name: &str, v: i8) {
        self.field(BYTE, name);
        self.out.push(v as u8);
    }
    pub fn int(&mut self, name: &str, v: i32) {
        self.field(INT, name);
        self.out.extend_from_slice(&v.to_be_bytes());
    }
    pub fn long(&mut self, name: &str, v: i64) {
        self.field(LONG, name);
        self.out.extend_from_slice(&v.to_be_bytes());
    }
    pub fn text(&mut self, name: &str, v: &str) {
        self.field(STRING, name);
        self.text_value(v);
    }
    /// A list of `n` things of a kind, which come next, with no names.
    pub fn list(&mut self, name: &str, tag: u8, n: usize) {
        self.field(LIST, name);
        self.out.push(tag);
        self.out.extend_from_slice(&(n as i32).to_be_bytes());
    }
    /// A compound: its fields come next, and [`Writer::close`].
    pub fn open(&mut self, name: &str) {
        self.field(COMPOUND, name);
    }
    pub fn close(&mut self) {
        self.out.push(0);
    }
    pub fn longs(&mut self, name: &str, longs: impl ExactSizeIterator<Item = u64>) {
        self.field(LONGS, name);
        self.out
            .extend_from_slice(&(longs.len() as i32).to_be_bytes());
        self.out.reserve(longs.len() * 8);
        for v in longs {
            self.out.extend_from_slice(&v.to_be_bytes());
        }
    }
    /// A value made elsewhere, with no name.
    pub fn value(&mut self, v: &Nbt) {
        crate::nbt::write_value_big(v, &mut self.out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt::{read_compound_big, write_compound_big};
    use std::collections::BTreeMap;

    fn some() -> Nbt {
        let text = |s: &str| Nbt::String(s.to_string());
        let compound = |fields: Vec<(&str, Nbt)>| {
            let each = fields.into_iter().map(|(k, v)| (k.to_string(), v));
            Nbt::Compound(each.collect::<BTreeMap<_, _>>())
        };
        compound(vec![
            ("a", Nbt::Byte(-3)),
            ("b", Nbt::List(vec![text("x"), text("ñ")])),
            ("c", compound(vec![("in", Nbt::LongArray(vec![1, -2]))])),
            ("d", Nbt::List(Vec::new())),
            ("e", Nbt::Double(2.5)),
            ("f", Nbt::IntArray(vec![7, 8])),
            ("g", Nbt::Long(1 << 40)),
            ("h", text("end")),
        ])
    }

    #[test]
    fn what_is_looked_at_is_what_is_read() {
        let bytes = write_compound_big(&some());
        let raw = Raw::root(&bytes).unwrap();
        assert_eq!(raw.get("a").unwrap().number(), Some(-3));
        assert_eq!(raw.get("g").unwrap().number(), Some(1 << 40));
        assert_eq!(raw.get("h").unwrap().text(), Some("end"));
        let longs = raw.get("c").unwrap().get("in").unwrap().longs().unwrap();
        let longs: Vec<i64> = longs.iter().map(|l| i64::from_be_bytes(*l)).collect();
        assert_eq!(longs, [1, -2]);
        let mut items = Vec::new();
        raw.get("b")
            .unwrap()
            .items(|i| items.push(i.text().unwrap().to_string()));
        assert_eq!(items, ["x", "ñ"]);
        assert!(raw.get("z").is_none() && raw.get("a").unwrap().get("b").is_none());
        let mut back = BTreeMap::new();
        raw.fields(|name, v| {
            back.insert(
                String::from_utf8(name.to_vec()).unwrap(),
                v.value().unwrap(),
            );
            true
        })
        .unwrap();
        assert_eq!(Nbt::Compound(back), some());
        // each of its fields, written again byte by byte, is the whole
        assert_eq!(raw.bytes().unwrap().len() + 3, bytes.len());
    }

    #[test]
    fn what_is_written_field_by_field_is_what_a_tree_would_be() {
        let mut w = Writer::default();
        w.begin();
        w.byte("a", -3);
        w.list("b", STRING, 2);
        w.text_value("x");
        w.text_value("ñ");
        w.open("c");
        w.longs("in", [1u64, -2i64 as u64].into_iter());
        w.close();
        w.list("d", 0, 0);
        w.field(6, "e");
        w.value(&Nbt::Double(2.5));
        w.field(11, "f");
        w.value(&Nbt::IntArray(vec![7, 8]));
        w.long("g", 1 << 40);
        w.text("h", "end");
        w.close();
        assert_eq!(w.out, write_compound_big(&some()));
        assert_eq!(read_compound_big(&w.out).unwrap().0, some());
    }

    #[test]
    fn damage_is_none_and_never_a_panic() {
        let bytes = write_compound_big(&some());
        let look = |b: &[u8]| {
            let Some(raw) = Raw::root(b) else { return };
            for key in ["a", "b", "c", "d", "e", "f", "g", "h", "z"] {
                if let Some(v) = raw.get(key) {
                    let _ = (v.number(), v.text(), v.longs(), v.bytes(), v.value());
                    v.items(|i| {
                        let _ = i.bytes();
                    });
                    v.get("in");
                }
            }
        };
        for cut in 0..bytes.len() {
            look(&bytes[..cut]);
        }
        let mut seed = 9u32;
        for _ in 0..20_000 {
            let mut bad = bytes.clone();
            for _ in 0..2 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = seed as usize % bad.len();
                bad[at] = (seed >> 24) as u8;
            }
            look(&bad);
        }
        // a thousand compounds, one in another
        let mut deep = vec![COMPOUND, 0, 0];
        (0..1000).for_each(|_| deep.extend_from_slice(&[COMPOUND, 0, 1, b'a']));
        look(&deep);
    }
}
