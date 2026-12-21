//! What has been read, by its very bytes, for every core: the entries of palettes, which a world has
//! some thousands of and says again in millions of places. Kept by each thread, they were read
//! again by each new one, and a world is read by hundreds. In pieces, each with its own lock, so
//! that cores seldom wait for each other.

use kebitx_core::hash::{quick, QuickMap};
use std::hash::BuildHasherDefault;
use std::sync::{PoisonError, RwLock};

const PIECES: usize = 16;

/// Bytes, and what they were read as.
pub(crate) struct Kept<V> {
    pieces: [RwLock<QuickMap<Box<[u8]>, V>>; PIECES],
    /// Past this, a piece starts again: more than a world has.
    most: usize,
}

impl<V: Clone> Kept<V> {
    pub(crate) const fn new(most: usize) -> Self {
        Kept {
            pieces: [const { RwLock::new(QuickMap::with_hasher(BuildHasherDefault::new())) };
                PIECES],
            most: most / PIECES,
        }
    }

    fn piece(&self, bytes: &[u8]) -> &RwLock<QuickMap<Box<[u8]>, V>> {
        &self.pieces[(quick(bytes) >> 60) as usize % PIECES]
    }

    pub(crate) fn get(&self, bytes: &[u8]) -> Option<V> {
        let piece = self.piece(bytes).read();
        piece
            .unwrap_or_else(PoisonError::into_inner)
            .get(bytes)
            .cloned()
    }

    pub(crate) fn put(&self, bytes: &[u8], value: V) {
        let mut piece = self
            .piece(bytes)
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if piece.len() >= self.most {
            piece.clear();
        }
        piece.insert(bytes.into(), value);
    }
}
