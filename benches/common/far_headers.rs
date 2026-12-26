//! A header service some way off (#788): the wallet library's own client over
//! HTTP to a server in this process that takes [`AWAY`] an answer and counts
//! the requests it receives.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::{routing::get, Json, Router};
use bsv_wallet_toolbox::{BlockHeader, Chain, Services, ServicesOptions, WalletServices};
use serde_json::{json, Value};

use super::common::history::History;
use super::common::{header_with_hash, TIP_HEIGHT};

/// How long the service takes an answer.
pub const AWAY: Duration = Duration::from_millis(50);

struct Chainwork {
    /// The coins' blocks: their merkle roots by height.
    roots: HashMap<u32, String>,
    tip: AtomicU32,
    requests: AtomicUsize,
}

pub struct FarHeaders {
    port: u16,
    chain: Arc<Chainwork>,
}

impl Chainwork {
    async fn answer(&self, height: u32) -> Json<Value> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(AWAY).await;
        let root = self.roots.get(&height).cloned();
        let h: BlockHeader = header_with_hash(height, &root.unwrap_or_else(|| "0c".repeat(32)));
        Json(json!({"status": "success", "value": {
            "version": h.version, "previousHash": h.previous_hash, "merkleRoot": h.merkle_root,
            "time": h.time, "bits": h.bits, "nonce": h.nonce, "height": h.height, "hash": h.hash,
        }}))
    }
}

async fn tip(State(chain): State<Arc<Chainwork>>) -> Json<Value> {
    chain.answer(chain.tip.load(Ordering::SeqCst)).await
}

async fn by_height(
    State(chain): State<Arc<Chainwork>>,
    Query(asked): Query<HashMap<String, u32>>,
) -> Json<Value> {
    chain.answer(asked["height"]).await
}

impl FarHeaders {
    /// The service of `store`'s chain, on a port of its own.
    pub async fn start(store: &History) -> Self {
        let mut roots = HashMap::new();
        for height in &store.heights {
            let header = store.services.get_header_for_height(*height).await.unwrap();
            let root: Vec<u8> = header[36..68].iter().rev().copied().collect();
            roots.insert(*height, hex::encode(root));
        }
        let chain = Arc::new(Chainwork {
            roots,
            tip: AtomicU32::new(TIP_HEIGHT),
            requests: AtomicUsize::new(0),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = Router::new()
            .route("/findChainTipHeaderHex", get(tip))
            .route("/findHeaderHexForHeight", get(by_height))
            .with_state(chain.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { port, chain }
    }

    /// The wallet library's services, their header service this one; the gate
    /// asks them for nothing else.
    pub fn services(&self) -> Services {
        let base = format!("http://127.0.0.1:{}", self.port);
        let options = ServicesOptions::mainnet().with_chaintracks_url(base);
        Services::with_options(Chain::Main, options).unwrap()
    }

    /// The requests received since the last call.
    pub fn requests(&self) -> usize {
        self.chain.requests.swap(0, Ordering::SeqCst)
    }

    pub fn next_block(&self) {
        self.chain.tip.fetch_add(1, Ordering::SeqCst);
    }
}
