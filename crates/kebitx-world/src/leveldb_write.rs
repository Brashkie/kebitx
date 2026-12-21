//! Writing a LevelDB database, the one Bedrock keeps a world in, with kebitx's own code.
//!
//! Only a new database is written, into a folder that is empty: never one that exists. Its
//! keys are written sorted into tables, each of blocks with an index, all on one level so that
//! none of them overlaps another, and a manifest that lists them. The format is LevelDB's, with
//! its CRC-32C checksums, and its blocks are compressed as Bedrock's own are: raw DEFLATE.
//! What is written is read back by [`crate::leveldb`] in the tests.

use crate::leveldb::masked_crc;
use kebitx_core::codec::{deflate_into, swift, Effort};
use kebitx_core::par::{par_map, threads};
use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;

/// Before they are compressed: a block of a table, of the size Bedrock's are, and a table.
const BLOCK_SIZE: usize = 160 << 10;
const TABLE_SIZE: usize = 4 << 20;
/// How a block says that it is raw DEFLATE, in Bedrock's LevelDB.
const RAW_DEFLATE: u8 = 4;
const TABLE_MAGIC: u64 = 0xdb47_7524_8b80_fb57;
const FOOTER: usize = 48;
const LOG_BLOCK: usize = 32768;
const LOG_HEADER: usize = 7;
/// The level the tables go on: above the first, whose tables may overlap.
const LEVEL: u64 = 1;
/// A value, as LevelDB marks it after its key.
const PUT: u64 = 1;
/// How the manifest names the order of keys: bytes, as Bedrock's do.
const COMPARATOR: &[u8] = b"leveldb.BytewiseComparator";

pub(crate) fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 128 {
        out.push((v & 127) as u8 | 128);
        v >>= 7;
    }
    out.push(v as u8);
}

/// What goes under a key. A whole world waits in memory to be sorted: most of it waits packed.
#[derive(Debug, Clone)]
pub enum Value {
    Whole(Vec<u8>),
    /// As [`swift`] packs it, and how long it is without it.
    Packed(Box<[u8]>, usize),
}

impl Value {
    pub fn pack(bytes: Vec<u8>) -> Self {
        let packed = swift::pack(&bytes);
        if packed.len() < bytes.len() {
            Value::Packed(packed.into_boxed_slice(), bytes.len())
        } else {
            Value::Whole(bytes)
        }
    }
    fn len(&self) -> usize {
        match self {
            Value::Whole(bytes) => bytes.len(),
            Value::Packed(_, size) => *size,
        }
    }
    fn bytes(&self) -> std::io::Result<Cow<'_, [u8]>> {
        Ok(match self {
            Value::Whole(bytes) => Cow::Borrowed(bytes),
            Value::Packed(packed, size) => Cow::Owned(
                swift::unpack(packed, *size)
                    .ok_or_else(|| std::io::Error::other("what waited came back damaged"))?,
            ),
        })
    }
}

impl From<Vec<u8>> for Value {
    fn from(bytes: Vec<u8>) -> Self {
        Value::Whole(bytes)
    }
}

/// Records as a log file: in 32 KB blocks, each record whole or in pieces.
pub(crate) fn log_file(records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for record in records {
        let mut left: &[u8] = record;
        let mut first = true;
        loop {
            let room = LOG_BLOCK - out.len() % LOG_BLOCK;
            if room < LOG_HEADER {
                out.resize(out.len() + room, 0);
                continue;
            }
            let take = left.len().min(room - LOG_HEADER);
            let last = take == left.len();
            let kind: u8 = match (first, last) {
                (true, true) => 1,
                (true, false) => 2,
                (false, false) => 3,
                (false, true) => 4,
            };
            let (data, rest) = left.split_at(take);
            out.extend_from_slice(&masked_crc(&[&[kind], data]).to_le_bytes());
            out.extend_from_slice(&(take as u16).to_le_bytes());
            out.push(kind);
            out.extend_from_slice(data);
            left = rest;
            first = false;
            if last {
                break;
            }
        }
    }
    out
}

/// One block of sorted entries, with prefix compression and one restart point.
fn block_bytes(entries: &[(Vec<u8>, &[u8])]) -> Vec<u8> {
    let mut block = Vec::new();
    let mut last: &[u8] = &[];
    for (key, value) in entries {
        let shared = key.iter().zip(last).take_while(|(a, b)| a == b).count();
        put_varint(&mut block, shared as u64);
        put_varint(&mut block, (key.len() - shared) as u64);
        put_varint(&mut block, value.len() as u64);
        block.extend_from_slice(&key[shared..]);
        block.extend_from_slice(value);
        last = key;
    }
    block.extend_from_slice(&0u32.to_le_bytes());
    block.extend_from_slice(&1u32.to_le_bytes());
    block
}

/// A block, compressed unless that makes it longer, with its trailer: where it starts and how long
/// it is.
fn add_block(file: &mut Vec<u8>, body: &[u8]) -> (u64, u64) {
    let offset = file.len();
    deflate_into(body, Effort::FAST, file);
    let mut how = RAW_DEFLATE;
    if file.len() - offset >= body.len() {
        file.truncate(offset);
        file.extend_from_slice(body);
        how = 0;
    }
    let length = file.len() - offset;
    let sum = masked_crc(&[&file[offset..], &[how]]);
    file.push(how);
    file.extend_from_slice(&sum.to_le_bytes());
    (offset as u64, length as u64)
}

/// A key as a table keeps it: with its sequence number and that it is a value.
fn internal_key(key: &[u8], sequence: u64) -> Vec<u8> {
    let mut k = key.to_vec();
    k.extend_from_slice(&((sequence << 8) | PUT).to_le_bytes());
    k
}

/// A whole table of sorted keys: its data blocks, an empty metaindex, its index and footer.
fn table_file(entries: &[(&[u8], Cow<[u8]>)], sequence: u64) -> Vec<u8> {
    let mut file = Vec::new();
    let mut index: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let mut block: Vec<(Vec<u8>, &[u8])> = Vec::new();
    let mut size = 0;
    let mut flush = |block: &mut Vec<(Vec<u8>, &[u8])>, file: &mut Vec<u8>| {
        let Some((last, _)) = block.last() else {
            return;
        };
        let last = last.clone();
        let (offset, length) = add_block(file, &block_bytes(block));
        let mut handle = Vec::new();
        put_varint(&mut handle, offset);
        put_varint(&mut handle, length);
        index.push((last, handle));
        block.clear();
    };
    for (key, value) in entries {
        block.push((internal_key(key, sequence), value));
        size += key.len() + value.len();
        if size >= BLOCK_SIZE {
            flush(&mut block, &mut file);
            size = 0;
        }
    }
    flush(&mut block, &mut file);
    let (meta_offset, meta_size) = add_block(&mut file, &block_bytes(&[]));
    let index: Vec<(Vec<u8>, &[u8])> = index
        .iter()
        .map(|(k, h)| (k.clone(), h.as_slice()))
        .collect();
    let (index_offset, index_size) = add_block(&mut file, &block_bytes(&index));
    let mut footer = Vec::new();
    put_varint(&mut footer, meta_offset);
    put_varint(&mut footer, meta_size);
    put_varint(&mut footer, index_offset);
    put_varint(&mut footer, index_size);
    footer.resize(FOOTER - 8, 0);
    footer.extend_from_slice(&TABLE_MAGIC.to_le_bytes());
    file.extend_from_slice(&footer);
    file
}

/// Writes a database of these keys into `dir`, which must not exist yet: sorted tables on one
/// level, a manifest that lists them, and the file that names the manifest.
pub fn write_db(dir: &Path, mut entries: Vec<(Vec<u8>, Value)>) -> std::io::Result<()> {
    if dir.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "a database is only written where there is none",
        ));
    }
    std::fs::create_dir_all(dir)?;
    // some on each core, and then all: of parts in order already, the sort only puts them together
    let some = entries.len().div_ceil(threads()).max(1);
    std::thread::scope(|s| {
        for part in entries.chunks_mut(some) {
            s.spawn(|| part.sort_by(|a, b| a.0.cmp(&b.0)));
        }
    });
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries.dedup_by(|a, b| a.0 == b.0);
    let sequence = 1;
    let mut edit = Vec::new();
    put_varint(&mut edit, 1);
    put_varint(&mut edit, COMPARATOR.len() as u64);
    edit.extend_from_slice(COMPARATOR);
    // what goes in each table, which each core then writes on its own
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut start = 0;
    while start < entries.len() {
        let mut end = start;
        let mut size = 0;
        while end < entries.len() && (size < TABLE_SIZE || end == start) {
            size += entries[end].0.len() + entries[end].1.len();
            end += 1;
        }
        ranges.push(start..end);
        start = end;
    }
    // file numbers: the manifest is 1, the tables from 3, and the log the game opens after
    let first = 3u64;
    let tables: Vec<(u64, Range<usize>)> = (first..).zip(ranges).collect();
    let sizes = par_map(&tables, |(number, range)| {
        let part: Vec<(&[u8], Cow<[u8]>)> = entries[range.clone()]
            .iter()
            .map(|(k, v)| Ok((k.as_slice(), v.bytes()?)))
            .collect::<std::io::Result<_>>()?;
        let bytes = table_file(&part, sequence);
        std::fs::write(dir.join(format!("{number:06}.ldb")), &bytes)?;
        Ok::<usize, std::io::Error>(bytes.len())
    });
    for ((number, range), size) in tables.iter().zip(sizes) {
        let smallest = internal_key(&entries[range.start].0, sequence);
        let largest = internal_key(&entries[range.end - 1].0, sequence);
        put_varint(&mut edit, 7);
        put_varint(&mut edit, LEVEL);
        put_varint(&mut edit, *number);
        put_varint(&mut edit, size? as u64);
        put_varint(&mut edit, smallest.len() as u64);
        edit.extend_from_slice(&smallest);
        put_varint(&mut edit, largest.len() as u64);
        edit.extend_from_slice(&largest);
    }
    // hundreds of thousands of small things to give back: nobody has to wait for it
    std::thread::spawn(move || drop(entries));
    let number = first + tables.len() as u64;
    let log_number = number;
    // an empty log, as a closed database has
    std::fs::write(dir.join(format!("{log_number:06}.log")), [])?;
    put_varint(&mut edit, 2);
    put_varint(&mut edit, log_number);
    put_varint(&mut edit, 3);
    put_varint(&mut edit, log_number + 1);
    put_varint(&mut edit, 4);
    put_varint(&mut edit, sequence);
    std::fs::write(dir.join("MANIFEST-000001"), log_file(&[edit]))?;
    std::fs::write(dir.join("CURRENT"), "MANIFEST-000001\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::leveldb::Db;
    use std::collections::BTreeMap;

    fn read_all(dir: &Path) -> (BTreeMap<Vec<u8>, Vec<u8>>, usize) {
        let mut db = Db::open(dir).unwrap();
        let mut out = BTreeMap::new();
        db.for_each(
            &mut |k, v| {
                out.insert(k.to_vec(), v.to_vec());
            },
            &mut |_, _| true,
        );
        let damage = db.damage.tables + db.damage.blocks + db.damage.missing_tables;
        (out, damage)
    }

    #[test]
    fn what_is_written_reads_back_the_same() {
        let dir = std::env::temp_dir().join(format!("kebitx-ldbw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // enough to fill many blocks and more than one table, keys sharing their starts
        let mut entries = Vec::new();
        let mut seed = 7u32;
        for i in 0..14000u32 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let mut key = b"chunk".to_vec();
            key.extend_from_slice(&i.to_be_bytes());
            let value: Vec<u8> = (0..(seed % 900) as usize)
                .map(|j| (j as u8) ^ (seed as u8))
                .collect();
            entries.push((key, value));
        }
        entries.push((b"~local_player".to_vec(), b"me".to_vec()));
        entries.push((Vec::new(), b"an empty key".to_vec()));
        // some wait packed and some as they are: what is read is the same
        let given = entries.iter().enumerate().map(|(i, (k, v))| {
            let value = if i % 2 == 0 {
                v.clone().into()
            } else {
                Value::pack(v.clone())
            };
            (k.clone(), value)
        });
        write_db(&dir, given.collect()).unwrap();
        let tables = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "ldb"))
            .count();
        let (back, damage) = read_all(&dir);
        // and never where something is
        assert!(write_db(&dir, Vec::new()).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(tables > 1, "{tables} tables");
        assert_eq!(damage, 0);
        let expected: BTreeMap<Vec<u8>, Vec<u8>> = entries.into_iter().collect();
        assert_eq!(back, expected);
    }

    #[test]
    fn an_empty_database_is_one_too() {
        let dir = std::env::temp_dir().join(format!("kebitx-ldbw-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write_db(&dir, Vec::new()).unwrap();
        let (back, damage) = read_all(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(back.is_empty());
        assert_eq!(damage, 0);
    }
}
