//! Bytes packed for a while in memory, and never written to a file: what waits its turn in a
//! conversion. Four times as fast as DEFLATE to pack and to unpack, and a little larger.
//!
//! Matches of four bytes or more, found through one table with no chains, and lengths in whole bytes:
//! no code, no bits. Each step is a byte with how many bytes come as they are (its high half) and
//! how long the match after them is, less four (its low half), 15 of either going on in the bytes that
//! follow; then those bytes, and how far back the match is, in two. The last step has no match.

use super::deflate::same_bytes;

const HASH_BITS: u32 = 12;
const SHORTEST: usize = 4;
const FARTHEST: usize = u16::MAX as usize;
/// Every so many places with no match, one more is stepped over: what does not pack is soon passed.
const PATIENCE: u32 = 5;

fn four(data: &[u8], at: usize) -> Option<u32> {
    let b: &[u8; 4] = data.get(at..at + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(*b))
}

/// What is left of a length past the 15 its half of a byte holds.
fn put_length(out: &mut Vec<u8>, length: usize) {
    if let Some(mut left) = length.checked_sub(15) {
        while left >= 255 {
            out.push(255);
            left -= 255;
        }
        out.push(left as u8);
    }
}

fn step(out: &mut Vec<u8>, plain: &[u8], found: Option<(usize, usize)>) {
    let more = found.map_or(0, |(length, _)| length - SHORTEST);
    out.push((plain.len().min(15) << 4 | more.min(15)) as u8);
    put_length(out, plain.len());
    out.extend_from_slice(plain);
    if let Some((_, back)) = found {
        out.extend_from_slice(&(back as u16).to_le_bytes());
        put_length(out, more);
    }
}

/// `data`, packed.
pub fn pack(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2 + 16);
    // the last place with four bytes of each hash, and one more: 0 is none
    let mut seen = [0u32; 1 << HASH_BITS];
    let (mut at, mut from, mut missed) = (0, 0, 0u32);
    while let Some(here) = four(data, at) {
        let hash = (here.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize;
        let before = std::mem::replace(&mut seen[hash], at as u32 + 1) as usize;
        let back = (at + 1).wrapping_sub(before);
        if before == 0 || back > FARTHEST || four(data, before - 1) != Some(here) {
            at += 1 + (missed >> PATIENCE) as usize;
            missed += 1;
            continue;
        }
        let place = before - 1;
        let length = SHORTEST + same_bytes(&data[place + SHORTEST..], &data[at + SHORTEST..]);
        step(&mut out, &data[from..at], Some((length, back)));
        at += length;
        (from, missed) = (at, 0);
    }
    step(&mut out, &data[from..], None);
    out
}

/// What [`pack`] was given, `size` bytes of it; `None` if these are not its bytes.
pub fn unpack(packed: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(size);
    let mut at = 0;
    let length = |half: u8, at: &mut usize| {
        let mut length = usize::from(half);
        if half == 15 {
            loop {
                let more = *packed.get(*at)?;
                *at += 1;
                length += usize::from(more);
                if more < 255 {
                    break;
                }
            }
        }
        Some(length)
    };
    loop {
        let halves = *packed.get(at)?;
        at += 1;
        let plain = length(halves >> 4, &mut at)?;
        out.extend_from_slice(packed.get(at..at.checked_add(plain)?)?);
        at += plain;
        if at == packed.len() {
            return (out.len() == size).then_some(out);
        }
        let back: &[u8; 2] = packed.get(at..at + 2)?.try_into().ok()?;
        let back = usize::from(u16::from_le_bytes(*back));
        at += 2;
        let mut left = length(halves & 15, &mut at)? + SHORTEST;
        if back == 0 || back > out.len() || out.len() + left > size {
            return None;
        }
        // a match may reach into itself: what is there already, and then twice as much
        let start = out.len() - back;
        while left > 0 {
            let some = left.min(out.len() - start);
            out.extend_from_within(start..start + some);
            left -= some;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_comes_back() {
        let mut x = 3u32;
        let mut noise = |n: usize, values: u32| -> Vec<u8> {
            (0..n)
                .map(|_| {
                    x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    ((x >> 16) % values) as u8
                })
                .collect()
        };
        let mut inputs = vec![vec![], vec![1], vec![2; 4], vec![0; 200_000]];
        for n in [3, 14, 15, 16, 17, 269, 270, 271, 5_000, 90_000] {
            for values in [1, 2, 5, 256] {
                inputs.push(noise(n, values));
            }
        }
        // a match farther back than can be said
        let far = [noise(400, 256), vec![7; 70_000], noise(3, 256)].concat();
        inputs.push([far.clone(), far].concat());
        for input in &inputs {
            let packed = pack(input);
            assert!(
                unpack(&packed, input.len()).as_ref() == Some(input),
                "{}",
                input.len()
            );
        }
        assert!(pack(&inputs[3]).len() < 1_000);
    }

    #[test]
    fn what_is_damaged_is_none_or_another_and_never_a_panic() {
        let input: Vec<u8> = (0..3_000u32).map(|i| (i * i / 7 % 40) as u8).collect();
        let packed = pack(&input);
        for i in 0..packed.len() {
            assert_eq!(unpack(&packed[..i], input.len()), None);
            for flip in [1, 0x80, 0xff] {
                let mut bad = packed.clone();
                bad[i] ^= flip;
                let _ = unpack(&bad, input.len());
            }
        }
        assert_eq!(unpack(&packed, input.len() + 1), None);
        assert_eq!(unpack(&packed, input.len() - 1), None);
    }
}
