//! A broadcaster's answer that is no take, at this wallet's door (#746): the
//! binary serves a wallet of one mined coin; a local server stands for Arcade
//! and gives every post the row's answer; it and both chain indexes answer 404
//! to every question about the payment (absent everywhere), and the two
//! explorers a post also goes to are behind a closed proxy, so they never
//! answer.

use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

use super::wire_support::{header_stub, serve_local};
use super::{on_runtime, one_coin, COIN, ENVIRONMENT};

/// The answers: a 400 whose body is empty, plain text or a document with no
/// reason, or that tells of a timeout, or of a payment not final yet; a stated
/// reason under two other statuses; a refusing word for another transaction;
/// and the control, a 400 that states its reason.
const ANSWERS: [(&str, u16, &str); 9] = [
    ("empty", 400, ""),
    ("plain text", 400, "upstream said PLAINWORDS"),
    ("no reason", 400, r#"{"status":400}"#),
    (
        "a timeout beside 465",
        400,
        r#"{"status":465,"title":"Fee too low","detail":"validation timed out"}"#,
    ),
    (
        "not final",
        400,
        r#"{"status":476,"title":"Not final","detail":"STATEDREASON"}"#,
    ),
    (
        "a reason under 422",
        422,
        r#"{"status":465,"title":"Fee too low","detail":"STATEDREASON"}"#,
    ),
    (
        "a reason under 465",
        465,
        r#"{"status":465,"title":"Fee too low","detail":"STATEDREASON"}"#,
    ),
    (
        "a word for another payment",
        200,
        r#"{"txid":"bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22","txStatus":"REJECTED"}"#,
    ),
    (
        "a reason",
        400,
        r#"{"status":465,"title":"Fee too low","detail":"STATEDREASON"}"#,
    ),
];

/// The root of every header but the coin's.
const ROOT: &str = "1111111111111111111111111111111111111111111111111111111111111111";

/// A `serve` of the scene's, stopped when the scene ends.
struct Served(Child);

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The binary on the wallet in `dir`, its services at `arcade` and `headers`.
fn binary(dir: &std::path::Path, root: &str, arcade: &str, headers: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bsv-wallet"));
    cmd.current_dir(dir).args(["--db", "wallet.db"]);
    for (name, value) in ENVIRONMENT {
        match value {
            Some(value) => cmd.env(name, value),
            None => cmd.env_remove(name),
        };
    }
    for (name, value) in [
        ("ROOT_KEY", root),
        ("CHAINTRACKS_URL", headers),
        ("ARC_URL", arcade),
        ("WOC_BASE", arcade),
        ("BITAILS_BASE", arcade),
        ("NO_PROXY", "127.0.0.1"),
        ("ALLOWED_ORIGINS", "app.example"),
        ("BSV_WALLET_BROADCAST_VERIFY_ATTEMPTS", "1"),
        ("BSV_WALLET_BROADCAST_VERIFY_DELAY_MS", "0"),
    ] {
        cmd.env(name, value);
    }
    cmd
}

fn said(out: &std::process::Output) -> String {
    let words = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    format!(
        "{:?} {} {}",
        out.status.code(),
        words(&out.stdout),
        words(&out.stderr)
    )
}

async fn scene(name: &str, code: u16, body: &'static str) {
    let (dir, root, storage, coin) = one_coin().await;
    let headers = header_stub(false, [(870_800, coin.clone())].into(), ROOT).await;
    let posts = Arc::new(AtomicUsize::new(0));
    let counted = posts.clone();
    let refuse = move || async move {
        counted.fetch_add(1, Ordering::SeqCst);
        let json = [(axum::http::header::CONTENT_TYPE, "application/json")];
        (StatusCode::from_u16(code).unwrap(), json, body)
    };
    let absent = Router::new()
        .route("/tx", axum::routing::post(refuse))
        .fallback(|| async {
            (
                StatusCode::NOT_FOUND,
                axum::Json(json!({"error": "not found"})),
            )
        });
    let arcade = serve_local(absent).await;
    let root = root.to_hex();
    let run = |args: &[&str]| {
        let mut cmd = binary(dir.path(), &root, &arcade, &headers);
        said(
            &cmd.env("TRACKER_AGE_SECS", "1")
                .args(args)
                .output()
                .unwrap(),
        )
    };
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port().to_string();
    drop(socket);
    let mut cmd = binary(dir.path(), &root, &arcade, &headers);
    cmd.args(["--port", &port, "serve"]).stdout(Stdio::null());
    let _served = Served(cmd.spawn().unwrap());
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let base = format!("http://127.0.0.1:{port}");
    for _ in 0..100 {
        if http.get(format!("{base}/health")).send().await.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let pay = |sats: i64| {
        let args = json!({"description": "a payment", "options": {"acceptDelayedBroadcast": false},
            "outputs": [{"lockingScript": "51", "satoshis": sats, "outputDescription": "the payment"}]});
        let call = http.post(format!("{base}/createAction")).json(&args);
        async move {
            let answer = call
                .header("origin", "http://app.example")
                .send()
                .await
                .unwrap();
            let status = answer.status().as_u16();
            let mut body: Value = answer.json().await.unwrap();
            body.as_object_mut().unwrap().remove("tx");
            (status, body)
        }
    };
    println!("==== {name}: {code} {body}");
    let (created, answer) = pay(1_000).await;
    println!("createAction {created} {answer:#}");
    let state = || async {
        let row: (String, String, String, i64, Option<String>) = sqlx::query_as(
            "SELECT t.txid, t.status, r.status, o.spendable, s.txid FROM transactions t \
             JOIN proven_tx_reqs r ON r.txid = t.txid JOIN outputs o ON o.txid = ? \
             LEFT JOIN transactions s ON s.transaction_id = o.spent_by WHERE t.is_outgoing = 1",
        )
        .bind(&coin)
        .fetch_one(storage.pool())
        .await
        .unwrap();
        row
    };
    let first = state().await;
    println!("state {first:?}");
    let txid = first.0.clone();
    // The payment lives, waits to be offered again and is held with its coin.
    let kept = (
        txid.clone(),
        "sending".into(),
        "unsent".into(),
        0,
        Some(txid.clone()),
    );
    assert_eq!(first, kept, "{name}");
    assert_eq!(
        answer["broadcast"]["held"]["road"], "createAction",
        "{name}"
    );
    // A stated reason waits the hour of an answered post, every other answer
    // the minute after which silent broadcasters are asked again.
    let hint = &answer["broadcast"]["hint"];
    let stated = name == "a reason";
    let paced = [json!("serviceError"), json!(1)];
    let paced = if stated {
        [json!("invalidTx"), json!(60)]
    } else {
        paced
    };
    let said = [hint["outcome"].clone(), hint["nextReaskMinutes"].clone()];
    assert_eq!(said, paced, "{name}");
    let word = http.get(format!("{base}/tx/{txid}")).send().await.unwrap();
    let word: Value = word.json().await.unwrap();
    println!("GET /tx {word}");
    // A second payment has no coin: the 402 names the one that is held.
    let (status, short) = pay(COIN - 500).await;
    println!("402 {short:#}");
    println!(
        "ROW {name} | createAction {created} | payment {} | held {} | next createAction {status}, {} sats offered | GET /tx {}, held {} | hint {} {}",
        first.1, answer["broadcast"]["held"]["road"], short["offeredSatoshis"], word["word"],
        !word["held"].is_null(), said[0], said[1],
    );
    assert_eq!(status, 402, "{name}");
    assert_eq!(short["held"][0]["outpoint"], format!("{coin}.0"), "{name}");
    println!("held {}", run(&["actions", "--held"]));
    println!("release-held {}", run(&["release-held", &txid]));
    let refused = run(&["release-held", &txid, "--execute"]);
    println!("release-held --execute {refused}");
    assert!(refused.starts_with("Some(1) "), "{name}: {refused}");
    assert!(refused.contains("never answered"), "{name}: {refused}");
    for _ in 0..2 {
        use bsv_wallet_toolbox::WriteOne;
        sqlx::query(
            "UPDATE proven_tx_reqs SET created_at = datetime(created_at, '-1 hour'), \
             updated_at = datetime(updated_at, '-1 hour'), history = json_set(history, '$.offers.lastAt', '2026-01-01T00:00:00Z') WHERE txid = ?",
        )
        .bind(&txid)
        .write_on(&storage)
        .await
        .unwrap();
        // A post nobody answered leaves every broadcaster alone for a while.
        sqlx::query(
            "UPDATE monitor_state SET updated_at = datetime(updated_at, '-2 hours') \
             WHERE key = 'broadcasters_silent'",
        )
        .write_on(&storage)
        .await
        .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        println!("tick {}", run(&["tick"]));
        println!(
            "posts {} state {:?}",
            posts.load(Ordering::SeqCst),
            state().await
        );
    }
    let refused = run(&["release-held", &txid, "--execute"]);
    println!("release-held --execute, later {refused}");
    assert!(refused.starts_with("Some(1) "), "{name}: {refused}");
    assert!(refused.contains("Its hold stays"), "{name}: {refused}");
    assert_eq!(
        posts.load(Ordering::SeqCst),
        3,
        "{name}: offered again twice"
    );
    assert_eq!(state().await, kept, "{name}");
}

#[test]
fn no_answer_of_arcades_alone_frees_a_coin_or_ends_a_payment() {
    on_runtime(|| async {
        for (name, code, body) in ANSWERS {
            scene(name, code, body).await;
        }
    });
}
