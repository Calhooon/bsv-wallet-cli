//! OF TWO PAYMENTS THAT SPEND ONE COIN, ONE IS COUNTED AND OFFERED (#746), at
//! the served doors: each bundle honest on its own, neither payment proven.
//! Which one is the wallet library's rule; this wallet carries its answer.
//! Every scene is a transcript: the whole answers, a name for each txid.

use bsv_wallet_cli::server::handlers::create_action_args;
use bsv_wallet_cli::spend_gate::{create_action_from, GateOptions};
use bsv_wallet_toolbox::{Chain, MonitorStorage, Services, ServicesOptions};
use std::sync::Arc;

use super::*;
use crate::wire_support::header_stub;

/// The word that names coins, and a coin a caller names (#746).
#[path = "named_word.rs"]
mod named_word;

/// The root of every block no transaction of a scene is in.
const OTHER_ROOT: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

/// The library's sentence of a payment that waits for another one: `{waits}`
/// in the transcripts.
const HELD_BESIDE: &str = "The payment is valid and held: another transaction is counted in its \
    place, which spends a coin that it, or a payment it is built on, spends. It will be counted \
    once that one ends or its own proof is checked; the payer has nothing more to do.";

/// A served wallet, the payments of a scene by their names, and what was told.
struct Story {
    scene: Scene,
    maker: Transaction,
    named: Vec<(&'static str, Transaction)>,
    told: Vec<String>,
}

impl Story {
    /// A wallet whose headers have the block of `maker` and of every payment.
    async fn new(
        named: Vec<(&'static str, Transaction)>,
        maker: Transaction,
        keys: &Paying,
    ) -> Self {
        crate::seal::seal_network();
        let all = [&maker].into_iter().chain(named.iter().map(|(_, tx)| tx));
        let blocks: Vec<_> = (DEEP..).zip(all.map(Transaction::id)).collect();
        let roots: Vec<_> = blocks.iter().map(|(at, id)| (*at, id.as_str())).collect();
        let storage = rooted_store(&keys.root, Some(&roots)).await;
        let headers = header_stub(false, blocks.into_iter().collect(), OTHER_ROOT).await;
        let options = ServicesOptions::mainnet().with_chaintracks_url(headers);
        let services = Services::with_options(Chain::Main, options).unwrap();
        let posts = Arc::new(accepting());
        let (wallet, app) = served_over(&keys.root, storage, posts, services).await;
        let scene = Scene {
            sender: keys.sender.clone(),
            wallet,
            app,
        };
        Self {
            scene,
            maker,
            named,
            told: Vec::new(),
        }
    }

    /// The first spends two coins and pays 4,000, the second one of them and
    /// pays 4,500; the rival spends the other one and pays nobody here.
    async fn pair() -> Self {
        let (keys, maker) = (Paying::new(), maker());
        let first = made(&[(&maker, 0), (&maker, 1)], &[(4_000, keys.lock())]);
        let second = made(&[(&maker, 0)], &[(4_500, keys.lock())]);
        let rival = made(&[(&maker, 1)], &[(900, anyone())]);
        let named = vec![("first", first), ("second", second), ("rival", rival)];
        Self::new(named, maker, &keys).await
    }

    /// [`Self::pair`], both taken to the door.
    async fn both() -> Self {
        let mut story = Self::pair().await;
        story.brings("first").await;
        story.brings("second").await;
        story.told.clear();
        story
    }

    /// A fresh [`Self::both`] that goes on with this transcript.
    async fn again(self) -> Self {
        let told = self.told;
        Self {
            told,
            ..Self::both().await
        }
    }

    fn tx(&self, name: &str) -> &Transaction {
        &self.named.iter().find(|(of, _)| *of == name).unwrap().1
    }

    /// The payment `name` over its parent's proof, as a BEEF and its atomic form.
    fn unproven(&self, name: &str) -> [Vec<u8>; 2] {
        let rows = [(&self.maker, Some(DEEP)), (self.tx(name), None)];
        [bundle(&rows), atomic(&rows)]
    }

    /// `line`, each txid by its name.
    fn by_name(&self, line: String) -> String {
        let names = self.named.iter().map(|(name, tx)| (*name, tx.id()));
        let all = names.chain([("maker", self.maker.id())]);
        all.fold(line, |line, (name, txid)| {
            let line = line.replace(&txid, name);
            line.replace(&txid.to_uppercase(), &name.to_uppercase())
        })
    }

    fn say(&mut self, line: String) {
        self.told.push(self.by_name(line));
    }

    /// The answer of `body` at `route`.
    async fn asks(&mut self, what: &str, route: &str, body: Value) -> Value {
        let (status, body) = post_to(&self.scene.app, route, body).await;
        self.say(format!("{what}: {} {body}", status.as_u16()));
        body
    }

    async fn takes_in(&mut self, what: &str, tx: Vec<u8>, output: Value) {
        let body = json!({ "tx": tx, "outputs": [output], "description": "a payment in" });
        self.asks(what, "/internalizeAction", body).await;
    }

    /// The payment `name` at the receive door, unproven.
    async fn brings(&mut self, name: &str) {
        let ([_, tx], output) = (self.unproven(name), self.scene.payment(0));
        self.takes_in(name, tx, output).await;
    }

    /// The transaction `name` at the receive door with its own proof.
    async fn proves(&mut self, name: &str) {
        let at = self.named.iter().position(|(of, _)| *of == name).unwrap();
        let at = DEEP + 1 + u32::try_from(at).unwrap();
        let tx = atomic(&[(self.tx(name), Some(at))]);
        let output = match name {
            "rival" => insertion(0, "theirs"),
            _ => self.scene.payment(0),
        };
        self.takes_in(&format!("{name}, proven"), tx, output).await;
    }

    /// What each door reads of the payments now.
    async fn looks(&mut self) {
        let listed = json!({ "basket": "default" });
        let (_, listed) = post_to(&self.scene.app, "/listOutputs", listed).await;
        let coins = listed["outputs"].as_array().unwrap().iter();
        let coins = coins.map(|coin| (coin["outpoint"].as_str().unwrap(), &coin["satoshis"]));
        let mut coins: Vec<_> = coins
            .map(|(coin, satoshis)| self.by_name(format!("{coin}={satoshis}")))
            .collect();
        coins.sort();
        let asked = json!({ "labels": [], "limit": 100 });
        let (_, actions) = post_to(&self.scene.app, "/listActions", asked).await;
        let counted = balance(&self.scene.wallet).await;
        self.say(format!("  balance {counted}; listed {}", coins.join(" ")));
        for (name, tx) in self.named.clone() {
            let actions = actions["actions"].as_array().unwrap().iter();
            let its = actions.filter(|action| action["txid"] == json!(tx.id()));
            let its: Vec<_> = its.map(|action| action["status"].to_string()).collect();
            let (status, body) = get_from(&self.scene.app, &format!("/tx/{}", tx.id())).await;
            if its.is_empty() && status != 200 {
                continue;
            }
            let (word, its) = (&body["word"], its.join(","));
            self.say(format!(
                "  {name}: action {its}, GET /tx {} {word}",
                status.as_u16()
            ));
        }
        // More than any scene holds: who waits, and why.
        for word in [None, Some("received")] {
            let (_, short) =
                post_to(&self.scene.app, "/createAction", self.action(90_000, word)).await;
            assert_eq!(short["code"], "INSUFFICIENT_FUNDS", "{short}");
            for held in short["held"].as_array().unwrap() {
                let (coin, why) = (&held["outpoint"], &held["reason"]);
                self.say(format!("  402 under {word:?}: {coin} {why}"));
            }
        }
    }

    fn action(&self, satoshis: u64, word: Option<&str>) -> Value {
        let mut body = json!({
            "description": "an action beside a pair",
            "outputs": [{ "lockingScript": hex::encode(other_lock()), "satoshis": satoshis,
                "outputDescription": "an output" }],
            "options": { "signAndProcess": false, "randomizeOutputs": false,
                "acceptDelayedBroadcast": false },
        });
        if let Some(word) = word {
            body["allowPending"] = json!(word);
        }
        body
    }

    /// The coins an action holds.
    async fn spent(&self) -> Vec<String> {
        let spent = "SELECT txid || '.' || vout FROM outputs \
                     WHERE spent_by IS NOT NULL AND txid <> '' ORDER BY 1";
        let pool = self.scene.wallet.storage().pool();
        sqlx::query_scalar(spent).fetch_all(pool).await.unwrap()
    }

    /// `body` at `/createAction` or `/signAction`: the refusal whole, or the
    /// coins the action spends, and its signed transaction as `name`.
    async fn acts(&mut self, what: &str, route: &str, body: Value, name: &'static str) -> Value {
        let spent = self.spent().await;
        let (status, body) = post_to(&self.scene.app, route, body).await;
        if status != 200 {
            self.say(format!("{what}: {} {body}", status.as_u16()));
            return body;
        }
        let mut took = self.spent().await;
        took.retain(|coin| !spent.contains(coin));
        let mut took: Vec<_> = took.into_iter().map(|coin| self.by_name(coin)).collect();
        took.sort();
        if let Ok(tx) = serde_json::from_value::<Vec<u8>>(body["tx"].clone()) {
            self.named
                .push((name, Transaction::from_atomic_beef(&tx).unwrap()));
        }
        let kind = if body["txid"].is_string() {
            "signed"
        } else {
            "unsigned"
        };
        self.say(format!("{what}: 200 {kind}, takes [{}]", took.join(" ")));
        body
    }

    /// An action of `satoshis` that names `coin` of `name`, and brings `beef`.
    async fn names(
        &mut self,
        (what, name): (&str, &str),
        satoshis: u64,
        beef: Option<Vec<u8>>,
        word: Option<&str>,
    ) -> Value {
        let txid = match name {
            "maker" => self.maker.id(),
            name => self.tx(name).id(),
        };
        let mut body = self.action(satoshis, word);
        body["inputs"] = json!([{ "outpoint": format!("{txid}.0"),
            "inputDescription": "a named coin", "unlockingScriptLength": 107 }]);
        if let Some(beef) = beef {
            body["inputBEEF"] = json!(beef);
        }
        self.acts(what, "/createAction", body, "").await
    }

    /// An action of the wallet's own that spends the coin the pair shares.
    async fn starts_own(&mut self, satoshis: u64, word: Option<&str>) -> Value {
        let beef = bundle(&[(&self.maker, Some(DEEP))]);
        let what = format!("an own action of {satoshis} names the shared coin");
        self.names((&what, "maker"), satoshis, Some(beef), word)
            .await
    }

    /// The unsigned `action` signed; its first input is the named one or ours.
    async fn signs(&mut self, action: &Value, named: bool, name: &'static str) {
        let spends = if named {
            json!({ "0": { "unlockingScript": "00" } })
        } else {
            json!({})
        };
        let reference = &action["signableTransaction"]["reference"];
        let body = json!({ "reference": reference, "spends": spends,
            "options": { "acceptDelayedBroadcast": false } });
        self.acts("  signed", "/signAction", body, name).await;
    }

    /// The prepared action `made` sent by its name.
    async fn sends(&mut self, made: &Value) {
        let body = json!({ "description": "sends what is prepared",
            "options": { "sendWith": [made["txid"]] } });
        self.asks("sendWith", "/createAction", body).await;
    }

    /// The transcript is the one `one_offered.txt` keeps under `name`.
    fn is(&self, name: &str) {
        self.kept(include_str!("one_offered.txt"), name);
    }

    /// The transcript is the one the text `kept` has under `name`.
    fn kept(&self, kept: &str, name: &str) {
        let told = self.told.join("\n").replace(HELD_BESIDE, "{waits}");
        println!("== {name}\n{told}\n== end");
        let kept = kept.split("== ");
        let kept = kept.filter_map(|scene| scene.split_once('\n'));
        let kept: BTreeMap<_, _> = kept.collect();
        let kept = kept.get(name).map(|lines| lines.trim_end());
        assert_eq!(Some(told.as_str()), kept, "{name}");
    }
}

/// The pair, one after the other, then the second presented again; (i) a mined
/// transaction takes the first one's other coin, and the library's proof pass
/// ends it; (ii) the second's own proof.
#[tokio::test]
async fn of_a_pair_at_the_receive_door_one_is_counted_until_it_is_decided() {
    for decided in ["rival", "second"] {
        let mut story = Story::pair().await;
        story.brings("first").await;
        story.looks().await;
        story.brings("second").await;
        story.looks().await;
        story.brings("second").await;
        story.proves(decided).await;
        story.looks().await;
        story.brings("second").await;
        story.brings("first").await;
        let storage = story.scene.wallet.storage();
        storage.synchronize_transaction_statuses().await.unwrap();
        story.say("the proof pass".into());
        story.looks().await;
        story.is(decided);
    }
}

/// (iii) An action of the wallet's own that spends the coin stands ahead of a
/// payment received before it or after, signed or not; and behind a payment
/// another action is built on already.
#[tokio::test]
async fn an_own_action_stands_ahead_of_a_payment_nothing_is_built_on() {
    let mut story = Story::pair().await;
    let own = story.starts_own(500, None).await;
    story.brings("second").await;
    story.looks().await;
    story.signs(&own, true, "own").await;
    story.brings("second").await;
    story.looks().await;
    story.is("own first");

    let mut story = Story::pair().await;
    story.brings("second").await;
    let spend = story.action(1_000, Some("received"));
    let spend = story
        .acts("a spend of 1000", "/createAction", spend, "")
        .await;
    story.signs(&spend, false, "over").await;
    let own = story.starts_own(500, None).await;
    story.signs(&own, true, "own").await;
    story.looks().await;
    story.is("own late");
}

/// An action that is itself the second spender: refused by name.
#[tokio::test]
async fn an_action_that_is_the_second_spender_is_refused_by_name() {
    let word = Some("received");
    let mut story = Story::pair().await;
    story.brings("second").await;
    story.starts_own(12_000, word).await;
    story.starts_own(9_000, word).await;
    story.is("beside an unproven one");

    let mut story = Story::pair().await;
    story.proves("second").await;
    for satoshis in [12_000, 9_000] {
        story.starts_own(satoshis, word).await;
    }
    story.is("beside a mined one");

    // Built on a payment whose child was mined when it was spent.
    let (keys, maker) = (Paying::new(), maker());
    let below = made(&[(&maker, 0)], &[(1_000, keys.lock()), (8_000, anyone())]);
    let child = made(&[(&below, 1)], &[(6_000, keys.lock())]);
    let txid = child.id();
    let named = vec![("below", below), ("child", child)];
    let mut story = Story::new(named, maker, &keys).await;
    let ([_, tx], output) = (story.unproven("below"), insertion(0, "apart"));
    story.takes_in("below", tx, output).await;
    story.proves("child").await;
    let mut spend = story.action(1_000, word);
    spend["options"] = json!({ "noSend": true });
    let what = "a spend of 1000";
    let over = story.acts(what, "/createAction", spend, "over").await;
    story.sends(&over).await;
    let storage = story.scene.wallet.storage();
    assert!(storage.demote_stale_proof(&txid).await.unwrap());
    story.say("the child's proof is taken back".into());
    story.starts_own(11_000, word).await;
    story.is("below a proof taken back");
}

/// EACH ROAD to a coin at this wallet's doors, for 4,200: only the second
/// payment's 4,500 covers it, and the second waits. The gate hands that coin
/// to the library on every one; who keeps it back is the library.
#[tokio::test]
async fn no_road_but_a_named_input_reaches_the_coin_that_waits() {
    for word in [None, Some("received")] {
        let mut story = Story::both().await;
        let plain = story.action(4_200, word);
        story.acts("unsigned", "/createAction", plain, "").await;

        let mut story = story.again().await;
        let mut unsent = story.action(4_200, word);
        unsent["options"] = json!({ "noSend": true });
        story.acts("noSend", "/createAction", unsent, "").await;

        let mut story = story.again().await;
        let mut sent = story.action(4_200, word);
        sent["options"] = json!({ "acceptDelayedBroadcast": false });
        story.acts("sent", "/createAction", sent, "").await;

        let mut story = story.again().await;
        let body = serde_json::from_value(story.action(1_000, word)).unwrap();
        let (args, pending) = create_action_args(body).unwrap();
        let gate = GateOptions::default().with_allow_pending(pending);
        let from = [(story.tx("second").id(), 0)];
        let wallet = &story.scene.wallet;
        let made = create_action_from(wallet, args, "test.local", &gate, &from).await;
        let made = made.map(|made| made.signable_transaction.is_some());
        story.say(format!("--from: {made:?}"));
        story.is(&format!("roads under {word:?}"));
    }

    // The library's known limit: a coin named in `inputs` is given to the call.
    let mut story = Story::pair().await;
    story.brings("first").await;
    let ([_, tx], output) = (story.unproven("second"), insertion(0, "apart"));
    story.takes_in("second, in a basket", tx, output).await;
    let listed = json!({ "basket": "apart" });
    story.asks("the basket", "/listOutputs", listed).await;
    for word in [None, Some("received")] {
        let what = format!("named in inputs under {word:?}");
        story.names((&what, "second"), 1_000, None, word).await;
    }
    story.is("named in inputs");

    // Taken while the second stood alone: it keeps its place, the first waits.
    for prepared in [true, false] {
        let mut story = Story::pair().await;
        story.brings("second").await;
        let mut over = story.action(4_200, Some("received"));
        if prepared {
            over["options"] = json!({ "noSend": true });
        }
        let over = story
            .acts("over the second alone", "/createAction", over, "over")
            .await;
        story.brings("first").await;
        if prepared {
            story.sends(&over).await;
        } else {
            story.signs(&over, false, "over").await;
        }
        story.looks().await;
        story.is(if prepared { "sendWith" } else { "signed later" });
    }

    let mut story = Story::both().await;
    let coin = format!("{}.0", story.tx("second").id());
    let body = json!({ "basket": "default", "output": coin });
    story
        .asks("relinquishOutput", "/relinquishOutput", body)
        .await;
    story.looks().await;
    story.is("relinquished");
}
