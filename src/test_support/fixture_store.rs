//! Fixture transactions by txid, for the fixtures that store a
//! transaction's bytes, so a stored path is bound to a subject whose bytes
//! hash to its txid (`proof_length::read_subject`). Only `std`, so a test
//! target outside the crate mounts this file by `#[path]`.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// The fixture transactions made so far, by txid.
pub struct Fixtures(Mutex<Option<HashMap<String, Vec<u8>>>>);

impl Fixtures {
    /// None made yet.
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// Keep `raw` as the bytes of `txid`.
    pub fn keep(&self, txid: &str, raw: Vec<u8>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(HashMap::new)
            .insert(txid.to_ascii_lowercase(), raw);
    }

    /// The bytes kept for `txid`, else the four bytes the fixtures stored
    /// before, which hash to no txid.
    pub fn raw_of(&self, txid: &str) -> Vec<u8> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|fixtures| fixtures.get(&txid.to_ascii_lowercase()).cloned())
            .unwrap_or_else(|| vec![1, 0, 0, 0])
    }
}
