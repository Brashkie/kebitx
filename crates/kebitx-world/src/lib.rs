//! Minecraft worlds, read with kebitx's own code.
//!
//! `leveldb` reads the database Bedrock keeps a world in, `bedrock` says what is saved
//! there, and `java` does the same with Java's region files. Nothing here writes: a
//! world is read, never touched. Every byte of it is untrusted, so damage is counted
//! and reported, never a crash.
#![forbid(unsafe_code)]

pub mod bedrock;
pub mod biomes;
pub mod java;
mod kept;
pub mod leveldb;
pub mod leveldb_write;

use bedrock::World;
use std::path::Path;

/// Is there saved data here that `inspect` can read: a world of either edition?
pub fn can_read(dir: &Path) -> bool {
    java::is_world(dir) || dir.join("db").join("CURRENT").is_file()
}

/// What a world has saved, whichever edition it is. `step` is told how far along it
/// is, and false stops it: then `Ok(None)`. Reads, and never writes.
pub fn inspect(
    dir: &Path,
    step: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Option<World>, String> {
    if java::is_world(dir) {
        java::inspect(dir, step)
    } else {
        bedrock::inspect(dir, step)
    }
}
