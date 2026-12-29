//! A re-ask the tracker leaves for this host is never lost (#847): three
//! scenes at this host's own door, then what each act does and does not do.
//! Real SQLite and the toolbox's mock services; nothing reaches the network.

use bsv_wallet_toolbox::services::mock::{
    already_known_post_beef_result, MockErrorKind, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::services::GetRawTxResult;

use super::tests::{
    header, header_with_hash, insert_tx, opts, path_of, proof_answer, wallet_storage, FixedClock,
};
use super::*;
use crate::test_support::first_headers::{During, FirstHeaders};
use crate::test_support::{fixture_txid, p2pkh, raw_tx, txid_of};

const T0: Timestamp = 1_800_000_000;
const AGE: Timestamp = DEFAULT_AGE_SECS;
const HEIGHT: Height = 900;

/// Our payment's bytes and its competitor's: both spend one coin.
fn rivals() -> (Vec<u8>, Vec<u8>) {
    let coin = fixture_txid(0x31);
    let pays = |satoshis, to| raw_tx(&[(&coin, 0)], &[(satoshis, p2pkh([to; 20]))]);
    (pays(900, 0x41), pays(700, 0x42))
}

/// One payment of ours, its competitor, and the services of the scene.
struct Scene {
    storage: StorageSqlx,
    services: MockWalletServices,
    payment: TxId,
    competitor: TxId,
    /// The wallet library's monitor runs beside the pass, and posts.
    monitor_runs: bool,
}

/// The two sides: no monitor of the library's (`serve`, `tracker-tick`), and
/// under it (`daemon`, `serve-fleet --daemon`); with the age act's posts.
const SIDES: [(bool, usize); 2] = [(false, 1), (true, 0)];

impl Scene {
    fn beside(self, monitor_runs: bool) -> Self {
        Self {
            monitor_runs,
            ..self
        }
    }

    /// Our payment out under `status`, with no word heard. No courier has a
    /// path; the competitor's bytes are answered; a broadcaster has ours.
    async fn new(status: &str) -> Self {
        let (ours, theirs) = rivals();
        let services = |payment: &str, competitor: &str| {
            MockWalletServices::builder()
                .get_merkle_path_response(proof_answer(None))
                .get_raw_tx_response(MockResponse::Success(GetRawTxResult {
                    name: "mock".to_string(),
                    txid: competitor.to_string(),
                    raw_tx: Some(theirs.clone()),
                    error: None,
                    could_not_look: false,
                }))
                .post_beef_response(MockResponse::Success(vec![already_known_post_beef_result(
                    "arcade", payment,
                )]))
        };
        let (payment, competitor) = (txid_of(&ours), txid_of(&theirs));
        Self::with(status, services(&payment, &competitor)).await
    }

    /// The scene, with every courier answering `path` and every post `posted`.
    async fn answering(path: Option<String>, posted: PostBeefResult) -> Self {
        let bytes = GetRawTxResult {
            name: "mock".to_string(),
            txid: txid_of(&rivals().1),
            raw_tx: Some(rivals().1),
            error: None,
            could_not_look: false,
        };
        let services = MockWalletServices::builder()
            .get_merkle_path_response(proof_answer(path))
            .get_raw_tx_response(MockResponse::Success(bytes))
            .post_beef_response(MockResponse::Success(vec![posted]));
        Self::with("unproven", services).await
    }

    async fn with(
        status: &str,
        services: bsv_wallet_toolbox::services::mock::MockWalletServicesBuilder,
    ) -> Self {
        let (ours, theirs) = rivals();
        let (payment, competitor) = (txid_of(&ours), txid_of(&theirs));
        let (storage, user) = wallet_storage().await;
        insert_tx(&storage, user, &payment, status).await;
        sqlx::query("UPDATE transactions SET raw_tx = ? WHERE txid = ?")
            .bind(&ours)
            .bind(&payment)
            .write_on(&storage)
            .await
            .unwrap();
        let services = services.build();
        services.set_header_for_height(header(HEIGHT, &competitor, 0));
        services.set_tip_header(header_with_hash(HEIGHT + 5, &"0c".repeat(32), 0));
        Self {
            storage,
            services,
            payment,
            competitor,
            monitor_runs: false,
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

    /// Another names the competitor.
    async fn names_the_competitor(&self, at: Timestamp) {
        let competitors = vec![self.competitor.clone()];
        let named = HintStatus::DoubleSpend { competitors };
        self.hears("taal|double_spend", named, at).await;
    }

    async fn pass(&self, at: Timestamp) -> TickReport {
        self.services.reset_history();
        let opts = TickOptions {
            monitor_runs: self.monitor_runs,
            ..opts()
        };
        tick(&self.storage, &self.services, &FixedClock(at), &opts)
            .await
            .unwrap()
    }

    /// How often the last pass asked for the path of `txid`.
    fn asked_for(&self, txid: &str) -> usize {
        let calls = self.services.call_history();
        let path = |c: &&bsv_wallet_toolbox::services::mock::MockCallRecord| {
            c.method == "get_merkle_path" && c.args == [txid]
        };
        calls.iter().filter(path).count()
    }

    fn posts(&self) -> usize {
        self.services.call_count("post_beef")
    }

    /// What the last pass asked: our proof, the competitor's, and the posts.
    fn acts(&self) -> (usize, usize, usize) {
        (
            self.asked_for(&self.payment),
            self.asked_for(&self.competitor),
            self.posts(),
        )
    }

    /// The payment's status, the wallet library's.
    async fn status(&self) -> String {
        sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
            .bind(&self.payment)
            .fetch_one(self.storage.pool())
            .await
            .unwrap()
    }

    async fn word(&self) -> String {
        let stored = stored_word(&self.storage, &self.payment).await.unwrap();
        stored.expect("a row").0
    }
}

/// Scene 1: `announced` past the threshold and a broadcaster's word naming a
/// competitor, in one pass. The competitor is read and our proof is asked
/// for on both sides; the age act posts once where no monitor runs.
#[tokio::test]
async fn a_named_competitor_and_a_due_age_are_both_carried_out_in_one_pass() {
    for (monitor_runs, posts) in SIDES {
        let scene = Scene::new("unproven").await.beside(monitor_runs);
        scene.announced().await;
        scene.names_the_competitor(T0 + AGE).await;
        scene.pass(T0 + AGE).await;
        let asked = "ours, the competitor's, the posts";
        assert_eq!(scene.acts(), (1, 1, posts), "{asked}: {monitor_runs}");
        assert_eq!(scene.word().await, "announced");
    }
}

/// Scene 2: the competitor's block is gone, so the word comes back from the
/// conflict with hints long past the threshold. That pass asks for our proof
/// and the competitor's again and posts nothing. The clock starts there: the
/// age falls due one threshold later and not at every reload.
#[tokio::test]
async fn a_return_from_a_conflict_asks_for_both_proofs_and_posts_nothing() {
    for (monitor_runs, due) in SIDES {
        let scene = Scene::new("unproven").await.beside(monitor_runs);
        scene.announced().await;
        let was = beaten::Beaten::default();
        let kept = beaten::Beaten {
            proof: Some(beaten::CompetitorProof {
                txid: scene.competitor.clone(),
                raw: hex::encode(rivals().1),
                path: path_of(&scene.competitor, HEIGHT),
                height: HEIGHT,
                header_hash: "0b".repeat(32),
            }),
            competitors: vec![scene.competitor.clone()],
            ..Default::default()
        };
        let gone = beaten::Beaten {
            proof: None,
            ..kept.clone()
        };
        let back = T0 + 10 * AGE;
        for (rows, word) in [((&was, &kept), "conflicted"), ((&kept, &gone), "announced")] {
            let mut headers = HeaderSnapshot::take(&scene.services, []).await;
            let (storage, services, payment) = (&scene.storage, &scene.services, &scene.payment);
            let opts = opts();
            let written = beaten::keep(storage, services, &mut headers, &opts, payment, rows, back);
            assert!(written.await.unwrap());
            assert_eq!(scene.word().await, word);
            // Another block at that height from here on.
            services.set_header_for_height(header(HEIGHT, &"0d".repeat(32), 0));
        }
        scene.pass(back).await;
        assert_eq!(scene.acts(), (1, 1, 0), "ours, the competitor's, the posts");
        for (at, posts) in [(back + AGE - 1, 0), (back + AGE, due)] {
            scene.pass(at).await;
            assert_eq!(scene.posts(), posts, "at {}", at - back);
        }
    }
}

/// Scene 3: `announced`, a word naming a competitor, then a spend attempt on
/// a coin of that payment ahead of the pass. The competitor is still read.
#[tokio::test]
async fn a_spend_attempt_ahead_of_the_pass_loses_no_competitor() {
    for (monitor_runs, _) in SIDES {
        let scene = Scene::new("unproven").await.beside(monitor_runs);
        scene.announced().await;
        scene.names_the_competitor(T0 + 1).await;
        let (clock, opts) = (FixedClock(T0 + 2), opts());
        let (storage, services, payment) = (&scene.storage, &scene.services, &scene.payment);
        let guard = spend_guard(storage, services, &clock, &opts, payment).await;
        assert_eq!(guard.unwrap(), Ok(false));
        let coin = [(payment.clone(), None)];
        let read = read_creators(storage, services, &opts, &coin)
            .await
            .unwrap();
        assert!(!read[payment].offered());
        scene.pass(T0 + 3).await;
        assert_eq!(scene.acts(), (1, 1, 0), "ours, the competitor's, the posts");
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

/// A pass makes the age act while another proves the payment in a block the
/// first one's headers do not hold. The proof stands, nothing is posted, and
/// the act is on the row: its pause holds should that block go.
#[tokio::test]
async fn an_age_act_is_kept_beside_a_path_this_pass_cannot_read() {
    for (monitor_runs, _) in SIDES {
        let scene = Scene::new("unproven").await;
        scene.announced().await;
        let (storage, payment) = (scene.storage.clone(), scene.payment.clone());
        let new = path_of(&payment, HEIGHT + 2);
        let passing = MockWalletServices::builder()
            .get_merkle_path_response(proof_answer(Some(new.clone())))
            .build();
        passing.set_header_for_height(header(HEIGHT + 2, &payment, 0));
        passing.set_tip_header(header_with_hash(HEIGHT + 5, &"0c".repeat(32), 0));
        let store = storage.clone();
        let pass = async move {
            let report = tick(&store, &passing, &FixedClock(T0 + AGE), &opts()).await;
            assert_eq!(report.unwrap().mined.len(), 1);
        };
        let services = FirstHeaders::meanwhile(scene.services, During::Path, pass);
        let (now, opts) = (
            T0 + AGE + 1,
            TickOptions {
                monitor_runs,
                ..opts()
            },
        );
        let report = tick(&storage, &services, &FixedClock(now), &opts).await;
        assert!(services.other_ran());
        assert!(report.unwrap().posted.is_empty());
        let row = load_row(&storage, &payment).await.unwrap().unwrap();
        assert_eq!(row.stored_word.as_deref(), Some("mined"));
        assert_eq!(row.bump, Some(new));
        let acts = row.acts.stored().unwrap().expect("the act is kept");
        let acts: serde_json::Value = serde_json::from_str(&acts).unwrap();
        assert_eq!((&acts["asks"], &acts["last"]), (&1.into(), &now.into()));
    }
}

/// Under the library's monitor the age act asks for the proof at its own pace
/// and posts nothing: the monitor's own passes post the payment again.
#[tokio::test]
async fn under_the_librarys_monitor_the_age_act_asks_and_posts_nothing() {
    let scene = Scene::new("unproven").await.beside(true);
    scene.announced().await;
    let due = [
        (AGE - 1, 0),
        (AGE, 1),
        (AGE + 60, 0),
        (2 * AGE, 1),
        (4 * AGE - 1, 0),
        (4 * AGE, 1),
    ];
    for (at, asks) in due {
        let report = scene.pass(T0 + at).await;
        assert_eq!(scene.acts(), (asks, 0, 0), "at {at}");
        assert!(report.posted.is_empty());
        assert_eq!(scene.word().await, "announced");
    }
}

/// With no monitor of the library's the age act posts once, on the library's
/// record (`host_post`): the start and the answer are in the request's history.
#[tokio::test]
async fn with_no_monitor_the_age_act_posts_once_on_the_librarys_record() {
    let scene = Scene::new("unproven").await;
    scene.announced().await;
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, \
            created_at, updated_at) \
         SELECT txid, 'unmined', 0, '{}', 0, '{}', raw_tx, created_at, updated_at \
         FROM transactions WHERE txid = ?",
    )
    .bind(&scene.payment)
    .write_on(&scene.storage)
    .await
    .unwrap();
    let report = scene.pass(T0 + AGE).await;
    assert_eq!(scene.acts(), (1, 0, 1), "ours, the competitor's, the posts");
    assert_eq!(report.posted, std::slice::from_ref(&scene.payment));
    assert!(report.faults.is_empty(), "{:?}", report.faults);
    let history: String = sqlx::query_scalar("SELECT history FROM proven_tx_reqs WHERE txid = ?")
        .bind(&scene.payment)
        .fetch_one(scene.storage.pool())
        .await
        .unwrap();
    assert!(history.contains("submissionStarted"), "{history}");
    assert!(history.contains("arcade"), "the answer: {history}");
}

fn taken() -> PostBeefResult {
    already_known_post_beef_result("arcade", &txid_of(&rivals().0))
}

/// The age act keeps its own pace, from its own last act: a pass between two
/// of them neither asks nor posts, and each wait is twice the last. Where the
/// broadcaster's answer to the first post moves the word (`announced` to
/// `seen`), the waits double from the first again and none is skipped.
#[tokio::test]
async fn the_age_act_posts_at_its_own_pace_and_not_at_every_pass() {
    for (label, status, third) in [
        ("seen", HintStatus::Seen, 4 * AGE),
        ("accepted", HintStatus::Accepted, 3 * AGE),
    ] {
        let scene = Scene::new("unproven").await;
        scene.hears(&format!("arcade|{label}"), status, T0).await;
        let due = [
            (AGE - 1, 0),
            (AGE, 1),
            (AGE + 60, 0),
            (2 * AGE - 1, 0),
            (2 * AGE, 1),
            (2 * AGE + 60, 0),
            (third - 1, 0),
            (third, 1),
        ];
        for (at, times) in due {
            let report = scene.pass(T0 + at).await;
            assert_eq!(scene.acts(), (times, 0, times), "{label} at {at}");
            assert_eq!(report.posted.len(), times);
        }
        assert_eq!(scene.word().await, "seen");
    }
}

/// An action its user did not tell the wallet to send is asked for and never
/// posted, whatever a broadcaster said of it.
#[tokio::test]
async fn an_action_not_told_to_be_sent_is_never_posted_by_age() {
    for status in ["nosend", "unprocessed", "failed"] {
        let scene = Scene::new(status).await;
        scene.announced().await;
        for at in [AGE, 2 * AGE] {
            scene.pass(T0 + at).await;
            assert_eq!(scene.acts(), (1, 0, 0), "{status} at {at}");
        }
    }
}

/// The age ask that brings a path that checks posts nothing.
#[tokio::test]
async fn an_age_ask_that_brings_a_checked_path_posts_nothing() {
    let path = path_of(&txid_of(&rivals().0), HEIGHT + 1);
    let scene = Scene::answering(Some(path), taken()).await;
    let root = header(HEIGHT + 1, &scene.payment, 0);
    scene.services.set_header_for_height(root);
    scene.announced().await;
    scene.pass(T0 + AGE).await;
    assert_eq!(scene.acts(), (1, 0, 0));
    assert_eq!(scene.word().await, "mined");
}

/// The age act's post is on the wallet library's record: its words reach the
/// request's history. One the library refuses, since the payment ended while
/// the pass ran, sends nothing.
#[tokio::test]
async fn the_age_post_is_the_librarys_record_and_its_refusal_sends_nothing() {
    let scene = Scene::new("unproven").await;
    scene.announced().await;
    let params = opts().params();
    let mut row = load_row(&scene.storage, &scene.payment)
        .await
        .unwrap()
        .unwrap();
    let snapshot = HeaderSnapshot::take(&scene.services, []).await;
    let (mut state, _) = row.replay(&params, &snapshot);
    let mut report = TickReport::default();
    for (status, posts) in [("unproven", 1), ("failed", 1)] {
        sqlx::query("UPDATE transactions SET status = ? WHERE txid = ?")
            .bind(status)
            .bind(&scene.payment)
            .write_on(&scene.storage)
            .await
            .unwrap();
        let opts = opts();
        let (storage, services) = (&scene.storage, &scene.services);
        let mut acting = reasks::Acting::begin(storage, services, &opts, &params, T0 + AGE);
        acting
            .post(&mut row, &mut state, &snapshot, &mut report)
            .await
            .unwrap();
        assert_eq!(scene.posts(), posts, "{status}");
    }
    assert_eq!(report.posted, vec![scene.payment.clone()]);
    let said = format!("{0}: not posted again: {0} has ended", scene.payment);
    assert_eq!(report.faults, vec![said]);
}

/// A broadcaster refuses the age act's post and names a competitor: a hint,
/// so the word stands, no payment ends, and the next pass reads it.
#[tokio::test]
async fn a_competitor_the_age_post_names_is_read_in_the_next_pass() {
    let mut refused = taken();
    refused.status = "error".to_string();
    refused.txid_results[0].status = "error".to_string();
    refused.txid_results[0].double_spend = true;
    refused.txid_results[0].competing_txs = Some(vec![txid_of(&rivals().1)]);
    let scene = Scene::answering(None, refused).await;
    scene.announced().await;
    scene.pass(T0 + AGE).await;
    assert_eq!(scene.acts(), (1, 0, 1));
    assert_eq!(scene.word().await, "announced");
    scene.pass(T0 + AGE + 1).await;
    assert_eq!(scene.acts(), (1, 1, 0));
    assert_ne!(scene.status().await, "failed");
}

/// A named competitor whose proof checks is fed to the tracker: the word is
/// `conflicted`, nothing is posted, and the payment is not ended here.
#[tokio::test]
async fn a_named_competitor_that_is_mined_is_fed_and_ends_nothing_here() {
    let path = path_of(&txid_of(&rivals().1), HEIGHT);
    let scene = Scene::answering(Some(path), taken()).await;
    scene.announced().await;
    scene.names_the_competitor(T0 + AGE).await;
    scene.pass(T0 + AGE).await;
    assert_eq!(scene.acts(), (1, 1, 0));
    assert_eq!(scene.word().await, "conflicted");
    assert_eq!(scene.status().await, "unproven");
    let kept = beaten::read(&scene.storage, &scene.payment).await.unwrap();
    assert_eq!(kept.proof.unwrap().txid, scene.competitor);
}

/// A competitor no source could look for is still to be read, however often
/// it was asked for; one that was answered is not read again.
#[tokio::test]
async fn a_competitor_nobody_could_look_for_is_still_read() {
    let scene = Scene::new("nosend").await;
    scene.announced().await;
    scene.names_the_competitor(T0 + 1).await;
    let blind = MockWalletServices::builder()
        .get_merkle_path_response(MockResponse::Error(
            MockErrorKind::ServiceError,
            "down".to_string(),
        ))
        .build();
    blind.set_tip_header(header_with_hash(HEIGHT + 5, &"0c".repeat(32), 0));
    let mut at = T0 + 2;
    for _ in 0..2 * MAX_ASKS_PER_TX {
        tick(&scene.storage, &blind, &FixedClock(at), &opts())
            .await
            .unwrap();
        at += backoff(AGE, MAX_BACKOFF_DOUBLINGS);
    }
    scene.pass(at).await;
    assert_eq!(scene.asked_for(&scene.competitor), 1);
    let row = load_row(&scene.storage, &scene.payment).await.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&row.unwrap().acts.stored().unwrap().unwrap())
            .unwrap()["read"],
        serde_json::json!([scene.competitor])
    );
}

/// A store of the version before: the column is added, and a payment that was
/// waiting out a pause waits it out before its first post.
#[tokio::test]
async fn an_older_store_gains_the_column_and_does_not_post_at_once() {
    let scene = Scene::new("unproven").await;
    scene.announced().await;
    let next = T0 + 9 * AGE;
    for sql in [
        "ALTER TABLE tracker_states DROP COLUMN acts".to_string(),
        format!("UPDATE tracker_states SET reask = 'age', asks = 3, next_ask_at = {next}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .write_on(&scene.storage)
            .await
            .unwrap();
    }
    for (at, posts) in [(T0 + 5 * AGE, 0), (next - 1, 0), (next, 1), (next + 1, 0)] {
        scene.pass(at).await;
        assert_eq!(scene.posts(), posts, "at {}", at - T0);
    }
}
