//! THE WORD THAT NAMES COINS, AND A COIN A CALLER NAMES (#746), at the served
//! `createAction`: what each is given and what each is refused. Both are the
//! wallet library's answers; this wallet carries them. Each scene is a
//! transcript, kept in `named_word.txt`.

use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
use bsv_wallet_toolbox::{ReceivedTake, WalletStorageProvider};

use super::*;

const TAKES: [ReceivedTake; 3] = [
    ReceivedTake::Node,
    ReceivedTake::NodeCounted,
    ReceivedTake::CheckedProof,
];

impl Story {
    /// The transcript is the one `named_word.txt` keeps under `name`.
    fn keeps(&self, name: &str) {
        self.kept(include_str!("named_word.txt"), name);
    }

    /// P1 pays 4,000 and P2 pays 9,000 and 900; C is the wallet's change of an
    /// action that spent P2's 9,000, sent. No block holds any, a node holds
    /// all; then the store asks for `take`.
    async fn lines(take: ReceivedTake) -> Self {
        let (keys, maker) = (Paying::new(), maker());
        let p1 = made(&[(&maker, 0)], &[(4_000, keys.lock())]);
        let p2 = made(&[(&maker, 1)], &[(9_000, keys.lock()), (900, keys.lock())]);
        let mut story = Self::new(vec![("P1", p1), ("P2", p2)], maker, &keys).await;
        story.brings("P1").await;
        let [_, tx] = story.unproven("P2");
        let both = [story.scene.payment(0), story.scene.payment(1)];
        let body = json!({ "tx": tx, "outputs": both, "description": "a payment in" });
        story.asks("P2", "/internalizeAction", body).await;
        let spend = story.under(500, story.scope(&[("P2", 0)]));
        let over = story.acts("C", "/createAction", spend, "C").await;
        story.sends(&over).await;
        let storage = story.scene.wallet.storage();
        storage.set_received_take(take).await.unwrap();
        story.told.clear();
        story
    }

    /// `allowPending` that names `coins`.
    fn scope(&self, coins: &[(&str, u32)]) -> Value {
        let coins = coins.iter();
        let coins = coins.map(|(name, vout)| format!("{}:{vout}", self.tx(name).id()));
        json!({ "received": coins.collect::<Vec<_>>() })
    }

    /// A signed action of `satoshis`, not sent, under `word`.
    fn under(&self, satoshis: u64, word: Value) -> Value {
        let mut body = self.action(satoshis, None);
        body["options"] = json!({ "noSend": true });
        body["allowPending"] = word;
        body
    }

    /// An action of 1,000 that spends `coin` by the command's `--from`.
    async fn from(&mut self, what: &str, (name, vout): (&str, u32), word: Value) {
        let body = serde_json::from_value(self.under(1_000, word)).unwrap();
        let (args, pending) = create_action_args(body).unwrap();
        let gate = GateOptions::default().with_allow_pending(pending);
        let from = [(self.tx(name).id(), vout)];
        let wallet = &self.scene.wallet;
        let made = create_action_from(wallet, args, "test.local", &gate, &from).await;
        let made = made.map(|made| made.txid.is_some());
        self.say(format!("{what}: {made:?}"));
    }
}

/// The word, by what it names, for an amount P1 covers and for one that only C
/// could: at every value of `RECEIVED_TAKE`.
#[tokio::test]
async fn a_word_that_names_coins_opens_their_payments() {
    for take in TAKES {
        let mut told = Vec::new();
        for (what, satoshis, coins) in [
            ("(i) 1000, P1 named", 1_000, Some(&[("P1", 0)][..])),
            ("(ii) 6000, P1 named", 6_000, Some(&[("P1", 0)][..])),
            (
                "(iii) 6000, both named",
                6_000,
                Some(&[("P1", 0), ("P2", 1)][..]),
            ),
            ("(iv) 6000, the whole word", 6_000, None),
            ("(v) 6000, no word", 6_000, Some(&[][..])),
        ] {
            let mut story = Story::lines(take).await;
            let word = coins.map_or(json!("received"), |coins| story.scope(coins));
            let spend = story.under(satoshis, word);
            story.acts(what, "/createAction", spend, "made").await;
            told.append(&mut story.told);
        }
        // The command's own road to one coin, `--from`.
        for (named, coins) in [("P1", &[("P1", 0)][..]), ("both", &[("P1", 0), ("P2", 1)])] {
            let mut story = Story::lines(take).await;
            let word = story.scope(coins);
            let what = format!("--from C, {named} named");
            story.from(&what, ("C", 1), word).await;
            told.append(&mut story.told);
        }
        let mut story = Story::named_coins().await;
        story.told = told;
        // Taken in at this value, as the table's payments were not.
        story
            .scene
            .wallet
            .storage()
            .set_received_take(take)
            .await
            .unwrap();
        story.stored("first").await;
        let spend = story.under(1_000, story.scope(&[("first", 0)]));
        story
            .acts("1000, it named", "/createAction", spend, "made")
            .await;
        story.keeps(&format!("the word at {take:?}"));
    }
}

/// The ways an action is made.
fn modes() -> [(&'static str, Value); 4] {
    [
        ("noSend", json!({ "noSend": true })),
        ("unsigned", json!({ "signAndProcess": false })),
        ("delayed", json!({ "acceptDelayedBroadcast": true })),
        ("by default", json!({})),
    ]
}

/// A coin a call names, and what the call brings and says with it.
struct Coin {
    of: (&'static str, u32),
    beef: Option<Vec<u8>>,
    word: Value,
}

impl Story {
    /// `first` and `second` spend one coin and `first` came first; `rival`, in
    /// a block, spends the other one `first` spends. Each pays the wallet, and
    /// has coins anyone spends. `over ...` is built on the one it names.
    async fn named_coins() -> Self {
        let (keys, maker) = (Paying::new(), maker());
        let pays = |satoshis| {
            [
                (satoshis, keys.lock()),
                (3_000, anyone()),
                (1_000, anyone()),
            ]
        };
        let first = made(&[(&maker, 0), (&maker, 1)], &pays(4_000));
        let second = made(&[(&maker, 0)], &pays(4_500));
        let named = vec![
            ("over first", made(&[(&first, 2)], &[(900, anyone())])),
            ("over second", made(&[(&second, 2)], &[(900, anyone())])),
            ("first", first),
            ("second", second),
            ("rival", made(&[(&maker, 1)], &[(900, anyone())])),
            ("stranger", made(&[(&maker, 1)], &[(900, anyone())])),
        ];
        Self::new(named, maker, &keys).await
    }

    /// The maker, in its block, and each of `names`, in none.
    fn rows(&self, names: &[&str]) -> Vec<Row<'_>> {
        let named = names.iter().map(|name| (self.tx(name), None));
        [(&self.maker, Some(DEEP))]
            .into_iter()
            .chain(named)
            .collect()
    }

    /// The payment `name` at the receive door, its second coin to a basket.
    async fn pays_twice(&mut self, name: &str, tx: Vec<u8>) {
        let outputs = [self.scene.payment(0), insertion(1, "apart")];
        let body = json!({ "tx": tx, "outputs": outputs, "description": "a payment in" });
        self.asks(name, "/internalizeAction", body).await;
    }

    async fn stored(&mut self, name: &str) {
        let tx = atomic(&self.rows(&[name]));
        self.pays_twice(name, tx).await;
    }

    /// `first` ends: `rival` is mined, and the library's proof pass reads it.
    async fn first_ends(&mut self) {
        self.proves("rival").await;
        let storage = self.scene.wallet.storage();
        storage.synchronize_transaction_statuses().await.unwrap();
    }

    /// The scene `of`, up to the call that names the coin.
    async fn before(of: &str) -> (Self, Coin) {
        let mut story = Self::named_coins().await;
        story.stored("first").await;
        let (mut word, mut beef) = (json!("received"), None);
        let of = match of {
            "(i) a coin of the one that waits" => {
                story.stored("second").await;
                ("second", 1)
            }
            "(i) a coin of it the store has no row of" => {
                story.stored("second").await;
                beef = Some(bundle(&story.rows(&["second"])));
                ("second", 2)
            }
            "(i) a coin built on it, brought" => {
                story.stored("second").await;
                beef = Some(bundle(&story.rows(&["second", "over second"])));
                ("over second", 0)
            }
            "(ii) a coin of one that ended" => {
                story.stored("second").await;
                story.first_ends().await;
                ("first", 1)
            }
            "(ii) a coin built on it, brought" => {
                story.stored("second").await;
                story.first_ends().await;
                beef = Some(bundle(&story.rows(&["first", "over first"])));
                ("over first", 0)
            }
            "(ii) a coin built on it, stored" => {
                let tx = atomic(&story.rows(&["first", "over first"]));
                story
                    .takes_in("over first", tx, insertion(0, "apart"))
                    .await;
                story.stored("second").await;
                story.first_ends().await;
                ("over first", 0)
            }
            "(ii) a coin brought beside a mined spender" => {
                story.stored("second").await;
                story.first_ends().await;
                beef = Some(bundle(&story.rows(&["stranger"])));
                ("stranger", 0)
            }
            "(iii) a coin of one with a checked proof" => {
                let at = story.named.iter().position(|(of, _)| *of == "second");
                let at = DEEP + 1 + u32::try_from(at.unwrap()).unwrap();
                let tx = atomic(&[(story.tx("second"), Some(at))]);
                story.pays_twice("second", tx).await;
                ("second", 1)
            }
            "(iv) the word names the one that waits" => {
                story.stored("second").await;
                word = story.scope(&[("second", 0)]);
                ("second", 0)
            }
            "(v) it waits, and no node holds it" => {
                let silent = MockWalletServices::builder()
                    .post_beef_response(MockResponse::Success(Vec::new()))
                    .build();
                let storage = story.scene.wallet.storage();
                WalletStorageProvider::set_services(storage, Arc::new(silent));
                story.stored("second").await;
                ("second", 1)
            }
            "(v) it waits, and the word names another" => {
                story.stored("second").await;
                word = story.scope(&[("first", 0)]);
                ("second", 1)
            }
            other => panic!("{other}"),
        };
        story.told.clear();
        (story, Coin { of, beef, word })
    }

    /// The call that names `coin`, and what it left.
    async fn is_named(&mut self, what: &str, coin: Coin, options: &Value) {
        let (name, vout) = coin.of;
        let mut body = self.action(500, None);
        let mut input = json!({ "outpoint": format!("{}.{vout}", self.tx(name).id()),
            "inputDescription": "a named coin" });
        if options["signAndProcess"] == json!(false) {
            input["unlockingScriptLength"] = json!(1);
        } else {
            input["unlockingScript"] = json!("00");
        }
        body["inputs"] = json!([input]);
        body["options"] = options.clone();
        body["allowPending"] = coin.word;
        if let Some(beef) = coin.beef {
            body["inputBEEF"] = json!(beef);
        }
        let told = self.scene.post(what, "/createAction", body).await;
        let answer = if told.status == 200 {
            let signed = told.body["txid"].is_string();
            (if signed { "signed" } else { "unsigned" }).to_string()
        } else {
            told.body.to_string()
        };
        let rows: i64 = told.moved.values().sum();
        let (status, took) = (told.status, told.took.join(" "));
        self.say(format!(
            "{what}: {status} {answer}, {rows} rows, coins [{took}]"
        ));
    }
}

/// A coin a call names, asked of the transaction that made it: one that waits,
/// one that ended, one in a block; each way an action is made.
#[tokio::test]
async fn a_named_coin_is_asked_of_its_maker() {
    let mut told = Vec::new();
    for of in [
        "(i) a coin of the one that waits",
        "(i) a coin of it the store has no row of",
        "(i) a coin built on it, brought",
        "(ii) a coin of one that ended",
        "(ii) a coin built on it, brought",
        "(ii) a coin built on it, stored",
        "(ii) a coin brought beside a mined spender",
        "(iii) a coin of one with a checked proof",
        "(iv) the word names the one that waits",
        "(v) it waits, and no node holds it",
        "(v) it waits, and the word names another",
    ] {
        for (mode, options) in modes() {
            let (mut story, coin) = Story::before(of).await;
            let what = format!("{of}, {mode}");
            story.is_named(&what, coin, &options).await;
            told.append(&mut story.told);
        }
    }
    let (mut story, _) = Story::before("(iv) the word names the one that waits").await;
    story.told = told;
    let word = story.scope(&[("second", 0)]);
    let spend = story.under(4_200, word.clone());
    let what = "(iv) the pick, for what only its coin covers";
    story.acts(what, "/createAction", spend, "made").await;
    story
        .from("(iv) --from its coin", ("second", 0), word)
        .await;
    story.keeps("a named coin");
}

/// A CALLER'S OWN LABEL IS NO WORD: with no `allowPending`, the library's
/// label in either form gives no coin and is on no record, at every value of
/// `RECEIVED_TAKE`; at the default, over a payment that waits there too, one
/// that arrived over a transaction with no proof.
#[tokio::test]
async fn a_callers_own_label_is_no_word() {
    for take in TAKES {
        let (keys, maker) = (Paying::new(), maker());
        let parent = made(&[(&maker, 0)], &[(5_000, anyone())]);
        let paid = made(&[(&parent, 0)], &[(4_000, keys.lock())]);
        let named = vec![("parent", parent), ("paid", paid)];
        let mut story = Story::new(named, maker, &keys).await;
        let txid = story.tx("paid").id();
        let forged = [
            format!("underReceivedRule:{txid}"),
            format!(" UNDERRECEIVEDRULE:{}\t", txid.to_uppercase()),
            "underReceivedRule".to_string(),
            "underReceivedRule:xyz".to_string(),
        ];
        let tx = atomic(&story.rows(&["parent", "paid"]));
        let body = json!({ "tx": tx, "outputs": [story.scene.payment(0)],
            "description": "a payment in", "labels": forged });
        story.asks("paid", "/internalizeAction", body).await;
        let storage = story.scene.wallet.storage();
        storage.set_received_take(take).await.unwrap();

        let mut spend = story.under(1_000, json!(null));
        let plain = spend.clone();
        let plain = story.acts("no label", "/createAction", plain, "own").await;
        for label in &forged {
            let mut spend = spend.clone();
            spend["labels"] = json!([label]);
            let what = format!("{label:?}");
            let told = story.acts(&what, "/createAction", spend, "stolen").await;
            if told == plain {
                *story.told.last_mut().unwrap() = story.by_name(format!("{what}: the same"));
            }
        }
        // A call that only sends hands the library its labels too.
        spend["allowPending"] = json!("received");
        let made = story.acts("prepared", "/createAction", spend, "made").await;
        for label in forged.iter().rev() {
            let body = json!({ "description": "sends what is prepared", "labels": [label],
                "options": { "sendWith": [made["txid"]] } });
            let what = format!("sendWith, {label:?}");
            story.asks(&what, "/createAction", body).await;
        }
        let asked = json!({ "labels": [], "includeLabels": true });
        let (_, actions) = post_to(&story.scene.app, "/listActions", asked).await;
        for action in actions["actions"].as_array().unwrap() {
            story.say(format!(
                "labels of {}: {}",
                action["txid"], action["labels"]
            ));
        }
        story.keeps(&format!("a caller's label at {take:?}"));
    }
}
