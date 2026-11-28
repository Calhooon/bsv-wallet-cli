//! The data of the 64-byte witnesses (GHSA-jjhc-7hvh-c3hm, BRC-237): a
//! block of four leaves, the shape the public advisory describes as data
//! (two adjacent leaves' hashes read as a transaction of exactly 64 bytes,
//! under a path one level shorter than the tree), and the control, an
//! ordinary transaction as a leaf of the same kind of block under its
//! real path. Only `bsv_sdk` and `hex`, so a test target outside the crate
//! mounts this file by `#[path]`. Nothing here is a transaction of the
//! chain, and no block here is one: its leaves are chosen bytes.

use bsv_sdk::primitives::hash::sha256d;
use bsv_sdk::transaction::{Beef, MerklePath, MerklePathLeaf};

/// A transaction of exactly 64 bytes: version 1, one input (its outpoint
/// `aa..aa:0`, an empty unlocking script), one output of 1,000 satoshis
/// with a four-byte script (`OP_DROP OP_1 OP_NOP OP_NOP`, which a spend
/// pushing one item satisfies), lock time 0. Its two halves are the block's
/// two left leaves: a test block's nodes are any 32 bytes.
fn sixty_four_bytes() -> Vec<u8> {
    let mut raw = 1u32.to_le_bytes().to_vec();
    raw.push(1);
    raw.extend_from_slice(&[0xaa; 32]);
    raw.extend_from_slice(&0u32.to_le_bytes());
    raw.push(0);
    raw.extend_from_slice(&0xffff_ffffu32.to_le_bytes());
    raw.push(1);
    raw.extend_from_slice(&1_000u64.to_le_bytes());
    raw.extend_from_slice(&[4, 0x75, 0x51, 0x61, 0x61]);
    raw.extend_from_slice(&0u32.to_le_bytes());
    raw
}

/// A hash as a txid or a root is displayed.
fn shown(hash: &[u8; 32]) -> String {
    let mut bytes = *hash;
    bytes.reverse();
    hex::encode(bytes)
}

/// The parent of two nodes.
fn parent(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    sha256d(&[&left[..], &right[..]].concat())
}

/// A subject with a path under a root: what a test plants.
#[derive(Debug, Clone)]
pub struct Planted {
    /// The subject's bytes.
    pub raw: Vec<u8>,
    /// Their double SHA-256, as displayed.
    pub txid: String,
    /// The path offered for the subject.
    pub path: MerklePath,
    /// The root the path computes: the block's own root.
    pub root: String,
}

impl Planted {
    /// The Atomic BEEF of the subject as a proven entry under its path.
    pub fn atomic_beef(&self) -> Vec<u8> {
        self.beef().to_binary_atomic(&self.txid).expect("atomic")
    }

    /// The BEEF holding the subject as a proven entry under its path.
    pub fn beef(&self) -> Beef {
        let mut beef = Beef::new();
        let bump = beef.merge_bump(self.path.clone());
        beef.merge_raw_tx(self.raw.clone(), Some(bump))
            .expect("the subject parses");
        beef
    }

    /// The BEEF holding the subject under a BUMP index that names `path`,
    /// a BUMP which need not carry the subject at all.
    pub fn beef_under(&self, path: &MerklePath) -> Beef {
        let mut beef = Beef::new();
        let bump = beef.merge_bump(path.clone());
        beef.merge_raw_tx(self.raw.clone(), Some(bump))
            .expect("the subject parses");
        beef
    }

    /// The Atomic BEEF of [`Self::beef_under`]'s bytes, written by hand:
    /// the Atomic header and the subject's txid before the BEEF as it is,
    /// its BUMP index kept (the library's own atomic writer drops an index
    /// whose BUMP does not carry its entry).
    pub fn atomic_under(&self, path: &MerklePath) -> Vec<u8> {
        let mut txid = hex::decode(&self.txid).expect("a txid");
        txid.reverse();
        let mut bytes = vec![0x01, 0x01, 0x01, 0x01];
        bytes.extend_from_slice(&txid);
        bytes.extend(self.beef_under(path).to_binary().expect("a BEEF"));
        bytes
    }

    /// The path's binary form, as the wallet's store keeps one.
    pub fn path_bytes(&self) -> Vec<u8> {
        self.path.to_binary().expect("a path")
    }
}

/// The two right leaves of every block here.
fn right_pair() -> ([u8; 32], [u8; 32]) {
    (sha256d(b"proof-64 leaf 2"), sha256d(b"proof-64 leaf 3"))
}

/// The advisory's shape at `height`: the 64 bytes are the block's two left
/// leaves' hashes, their "txid" is the left inner node, and the path is the
/// one level from that node to the root of a block two levels deep.
pub fn sixty_four(height: u32) -> Planted {
    let raw = sixty_four_bytes();
    assert_eq!(raw.len(), 64);
    let left: [u8; 32] = raw[..32].try_into().expect("32 bytes");
    let right: [u8; 32] = raw[32..].try_into().expect("32 bytes");
    let node = parent(&left, &right);
    let (two, three) = right_pair();
    let sibling = parent(&two, &three);
    let root = shown(&parent(&node, &sibling));
    let txid = shown(&node);
    let path = MerklePath::new(
        height,
        vec![vec![
            MerklePathLeaf::new_txid(0, txid.clone()),
            MerklePathLeaf::new(1, shown(&sibling)),
        ]],
    )
    .expect("a path of one level");
    assert_eq!(path.compute_root(Some(&txid)).expect("a root"), root);
    Planted {
        raw,
        txid,
        path,
        root,
    }
}

/// The control: `raw`, an ordinary transaction, as the leftmost leaf of a
/// block of four at `height`, under its real path of two levels.
pub fn ordinary(raw: Vec<u8>, height: u32) -> Planted {
    assert_ne!(raw.len(), 64, "the control is not 64 bytes");
    let leaf = sha256d(&raw);
    let beside = sha256d(b"proof-64 leaf 1");
    let (two, three) = right_pair();
    let sibling = parent(&two, &three);
    let root = shown(&parent(&parent(&leaf, &beside), &sibling));
    let txid = shown(&leaf);
    let path = MerklePath::new(
        height,
        vec![
            vec![
                MerklePathLeaf::new_txid(0, txid.clone()),
                MerklePathLeaf::new(1, shown(&beside)),
            ],
            vec![MerklePathLeaf::new(1, shown(&sibling))],
        ],
    )
    .expect("a path of two levels");
    assert_eq!(path.compute_root(Some(&txid)).expect("a root"), root);
    Planted {
        raw,
        txid,
        path,
        root,
    }
}
