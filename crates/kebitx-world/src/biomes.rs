//! The biomes of a chunk, in both editions.
//!
//! Bedrock keeps them after the chunk's heights, part by part from the lowest: the same packed
//! numbers its blocks have, one for each block, over a list of biome numbers; a part can also say
//! that it is as the one before. Java keeps them in each section, one for each cube of four
//! blocks, over a list of names. The cube of four is what both games make, so that is what is
//! kept here.

use kebitx_core::nbt_raw::{Raw, Writer, STRING};

/// Cubes of four blocks in a part.
pub const CELLS: usize = 64;
/// The heights before the biomes in Bedrock's record: 256 numbers of two bytes.
const HEIGHTS: usize = 512;
const PART_BLOCKS: usize = 4096;
/// A part that is as the one before it.
const AS_BEFORE: usize = 127;

/// The biomes of a part: each once, and which one each cube has, by `y * 16 + z * 4 + x`. No
/// cubes: all of it is the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Biomes<T> {
    pub palette: Vec<T>,
    pub cells: Option<Box<[u8; CELLS]>>,
}

impl<T> Biomes<T> {
    pub fn one(biome: T) -> Self {
        Biomes {
            palette: vec![biome],
            cells: None,
        }
    }

    fn at(&self, cell: usize) -> usize {
        self.cells.as_ref().map_or(0, |c| usize::from(c[cell]))
    }

    /// The biome of a cube.
    pub fn of(&self, cell: usize) -> Option<&T> {
        self.palette.get(self.at(cell))
    }
}

impl<T: Clone + PartialEq> Biomes<T> {
    /// From the biome of each cube. `None` if there are not as many as cubes.
    pub fn from_cells(all: &[T]) -> Option<Self> {
        if all.len() != CELLS {
            return None;
        }
        let mut palette: Vec<T> = Vec::new();
        let mut cells = Box::new([0u8; CELLS]);
        for (cell, biome) in cells.iter_mut().zip(all) {
            let at = palette.iter().position(|p| p == biome);
            *cell = at.unwrap_or_else(|| {
                palette.push(biome.clone());
                palette.len() - 1
            }) as u8;
        }
        Some(Biomes {
            cells: (palette.len() > 1).then_some(cells),
            palette,
        })
    }

    /// The same, its list in the order its biomes first come.
    fn in_order(self) -> Option<Self> {
        let cells = self.cells.as_deref()?;
        let mut next = 0;
        let mut right = true;
        for cell in cells {
            if usize::from(*cell) == next {
                next += 1;
            }
            right &= usize::from(*cell) < next;
        }
        if right && next == self.palette.len() {
            return Some(self);
        }
        let all: Vec<T> = (0..CELLS).filter_map(|c| self.of(c).cloned()).collect();
        Biomes::from_cells(&all)
    }

    /// The same, each biome as `to` says it.
    pub fn map<U: Clone + PartialEq>(&self, to: impl FnMut(&T) -> U) -> Biomes<U> {
        let palette: Vec<U> = self.palette.iter().map(to).collect();
        let different = |i: usize| !palette[..i].contains(&palette[i]);
        if (1..palette.len()).all(different) {
            return Biomes {
                palette,
                cells: self.cells.clone(),
            };
        }
        // two of one edition may be one in the other
        let mut first: Vec<u8> = Vec::with_capacity(palette.len());
        let mut kept: Vec<U> = Vec::with_capacity(palette.len());
        for biome in &palette {
            let at = kept.iter().position(|k| k == biome);
            first.push(at.unwrap_or_else(|| {
                kept.push(biome.clone());
                kept.len() - 1
            }) as u8);
        }
        let cells = self.cells.as_ref().filter(|_| kept.len() > 1);
        Biomes {
            cells: cells.map(|cells| Box::new(cells.map(|c| first[usize::from(c)]))),
            palette: kept,
        }
    }
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(four.try_into().ok()?))
}

/// Where a cube's blocks are, in Bedrock's order: `x * 256 + z * 16 + y`.
fn first_block(cell: usize) -> usize {
    let (x, z, y) = (cell % 4, cell / 4 % 4, cell / 16);
    x * 4 * 256 + z * 4 * 16 + y * 4
}

/// The biomes of Bedrock's record of a chunk (its tag is 43), from the lowest part up. `None` if it
/// is damaged.
pub fn read_bedrock(record: &[u8]) -> Option<Vec<Biomes<u32>>> {
    let mut out: Vec<Biomes<u32>> = Vec::new();
    let mut at = HEIGHTS;
    while at < record.len() {
        let bits = usize::from(record[at] >> 1);
        at += 1;
        if bits == AS_BEFORE {
            out.push(out.last()?.clone());
            continue;
        }
        if bits == 0 {
            out.push(Biomes::one(u32_at(record, at)?));
            at += 4;
            continue;
        }
        if bits > 16 {
            return None;
        }
        let per_word = 32 / bits;
        let words = at;
        at += PART_BLOCKS.div_ceil(per_word) * 4;
        let count = u32_at(record, at)? as usize;
        at += 4;
        if count == 0 || count > PART_BLOCKS {
            return None;
        }
        let palette: Vec<u32> = (0..count)
            .map(|i| u32_at(record, at + i * 4))
            .collect::<Option<_>>()?;
        at += count * 4;
        let mut all = [0u32; CELLS];
        for (cell, biome) in all.iter_mut().enumerate() {
            let i = first_block(cell);
            let word = u32_at(record, words + i / per_word * 4)?;
            let index = word >> (i % per_word * bits) & ((1 << bits) - 1);
            *biome = *palette.get(index as usize)?;
        }
        out.push(Biomes::from_cells(&all)?);
    }
    Some(out)
}

/// What goes after the heights in Bedrock's record.
pub fn write_bedrock(parts: &[Biomes<u32>]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 && parts[i - 1] == *part {
            out.push((AS_BEFORE << 1 | 1) as u8);
            continue;
        }
        let Some(cells) = part.cells.as_ref().filter(|_| part.palette.len() > 1) else {
            out.push(1);
            out.extend_from_slice(&part.palette.first().copied().unwrap_or(0).to_le_bytes());
            continue;
        };
        // at most 64 of them: six bits are enough, and all up to six are sizes the game has
        let bits = (usize::BITS - (part.palette.len() - 1).leading_zeros()) as usize;
        out.push((bits << 1 | 1) as u8);
        let (per_word, mut word, mut used) = (32 / bits, 0u32, 0);
        for i in 0..PART_BLOCKS {
            let (x, z, y) = (i >> 8, i >> 4 & 15, i & 15);
            let cell = y / 4 * 16 + z / 4 * 4 + x / 4;
            word |= u32::from(cells[cell]) << (used * bits);
            used += 1;
            if used == per_word || i + 1 == PART_BLOCKS {
                out.extend_from_slice(&word.to_le_bytes());
                (word, used) = (0, 0);
            }
        }
        out.extend_from_slice(&(part.palette.len() as u32).to_le_bytes());
        for biome in &part.palette {
            out.extend_from_slice(&biome.to_le_bytes());
        }
    }
    out
}

/// How many bits Java gives each cube.
fn java_bits(palette: usize) -> usize {
    (usize::BITS - (palette - 1).leading_zeros()) as usize
}

/// The `biomes` of one of Java's sections. `None` if it has none that can be read.
pub fn read_java(section: &Raw) -> Option<Biomes<String>> {
    let biomes = section.get("biomes")?;
    let mut palette: Vec<String> = Vec::new();
    let mut whole = true;
    biomes.get("palette")?.items(|b| match b.text() {
        Some(name) => palette.push(name.to_string()),
        None => whole = false,
    })?;
    if !whole || palette.len() > CELLS {
        return None;
    }
    if palette.len() < 2 {
        return palette.into_iter().next().map(Biomes::one);
    }
    let data = biomes.get("data")?.longs()?;
    let bits = java_bits(palette.len());
    let per_long = 64 / bits;
    let mut cells = Box::new([0u8; CELLS]);
    for (i, cell) in cells.iter_mut().enumerate() {
        let long = u64::from_be_bytes(*data.get(i / per_long)?);
        let index = (long >> (i % per_long * bits) & ((1 << bits) - 1)) as usize;
        if index >= palette.len() {
            return None;
        }
        *cell = index as u8;
    }
    // in the order they first come, as they are when they are made here
    Biomes {
        palette,
        cells: Some(cells),
    }
    .in_order()
}

/// The same, written in a section.
pub fn write_java<'a, T: 'a>(
    biomes: &'a Biomes<T>,
    name: impl Fn(&'a T) -> &'a str,
    w: &mut Writer,
) {
    w.open("biomes");
    if let Some(cells) = biomes.cells.as_ref().filter(|_| biomes.palette.len() > 1) {
        let bits = java_bits(biomes.palette.len());
        let longs = cells.chunks(64 / bits).map(|some| {
            let each = some.iter().enumerate();
            each.fold(0u64, |long, (i, c)| long | u64::from(*c) << (i * bits))
        });
        w.longs("data", longs);
    }
    w.list("palette", STRING, biomes.palette.len());
    for biome in &biomes.palette {
        w.text_value(name(biome));
    }
    w.close();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parts with one, two, as many as fit in each number of bits, and every cube its own.
    fn some() -> Vec<Vec<u32>> {
        let by = |n: usize| (0..CELLS).map(|c| (c * 7 % n) as u32 + 100).collect();
        vec![by(1), by(1), by(2), by(5), by(5), by(16), by(33), by(64)]
    }

    #[test]
    fn what_is_written_is_read_back_in_both_editions() {
        let parts: Vec<Biomes<u32>> = some()
            .iter()
            .map(|all| Biomes::from_cells(all).unwrap())
            .collect();
        let mut record = vec![0u8; HEIGHTS];
        record.extend(write_bedrock(&parts));
        assert_eq!(read_bedrock(&record).unwrap(), parts);
        for (part, all) in parts.iter().zip(some()) {
            let each: Vec<u32> = (0..CELLS).map(|c| *part.of(c).unwrap()).collect();
            assert_eq!(each, all);
            let java = part.map(|b| format!("minecraft:b{b}"));
            let mut w = Writer::default();
            w.begin();
            write_java(&java, |b| b, &mut w);
            w.close();
            let section = Raw::root(&w.out).unwrap();
            assert_eq!(read_java(&section).unwrap(), java);
        }
        // two that are one in the other edition
        let one = parts[2].map(|_| "minecraft:plains".to_string());
        assert_eq!(one, Biomes::one("minecraft:plains".to_string()));
    }

    #[test]
    fn a_damaged_record_is_refused_and_never_panics() {
        let parts: Vec<Biomes<u32>> = some()
            .iter()
            .map(|all| Biomes::from_cells(all).unwrap())
            .collect();
        let mut record = vec![0u8; HEIGHTS];
        record.extend(write_bedrock(&parts));
        assert_eq!(read_bedrock(&[]), Some(Vec::new()));
        for cut in HEIGHTS + 1..record.len() {
            let _ = read_bedrock(&record[..cut]);
        }
        let mut first_as_before = vec![0u8; HEIGHTS];
        first_as_before.push(0xFF);
        assert_eq!(read_bedrock(&first_as_before), None);
        let mut seed = 7u32;
        for _ in 0..4000 {
            let mut bad = record.clone();
            for _ in 0..3 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = HEIGHTS + seed as usize % (bad.len() - HEIGHTS);
                bad[at] = (seed >> 24) as u8;
            }
            let _ = read_bedrock(&bad);
        }
    }
}
