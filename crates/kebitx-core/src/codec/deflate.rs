//! DEFLATE, written: LZ77 matches found through hash chains, and each block in the cheapest of the
//! three ways the format has: as it is, with the fixed Huffman code, or with codes of its own.
//! Not the smallest output possible, always a valid one, and the same for the same input.
//!
//! What makes it fast, each measured on a world's chunks:
//!
//! - **Four bytes to a hash, not three.** A match of three saves next to nothing, and three bytes
//!   share their chain with far more places that lead nowhere.
//! - **The end of a match is looked at first.** A place is worth measuring only if it goes past the
//!   best so far, so the four bytes that would make it longer are compared before any other.
//! - **The tables are kept from one input to the next,** and not cleared: places go on counting
//!   from where the last input ended, and what is before its start is no place of this one.
//! - **Inside a long match** only its first and last places are remembered: what is like its middle is
//!   like its start too.

use std::cell::RefCell;

const WINDOW: usize = 32768;
const HASH_BITS: u32 = 15;
const MIN_MATCH: usize = 3;
/// The bytes a hash is made of: the shortest match looked for.
const HASHED: usize = 4;
const MAX_MATCH: usize = 258;
/// How much is tried before a match is taken: more is smaller, and slower.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Effort {
    /// How many earlier places with the same four bytes are looked at.
    pub chain: usize,
    /// The length that is enough.
    pub nice: usize,
    /// A match this long is taken with no look at whether the next byte starts a longer one.
    pub lazy: usize,
}
/// Of a longer match, so many places from each end are remembered.
const ENDS: usize = 16;
/// Literals and matches of a block: past these its codes would fit what comes worse.
const BLOCK: usize = 1 << 15;
/// In a token: a match, its length less 3 in 8 bits and its distance less 1 in 16.
const MATCH: u32 = 1 << 31;
const LITERALS: usize = 286;
const DISTANCES: usize = 30;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order the lengths of the codes' own codes are sent in.
const ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// The code of each length of a match, from 3.
static LEN_CODE: [u8; 256] = {
    let mut table = [0u8; 256];
    let (mut code, mut length) = (0, MIN_MATCH);
    while length <= MAX_MATCH {
        while code + 1 < 29 && LEN_BASE[code + 1] as usize <= length {
            code += 1;
        }
        table[length - MIN_MATCH] = code as u8;
        length += 1;
    }
    table
};

/// The code of a distance: two for each power of two.
fn dist_code(distance: usize) -> usize {
    let d = distance as u32 - 1;
    if d < 4 {
        return d as usize;
    }
    let top = 31 - d.leading_zeros();
    (top * 2 + ((d >> (top - 1)) & 1)) as usize
}

#[derive(Default)]
struct BitWriter {
    out: Vec<u8>,
    buf: u64,
    count: u32,
}

impl BitWriter {
    /// At most 32 bits at once.
    #[inline(always)]
    fn put(&mut self, value: u32, n: u32) {
        self.buf |= u64::from(value) << self.count;
        self.count += n;
        if self.count >= 32 {
            self.out.extend_from_slice(&(self.buf as u32).to_le_bytes());
            self.buf >>= 32;
            self.count -= 32;
        }
    }
    fn align(&mut self) {
        while self.count > 0 {
            self.out.push(self.buf as u8);
            self.buf >>= 8;
            self.count = self.count.saturating_sub(8);
        }
        self.buf = 0;
    }
}

/// A Huffman code: each symbol's bits, already in the order they are sent, and how many.
struct Codes<const N: usize> {
    bits: [u16; N],
    lens: [u8; N],
}

impl<const N: usize> Codes<N> {
    fn from_lens(lens: [u8; N]) -> Self {
        let mut count = [0u16; 16];
        for l in lens {
            count[usize::from(l)] += 1;
        }
        count[0] = 0;
        let mut next = [0u16; 16];
        for l in 1..16 {
            next[l] = (next[l - 1] + count[l - 1]) << 1;
        }
        let mut bits = [0u16; N];
        for (bits, l) in bits.iter_mut().zip(lens) {
            if l > 0 {
                let code = &mut next[usize::from(l)];
                *bits = code.reverse_bits() >> (16 - l);
                *code += 1;
            }
        }
        Codes { bits, lens }
    }
    /// The best code for these frequencies with none longer than `most`.
    fn best(freq: &[u32; N], most: u8) -> Self {
        const { assert!(N <= SYMBOLS) };
        // each symbol used as its frequency above its number: in order, the rarest first, and of two
        // as rare the lower
        let mut used = [0u64; SYMBOLS];
        let mut n = 0;
        for (s, f) in freq.iter().enumerate() {
            if *f > 0 {
                used[n] = u64::from(*f) << 16 | s as u64;
                n += 1;
            }
        }
        let mut lens = [0u8; N];
        // a code of one symbol is not whole, and readers want it whole: one more gets in
        while n < 2 {
            let other = u64::from(n == 1 && used[0] & 0xFFFF == 0);
            used[n] = 1 << 16 | other;
            n += 1;
        }
        let used = &mut used[..n];
        used.sort_unstable();
        // Huffman's tree, with two queues: the leaves in order, and what they join into
        let mut weight = [0u64; SYMBOLS * 2];
        let mut parent = [0u16; SYMBOLS * 2];
        for (w, u) in weight.iter_mut().zip(used.iter()) {
            *w = u >> 16;
        }
        let (mut leaf, mut joined) = (0, n);
        for new in n..n * 2 - 1 {
            let mut sum = 0;
            for _ in 0..2 {
                let take_leaf = leaf < n && (joined >= new || weight[leaf] <= weight[joined]);
                let from = if take_leaf { &mut leaf } else { &mut joined };
                sum += weight[*from];
                parent[*from] = new as u16;
                *from += 1;
            }
            weight[new] = sum;
        }
        let mut depth = [0u32; SYMBOLS * 2];
        for i in (0..n * 2 - 2).rev() {
            depth[i] = depth[usize::from(parent[i])] + 1;
        }
        // those too deep go up to the limit, and others go down to make the room they need
        let most = u32::from(most);
        let mut count = [0u32; 33];
        for d in &depth[..n] {
            count[(*d).min(most) as usize] += 1;
        }
        let full = 1u64 << most;
        let mut space: u64 = (1..=most)
            .map(|l| u64::from(count[l as usize]) << (most - l))
            .sum();
        while space > full {
            let from = (1..most).rev().find(|l| count[*l as usize] > 0);
            let Some(from) = from else { break };
            count[from as usize] -= 1;
            count[from as usize + 1] += 1;
            space -= 1 << (most - from - 1);
        }
        // and back up, while there is room left over: the code has to be whole
        while space < full {
            let up =
                (2..=most).find(|l| count[*l as usize] > 0 && space + (1 << (most - l)) <= full);
            let Some(up) = up else { break };
            count[up as usize] -= 1;
            count[up as usize - 1] += 1;
            space += 1 << (most - up);
        }
        // the rarest get the longest
        let mut l = most;
        for u in used.iter() {
            while count[l as usize] == 0 {
                l -= 1;
            }
            lens[(u & 0xFFFF) as usize] = l as u8;
            count[l as usize] -= 1;
        }
        Self::from_lens(lens)
    }
    fn cost(&self, freq: &[u32; N]) -> u64 {
        let each = freq.iter().zip(self.lens);
        each.map(|(f, l)| u64::from(*f) * u64::from(l)).sum()
    }
}

fn fixed() -> (Codes<288>, Codes<32>) {
    let mut lens = [8u8; 288];
    lens[144..256].fill(9);
    lens[256..280].fill(7);
    (Codes::from_lens(lens), Codes::from_lens([5; 32]))
}

/// The most symbols a code has.
const SYMBOLS: usize = 288;

/// The lengths of both codes as they are sent: each symbol, its extra bits and how many.
struct Runs {
    each: [(u8, u8, u8); LITERALS + DISTANCES],
    len: usize,
}

impl Runs {
    fn push(&mut self, run: (u8, u8, u8)) {
        self.each[self.len] = run;
        self.len += 1;
    }
    fn all(&self) -> &[(u8, u8, u8)] {
        &self.each[..self.len]
    }
}

fn run_lengths(lens: &[u8]) -> Runs {
    let mut out = Runs {
        each: [(0, 0, 0); LITERALS + DISTANCES],
        len: 0,
    };
    let mut i = 0;
    while i < lens.len() {
        let value = lens[i];
        let run = lens[i..].iter().take_while(|l| **l == value).count();
        i += run;
        let mut left = run;
        if value == 0 {
            while left >= 3 {
                let n = left.min(138);
                out.push(if n <= 10 {
                    (17, (n - 3) as u8, 3)
                } else {
                    (18, (n - 11) as u8, 7)
                });
                left -= n;
            }
        } else {
            out.push((value, 0, 0));
            left -= 1;
            while left >= 3 {
                let n = left.min(6);
                out.push((16, (n - 3) as u8, 2));
                left -= n;
            }
        }
        (0..left).for_each(|_| out.push((value, 0, 0)));
    }
    out
}

/// What a block has: literals, as their byte, and matches, as a length and a distance.
struct Block {
    tokens: Box<[u32; BLOCK]>,
    /// How many of them there are: less than `BLOCK`.
    count: usize,
    lit: [u32; LITERALS],
    dist: [u32; DISTANCES],
    extra: u64,
    start: usize,
}

impl Block {
    fn new() -> Self {
        Block {
            tokens: Box::new([0; BLOCK]),
            count: 0,
            lit: [0; LITERALS],
            dist: [0; DISTANCES],
            extra: 0,
            start: 0,
        }
    }
    #[inline(always)]
    fn add(&mut self, token: u32) {
        self.tokens[self.count % BLOCK] = token;
        self.count += 1;
    }
    #[inline(always)]
    fn literal(&mut self, byte: u8) {
        self.lit[usize::from(byte)] += 1;
        self.add(u32::from(byte));
    }
    #[inline(always)]
    fn found(&mut self, length: usize, distance: usize) {
        let (l, d) = (
            usize::from(LEN_CODE[length - MIN_MATCH]),
            dist_code(distance),
        );
        self.lit[257 + l] += 1;
        self.dist[d] += 1;
        self.extra += u64::from(LEN_EXTRA[l]) + u64::from(DIST_EXTRA[d]);
        self.add(MATCH | ((length - MIN_MATCH) as u32) << 16 | (distance - 1) as u32);
    }

    /// Writes the block, in the cheapest form; `data` is what it stands for.
    fn write(
        &mut self,
        w: &mut BitWriter,
        data: &[u8],
        last: bool,
        fixed: &(Codes<288>, Codes<32>),
    ) {
        self.lit[256] = 1;
        let lit = Codes::best(&self.lit, 15);
        let dist = Codes::best(&self.dist, 15);
        // both codes, as their lengths, which have a code of their own
        let lits = LITERALS
            - lit.lens[257..]
                .iter()
                .rev()
                .take_while(|l| **l == 0)
                .count();
        let dists = DISTANCES - dist.lens[1..].iter().rev().take_while(|l| **l == 0).count();
        let mut lens = [0u8; LITERALS + DISTANCES];
        lens[..lits].copy_from_slice(&lit.lens[..lits]);
        lens[lits..lits + dists].copy_from_slice(&dist.lens[..dists]);
        let runs = run_lengths(&lens[..lits + dists]);
        let mut freq = [0u32; 19];
        runs.all()
            .iter()
            .for_each(|(s, ..)| freq[usize::from(*s)] += 1);
        let meta = Codes::best(&freq, 7);
        let sent = 19
            - ORDER
                .iter()
                .rev()
                .take_while(|s| meta.lens[**s] == 0)
                .count();
        let sent = sent.max(4);
        let header = 14
            + sent as u64 * 3
            + meta.cost(&freq)
            + runs.all().iter().map(|(.., n)| u64::from(*n)).sum::<u64>();
        let own = header + lit.cost(&self.lit) + dist.cost(&self.dist);
        let each = |freq: &[u32], lens: &[u8]| -> u64 {
            let pairs = freq.iter().zip(lens);
            pairs.map(|(f, l)| u64::from(*f) * u64::from(*l)).sum()
        };
        let plain = each(&self.lit, &fixed.0.lens) + each(&self.dist, &fixed.1.lens);
        let stored = (data.len() as u64 + data.len().div_ceil(65535).max(1) as u64 * 5) * 8;
        if stored < own.min(plain) + self.extra {
            let mut pieces = data.chunks(65535).peekable();
            while let Some(piece) = pieces.next() {
                w.put(u32::from(last && pieces.peek().is_none()), 3);
                w.align();
                let n = piece.len() as u16;
                w.out.extend_from_slice(&n.to_le_bytes());
                w.out.extend_from_slice(&(!n).to_le_bytes());
                w.out.extend_from_slice(piece);
            }
        } else if plain <= own {
            w.put(u32::from(last) | 1 << 1, 3);
            self.tokens_with(w, &fixed.0, &fixed.1);
        } else {
            w.put(u32::from(last) | 2 << 1, 3);
            w.put(lits as u32 - 257, 5);
            w.put(dists as u32 - 1, 5);
            w.put(sent as u32 - 4, 4);
            for symbol in &ORDER[..sent] {
                w.put(u32::from(meta.lens[*symbol]), 3);
            }
            for (symbol, extra, n) in runs.all() {
                let s = usize::from(*symbol);
                w.put(u32::from(meta.bits[s]), u32::from(meta.lens[s]));
                w.put(u32::from(*extra), u32::from(*n));
            }
            self.tokens_with(w, &lit, &dist);
        }
        let start = self.start + data.len();
        self.count = 0;
        self.lit = [0; LITERALS];
        self.dist = [0; DISTANCES];
        self.extra = 0;
        self.start = start;
    }

    fn tokens_with<const L: usize, const D: usize>(
        &self,
        w: &mut BitWriter,
        lit: &Codes<L>,
        dist: &Codes<D>,
    ) {
        for token in &self.tokens[..self.count] {
            if token & MATCH == 0 {
                let s = *token as usize;
                w.put(u32::from(lit.bits[s]), u32::from(lit.lens[s]));
                continue;
            }
            let over = (token >> 16 & 0xFF) as usize;
            let distance = (token & 0xFFFF) as usize + 1;
            let l = usize::from(LEN_CODE[over]);
            let d = dist_code(distance);
            // a code and its extra bits are 20 at most, and 28 for a distance
            let n = u32::from(lit.lens[257 + l]);
            let extra = (over + MIN_MATCH) as u32 - u32::from(LEN_BASE[l]);
            w.put(
                u32::from(lit.bits[257 + l]) | extra << n,
                n + u32::from(LEN_EXTRA[l]),
            );
            let n = u32::from(dist.lens[d]);
            let extra = distance as u32 - u32::from(DIST_BASE[d]);
            w.put(
                u32::from(dist.bits[d]) | extra << n,
                n + u32::from(DIST_EXTRA[d]),
            );
        }
        w.put(u32::from(lit.bits[256]), u32::from(lit.lens[256]));
    }
}

/// The earlier places with the same four bytes, the latest first.
struct Chains {
    /// By hash: the latest place, counted from the first input of this thread. Less than `base`:
    /// none of this one.
    head: Box<[u32; 1 << HASH_BITS]>,
    /// By place in the window: the one before it in its chain.
    prev: Box<[u32; WINDOW]>,
    base: u32,
}

impl Chains {
    fn new() -> Self {
        Chains {
            head: Box::new([0; 1 << HASH_BITS]),
            prev: Box::new([0; WINDOW]),
            base: 1,
        }
    }

    /// Makes room for an input of this size after the last one.
    fn begin(&mut self, size: usize) {
        if u32::MAX as usize - (self.base as usize) < size + WINDOW {
            *self = Chains::new();
        }
    }

    #[inline(always)]
    fn four(data: &[u8], at: usize) -> Option<u32> {
        let b: &[u8; HASHED] = data.get(at..at + HASHED)?.try_into().ok()?;
        Some(u32::from_le_bytes(*b))
    }

    #[inline(always)]
    fn hash(four: u32) -> usize {
        (four.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize
    }

    #[inline(always)]
    fn insert(&mut self, data: &[u8], at: usize) {
        if let Some(four) = Self::four(data, at) {
            let hash = Self::hash(four);
            self.prev[at % WINDOW] = self.head[hash];
            self.head[hash] = self.base + at as u32;
        }
    }

    /// The longest match for what starts at `at`, if one is longer than `over`; and `at` is
    /// remembered for what comes.
    #[inline(always)]
    fn longest(
        &mut self,
        data: &[u8],
        at: usize,
        over: usize,
        effort: Effort,
    ) -> Option<(usize, usize)> {
        let four = Self::four(data, at)?;
        let hash = Self::hash(four);
        let mut candidate = self.head[hash];
        self.prev[at % WINDOW] = candidate;
        let now = self.base + at as u32;
        self.head[hash] = now;
        let most = (data.len() - at).min(MAX_MATCH);
        let mut best = over.max(HASHED - 1);
        if best >= most {
            return None;
        }
        let here = &data[at..at + most];
        let enough = effort.nice.min(most);
        // the four bytes that end just past the best so far
        let mut end = Self::four(here, best + 1 - HASHED)?;
        let mut from = None;
        for _ in 0..effort.chain {
            let back = now.wrapping_sub(candidate) as usize;
            if candidate < self.base || back == 0 || back > WINDOW {
                break;
            }
            let place = at - back;
            if Self::four(data, place + best + 1 - HASHED) == Some(end) {
                let length = same_bytes(&data[place..place + most], here);
                if length > best {
                    (best, from) = (length, Some(back));
                    if length >= enough {
                        break;
                    }
                    end = Self::four(here, best + 1 - HASHED)?;
                }
            }
            let before = self.prev[(candidate - self.base) as usize % WINDOW];
            // older than the window: its place was used again
            if before >= candidate {
                break;
            }
            candidate = before;
        }
        from.map(|back| (best, back))
    }
}

/// What is kept from one input to the next.
struct Kept {
    chains: Chains,
    block: Block,
    fixed: (Codes<288>, Codes<32>),
}

thread_local! {
    static KEPT: RefCell<Kept> = RefCell::new(Kept {
        chains: Chains::new(),
        block: Block::new(),
        fixed: fixed(),
    });
}

impl Effort {
    /// For what is kept or given to others.
    pub const SMALL: Effort = Effort {
        chain: 48,
        nice: 96,
        lazy: 16,
    };
    /// For what is written by the million, and the game itself writes again as it is played.
    pub const FAST: Effort = Effort {
        chain: 4,
        nice: 32,
        lazy: 8,
    };
}

/// How many bytes two pieces have the same from their start, eight at a time.
#[inline(always)]
pub(super) fn same_bytes(a: &[u8], b: &[u8]) -> usize {
    let (a8, _) = a.as_chunks::<8>();
    let (b8, _) = b.as_chunks::<8>();
    for (i, (x, y)) in a8.iter().zip(b8).enumerate() {
        let unlike = u64::from_le_bytes(*x) ^ u64::from_le_bytes(*y);
        if unlike != 0 {
            return i * 8 + (unlike.trailing_zeros() / 8) as usize;
        }
    }
    let done = a8.len().min(b8.len()) * 8;
    done + a[done..]
        .iter()
        .zip(&b[done..])
        .take_while(|(x, y)| x == y)
        .count()
}

/// `data` as raw DEFLATE.
pub fn deflate(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 4 + 64);
    deflate_into(data, Effort::SMALL, &mut out);
    out
}

/// The same, after what `out` has. With the native kernel, its C writes the same bytes.
pub fn deflate_into(data: &[u8], effort: Effort, out: &mut Vec<u8>) {
    #[cfg(feature = "native")]
    if kebitx_native::deflate(data, effort.chain, effort.nice, effort.lazy, out) {
        return;
    }
    deflate_into_rust(data, effort, out)
}

/// The same, without the native kernel: what it must always agree with.
pub fn deflate_into_rust(data: &[u8], effort: Effort, out: &mut Vec<u8>) {
    KEPT.with_borrow_mut(|kept| {
        let Kept {
            chains,
            block,
            fixed,
        } = kept;
        let mut w = BitWriter {
            out: std::mem::take(out),
            ..Default::default()
        };
        chains.begin(data.len());
        block.start = 0;
        let mut at = 0;
        while at < data.len() {
            match chains.longest(data, at, 0, effort) {
                None => {
                    block.literal(data[at]);
                    at += 1;
                }
                Some((mut length, mut distance)) => {
                    // what starts one byte later may be longer
                    let mut known = at;
                    while length < effort.lazy && at + 1 < data.len() {
                        known = at + 1;
                        let Some(next) = chains.longest(data, at + 1, length, effort) else {
                            break;
                        };
                        block.literal(data[at]);
                        at += 1;
                        (length, distance) = next;
                    }
                    block.found(length, distance);
                    let end = at + length;
                    let first = known + 1;
                    if length > ENDS * 2 {
                        (first..at + ENDS).for_each(|place| chains.insert(data, place));
                        (end - ENDS..end).for_each(|place| chains.insert(data, place));
                    } else {
                        (first..end).for_each(|place| chains.insert(data, place));
                    }
                    at = end;
                }
            }
            if block.count >= BLOCK - MAX_MATCH && at < data.len() {
                let from = block.start;
                block.write(&mut w, &data[from..at], false, fixed);
            }
        }
        let from = block.start;
        block.write(&mut w, &data[from..], true, fixed);
        w.align();
        chains.base += data.len() as u32 + 1;
        *out = w.out;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::inflate::{inflate, inflate_careful};

    fn round(data: &[u8]) -> usize {
        let packed = deflate(data);
        let (back, used) = inflate(&packed, data.len() + 1).unwrap();
        assert!(back == data, "{} bytes", data.len());
        assert_eq!(used, packed.len());
        assert!(inflate_careful(&packed, data.len() + 1).unwrap().0 == data);
        packed.len()
    }

    fn noise(n: usize, values: u32) -> Vec<u8> {
        let mut x = 7u32;
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                ((x >> 16) % values) as u8
            })
            .collect()
    }

    #[test]
    fn every_kind_of_input_comes_back() {
        for n in [0, 1, 2, 3, 4, 257, 258, 259, 32767, 32768, 32769, 200_000] {
            round(&vec![7; n]);
            round(&noise(n, 256));
            round(&noise(n, 3));
            let far: Vec<u8> = (0..n).map(|i| (i % 32768 / 128) as u8).collect();
            round(&far);
        }
        // few matches and very uneven counts: codes that would be longer than the format allows
        let mut uneven = Vec::new();
        for (i, symbol) in (0..24u8).enumerate() {
            uneven.extend(std::iter::repeat_n(symbol, 1 << i.min(17)));
        }
        let mut mixed = uneven.clone();
        for i in (1..mixed.len()).rev() {
            mixed.swap(i, (i * 7919) % (i + 1));
        }
        round(&uneven);
        round(&mixed);
    }

    #[test]
    fn what_cannot_be_smaller_is_kept_as_it_is() {
        let size = round(&noise(100_000, 256));
        assert!(size <= 100_000 + 20, "{size}");
        assert!(round(&vec![0; 100_000]) < 200);
    }

    #[test]
    fn codes_are_whole_and_never_too_long() {
        let mut freq = [0u32; 30];
        let (mut a, mut b) = (1u32, 1u32);
        for f in freq.iter_mut() {
            *f = a;
            (a, b) = (b, a.saturating_add(b));
        }
        for most in [7u8, 15] {
            let code = Codes::best(&freq, most);
            let full: u32 = code.lens.iter().map(|l| 1 << (most - l)).sum();
            assert_eq!(full, 1 << most);
            assert!(code.lens.iter().all(|l| (1..=most).contains(l)));
        }
    }
}
