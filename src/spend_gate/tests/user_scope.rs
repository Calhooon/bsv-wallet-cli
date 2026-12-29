//! #201 and #221: all gate reads belong to the user whose action is at the
//! door: the coins (#201), and the lineage walk, the rule labels and the
//! frozen set (#221).
//!
//! A store holds one wallet: the wallet library refuses a second identity
//! (`a_second_identity_on_a_store_is_refused`) and does not open a file
//! that holds several. A row of another identity can still stand in an open
//! store: another program (a version that shared stores) adds a user and
//! its rows to the file while this wallet has it open, and until the
//! library's next write ends the store this wallet's own reads still run.
//! Each test below is on a store shaped that way ([`two_users`]): the
//! second user and every row of its are written by SQL, as that program
//! would, after the wallet is built; none of them is read or written for
//! the wallet's own user.
//!
//! That program writes on a connection of its own to the store's file
//! ([`AnotherProgram`]), so the store is a file. Every write of this
//! wallet's reads the one-wallet rule as it begins and is refused once the
//! second user stands (#767): a test writes the wallet's own rows first,
//! and what it changes afterwards is the other program's to write.

use super::*;
use crate::test_support::coins::{storage_at, Statement};
use crate::test_support::fixture_txid;
use axum::response::IntoResponse;

/// One wallet on its store, and what another program wrote to the file
/// since: a second user (`owner`), its default basket and one coin.
pub(super) struct TwoUsers {
    pub(super) wallet: Wallet<StorageSqlx, MockWalletServices>,
    /// The wallet's own user and default basket.
    me: (i64, i64),
    /// The other program's user and its default basket.
    owner: (i64, i64),
    pub(super) txid: String,
    output: i64,
    /// The other program, for what it writes later.
    program: AnotherProgram,
    /// The store's folder.
    _dir: tempfile::TempDir,
}

/// The wallet alone on its store's file, before another program writes to
/// it: the wallet, its user and default basket, and the store's folder.
pub(super) struct Alone {
    pub(super) wallet: Wallet<StorageSqlx, MockWalletServices>,
    pub(super) me: (i64, i64),
    dir: tempfile::TempDir,
}

/// The store's file in its folder.
const FILE: &str = "wallet.db";

/// Another program on the store's file: a connection of its own.
struct AnotherProgram(sqlx::SqlitePool);

impl AnotherProgram {
    async fn on(dir: &tempfile::TempDir) -> Self {
        let file = sqlx::sqlite::SqliteConnectOptions::new().filename(dir.path().join(FILE));
        let own = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1);
        Self(own.connect_with(file).await.unwrap())
    }
}

impl Hand for AnotherProgram {
    async fn write(&self, statement: Statement<'_>) -> sqlx::sqlite::SqliteQueryResult {
        statement.execute(&self.0).await.unwrap()
    }
}

impl TwoUsers {
    /// The two user numbers: (the wallet's own, the other program's).
    fn ids(&self) -> (i64, i64) {
        (self.me.0, self.owner.0)
    }

    /// The other identity's rows, read as the gate reads a user's: the
    /// control that shows a row is there to be read.
    fn owners(&self) -> UserCoins<'_> {
        UserCoins::new(self.wallet.storage(), self.owner.0)
    }
}

/// A second user and its default basket, written by SQL as another program
/// on the file writes them: (user, basket).
async fn another_programs_user(program: &AnotherProgram) -> (i64, i64) {
    let identity = PrivateKey::random().public_key().to_hex();
    let user: i64 = sqlx::query_scalar(
        "INSERT INTO users (identity_key, active_storage) VALUES (?, '') RETURNING user_id",
    )
    .bind(identity)
    .fetch_one(&program.0)
    .await
    .unwrap();
    let basket: i64 = sqlx::query_scalar(
        "INSERT INTO output_baskets (user_id, name) VALUES (?, 'default') RETURNING basket_id",
    )
    .bind(user)
    .fetch_one(&program.0)
    .await
    .unwrap();
    (user, basket)
}

/// The other program's coin's transaction.
fn theirs() -> String {
    fixture_txid(0xab)
}

async fn two_users() -> TwoUsers {
    another_program_writes(one_wallet().await).await
}

/// A row that makes `user` a wallet and is neither a transaction nor a coin:
/// a user that holds nothing is no wallet to the library (its #1016).
async fn holds_a_wallet(storage: &StorageSqlx, user: i64) {
    let held = sqlx::query(
        "INSERT INTO sync_states (user_id, storage_name, ref_num, sync_map) \
         VALUES (?, 'gate', 'held', '{}')",
    )
    .bind(user);
    storage.write(held).await;
}

pub(super) async fn one_wallet() -> Alone {
    let root = PrivateKey::random();
    let dir = tempfile::tempdir().unwrap();
    let (storage, me, basket) =
        storage_at(&dir.path().join(FILE), &root.public_key().to_hex()).await;
    holds_a_wallet(&storage, me).await;
    // This wallet's own tables, as a store it has served on holds them: a
    // read that finds one missing makes it, and that is a write.
    crate::tracker_host::ensure_tables(&storage).await.unwrap();
    crate::tracker_host::frozen_count(&storage).await.unwrap();
    let headers = headers_with(&"0c".repeat(32), 900, 900);
    match Wallet::new(Some(root), storage, headers).await {
        Ok(wallet) => Alone {
            wallet,
            me: (me, basket),
            dir,
        },
        Err(refused) => panic!("the store's own wallet: {refused}"),
    }
}

pub(super) async fn another_program_writes(alone: Alone) -> TwoUsers {
    let program = AnotherProgram::on(&alone.dir).await;
    let owner = another_programs_user(&program).await;
    let txid = theirs();
    let output = coin(&program, owner, &txid, false, None, 8_000, 5).await;
    TwoUsers {
        wallet: alone.wallet,
        me: alone.me,
        owner,
        txid,
        output,
        program,
        _dir: alone.dir,
    }
}

/// The library's own word on a second identity: a wallet of another root
/// key on a store that holds one is refused, `Error::SharedStore`, and the
/// store holds the one user it held. This stands in for the tests whose
/// subject was two wallets served by one store.
#[tokio::test]
async fn a_second_identity_on_a_store_is_refused() {
    let alone = one_wallet().await;
    let storage = alone.wallet.storage().clone();
    let second = Wallet::new(
        Some(PrivateKey::random()),
        storage.clone(),
        headers_with(&"0c".repeat(32), 900, 900),
    )
    .await;
    let Err(refused) = second else {
        panic!("a second identity was taken in");
    };
    assert!(
        matches!(refused, bsv_wallet_toolbox::Error::SharedStore { .. }),
        "{refused:?}"
    );
    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_eq!(users, 1, "nothing written");
    // At a served door the library's class for it: the wallet's state
    // refuses the request.
    let served = crate::server::error::AppError::from(anyhow::Error::new(refused));
    assert_eq!(
        served.into_response().status(),
        axum::http::StatusCode::CONFLICT
    );
}

async fn refusal_response(w: &TwoUsers, txid: &str, scoped: bool) -> serde_json::Value {
    let mut args = pay(1_000);
    let gate = if scoped {
        opts(1, true).with_allow_pending(AllowPending::ReceivedOnly(vec![(txid.into(), 0)]))
    } else {
        args.inputs = Some(vec![named_input(txid)]);
        opts(1, true)
    };
    let (result, asked) = at_the_door(create_action(&w.wallet, args, "gate.local", &gate)).await;
    let err = result.unwrap_err();
    assert!(matches!(err, GateError::Scope(_)), "{err:?}");
    assert!(!asked, "the toolbox was asked");
    let response = crate::server::error::AppError::from_gate_error(err).into_response();
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&body).unwrap()
}

async fn not_held(scoped: bool) {
    let w = two_users().await;
    let before = stored_rows(w.wallet.storage()).await;
    let absent = fixture_txid(0xcd);
    let foreign = refusal_response(&w, &w.txid, scoped).await;
    let missing = refusal_response(&w, &absent, scoped).await;
    assert_eq!(foreign["code"], "VALIDATION_ERROR");
    let message = foreign["message"].as_str().unwrap();
    assert!(message.ends_with(NOT_HELD), "{foreign}");
    assert_eq!(message.replace(&w.txid, &absent), missing["message"]);
    assert_eq!(foreign.as_object().unwrap().len(), 2, "no coin details");
    assert_eq!(w.wallet.services().total_calls(), 0, "no creator read");
    assert_eq!(
        stored_rows(w.wallet.storage()).await,
        before,
        "nothing stored"
    );
}

#[tokio::test]
async fn another_users_named_input_is_not_held() {
    not_held(false).await;
}

#[tokio::test]
async fn another_users_scoped_coin_is_not_held() {
    not_held(true).await;
}

#[tokio::test]
async fn only_the_owner_holds_and_is_offered_the_coin() {
    let w = two_users().await;
    let owner = w.owners();
    let caller = UserCoins::from_wallet(&w.wallet).await.unwrap();
    let outpoints = [(w.txid.clone(), 0)];
    let named = [(w.txid.clone(), 0).into()];
    let plain = opts(1, true);
    let held = assess_named(owner, w.wallet.services(), &plain, &named, &[], false)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&held).unwrap(),
        serde_json::json!([{
            "outpoint": format!("{}.0", w.txid), "satoshis": 8_000,
            "word": "unknown", "origin": "received", "age_minutes": 5,
            "reason": "depth 1: 0 blocks; received, no proof; offered under allowPending: received"
        }])
    );
    let owned = assess(owner, w.wallet.services(), &plain, None)
        .await
        .unwrap();
    assert_eq!(owned.held, held, "the same held listing on both doors");
    let scoped = plain.with_allow_pending(AllowPending::ReceivedOnly(outpoints.to_vec()));
    assert_eq!(check_scope(owner, &outpoints).await.unwrap(), None);
    assert!(
        assess_named(owner, w.wallet.services(), &scoped, &named, &[], false)
            .await
            .unwrap()
            .is_empty()
    );
    for gate in [opts(1, true).with_allow_received(true), scoped] {
        let owned = assess(owner, w.wallet.services(), &gate, None)
            .await
            .unwrap();
        assert_eq!(owned.offered, vec![(w.output, 8_000)]);
        let foreign = assess(caller, w.wallet.services(), &gate, None)
            .await
            .unwrap();
        assert!(foreign.offered.is_empty() && foreign.held.is_empty() && foreign.unread.is_empty());
    }
}

#[tokio::test]
async fn another_users_lost_and_spent_coins_never_enter_a_refusal() {
    let w = two_users().await;
    let caller = UserCoins::from_wallet(&w.wallet).await.unwrap();
    let owner = w.owners();
    let gate = opts(1, true).with_allow_received(true);
    lose(&w.program, w.output).await;
    assert_eq!(
        assess(owner, w.wallet.services(), &gate, None)
            .await
            .unwrap()
            .held[0]
            .word,
        "lost"
    );
    assert!(assess(caller, w.wallet.services(), &gate, None)
        .await
        .unwrap()
        .held
        .is_empty());
    let spent = sqlx::query("UPDATE outputs SET spent_by = transaction_id WHERE output_id = ?")
        .bind(w.output);
    w.program.write(spent).await;
    assert_eq!(locked(owner).await.unwrap().len(), 1);
    assert!(locked(caller).await.unwrap().is_empty());
    let error = bsv_sdk::Error::WalletRefusal {
        class: bsv_sdk::WalletRefusalClass::InsufficientFunds,
        message: "Insufficient funds".into(),
    };
    let GateError::Refused(refused) = refusal(caller, &Assessment::default(), &error, 1_000).await
    else {
        panic!("expected a funds refusal");
    };
    assert!(refused.held.is_empty(), "{refused:?}");
}

/// The harness with a coin of this user's at `txid`, made or received:
/// (the harness, this user's id, the other user's id).
async fn with_my_coin(txid: &str, made: bool) -> (TwoUsers, i64, i64) {
    let alone = one_wallet().await;
    coin(alone.wallet.storage(), alone.me, txid, made, None, 6_000, 3).await;
    let w = another_program_writes(alone).await;
    let (me, owner) = w.ids();
    (w, me, owner)
}

/// This user's allocation read under `gate`.
async fn my_assessment(w: &TwoUsers, me: i64, gate: &GateOptions) -> Assessment {
    let coins = UserCoins::new(w.wallet.storage(), me);
    assess(coins, w.wallet.services(), gate, None)
        .await
        .unwrap()
}

/// #221: another user's failed transaction whose output's `spent_by` names
/// this user's action (a pair planted by hand: one transaction with inputs
/// from two users of the store) is no dead candidate of this user's walk,
/// so this user's change is offered through both doors and names nothing.
#[tokio::test]
async fn another_users_failed_transaction_leaves_our_child_offered() {
    let child = fixture_txid(0xc1);
    let (w, me, _) = with_my_coin(&child, true).await;
    let storage = w.wallet.storage();
    // The other program's failure of its received transaction, as the
    // library writes one: the transaction `failed`, its outputs not
    // spendable, no spender (`fail` is the library's own write, which a
    // store another program added a user to refuses).
    set_status(&w.program, &w.txid, "failed").await;
    lose(&w.program, w.output).await;
    let spent = sqlx::query(
        "UPDATE outputs SET spent_by = (SELECT transaction_id FROM transactions WHERE txid = ?) \
         WHERE output_id = ?",
    )
    .bind(&child)
    .bind(w.output);
    w.program.write(spent).await;
    let gate = opts(1, true);
    let a = my_assessment(&w, me, &gate).await;
    assert_eq!(reason_of(&a, &child), None, "{:?}", a.held);
    assert_eq!(a.offered.len(), 1);
    let (coins, named) = (UserCoins::new(storage, me), [(child.clone(), 0).into()]);
    let named = assess_named(coins, w.wallet.services(), &gate, &named, &[], false).await;
    assert!(named.unwrap().is_empty());
    let lineage = lineage_candidates(storage, me).await.unwrap();
    assert!(lineage.dead(&HashMap::new()).is_empty());
}

/// #221: another user's action of the same txid carrying the received
/// rule's label never reaches this user's rules (`rules_of`), while the owner's read
/// still names it.
#[tokio::test]
async fn another_users_label_never_reaches_our_rules() {
    let shared = fixture_txid(0xc2);
    let (w, me, owner) = with_my_coin(&shared, true).await;
    let storage = w.wallet.storage();
    let theirs: i64 = sqlx::query_scalar(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, created_at, updated_at) \
         VALUES (?, 'unproven', 'ref-theirs', 1, 0, 1, 0, 'gate', ?, ?, ?) RETURNING transaction_id",
    )
    .bind(owner)
    .bind(&shared)
    .bind(Utc::now())
    .bind(Utc::now())
    .fetch_one(&w.program.0)
    .await
    .unwrap();
    let mut conn = w.program.0.acquire().await.unwrap();
    label_in(&mut conn, owner, theirs, RECEIVED_PENDING)
        .await
        .unwrap();
    drop(conn);
    let theirs = rules_of(storage, owner).await.unwrap();
    assert_eq!(
        theirs.get(&shared).map(String::as_str),
        Some(RECEIVED_PENDING)
    );
    let ours = rules_of(storage, me).await.unwrap();
    assert!(ours.is_empty(), "{ours:?}");
}

/// #221: another user's unlabelled unsigned template of the same shape
/// cannot make this user's labelled template ambiguous in their listing.
#[tokio::test]
async fn another_users_template_never_hides_our_rule() {
    let template = |user: i64, reference: &'static str| {
        sqlx::query_scalar::<_, i64>(
            "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, created_at, updated_at) \
             VALUES (?, 'unsigned', ?, 1, -1000, 1, 0, 'pay someone', ?, ?) RETURNING transaction_id",
        )
        .bind(user)
        .bind(reference)
        .bind(Utc::now())
        .bind(Utc::now())
    };
    // Ours and its label while the wallet is alone, in one write; theirs
    // by the other program.
    let alone = one_wallet().await;
    let mut ours = alone.wallet.storage().write_tx().await.unwrap();
    let id = template(alone.me.0, "our-template");
    let id = id.fetch_one(&mut *ours).await.unwrap();
    label_in(&mut ours, alone.me.0, id, RECEIVED_PENDING)
        .await
        .unwrap();
    ours.commit().await.unwrap();
    let w = another_program_writes(alone).await;
    let (me, owner) = w.ids();
    let storage = w.wallet.storage();
    let theirs = template(owner, "their-template");
    theirs.fetch_one(&w.program.0).await.unwrap();
    let list = w
        .wallet
        .list_actions(list_args(), Some("gate.local"))
        .await
        .unwrap();
    let rules = action_rules(storage, me).await.unwrap();
    assert_eq!(
        listed(serde_json::to_value(list).unwrap(), &rules),
        vec![("unsigned".to_string(), Some(RECEIVED_PENDING.to_string()))]
    );
}

/// #221: a 0.15 record naming another user's signed action, by txid or
/// reference, answers for that owner only and never enters our action rules.
#[tokio::test]
async fn another_users_015_records_never_reach_our_rules() {
    // The 0.15 table is on the store before the other program writes.
    let alone = one_wallet().await;
    a_015_rule_table(alone.wallet.storage()).await;
    let w = another_program_writes(alone).await;
    let (me, owner) = w.ids();
    let storage = w.wallet.storage();
    let by_reference = fixture_txid(0xc4);
    coin(&w.program, w.owner, &by_reference, true, None, 1_000, 1).await;
    for (txid, reference) in [
        (Some(w.txid.to_ascii_uppercase()), None),
        (None, Some(format!("ref-{}", &by_reference[..8]))),
    ] {
        let record = sqlx::query(
            "INSERT INTO spend_gate_actions (txid, rule, recorded_at, reference) VALUES (?, ?, 0, ?)",
        )
        .bind(txid)
        .bind(RECEIVED_PENDING)
        .bind(reference);
        w.program.write(record).await;
    }
    let theirs = action_rules(storage, owner).await.unwrap();
    assert_eq!(
        theirs.by_txid,
        HashMap::from([
            (w.txid, RECEIVED_PENDING.to_string()),
            (by_reference, RECEIVED_PENDING.to_string()),
        ])
    );
    let ours = action_rules(storage, me).await.unwrap();
    assert!(ours.by_txid.is_empty(), "{:?}", ours.by_txid);
    assert!(ours.by_template.is_empty(), "{:?}", ours.by_template);
}

/// #221: another user's frozen coin is not in this user's frozen set, and
/// this user's own frozen coin is still held frozen; the record's count
/// stays every user's. The feed's two events are delivered while the wallet
/// is alone on its store (a delivery is a write of the library's, which
/// refuses once the other program has added its user); the other program's
/// coin then stands at the first frozen outpoint.
#[tokio::test]
async fn another_users_frozen_coin_is_not_in_our_frozen_set() {
    let mine = fixture_txid(0xc3);
    let alone = one_wallet().await;
    freeze(alone.wallet.storage(), &theirs(), 7).await;
    freeze(alone.wallet.storage(), &mine, 8).await;
    coin(
        alone.wallet.storage(),
        alone.me,
        &mine,
        false,
        None,
        6_000,
        3,
    )
    .await;
    let w = another_program_writes(alone).await;
    let (me, owner) = w.ids();
    let storage = w.wallet.storage();
    let frozen = |user| crate::tracker_host::frozen_outpoints(storage, user);
    let set = |txid: &str| std::collections::HashSet::from([(txid.to_string(), 0)]);
    assert_eq!(frozen(me).await.unwrap(), set(&mine));
    assert_eq!(frozen(owner).await.unwrap(), set(&w.txid));
    assert_eq!(crate::tracker_host::frozen_count(storage).await.unwrap(), 2);
    let gate = opts(1, true).with_allow_received(true);
    let a = my_assessment(&w, me, &gate).await;
    assert!(a.offered.is_empty());
    assert_eq!(
        (
            a.held.len(),
            a.held[0].word.as_str(),
            a.held[0].reason.as_str()
        ),
        (1, "frozen", "frozen: never offered")
    );
}
