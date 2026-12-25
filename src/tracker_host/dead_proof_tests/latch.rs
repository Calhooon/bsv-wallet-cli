//! The latch as this host's machine has it today: a `conflicted` word is
//! never rechecked. A node's verdict, and a competitor's proof whose block
//! has since left the active chain, both leave `conflicted` standing under
//! a reorg at its competitor's height and a recheck (the host's own
//! parameters, `TickOptions::params`); a stored `conflicted` row keeping
//! a reorg stays as stored through the host's pass (#660).

use super::super::tests::{header_with_hash, reorg_at_900};
use super::*;
use crate::test_support::{p2pkh, raw_tx, txid_of};
use bsv_wallet_toolbox::services::BlockHeader;
use std::collections::BTreeMap;

/// A header snapshot of `headers`, its tip at 1000.
fn snapshot(headers: &[(Height, BlockHeader)]) -> HeaderSnapshot {
    HeaderSnapshot {
        tip: Ok((1_000, header_with_hash(1_000, &fixture_txid(0xaa), 0).hash)),
        headers: headers
            .iter()
            .map(|(height, h)| (*height, header_of(&h.to_binary())))
            .collect::<BTreeMap<_, _>>(),
    }
}

/// The reorg at 900 that took the header carrying `root`.
fn reorg_taking(root: &str) -> ChainEvent {
    let gone = header_with_hash(900, root, 0).hash;
    decode_envelope(reorg_at_900(&gone, root).to_string().as_bytes()).unwrap()
}

/// That reorg, fed to `state` against the new branch (another root at
/// 900); the new branch.
fn reorged(state: &mut State, root: &str) -> HeaderSnapshot {
    let new = snapshot(&[(900, header(900, &fixture_txid(0xef), 0))]);
    let event = Input::Evidence(Evidence::Chain(reorg_taking(root)));
    assert_eq!(state.step(&opts().params(), &new, event), Ok(()));
    new
}

/// `state` under the reorg that took `root`'s header at 900 and then a
/// recheck, both against the new branch: the word is `want`, unmarked.
fn assert_latched(mut state: State, root: &str, want: &Word) {
    let new = reorged(&mut state, root);
    assert_eq!(state.word(), want);
    assert_eq!(
        state.step(&opts().params(), &new, Input::Evidence(Evidence::Recheck)),
        Ok(())
    );
    assert_eq!(state.word(), want);
    assert!(!state.suspect());
    assert_eq!(state.reask(), None);
}

/// A node's verdict, and a competitor's proof at 900 whose header a reorg
/// then took: each stays `conflicted`, naming its competitor, under the
/// reorg and a recheck.
#[test]
fn a_conflicted_word_stands_under_a_reorg_and_a_recheck() {
    let params = opts().params();
    let txid = fixture_txid(0xd1);
    // The competitor's own bytes: a proof with a stated length is no
    // measured one, and the tracker takes no competitor on it.
    let raw = raw_tx(&[(&fixture_txid(0xd2), 0)], &[(500, p2pkh([3; 20]))]);
    let competitor = txid_of(&raw);
    let want = Word::Conflicted {
        competitors: vec![competitor.clone()],
    };

    let mut verdict = State::new(txid.clone());
    let unread = HeaderSnapshot::unread();
    let _ = verdict.step(&params, &unread, Input::Host(HostAction::Build));
    let node = NodeVerdict::Conflicted {
        competitors: vec![competitor.clone()],
    };
    let _ = verdict.step(&params, &unread, Input::Evidence(Evidence::Verdict(node)));
    assert_eq!(verdict.word(), &want);
    assert_latched(verdict, &competitor, &want);

    let mut proven = State::new(txid);
    let old = snapshot(&[(900, header(900, &competitor, 0))]);
    let _ = proven.step(&params, &old, Input::Host(HostAction::Build));
    let path = MerklePath::from_hex(&path_of(&competitor, 900)).unwrap();
    let proof = Proof::new(&raw, path).unwrap();
    let carried = Input::Evidence(Evidence::Competitor(proof));
    assert_eq!(proven.step(&params, &old, carried), Ok(()));
    assert_eq!(proven.word(), &want);
    assert_latched(proven, &competitor, &want);
}

/// The control: the same reorg takes a `mined` word of the same block to
/// `stale`, so the events above are ones the machine reads.
#[test]
fn the_same_reorg_takes_a_mined_word_to_stale() {
    let params = opts().params();
    let txid = fixture_txid(0xd5);
    let old = snapshot(&[(900, header(900, &txid, 0))]);
    let mut state = State::new(txid.clone());
    let path = MerklePath::from_hex(&path_of(&txid, 900)).unwrap();
    let proof = Input::Evidence(Evidence::Proof(
        Proof::with_stated_len(txid.clone(), 191, path).unwrap(),
    ));
    assert_eq!(state.step(&params, &old, proof), Ok(()));
    assert_eq!(word_label(state.word()), "mined");
    reorged(&mut state, &txid);
    assert_eq!(word_label(state.word()), "stale");
}

/// A stored `conflicted` row keeping the reorg that took its competitor's
/// header at 900, under a pass whose header service answers another root
/// there: its word and every stored byte stand.
#[tokio::test]
async fn a_stored_conflicted_row_keeping_a_reorg_stands_through_a_pass() {
    let txid = fixture_txid(0xd3);
    let competitor = fixture_txid(0xd4);
    let (storage, _) = wallet_storage().await;
    ensure_tables(&storage).await.unwrap();
    let mut row = TrackedRow::new(&txid);
    row.built = true;
    row.chain
        .push(serde_json::to_string(&ChainEnvelope::new(reorg_taking(&competitor))).unwrap());
    row.verdict = Some(StoredVerdict::Conflicted {
        competitors: vec![competitor],
    });
    store_unread(&storage, &row).await;
    let before = stored_bytes(&storage, &txid).await;
    let services = services();
    services.set_header_for_height(header(900, &fixture_txid(0xef), 0));
    pass(&storage, &services, 100).await;
    assert_word(&storage, &txid, ("conflicted", None, None)).await;
    assert_eq!(stored_bytes(&storage, &txid).await, before);
}
