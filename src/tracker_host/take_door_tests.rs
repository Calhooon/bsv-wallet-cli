//! The crate's take door (`Params::doors`, bsv-tracker 0.9.0) through this
//! host: a transaction that was ended (`abandoned`) and is then taken by a
//! broadcaster or seen by a courier lives again, and its state is marked
//! `retaken`. This host keeps the doors off (`tests/arch_tracker_doors.rs`);
//! only these tests turn them on, so that the crate's door has run in one
//! real host.
//!
//! The end is fed by the test, where the wallet library will end the payment.
//! It is fed to a live state ([`Live`]) and not to the stored row, which
//! holds no end today: what a reload makes of an ended row is not judged
//! here. Every take comes in by the host's own road: the broadcast memory,
//! read by [`MemoryHints`], or a courier's sighting, both through
//! [`hear_takes`], the half of [`door`] that hears.
//!
//! A real store and no services at all, so nothing can be sent.

use bsv_wallet_toolbox::{BROADCAST_STATUS_ACCEPTED, BROADCAST_STATUS_SEEN};

use super::tests::{insert_tx, opts, wallet_storage, FixedClock};
use super::*;
use crate::test_support::fixture_txid;

const NOW: Timestamp = 1_800_000_000;
const COURIER: &str = "WhatsOnChain";

/// A tracked row and its state, held across the steps of a test as a pass
/// holds them.
pub(crate) struct Live {
    row: TrackedRow,
    params: Params,
    pub(crate) state: State,
}

impl Live {
    /// The stored row of `txid`, replayed under the parameters this host
    /// builds for itself: untouched, or with the doors turned on.
    pub(crate) async fn load(storage: &StorageSqlx, txid: &str, doors: bool) -> Self {
        let row = load_row(storage, txid).await.unwrap().expect("a row");
        let host = TickOptions::default().params();
        let params = if doors { host.with_doors(true) } else { host };
        let (state, fault) = row.replay(&params, &HeaderSnapshot::unread());
        assert_eq!(fault, None);
        Self { row, params, state }
    }

    /// Feed the host act that ends the transaction, and store the row.
    pub(crate) async fn end(&mut self, storage: &StorageSqlx, act: HostAction) {
        let headers = HeaderSnapshot::unread();
        let ended = self.state.step(&self.params, &headers, Input::Host(act));
        assert_eq!(ended, Ok(()));
        self.store(storage).await;
    }

    /// Hear what the store and `courier` say of it, as [`door`] does, and
    /// store the row. Whether anything was new.
    pub(crate) async fn hear(&mut self, storage: &StorageSqlx, courier: Option<&str>) -> bool {
        let (row, state) = (&mut self.row, &mut self.state);
        let heard = hear_takes(storage, &self.params, NOW, row, state, courier);
        let heard = heard.await.unwrap();
        self.store(storage).await;
        heard
    }

    /// Store the row, and take what is stored as what it was loaded as: the
    /// next store finds no other task's write.
    async fn store(&mut self, storage: &StorageSqlx) {
        let view = (&self.params, &HeaderSnapshot::unread());
        store_row(storage, &self.row, &self.state, NOW, view)
            .await
            .unwrap();
        let stored = load_row(storage, &self.row.txid).await.unwrap();
        self.row.loaded = stored.expect("the row just stored").loaded;
    }

    /// The word in the state and in the stored row, which must agree.
    pub(crate) async fn word(&self, storage: &StorageSqlx) -> &'static str {
        let word = word_label(self.state.word());
        let stored = stored_word(storage, &self.row.txid).await.unwrap();
        assert_eq!(stored.map(|(w, ..)| w).as_deref(), Some(word));
        word
    }
}

/// The takes the crate names: the hint's label, and the word it gives.
const TAKES: [(&str, &str); 3] = [
    ("accepted", "announced"),
    ("mempool_present", "announced"),
    ("seen", "seen"),
];

/// A payment of this wallet or one it received, out and unproven, with the
/// row [`door`] writes for it: `built`.
async fn built(storage: &StorageSqlx, user: i64, seed: u8, received: bool) -> String {
    let txid = fixture_txid(seed);
    insert_tx(storage, user, &txid, "sending").await;
    if received {
        sqlx::query("UPDATE transactions SET is_outgoing = 0 WHERE txid = ?")
            .bind(&txid)
            .write_on(storage)
            .await
            .unwrap();
    }
    let word = door(storage, &FixedClock(NOW), &opts(), &txid, None).await;
    assert_eq!(word.unwrap(), Some(("built".to_string(), None)));
    txid
}

/// Take `live`'s transaction the way `take` reaches this host.
async fn taken(storage: &StorageSqlx, live: &mut Live, take: &str) {
    let courier = match take {
        "mempool_present" => Some(COURIER),
        said => {
            let word = match said {
                "accepted" => BROADCAST_STATUS_ACCEPTED,
                _ => BROADCAST_STATUS_SEEN,
            };
            storage
                .record_broadcast_status(&live.row.txid, "arcade", word)
                .await
                .unwrap();
            None
        }
    };
    assert!(live.hear(storage, courier).await, "{take} is new");
    let kept: Vec<_> = live.row.hints.iter().map(|h| h.status.label()).collect();
    assert_eq!(kept, [take], "the take is kept on the row");
}

/// Every take the crate names, on a payment of our own (ended by an abandon)
/// and on a received one (its hold ended): the word at each step, with the
/// doors as named. What the crate's own compact form gives back of the last
/// state is that state, the mark in it.
async fn each_take_after_an_end(doors: bool) {
    let (storage, user) = wallet_storage().await;
    let mut seed = 0x10;
    for (act, received) in [(HostAction::Abandon, false), (HostAction::EndHold, true)] {
        for (take, word) in TAKES {
            let case = format!("{take}, received {received}, doors {doors}");
            let txid = built(&storage, user, seed, received).await;
            seed += 1;
            let mut live = Live::load(&storage, &txid, doors).await;
            assert_eq!(live.word(&storage).await, "built", "{case}");

            live.end(&storage, act.clone()).await;
            assert_eq!(live.word(&storage).await, "abandoned", "{case}");
            assert!(!live.state.retaken(), "{case}");

            taken(&storage, &mut live, take).await;
            let expected = if doors { word } else { "abandoned" };
            assert_eq!(live.word(&storage).await, expected, "{case}");
            assert_eq!(live.state.retaken(), doors, "{case}");
            let kept = State::from_compact(&live.state.to_compact());
            assert_eq!(kept.as_ref(), Ok(&live.state), "{case}");
        }
    }
}

#[tokio::test]
async fn with_the_doors_on_a_take_brings_an_ended_payment_back() {
    each_take_after_an_end(true).await;
}

/// The machine this host runs today, on its own parameters untouched: a
/// crate whose default turned the doors on fails here.
#[tokio::test]
async fn with_the_doors_off_an_ended_payment_stays_ended() {
    assert!(!TickOptions::default().params().doors);
    each_take_after_an_end(false).await;
}

/// A row of a payment that was taken and never ended, read back with the
/// doors on: the state it was stored from, and never `retaken`. It is the
/// row every release so far has written, by [`door`] itself.
#[tokio::test]
async fn a_taken_row_reads_back_as_it_was_and_not_retaken() {
    let (storage, user) = wallet_storage().await;
    for (seed, (take, word)) in (0x20..).zip(TAKES) {
        let txid = built(&storage, user, seed, true).await;
        let mut live = Live::load(&storage, &txid, true).await;
        taken(&storage, &mut live, take).await;
        assert_eq!(live.word(&storage).await, word, "{take}");

        let back = Live::load(&storage, &txid, true).await;
        assert_eq!(back.state, live.state, "{take}");
        assert!(!back.state.retaken(), "{take}");
    }
}
