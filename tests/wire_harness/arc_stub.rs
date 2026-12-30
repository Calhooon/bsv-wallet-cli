//! The `funded` worlds' local ARC (#147): it takes every post as the
//! toolbox's classic ARC client sends it and logs each request it takes.

use axum::extract::State;
use axum::routing::{get, post};
use axum::Router;
use bsv_sdk::transaction::{Beef, Transaction};

use crate::wire_support::serve_local;

/// The requests a world's local ARC took: each one's path and the txids
/// its body carried (a BEEF's transactions in order, or a raw
/// transaction's own), read by the cases that count posts (#147).
pub(crate) type ArcPosts = std::sync::Arc<std::sync::Mutex<Vec<(String, Vec<String>)>>>;

/// The path of an entry a scene puts in [`ArcPosts`] itself: every later post
/// is answered `DOUBLE_SPEND_ATTEMPTED` naming that entry's transaction,
/// whichever one the post carried, and logged under `refused`.
pub(crate) const DOUBLE_SPEND_OF: &str = "double spend of";

/// A local ARC that takes every post (the mock services'
/// `post_beef_success`, over the wire: the server's state holds the real
/// `Services`): `POST /v1/tx` answers `SEEN_ON_NETWORK` for the posted
/// transaction, the BEEF's subject or the raw or EF transaction's own txid;
/// `GET /v1/tx/{txid}` answers the same for a txid it took. Every other
/// request is a 404. Each post, and each request refused, is logged in
/// `posts`; a status read of a transaction it took is not.
pub(crate) async fn arc_stub(posts: ArcPosts) -> String {
    let app = Router::new()
        .route("/v1/tx", post(take))
        .route("/v1/tx/{txid}", get(status))
        .fallback(other)
        .with_state(posts);
    serve_local(app).await
}

/// A post's transaction bytes: a JSON body's `rawTx` hex, else the body.
fn bytes_of(body: &[u8]) -> Vec<u8> {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["rawTx"].as_str().and_then(|h| hex::decode(h).ok()))
        .unwrap_or_else(|| body.to_vec())
}

/// The txid the stub answers: the BEEF's subject or the raw transaction's
/// own txid, raw or EF (empty for anything else).
fn answered(bytes: &[u8]) -> String {
    match Beef::from_binary(bytes) {
        Ok(beef) => beef
            .txs()
            .last()
            .map(|t| t.txid().to_string())
            .unwrap_or_default(),
        Err(_) => Transaction::from_binary(bytes)
            .or_else(|_| Transaction::from_ef(bytes))
            .as_ref()
            .map(Transaction::id)
            .unwrap_or_default(),
    }
}

/// The txids the log records: a BEEF's transactions in order, else the one
/// transaction, raw or EF.
fn txids(body: &[u8]) -> Vec<String> {
    let bytes = bytes_of(body);
    if let Ok(beef) = Beef::from_binary(&bytes) {
        return beef.txs().iter().map(|t| t.txid().to_string()).collect();
    }
    Transaction::from_binary(&bytes)
        .or_else(|_| Transaction::from_ef(&bytes))
        .as_ref()
        .map(Transaction::id)
        .into_iter()
        .collect()
}

/// `POST /v1/tx`: taken, logged.
async fn take(
    State(posts): State<ArcPosts>,
    body: axum::body::Bytes,
) -> axum::Json<serde_json::Value> {
    let txid = answered(&bytes_of(&body));
    let refused = posts.lock().unwrap().iter().find_map(|(path, named)| {
        let named = named.first().filter(|_| path == DOUBLE_SPEND_OF)?;
        Some(named.clone())
    });
    if let Some(named) = refused {
        let refusing = ("refused".to_string(), txids(&body));
        posts.lock().unwrap().push(refusing);
        return axum::Json(
            serde_json::json!({"txid": named, "txStatus": "DOUBLE_SPEND_ATTEMPTED",
                "competingTxs": ["dd".repeat(32)]}),
        );
    }
    posts
        .lock()
        .unwrap()
        .push(("/v1/tx".to_string(), txids(&body)));
    axum::Json(serde_json::json!({"txid": txid, "txStatus": "SEEN_ON_NETWORK"}))
}

/// `GET /v1/tx/{txid}`: what it said of a transaction it took, else the
/// logged 404.
async fn status(
    State(posts): State<ArcPosts>,
    axum::extract::Path(txid): axum::extract::Path<String>,
) -> Result<axum::Json<serde_json::Value>, axum::http::StatusCode> {
    let mut log = posts.lock().unwrap();
    if log
        .iter()
        .any(|(path, ids)| path == "/v1/tx" && ids.contains(&txid))
    {
        return Ok(axum::Json(
            serde_json::json!({"txid": txid, "txStatus": "SEEN_ON_NETWORK"}),
        ));
    }
    log.push((format!("/v1/tx/{txid}"), Vec::new()));
    Err(axum::http::StatusCode::NOT_FOUND)
}

/// Any other request: a 404, logged.
async fn other(
    State(posts): State<ArcPosts>,
    uri: axum::http::Uri,
    body: axum::body::Bytes,
) -> axum::http::StatusCode {
    posts
        .lock()
        .unwrap()
        .push((uri.path().to_string(), txids(&body)));
    axum::http::StatusCode::NOT_FOUND
}
