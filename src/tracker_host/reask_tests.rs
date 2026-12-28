//! Two tasks that write one tracker row at once: neither loses the other's
//! write (#847). Real SQLite and the toolbox's mock services; nothing reaches
//! the network.

use bsv_wallet_toolbox::services::mock::MockWalletServices;

use super::tests::{
    header, header_with_hash, insert_tx, opts, path_of, proof_answer, wallet_storage, FixedClock,
};
use super::*;
use crate::test_support::first_headers::{During, FirstHeaders};
use crate::test_support::{fixture_txid, p2pkh, raw_tx, txid_of};

const T0: Timestamp = 1_800_000_000;
const AGE: Timestamp = DEFAULT_AGE_SECS;
const HEIGHT: Height = 900;

/// One payment of ours and the services of the scene.
struct Scene {
    storage: StorageSqlx,
    services: MockWalletServices,
    payment: TxId,
}

impl Scene {
    /// Our payment out under `status`, with no word heard. No courier has a
    /// path.
    async fn new(status: &str) -> Self {
        let ours = raw_tx(&[(&fixture_txid(0x31), 0)], &[(900, p2pkh([0x41; 20]))]);
        let payment = txid_of(&ours);
        let (storage, user) = wallet_storage().await;
        insert_tx(&storage, user, &payment, status).await;
        sqlx::query("UPDATE transactions SET raw_tx = ? WHERE txid = ?")
            .bind(&ours)
            .bind(&payment)
            .write_on(&storage)
            .await
            .unwrap();
        let services = MockWalletServices::builder()
            .get_merkle_path_response(proof_answer(None))
            .build();
        services.set_tip_header(header_with_hash(HEIGHT + 5, &"0c".repeat(32), 0));
        Self {
            storage,
            services,
            payment,
        }
    }

    async fn hears(&self, source: &str, status: HintStatus, at: Timestamp) {
        let hint = Hint::new(source, status, at);
        heard(
            &self.storage,
            &FixedClock(at),
            &opts(),
            &self.payment,
            hint,
            None,
            Keep::Nothing,
        )
        .await
        .unwrap();
    }

    /// A broadcaster took it at [`T0`].
    async fn announced(&self) {
        self.hears("arcade|accepted", HintStatus::Accepted, T0)
            .await;
    }
}

/// The spend guard and the pass load, step and store one row from different
/// tasks. The guard loads it, and while its header read is out a pass proves
/// the payment: the guard's store keeps the proof and the word.
#[tokio::test]
async fn the_guards_store_keeps_what_a_pass_wrote_meanwhile() {
    let scene = Scene::new("unproven").await;
    let (storage, payment) = (scene.storage.clone(), scene.payment.clone());
    // A path the guard replays: its header read is where the pass runs.
    let old = path_of(&payment, HEIGHT + 1);
    scene.announced().await;
    sqlx::query("UPDATE tracker_states SET bump = ? WHERE txid = ?")
        .bind(&old)
        .bind(&payment)
        .write_on(&storage)
        .await
        .unwrap();
    let headers = |services: &MockWalletServices| {
        // The old block is replaced; the payment is in the one above it.
        services.set_header_for_height(header(HEIGHT + 1, &"0d".repeat(32), 0));
        services.set_header_for_height(header(HEIGHT + 2, &payment, 0));
        services.set_tip_header(header_with_hash(HEIGHT + 5, &"0c".repeat(32), 0));
    };
    headers(&scene.services);
    let new = path_of(&payment, HEIGHT + 2);
    let passing = MockWalletServices::builder()
        .get_merkle_path_response(proof_answer(Some(new.clone())))
        .build();
    headers(&passing);
    let store = storage.clone();
    let pass = async move {
        let report = tick(&store, &passing, &FixedClock(T0 + 1), &opts()).await;
        assert_eq!(report.unwrap().mined.len(), 1);
    };
    let services = FirstHeaders::meanwhile(scene.services, During::Header(HEIGHT + 1), pass);
    let guard = spend_guard(&storage, &services, &FixedClock(T0 + 2), &opts(), &payment).await;
    assert!(services.other_ran());
    assert_eq!(guard.unwrap(), Ok(false), "judged on the row it loaded");
    let row = load_row(&storage, &payment).await.unwrap().unwrap();
    assert_eq!(row.bump, Some(new));
    assert_eq!(row.stored_word.as_deref(), Some("mined"));
}

/// The other order: while the pass asks for a proof a door hears a word of
/// the payment, and the guard stores the row. The pass's store keeps the
/// word heard, and its own pause.
#[tokio::test]
async fn the_passs_store_keeps_what_a_door_wrote_meanwhile() {
    let scene = Scene::new("unproven").await;
    let (storage, payment) = (scene.storage.clone(), scene.payment.clone());
    scene.announced().await;
    scene
        .hears("arcade|unknown", HintStatus::Unknown, T0 + 1)
        .await;
    let (store, txid) = (storage.clone(), payment.clone());
    let other = async move {
        let (clock, opts) = (FixedClock(T0 + 2), opts());
        let seen = Hint::new("taal|seen", HintStatus::Seen, T0 + 2);
        let kept = heard(&store, &clock, &opts, &txid, seen, None, Keep::Nothing);
        assert_eq!(kept.await.unwrap().0, "seen");
        let services = MockWalletServices::new();
        let guard = spend_guard(&store, &services, &clock, &opts, &txid).await;
        assert_eq!(guard.unwrap(), Ok(false));
    };
    let services = FirstHeaders::meanwhile(scene.services, During::Path, other);
    tick(&storage, &services, &FixedClock(T0 + 3), &opts())
        .await
        .unwrap();
    assert!(services.other_ran());
    let row = load_row(&storage, &payment).await.unwrap().unwrap();
    assert_eq!(row.stored_word.as_deref(), Some("seen"));
    let heard: Vec<&str> = row.hints.iter().map(|h| h.source.as_str()).collect();
    assert_eq!(heard, ["arcade|accepted", "arcade|unknown", "taal|seen"]);
    assert_eq!((row.asks, row.next_ask_at), (1, Some(T0 + 3 + AGE)));
}
