//! JPEG decoder for what the game writes: the pictures of worlds (`world_icon.jpeg`) and some
//! packs' textures. Baseline, 8 bits, grey or YCbCr, any subsampling, restart markers.
//! Progressive files say so and are not read.
//!
//! Hostile input is an error, never a panic: sizes are limited and every index checked.

use super::png::Rgba;

const MOST_SIDE: usize = 8192;
const MOST_PIXELS: usize = 32 << 20;

/// Where each coefficient of a block goes, in the order they are written.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// A Huffman table: for each length, the first code, how many, and where their values are.
#[derive(Clone, Default)]
struct Huffman {
    counts: [u16; 17],
    values: Vec<u8>,
}

struct Part {
    id: u8,
    /// How many blocks it has in a unit, across and down.
    across: usize,
    down: usize,
    quant: usize,
    dc: usize,
    ac: usize,
    /// The last DC value: the next says its difference.
    last: i32,
    wide: usize,
    pixels: Vec<u8>,
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    hold: u32,
    count: u32,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<u32, String> {
        if self.count == 0 {
            let byte = *self.data.get(self.at).ok_or("the picture is cut short")?;
            self.at += 1;
            if byte == 0xff {
                match self.data.get(self.at) {
                    Some(0) => self.at += 1,
                    // a marker: what is left of the scan is 0
                    _ => {
                        self.at -= 1;
                        self.hold = 0;
                        self.count = 8;
                        self.count -= 1;
                        return Ok(0);
                    }
                }
            }
            self.hold = u32::from(byte);
            self.count = 8;
        }
        self.count -= 1;
        Ok(self.hold >> self.count & 1)
    }

    fn bits(&mut self, n: u8) -> Result<i32, String> {
        let mut out = 0;
        for _ in 0..n {
            out = out << 1 | self.bit()? as i32;
        }
        Ok(out)
    }

    /// A number of `n` bits whose first says its sign.
    fn signed(&mut self, n: u8) -> Result<i32, String> {
        if n == 0 {
            return Ok(0);
        }
        let v = self.bits(n)?;
        Ok(if v < 1 << (n - 1) {
            v - (1 << n) + 1
        } else {
            v
        })
    }

    fn symbol(&mut self, table: &Huffman) -> Result<u8, String> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for n in 1..=16 {
            code |= self.bit()? as i32;
            let count = i32::from(table.counts[n]);
            if code - first < count {
                let i = usize::try_from(index + code - first).unwrap_or(usize::MAX);
                return table.values.get(i).copied().ok_or("a bad code".into());
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("a bad code".into())
    }
}

/// A block of 8 by 8, from its coefficients to its pixels.
fn pixels_of(block: &[f32; 64], basis: &[[f32; 8]; 8], out: &mut [u8; 64]) {
    let mut rows = [0f32; 64];
    for y in 0..8 {
        for x in 0..8 {
            rows[y * 8 + x] = (0..8).map(|u| block[y * 8 + u] * basis[x][u]).sum();
        }
    }
    for y in 0..8 {
        for x in 0..8 {
            let v: f32 = (0..8).map(|u| rows[u * 8 + x] * basis[y][u]).sum();
            out[y * 8 + x] = (v / 4.0 + 128.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

pub fn decode(data: &[u8]) -> Result<Rgba, String> {
    if !data.starts_with(&[0xff, 0xd8]) {
        return Err("not a JPEG".into());
    }
    let mut basis = [[0f32; 8]; 8];
    for (x, row) in basis.iter_mut().enumerate() {
        for (u, v) in row.iter_mut().enumerate() {
            let angle = (2 * x + 1) as f32 * u as f32 * std::f32::consts::PI / 16.0;
            *v = angle.cos()
                * if u == 0 {
                    std::f32::consts::FRAC_1_SQRT_2
                } else {
                    1.0
                };
        }
    }
    let mut quants = vec![[1f32; 64]; 4];
    let mut tables = vec![Huffman::default(); 8];
    let mut parts: Vec<Part> = Vec::new();
    let (mut wide, mut tall, mut restart) = (0usize, 0usize, 0usize);
    let mut at = 2;
    loop {
        while data.get(at) == Some(&0xff) && data.get(at + 1) == Some(&0xff) {
            at += 1;
        }
        let (Some(0xff), Some(&marker)) = (data.get(at), data.get(at + 1)) else {
            return Err("the picture is cut short".into());
        };
        let size = match (data.get(at + 2), data.get(at + 3)) {
            (Some(a), Some(b)) => usize::from(*a) << 8 | usize::from(*b),
            _ => return Err("the picture is cut short".into()),
        };
        let body = data.get(at + 4..at + 2 + size.max(2));
        let body = body.ok_or("the picture is cut short")?;
        at += 2 + size.max(2);
        match marker {
            0xdb => quantities(body, &mut quants)?,
            0xc4 => codes(body, &mut tables)?,
            0xdd if body.len() >= 2 => restart = usize::from(body[0]) << 8 | usize::from(body[1]),
            0xc0 | 0xc1 => {
                if body.len() < 6 || body[0] != 8 || !parts.is_empty() {
                    return Err("JPEG kind not supported".into());
                }
                tall = usize::from(body[1]) << 8 | usize::from(body[2]);
                wide = usize::from(body[3]) << 8 | usize::from(body[4]);
                let fine = (1..=MOST_SIDE).contains(&wide) && (1..=MOST_SIDE).contains(&tall);
                if !fine || wide * tall > MOST_PIXELS {
                    return Err("image size out of range".into());
                }
                for p in body[6..]
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .take(usize::from(body[5]))
                {
                    let (across, down) = (usize::from(p[1] >> 4), usize::from(p[1] & 15));
                    if !(1..=4).contains(&across) || !(1..=4).contains(&down) || p[2] > 3 {
                        return Err("bad JPEG header".into());
                    }
                    parts.push(Part {
                        id: p[0],
                        across,
                        down,
                        quant: usize::from(p[2]),
                        dc: 0,
                        ac: 4,
                        last: 0,
                        wide: 0,
                        pixels: Vec::new(),
                    });
                }
                if parts.len() != 1 && parts.len() != 3 {
                    return Err("JPEG kind not supported".into());
                }
            }
            0xc2 | 0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                return Err("progressive JPEG not supported".into())
            }
            0xda => {
                let count = usize::from(*body.first().ok_or("bad JPEG scan")?);
                if count != parts.len() || parts.is_empty() || body.len() < 1 + count * 2 {
                    return Err("JPEG kind not supported".into());
                }
                for p in body[1..].as_chunks::<2>().0.iter().take(count) {
                    let (dc, ac) = (usize::from(p[1] >> 4), usize::from(p[1] & 15));
                    let part = parts.iter_mut().find(|q| q.id == p[0]);
                    let part = part.filter(|_| dc < 4 && ac < 4).ok_or("bad JPEG scan")?;
                    (part.dc, part.ac) = (dc, 4 + ac);
                }
                scan(
                    &data[at..],
                    &mut parts,
                    (wide, tall),
                    restart,
                    &quants,
                    &tables,
                    &basis,
                )?;
                return Ok(colours(&parts, wide, tall));
            }
            0xd9 => return Err("a JPEG with no picture".into()),
            _ => {}
        }
    }
}

fn quantities(mut body: &[u8], quants: &mut [[f32; 64]]) -> Result<(), String> {
    while let Some((&first, rest)) = body.split_first() {
        let (two, i) = (usize::from(first >> 4 != 0) + 1, usize::from(first & 15));
        let (Some(values), Some(to)) = (rest.get(..64 * two), quants.get_mut(i)) else {
            return Err("bad JPEG table".into());
        };
        for (k, v) in values.chunks_exact(two).enumerate() {
            let v = v.iter().fold(0u16, |n, b| n << 8 | u16::from(*b));
            to[ZIGZAG[k]] = f32::from(v);
        }
        body = &rest[64 * two..];
    }
    Ok(())
}

fn codes(mut body: &[u8], tables: &mut [Huffman]) -> Result<(), String> {
    while let Some((&first, rest)) = body.split_first() {
        let i = usize::from(first >> 4 & 1) * 4 + usize::from(first & 3);
        let counts = rest.get(..16).ok_or("bad JPEG table")?;
        let total: usize = counts.iter().map(|c| usize::from(*c)).sum();
        let values = rest.get(16..16 + total).ok_or("bad JPEG table")?;
        let table = &mut tables[i];
        for (n, c) in counts.iter().enumerate() {
            table.counts[n + 1] = u16::from(*c);
        }
        table.values = values.to_vec();
        body = &rest[16 + total..];
    }
    Ok(())
}

/// The blocks of every part, unit by unit.
fn scan(
    data: &[u8],
    parts: &mut [Part],
    (wide, tall): (usize, usize),
    restart: usize,
    quants: &[[f32; 64]],
    tables: &[Huffman],
    basis: &[[f32; 8]; 8],
) -> Result<(), String> {
    if let [one] = parts {
        // alone, its blocks come one by one
        (one.across, one.down) = (1, 1);
    }
    let most_across = parts.iter().map(|p| p.across).max().unwrap_or(1);
    let most_down = parts.iter().map(|p| p.down).max().unwrap_or(1);
    let (units_x, units_y) = (wide.div_ceil(8 * most_across), tall.div_ceil(8 * most_down));
    for p in parts.iter_mut() {
        p.wide = units_x * p.across * 8;
        p.pixels = vec![0; p.wide * units_y * p.down * 8];
    }
    let mut bits = Bits {
        data,
        at: 0,
        hold: 0,
        count: 0,
    };
    for unit in 0..units_x * units_y {
        if restart > 0 && unit > 0 && unit % restart == 0 {
            // what is after the next marker begins again
            bits.count = 0;
            while !matches!(
                bits.data.get(bits.at..bits.at + 2),
                Some([0xff, 0xd0..=0xd7]) | None
            ) {
                bits.at += 1;
            }
            bits.at += 2;
            parts.iter_mut().for_each(|p| p.last = 0);
        }
        for p in parts.iter_mut() {
            for b in 0..p.across * p.down {
                let mut block = [0f32; 64];
                let quant = &quants[p.quant];
                let n = bits.symbol(&tables[p.dc])?;
                if n > 11 {
                    return Err("a bad code".into());
                }
                p.last = p.last.wrapping_add(bits.signed(n)?);
                block[0] = p.last as f32 * quant[0];
                let mut k = 1;
                while k < 64 {
                    let both = bits.symbol(&tables[p.ac])?;
                    let (zeros, n) = (usize::from(both >> 4), both & 15);
                    if n == 0 {
                        if zeros < 15 {
                            break;
                        }
                        k += 16;
                        continue;
                    }
                    k += zeros;
                    let place = *ZIGZAG.get(k).ok_or("a bad code")?;
                    block[place] = bits.signed(n)? as f32 * quant[place];
                    k += 1;
                }
                let mut out = [0; 64];
                pixels_of(&block, basis, &mut out);
                let x = (unit % units_x * p.across + b % p.across) * 8;
                let y = (unit / units_x * p.down + b / p.across) * 8;
                for (row, line) in out.as_chunks::<8>().0.iter().enumerate() {
                    let from = (y + row) * p.wide + x;
                    p.pixels[from..from + 8].copy_from_slice(line);
                }
            }
        }
    }
    Ok(())
}

fn colours(parts: &[Part], wide: usize, tall: usize) -> Rgba {
    let most_across = parts.iter().map(|p| p.across).max().unwrap_or(1);
    let most_down = parts.iter().map(|p| p.down).max().unwrap_or(1);
    let at = |p: &Part, x: usize, y: usize| {
        let (x, y) = (x * p.across / most_across, y * p.down / most_down);
        f32::from(p.pixels[y * p.wide + x])
    };
    let mut out = Rgba::new(wide as u32, tall as u32);
    for (i, pixel) in out.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i % wide, i / wide);
        let light = at(&parts[0], x, y);
        let (cb, cr) = match parts {
            [_, b, r] => (at(b, x, y) - 128.0, at(r, x, y) - 128.0),
            _ => (0.0, 0.0),
        };
        let rgb = [
            light + 1.402 * cr,
            light - 0.344_136 * cb - 0.714_136 * cr,
            light + 1.772 * cb,
        ];
        for (to, v) in pixel.iter_mut().zip(rgb) {
            *to = v.round().clamp(0.0, 255.0) as u8;
        }
        pixel[3] = 255;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One grey block: its DC says how light, and nothing else is written.
    fn grey(dc_bits: &[u8]) -> Vec<u8> {
        let mut b = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
        b.extend([8; 64]);
        b.extend([0xff, 0xc0, 0, 11, 8, 0, 4, 0, 4, 1, 1, 0x11, 0]);
        // DC: the code 0 is a number of 4 bits; AC: the code 0 is the end
        for class in [0x00, 0x10] {
            b.extend([0xff, 0xc4, 0, 20, class, 1]);
            b.extend([0; 15]);
            b.push(if class == 0 { 4 } else { 0 });
        }
        b.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0]);
        b.extend(dc_bits);
        b.extend([0xff, 0xd9]);
        b
    }

    #[test]
    fn a_block_of_one_colour_is_read() {
        // 0, then 1010 (10), then 0: 10 times 8, over 8, is 10 lighter than the middle
        let p = decode(&grey(&[0b0101_0011])).unwrap();
        assert_eq!((p.width, p.height), (4, 4));
        assert!(
            p.pixels.chunks(4).all(|c| c == [138, 138, 138, 255]),
            "{:?}",
            &p.pixels[..8]
        );
    }

    #[test]
    fn what_is_broken_is_an_error() {
        let whole = grey(&[0b0101_0011]);
        for n in 0..whole.len() - 4 {
            assert!(decode(&whole[..n]).is_err(), "{n}");
        }
        for i in 2..whole.len() {
            for v in [0, 1, 0x7f, 0xff] {
                let mut bad = whole.clone();
                bad[i] = v;
                let _ = decode(&bad);
            }
        }
    }
}
