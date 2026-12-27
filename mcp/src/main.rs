//! MCP server wrapping all 28 BRC-100 wallet HTTP endpoints, five tools
//! over the host's own routes (0.3.0), and three over the owner's (#414).
//!
//! Talks to bsv-wallet-cli at WALLET_URL (default http://localhost:3322).
//! Every request includes the Origin header required by the wallet, but
//! the owner's: they refuse any call carrying one.
//!
//! The host routes: `chain_feed_status` (`GET /chain-feed`) and `tx_word`
//! (`GET /tx/{txid}`) on the wallet, sent as the owner's routes are (no
//! `Origin`, the wallet's bearer when set): from the switch (#414 L5b) a
//! host route answers the owner's admission or the seed, never a page's
//! grant; `health` (`GET /health`), `pull`
//! (`GET /pull`) and `register` (`POST /register`, the relay's admin bearer
//! `RELAY_ADMIN_TOKEN`) on the callback relay at RELAY_URL
//! (`bsv-wallet-relay`).
//!
//! The owner's routes on the wallet (#414, `src/server/owner_door.rs`):
//! `list_origins` (`GET /origins`), `answer_origin` (`POST
//! /origins/answer`) and `revoke_origin` (`POST /origins/revoke`), sent
//! with no `Origin` header and with the wallet's bearer
//! `WALLET_AUTH_TOKEN` when it is set.
//!
//! The variables are read once at start into a typed [`Config`]
//! (`config.rs`, #171); `bsv-wallet-mcp --config` prints each with its
//! source, the admin token redacted.

use reqwest::Client;
use rmcp::{
    handler::server::wrapper::Parameters, model::*, tool, tool_handler, tool_router,
    transport::stdio, ErrorData, ServerHandler, ServiceExt,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

mod config;

use config::Config;

// ── Server struct ──────────────────────────────────────────────

#[derive(Clone)]
pub struct WalletMcp {
    client: Client,
    url: String,
    origin: String,
    /// The wallet's bearer (`WALLET_AUTH_TOKEN`), for the owner's routes.
    wallet_auth_token: Option<String>,
    /// The callback relay (`bsv-wallet-relay`), when one is named.
    relay_url: Option<String>,
    /// The relay's admin bearer, for `register`.
    relay_admin_token: Option<String>,
}

impl WalletMcp {
    fn err(msg: String) -> ErrorData {
        ErrorData::internal_error(msg, None)
    }

    async fn get(&self, path: &str) -> Result<CallToolResult, ErrorData> {
        let url = format!("{}/{path}", self.url);
        let resp = self
            .client
            .get(&url)
            .header("Origin", &self.origin)
            .send()
            .await
            .map_err(|e| Self::err(format!("HTTP error: {e}")))?;
        let body: Value = resp
            .json()
            .await
            .map_err(|e| Self::err(format!("JSON parse error: {e}")))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            serde_json::to_string_pretty(&body).unwrap_or_default(),
        )]))
    }

    /// The default basket's spendable sum beside the wallet's open holds, by
    /// its `GET /health`: `listOutputs` may list a coin a hold keeps. `None`
    /// with no hold open, or on a wallet that has no such route; else why it
    /// could not be read.
    async fn beside_the_holds(&self) -> Result<Option<u64>, String> {
        let mut request = self.client.get(format!("{}/health", self.url));
        if let Some(token) = &self.wallet_auth_token {
            request = request.bearer_auth(token);
        }
        let resp = request.send().await.map_err(|e| e.to_string())?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(format!("GET /health: HTTP {}", status.as_u16()));
        }
        let body: Value = resp.json().await.map_err(|e| e.to_string())?;
        let holds = &body["refusalHolds"];
        if holds["open"].as_u64().unwrap_or(0) == 0 {
            return Ok(None);
        }
        let sats = |key: &str| {
            holds[key]
                .as_u64()
                .ok_or_else(|| format!("GET /health names no {key}"))
        };
        Ok(Some(
            sats("basketSatoshis")?.saturating_sub(sats("satoshis")?),
        ))
    }

    /// What `wallet_balance` answers for `total` listed satoshis: the basket
    /// beside the holds, or the list's sum and a warning when they were not read.
    async fn balance_beside(&self, total: u64) -> Value {
        let (total, warning) = match self.beside_the_holds().await {
            Ok(beside) => (beside.unwrap_or(total), None),
            Err(why) => (total, Some(why)),
        };
        let bsv = total as f64 / 100_000_000.0;
        let mut answer = json!({"satoshis": total, "bsv": bsv});
        if let Some(why) = warning {
            answer["warning"] = json!(format!(
                "coins the wallet holds back from spending may be counted: its holds were not \
                 read ({why})"
            ));
        }
        answer
    }

    /// A host route: the answer's status and body (JSON when it parses,
    /// else the text), an error for a failing status.
    async fn host(
        &self,
        request: reqwest::RequestBuilder,
        route: &str,
    ) -> Result<CallToolResult, ErrorData> {
        Self::answer(request.header("Origin", &self.origin), route).await
    }

    /// One of the owner's routes (`/origins`) or the wallet's host routes
    /// (`/chain-feed`, `/tx/{txid}`): never an `Origin` header (the owner's
    /// admission), and the wallet's bearer when one is named; its answer as
    /// [`Self::host`]'s.
    async fn owner(
        &self,
        request: reqwest::RequestBuilder,
        route: &str,
    ) -> Result<CallToolResult, ErrorData> {
        let request = match &self.wallet_auth_token {
            Some(token) => request.bearer_auth(token),
            None => request,
        };
        Self::answer(request, route).await
    }

    /// A host or owner's route's answer: its status and body (JSON when
    /// it parses, else the text), an error for a failing status.
    async fn answer(
        request: reqwest::RequestBuilder,
        route: &str,
    ) -> Result<CallToolResult, ErrorData> {
        let resp = request
            .send()
            .await
            .map_err(|e| Self::err(format!("HTTP error on {route}: {e}")))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| Self::err(format!("body of {route}: {e}")))?;
        let body: Value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        if !status.is_success() {
            let msg = body
                .get("message")
                .or(body.get("error"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| body.to_string());
            return Err(Self::err(format!(
                "{route}: HTTP {}: {msg}",
                status.as_u16()
            )));
        }
        Ok(CallToolResult::success(vec![ContentBlock::text(
            serde_json::to_string_pretty(&body).unwrap_or_default(),
        )]))
    }

    fn relay(&self) -> Result<&str, ErrorData> {
        self.relay_url
            .as_deref()
            .ok_or_else(|| Self::err("RELAY_URL is not set: no callback relay is named".into()))
    }

    async fn post(&self, path: &str, body: Value) -> Result<CallToolResult, ErrorData> {
        let url = format!("{}/{path}", self.url);
        let resp = self
            .client
            .post(&url)
            .header("Origin", &self.origin)
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
            .map_err(|e| Self::err(format!("HTTP error: {e}")))?;
        let status = resp.status();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| Self::err(format!("JSON parse error: {e}")))?;
        if !status.is_success() {
            let msg = body
                .get("message")
                .or(body.get("error"))
                .and_then(|v| v.as_str())
                .unwrap_or("unknown error");
            return Err(Self::err(format!("Wallet HTTP {}: {msg}", status.as_u16())));
        }
        Ok(CallToolResult::success(vec![ContentBlock::text(
            serde_json::to_string_pretty(&body).unwrap_or_default(),
        )]))
    }
}

/// A tool's parameters as the wallet's JSON body.
fn args(p: &impl Serialize) -> Value {
    match serde_json::to_value(p) {
        Ok(value) => value,
        Err(e) => unreachable!(
            "the parameter structs hold only strings, numbers, bools, lists and JSON values: \
             they always serialize ({e})"
        ),
    }
}

// ── Typed parameter structs ────────────────────────────────────

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct GetPublicKeyParams {
    /// If true, returns the wallet's root identity key (ignores other fields)
    #[serde(rename = "identityKey", skip_serializing_if = "Option::is_none")]
    pub identity_key: Option<bool>,
    /// Protocol ID: [securityLevel, "protocolName"], e.g. [2, "my-protocol"]
    #[serde(rename = "protocolID", skip_serializing_if = "Option::is_none")]
    pub protocol_id: Option<Value>,
    /// Key ID for derivation (default: "1")
    #[serde(rename = "keyID", skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    /// Counterparty: 33-byte hex pubkey, "self", or "anyone"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counterparty: Option<String>,
    /// If true, derive key for self
    #[serde(rename = "forSelf", skip_serializing_if = "Option::is_none")]
    pub for_self: Option<bool>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct CreateSignatureParams {
    /// Data to sign as byte array, e.g. [72, 101, 108, 108, 111]
    pub data: Vec<u8>,
    /// Protocol ID: [securityLevel, "protocolName"]
    #[serde(rename = "protocolID")]
    pub protocol_id: Value,
    /// Key ID for the signing key
    #[serde(rename = "keyID")]
    pub key_id: String,
    /// Counterparty: hex pubkey, "self", or "anyone"
    pub counterparty: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct CreateActionParams {
    /// Human-readable description of the action
    pub description: String,
    /// Transaction outputs: [{lockingScript: "hex", satoshis: number, outputDescription: "desc"}]
    #[serde(default)]
    pub outputs: Vec<Value>,
    /// Labels to tag this action with
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// Options: {signAndProcess: bool, noSend: bool, acceptDelayedBroadcast: bool, randomizeOutputs: bool}.
    /// `sendWith: [txid]` sends prepared (`noSend`) payments; alone, with no
    /// outputs, it builds nothing and answers sendWithResults only (#147). A
    /// non-empty `noSendChange` is refused with 501 `SEND_WITH_NOT_SUPPORTED`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Value>,
    /// "received" offers a received coin whose creator is not yet mined (its
    /// ancestry proven at internalize) for this one action, recorded on it
    /// (R1 (d)); absent = off. The cost: if the sender double-spends, this
    /// action is conflicted.
    #[serde(
        rename = "allowPending",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub allow_pending: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ListActionsParams {
    /// Labels to filter by (empty = all)
    #[serde(default)]
    pub labels: Vec<String>,
    /// "any" or "all"
    #[serde(rename = "labelQueryMode", default = "default_any")]
    pub label_query_mode: String,
    /// Include label data in response
    #[serde(rename = "includeLabels", default)]
    pub include_labels: bool,
    /// Include input data in response
    #[serde(rename = "includeInputs", default)]
    pub include_inputs: bool,
    /// Include output data in response
    #[serde(rename = "includeOutputs", default)]
    pub include_outputs: bool,
    /// Max actions to return (default 10)
    #[serde(default = "default_10")]
    pub limit: u64,
    /// Pagination offset
    #[serde(default)]
    pub offset: u64,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ListOutputsParams {
    /// Basket name (default: "default")
    #[serde(default = "default_basket")]
    pub basket: String,
    /// Include mode: "locking scripts", "entire transactions"
    #[serde(default = "default_include")]
    pub include: String,
    /// Max outputs to return
    #[serde(default = "default_100")]
    pub limit: u64,
    /// Pagination offset
    #[serde(default)]
    pub offset: u64,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct InternalizeActionParams {
    /// Transaction bytes (AtomicBEEF format) as byte array
    pub tx: Vec<u8>,
    /// Outputs: [{outputIndex, protocol, paymentRemittance: {derivationPrefix, derivationSuffix, senderIdentityKey}}]
    pub outputs: Vec<Value>,
    /// Description of the incoming payment
    pub description: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ReferenceParams {
    /// Reference string from a previous createAction (signAndProcess=false)
    pub reference: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct VerifySignatureParams {
    /// Data that was signed, as byte array e.g. [72, 101, 108, 108, 111]
    pub data: Vec<u8>,
    /// Signature bytes to verify
    pub signature: Vec<u8>,
    /// Protocol ID: [securityLevel, "protocolName"], e.g. [2, "my-protocol"]
    #[serde(rename = "protocolID")]
    pub protocol_id: Value,
    /// Key ID for the signing key
    #[serde(rename = "keyID")]
    pub key_id: String,
    /// Counterparty: hex pubkey, "self", or "anyone"
    pub counterparty: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct EncryptParams {
    /// Data to encrypt as byte array, e.g. [72, 101, 108, 108, 111]
    pub plaintext: Vec<u8>,
    /// Protocol ID: [securityLevel, "protocolName"]
    #[serde(rename = "protocolID")]
    pub protocol_id: Value,
    /// Key ID for the encryption key
    #[serde(rename = "keyID")]
    pub key_id: String,
    /// Counterparty: hex pubkey, "self", or "anyone"
    pub counterparty: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct DecryptParams {
    /// Encrypted data as byte array
    pub ciphertext: Vec<u8>,
    /// Protocol ID: [securityLevel, "protocolName"]
    #[serde(rename = "protocolID")]
    pub protocol_id: Value,
    /// Key ID for the decryption key
    #[serde(rename = "keyID")]
    pub key_id: String,
    /// Counterparty: hex pubkey, "self", or "anyone"
    pub counterparty: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct CreateHmacParams {
    /// Data to HMAC as byte array
    pub data: Vec<u8>,
    /// Protocol ID: [securityLevel, "protocolName"]
    #[serde(rename = "protocolID")]
    pub protocol_id: Value,
    /// Key ID for the HMAC key
    #[serde(rename = "keyID")]
    pub key_id: String,
    /// Counterparty: hex pubkey, "self", or "anyone"
    pub counterparty: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct VerifyHmacParams {
    /// Data that was HMACed as byte array
    pub data: Vec<u8>,
    /// HMAC value to verify (32 bytes)
    pub hmac: Vec<u8>,
    /// Protocol ID: [securityLevel, "protocolName"]
    #[serde(rename = "protocolID")]
    pub protocol_id: Value,
    /// Key ID for the HMAC key
    #[serde(rename = "keyID")]
    pub key_id: String,
    /// Counterparty: hex pubkey, "self", or "anyone"
    pub counterparty: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct GetHeaderForHeightParams {
    /// Block height to get the header for
    pub height: u64,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AcquireCertificateParams {
    /// Certificate type, base64 encoding exactly 32 bytes
    #[serde(rename = "type")]
    pub certificate_type: String,
    /// Certifier's identity key (66-char hex compressed pubkey)
    pub certifier: String,
    /// Serial number, base64 encoding 32 bytes; required for direct acquisition
    #[serde(rename = "serialNumber", skip_serializing_if = "Option::is_none")]
    pub serial_number: Option<String>,
    /// Revocation outpoint, txid.vout; required for direct acquisition
    #[serde(rename = "revocationOutpoint", skip_serializing_if = "Option::is_none")]
    pub revocation_outpoint: Option<String>,
    /// DER signature in hex; required for direct acquisition
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// Field values: base64 ciphertext for direct acquisition, plaintext for issuance
    pub fields: Value,
    /// Acquisition protocol: "direct" or "issuance"
    #[serde(rename = "acquisitionProtocol", default = "default_direct")]
    pub acquisition_protocol: String,
    /// Public HTTPS certifier URL; required for issuance
    #[serde(rename = "certifierUrl", skip_serializing_if = "Option::is_none")]
    pub certifier_url: Option<String>,
    /// "certifier" or its compressed public key; required for direct acquisition
    #[serde(rename = "keyringRevealer", skip_serializing_if = "Option::is_none")]
    pub keyring_revealer: Option<String>,
    /// Map of field names to base64 encrypted keys; required for direct acquisition
    #[serde(rename = "keyringForSubject", skip_serializing_if = "Option::is_none")]
    pub keyring_for_subject: Option<Value>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ListCertificatesParams {
    /// Filter by certifier identity keys (66-char hex). Empty array = all certifiers.
    #[serde(default)]
    pub certifiers: Vec<String>,
    /// Filter by certificate type IDs. Empty array = all types.
    #[serde(default)]
    pub types: Vec<String>,
    /// Max certificates to return (default 10)
    #[serde(default = "default_10")]
    pub limit: u64,
    /// Pagination offset
    #[serde(default)]
    pub offset: u64,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ProveCertificateParams {
    /// The certificate object to prove (from listCertificates)
    pub certificate: Value,
    /// Field names to selectively reveal, e.g. ["name", "capabilities"]
    #[serde(rename = "fieldsToReveal")]
    pub fields_to_reveal: Vec<String>,
    /// Verifier's compressed public key in hex
    pub verifier: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelinquishCertificateParams {
    /// Certificate type identifier
    #[serde(rename = "type")]
    pub certificate_type: String,
    /// Serial number of the certificate to relinquish
    #[serde(rename = "serialNumber")]
    pub serial_number: String,
    /// Certifier's identity key (66-char hex)
    pub certifier: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct DiscoverByIdentityKeyParams {
    /// Identity key to look up (66-char hex compressed pubkey)
    #[serde(rename = "identityKey")]
    pub identity_key: String,
    /// Max results to return (default 10)
    #[serde(default = "default_10")]
    pub limit: u64,
    /// Pagination offset
    #[serde(default)]
    pub offset: u64,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct DiscoverByAttributesParams {
    /// Certificate attributes to search for, e.g. {"name": "MyAgent"}
    pub attributes: Value,
    /// Max results to return (default 10)
    #[serde(default = "default_10")]
    pub limit: u64,
    /// Pagination offset
    #[serde(default)]
    pub offset: u64,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RevealCounterpartyKeyLinkageParams {
    /// Counterparty identity key (66-char hex)
    pub counterparty: String,
    /// Verifier identity key (66-char hex) — who will receive the linkage
    pub verifier: String,
    /// BRC-100's privileged keyring, read, never ignored: true is refused
    /// with 501 `PRIVILEGED_NOT_SUPPORTED` until this wallet holds a privileged
    /// key; false (the default) is the everyday key
    #[serde(default)]
    pub privileged: bool,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RevealSpecificKeyLinkageParams {
    /// Counterparty identity key (66-char hex)
    pub counterparty: String,
    /// Verifier identity key (66-char hex)
    pub verifier: String,
    /// Protocol ID: [securityLevel, "protocolName"]
    #[serde(rename = "protocolID")]
    pub protocol_id: Value,
    /// Key ID for the specific key
    #[serde(rename = "keyID")]
    pub key_id: String,
    /// BRC-100's privileged keyring, read, never ignored: true is refused
    /// with 501 `PRIVILEGED_NOT_SUPPORTED` until this wallet holds a privileged
    /// key; false (the default) is the everyday key
    #[serde(default)]
    pub privileged: bool,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelinquishOutputParams {
    /// Basket name the output belongs to
    pub basket: String,
    /// The output to release: {txid: "64-char hex", vout: number}
    pub output: OutputRef,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct OutputRef {
    /// Transaction ID (64-char hex)
    pub txid: String,
    /// Output index in the transaction
    pub vout: u32,
}

fn default_any() -> String {
    "any".into()
}
fn default_basket() -> String {
    "default".into()
}
fn default_include() -> String {
    "locking scripts".into()
}
fn default_direct() -> String {
    "direct".into()
}
fn default_10() -> u64 {
    10
}
fn default_100() -> u64 {
    100
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct TxWordParams {
    /// The transaction id, 64 hex characters
    pub txid: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct PullParams {
    /// The wallet's callback token
    pub token: String,
    /// Return payloads with an id above this (default 0)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
    /// Delete payloads with an id at or below this first
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ack: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RegisterParams {
    /// The callback token to register
    pub token: String,
}

/// The owner's answer to a pending origin request.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OriginAnswer {
    /// Grant the request's power (a spending request names `amount`)
    Grant,
    /// Admit the one spending call, writing no grant (refused on a request
    /// of another kind than spending)
    Once,
    /// Deny the call
    Deny,
}

/// A grant's kind: the reference's four permission kinds, each row one
/// power.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OriginKind {
    /// A protocol at security level 1 or 2 with its counterparty (a label
    /// rides it as `action label <label>`)
    Protocol,
    /// An output basket
    Basket,
    /// A certificate type from a verifier, with the fields revealed
    Certificate,
    /// `createAction`'s spend, under a monthly ceiling
    Spending,
}

/// `answer_origin`'s parameters, `POST /origins/answer`'s body.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AnswerOriginParams {
    /// The pending request's id (`pendingId` in `list_origins`)
    #[serde(rename = "pendingId")]
    pub pending_id: i64,
    /// grant, once (a spending request alone) or deny
    pub answer: OriginAnswer,
    /// A grant's expiry in unix seconds; 0 or absent never expires (a
    /// spending grant never does)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiry: Option<i64>,
    /// A spending grant's monthly ceiling in satoshis (required to grant a
    /// spending request)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<i64>,
}

/// `revoke_origin`'s parameters, `POST /origins/revoke`'s body.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RevokeOriginParams {
    /// The originator: a host with an optional port, no scheme (app.example)
    pub originator: String,
    /// protocol, basket, certificate or spending; absent revokes every
    /// row of the originator
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<OriginKind>,
    /// The power's key, the canonical text `list_origins` prints
    /// (`["todo items"]`); with kind it revokes that one row, and it is
    /// refused without kind
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

// ── Tool definitions ───────────────────────────────────────────

#[tool_router]
impl WalletMcp {
    pub fn new(url: String, origin: String) -> Self {
        Self {
            client: Client::new(),
            url,
            origin,
            wallet_auth_token: None,
            relay_url: None,
            relay_admin_token: None,
        }
    }

    /// The server the configuration names: the wallet, its origin, and the
    /// relay with its admin bearer when one is named.
    #[must_use]
    pub fn from_config(config: &Config) -> Self {
        let exposed = |t: &config::Secret| t.expose().to_string();
        Self::new(config.wallet_url.clone(), config.wallet_origin.clone())
            .with_relay(
                config.relay_url.clone(),
                config.relay_admin_token.as_ref().map(exposed),
            )
            .with_wallet_bearer(config.wallet_auth_token.as_ref().map(exposed))
    }

    /// Name the wallet's bearer (`WALLET_AUTH_TOKEN`), sent on the owner's
    /// routes.
    #[must_use]
    pub fn with_wallet_bearer(mut self, token: Option<String>) -> Self {
        self.wallet_auth_token = token.filter(|t| !t.is_empty());
        self
    }

    /// Name the callback relay (`RELAY_URL`) and its admin bearer
    /// (`RELAY_ADMIN_TOKEN`).
    pub fn with_relay(mut self, url: Option<String>, admin_token: Option<String>) -> Self {
        self.relay_url = url.map(|u| u.trim_end_matches('/').to_string());
        self.relay_admin_token = admin_token.filter(|t| !t.is_empty());
        self
    }

    // ── Custom: Balance ────────────────────────────────────────

    #[tool(
        description = "Get the wallet's spendable balance in satoshis. Sums all spendable UTXOs but those the wallet's open holds keep."
    )]
    async fn wallet_balance(&self) -> Result<CallToolResult, ErrorData> {
        let mut total: u64 = 0;
        let mut offset: u64 = 0;
        let limit: u64 = 100;
        loop {
            let url = format!("{}/listOutputs", self.url);
            let resp = self
                .client
                .post(&url)
                .header("Origin", &self.origin)
                .header("Content-Type", "application/json")
                .json(&json!({
                    "basket": "default",
                    "include": "locking scripts",
                    "limit": limit,
                    "offset": offset,
                }))
                .send()
                .await
                .map_err(|e| Self::err(format!("HTTP error: {e}")))?;
            let body: Value = resp
                .json()
                .await
                .map_err(|e| Self::err(format!("JSON parse: {e}")))?;
            let outputs = body
                .get("outputs")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            if outputs.is_empty() {
                break;
            }
            for o in &outputs {
                if o.get("spendable")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    total += o.get("satoshis").and_then(|v| v.as_u64()).unwrap_or(0);
                }
            }
            if (outputs.len() as u64) < limit {
                break;
            }
            offset += limit;
        }
        let answer = self.balance_beside(total).await;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            serde_json::to_string_pretty(&answer).unwrap_or_default(),
        )]))
    }

    // ── Status (GET, no params) ────────────────────────────────

    #[tool(description = "Check if the wallet is authenticated. Returns {authenticated: true}.")]
    async fn is_authenticated(&self) -> Result<CallToolResult, ErrorData> {
        self.get("isAuthenticated").await
    }

    #[tool(description = "Get current blockchain height. Returns {height: number}.")]
    async fn get_height(&self) -> Result<CallToolResult, ErrorData> {
        self.get("getHeight").await
    }

    #[tool(description = "Get wallet network. Returns {network: \"mainnet\"}.")]
    async fn get_network(&self) -> Result<CallToolResult, ErrorData> {
        self.get("getNetwork").await
    }

    #[tool(description = "Get wallet version. Returns {version: \"wallet-brc100-1.0.0\"}.")]
    async fn get_version(&self) -> Result<CallToolResult, ErrorData> {
        self.get("getVersion").await
    }

    #[tool(description = "Wait until wallet is authenticated. Blocks until ready.")]
    async fn wait_for_authentication(&self) -> Result<CallToolResult, ErrorData> {
        self.get("waitForAuthentication").await
    }

    // ── Key & Crypto ───────────────────────────────────────────

    #[tool(
        description = "Get identity key or derive a BRC-42 public key. Set identityKey=true for root key, or provide protocolID+keyID+counterparty for derivation."
    )]
    async fn get_public_key(
        &self,
        p: Parameters<GetPublicKeyParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("getPublicKey", args(&p.0)).await
    }

    #[tool(description = "Create an ECDSA signature using a BRC-42 derived key.")]
    async fn create_signature(
        &self,
        p: Parameters<CreateSignatureParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("createSignature", args(&p.0)).await
    }

    #[tool(description = "Verify an ECDSA signature using a BRC-42 derived key.")]
    async fn verify_signature(
        &self,
        p: Parameters<VerifySignatureParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("verifySignature", args(&p.0)).await
    }

    #[tool(description = "Encrypt data using a BRC-42 derived key. Returns {ciphertext: [bytes]}.")]
    async fn encrypt(&self, p: Parameters<EncryptParams>) -> Result<CallToolResult, ErrorData> {
        self.post("encrypt", args(&p.0)).await
    }

    #[tool(description = "Decrypt data using a BRC-42 derived key. Returns {plaintext: [bytes]}.")]
    async fn decrypt(&self, p: Parameters<DecryptParams>) -> Result<CallToolResult, ErrorData> {
        self.post("decrypt", args(&p.0)).await
    }

    #[tool(description = "Create HMAC using a BRC-42 derived key. Returns {hmac: [32 bytes]}.")]
    async fn create_hmac(
        &self,
        p: Parameters<CreateHmacParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("createHmac", args(&p.0)).await
    }

    #[tool(description = "Verify HMAC using a BRC-42 derived key. Returns {valid: bool}.")]
    async fn verify_hmac(
        &self,
        p: Parameters<VerifyHmacParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("verifyHmac", args(&p.0)).await
    }

    // ── Chain ──────────────────────────────────────────────────

    #[tool(description = "Get block header for a height. Returns {header: \"hex\"}.")]
    async fn get_header_for_height(
        &self,
        p: Parameters<GetHeaderForHeightParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("getHeaderForHeight", args(&p.0)).await
    }

    // ── Transactions ───────────────────────────────────────────

    #[tool(
        description = "Create a BSV transaction. Build, sign, broadcast. Use options.signAndProcess=false for unsigned templates (sign later with sign_action). Use options.noSend=true to sign but not broadcast. To send a prepared noSend payment, call again with options.sendWith=[its txid] and no outputs: nothing new is built, no coin is taken, and the answer is sendWithResults alone, one entry a txid ('unproven': a broadcaster took it; 'sending': not taken yet or queued; 'failed': not sent, because it is unknown or aborted, and one failed entry stops the whole list). The spending permission is asked and counted when a payment is prepared, in that month; a send-only call asks nothing more of a standing origin. Only the origin that prepared a payment can send it: to any other its txid is unknown ('failed'). A payment prepared by an older version that has no record of who prepared it cannot be sent by a sendWith; it can be aborted. An origin whose spending permission is revoked is refused, ERR_PERMISSION_DENIED. Set options.acceptDelayedBroadcast=false to send at once or true to queue. A named payment whose coins the spend guard no longer offers refuses the call, 403 INPUT_NOT_OFFERED with the coins under held, and nothing is sent. A prepared payment that is not sent keeps its coins reserved until abort_action with its txid as the reference frees them (abort only a payment that was not handed over). A non-empty options.noSendChange is refused with 501 SEND_WITH_NOT_SUPPORTED. A broadcaster's refusal is not an error: the answer carries sendWithResults 'sending' and broadcast {word: 'built', request, hint, inputs: 'locked'}; the inputs stay locked until a proof, a competitor's checked proof or the wallet's retire, and nothing is released."
    )]
    async fn create_action(
        &self,
        p: Parameters<CreateActionParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("createAction", args(&p.0)).await
    }

    #[tool(
        description = "Sign a previously unsigned transaction (from create_action with signAndProcess=false). A broadcaster's refusal is not an error: the answer carries sendWithResults 'sending' and broadcast {word: 'built', request, hint, inputs: 'locked'}; the inputs stay locked until a proof, a competitor's checked proof or the wallet's retire, and nothing is released."
    )]
    async fn sign_action(
        &self,
        p: Parameters<ReferenceParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("signAction", args(&p.0)).await
    }

    #[tool(
        description = "Abort one action this wallet built and never sent (an unsigned template, or a prepared noSend payment) by its reference, or its txid as the reference, and release the UTXOs its inputs hold; the wallet then never sends it. A transaction a broadcaster accepted is never aborted (refused, 409): it stays until a proof, a node verdict or a competitor's checked proof. One a broadcaster may still hold (its post in flight, or handed to a broadcaster that has not refused it) is refused too, 409. An abort frees this wallet's coins only: a prepared transaction whose bytes were handed to someone else can still be posted by them, so abort only a payment that was not handed over. At the command line, bsv-wallet actions --prepared lists the prepared payments and the coins they hold, and bsv-wallet abort-action <txid> aborts one."
    )]
    async fn abort_action(
        &self,
        p: Parameters<ReferenceParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("abortAction", args(&p.0)).await
    }

    #[tool(
        description = "Accept incoming payment. tx must be AtomicBEEF format byte array. The CLI judges no transaction itself; internalize verification belongs to the toolbox, with the node's word per input on the toolbox's lane (#422). A payment no broadcaster has taken is held, not refused: it is recorded, the wallet goes on sending it, and the answer is the review-actions error (code 5, sendWithResults sending) whose message says what to tell the payer (do not ask for a new payment); its coins are in no balance until a broadcaster takes it."
    )]
    async fn internalize_action(
        &self,
        p: Parameters<InternalizeActionParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("internalizeAction", args(&p.0)).await
    }

    #[tool(
        description = "List transaction history. Filter by labels. Returns {totalActions, actions: [{txid, satoshis, status, description, ...}]}."
    )]
    async fn list_actions(
        &self,
        p: Parameters<ListActionsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("listActions", args(&p.0)).await
    }

    // ── Outputs (UTXOs) ────────────────────────────────────────

    #[tool(
        description = "List unspent outputs (UTXOs). Returns {totalOutputs, outputs: [{satoshis, spendable, outpoint, ...}]}."
    )]
    async fn list_outputs(
        &self,
        p: Parameters<ListOutputsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("listOutputs", args(&p.0)).await
    }

    #[tool(description = "Release an output from a basket.")]
    async fn relinquish_output(
        &self,
        p: Parameters<RelinquishOutputParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("relinquishOutput", args(&p.0)).await
    }

    // ── Certificates ───────────────────────────────────────────

    #[tool(
        description = "Acquire and store a certificate in the wallet. Sends no privileged flag: the wallet holds no privileged keyring, and a direct acquisition that asks for one is refused 501 PRIVILEGED_NOT_SUPPORTED (CLI #194)."
    )]
    async fn acquire_certificate(
        &self,
        p: Parameters<AcquireCertificateParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("acquireCertificate", args(&p.0)).await
    }

    #[tool(
        description = "List certificates. Filter by certifiers and/or types. Returns {certificates: [...]}."
    )]
    async fn list_certificates(
        &self,
        p: Parameters<ListCertificatesParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("listCertificates", args(&p.0)).await
    }

    #[tool(
        description = "Prove certificate ownership by selectively revealing fields. Sends no privileged flag: the wallet holds no privileged keyring, and a proof that asks for one is refused 501 PRIVILEGED_NOT_SUPPORTED (CLI #194)."
    )]
    async fn prove_certificate(
        &self,
        p: Parameters<ProveCertificateParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("proveCertificate", args(&p.0)).await
    }

    #[tool(description = "Delete a certificate from the wallet.")]
    async fn relinquish_certificate(
        &self,
        p: Parameters<RelinquishCertificateParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("relinquishCertificate", args(&p.0)).await
    }

    // ── Discovery ──────────────────────────────────────────────

    #[tool(
        description = "Find certificates by identity key: the certificates of the certifiers the wallet trusts (its TRUST_SETTINGS, else the chain's default certifiers), each with certifierInfo (CLI #331)."
    )]
    async fn discover_by_identity_key(
        &self,
        p: Parameters<DiscoverByIdentityKeyParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("discoverByIdentityKey", args(&p.0)).await
    }

    #[tool(
        description = "Find certificates by attributes: the overlay's certificates of the certifiers the wallet trusts, each with certifierInfo; no local leg, so it is empty without an overlay (CLI #331)."
    )]
    async fn discover_by_attributes(
        &self,
        p: Parameters<DiscoverByAttributesParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("discoverByAttributes", args(&p.0)).await
    }

    // ── Key Linkage ────────────────────────────────────────────

    #[tool(description = "Reveal counterparty key linkage to a verifier (BRC-69).")]
    async fn reveal_counterparty_key_linkage(
        &self,
        p: Parameters<RevealCounterpartyKeyLinkageParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("revealCounterpartyKeyLinkage", args(&p.0)).await
    }

    #[tool(description = "Reveal specific key linkage for a protocol+key to a verifier (BRC-70).")]
    async fn reveal_specific_key_linkage(
        &self,
        p: Parameters<RevealSpecificKeyLinkageParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.post("revealSpecificKeyLinkage", args(&p.0)).await
    }

    // ── The host's own routes (not BRC-100) ───────────────────

    #[tool(
        description = "The daemon's chain-event feed, pulled from the header service by the served pass before each tick, or with the pass off at use (the served createAction, at most once an interval; its read finishes outside the act): its stored status (state following, replaying, reconnecting, paused until pausedUntil, stopped or passOff; pace pass or use), its cursor and, when it stopped, the fault (GET /chain-feed). What it reports rests on the header service's events, each checked against the headers the wallet holds; null status where no feed runs."
    )]
    async fn chain_feed_status(&self) -> Result<CallToolResult, ErrorData> {
        let url = format!("{}/chain-feed", self.url);
        self.owner(self.client.get(url), "/chain-feed").await
    }

    #[tool(
        description = "The tracker's word for one transaction and its evidence (GET /tx/{txid}). A mined word rests on headers and a proof (a merkle path whose root our header at its height carries); every other word rests on a hint (a broadcaster's or the wallet's own act) and claims nothing about the chain."
    )]
    async fn tx_word(&self, p: Parameters<TxWordParams>) -> Result<CallToolResult, ErrorData> {
        let txid = p.0.txid.trim().to_ascii_lowercase();
        if txid.len() != 64 || !txid.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ErrorData::invalid_params(
                "txid must be 64 hex characters",
                None,
            ));
        }
        let url = format!("{}/tx/{txid}", self.url);
        self.owner(self.client.get(url), "/tx/{txid}").await
    }

    #[tool(
        description = "The callback relay's health (GET /health on RELAY_URL). It rests on nothing about the chain: a liveness answer, not a word about any transaction."
    )]
    async fn health(&self) -> Result<CallToolResult, ErrorData> {
        let url = format!("{}/health", self.relay()?);
        self.host(self.client.get(url), "/health").await
    }

    #[tool(
        description = "Drain the wallet's queue on the callback relay (GET /pull?token=&after=&ack= on RELAY_URL): the ARC/Arcade callbacks held for this token. Each payload is a hint (a broadcaster's word); only a merkle path in it that checks against our headers becomes a proof."
    )]
    async fn pull(&self, p: Parameters<PullParams>) -> Result<CallToolResult, ErrorData> {
        let url = format!("{}/pull", self.relay()?);
        let mut query = vec![
            ("token", p.0.token.clone()),
            ("after", p.0.after.unwrap_or(0).to_string()),
        ];
        if let Some(ack) = p.0.ack {
            query.push(("ack", ack.to_string()));
        }
        self.host(self.client.get(url).query(&query), "/pull").await
    }

    #[tool(
        description = "Register a callback token with the relay (POST /register on RELAY_URL, with the bearer RELAY_ADMIN_TOKEN). It rests on nothing about the chain: it names a queue for the broadcasters' hints."
    )]
    async fn register(&self, p: Parameters<RegisterParams>) -> Result<CallToolResult, ErrorData> {
        let url = format!("{}/register", self.relay()?);
        let mut request = self
            .client
            .post(url)
            .header("Content-Type", "application/json")
            .json(&json!({ "token": p.0.token }));
        if let Some(admin) = &self.relay_admin_token {
            request = request.bearer_auth(admin);
        }
        self.host(request, "/register").await
    }

    // ── The owner's routes (#414, not BRC-100) ────────────────

    #[tool(
        description = "The owner's per-origin grants and prompts (GET /origins): every grant row, one power each (originator, kind, key, state granted|expired|revoked, a spending row's monthly ceiling as amount, this month's spend as spentThisMonth and ceilingReached once that spend has reached the ceiling, grantedAt, expiry in unix seconds (0 never), revokedAt), and the pending requests with the power each asks (kind, key, usage, the prompt's words, the call and its reason), the open ones and the last 50 answered; and the probe record, the answers given with no grant (the open doors and level-0 protocols: originator, door, the level-0 power's key, count, first and last seen), never a grant. Sent without an Origin header, with WALLET_AUTH_TOKEN as the bearer when set."
    )]
    async fn list_origins(&self) -> Result<CallToolResult, ErrorData> {
        let url = format!("{}/origins", self.url);
        self.owner(self.client.get(url), "/origins").await
    }

    #[tool(
        description = "Answer a pending origin request as the owner (POST /origins/answer): grant (the one power the request names; a spending request names amount, its monthly ceiling), once (a spending request alone, no grant written) or deny. A request is answered once: a second answer, from here, the CLI or anywhere, is refused naming the first."
    )]
    async fn answer_origin(
        &self,
        p: Parameters<AnswerOriginParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let url = format!("{}/origins/answer", self.url);
        let request = self.client.post(url).json(&args(&p.0));
        self.owner(request, "/origins/answer").await
    }

    #[tool(
        description = "Revoke an originator's grants as the owner (POST /origins/revoke): one power's row (kind and key, the key as list_origins prints it), every row of a kind (kind alone), or every row of the originator (neither). The rows are stamped revoked, never deleted; an originator holding no live row is refused by name."
    )]
    async fn revoke_origin(
        &self,
        p: Parameters<RevokeOriginParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let url = format!("{}/origins/revoke", self.url);
        let request = self.client.post(url).json(&args(&p.0));
        self.owner(request, "/origins/revoke").await
    }
}

// ── ServerHandler ──────────────────────────────────────────────

#[tool_handler]
impl ServerHandler for WalletMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_protocol_version(ProtocolVersion::LATEST)
            .with_instructions(
                "BSV wallet MCP server. All 28 BRC-100 wallet endpoints plus wallet_balance, \
                 five tools over the host's own routes: chain_feed_status, tx_word, health, \
                 pull, register, and three over the owner's: list_origins, answer_origin, \
                 revoke_origin.",
            )
    }
}

// ── main ───────────────────────────────────────────────────────

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = match Config::load() {
        Ok(config) => config,
        Err(refused) if config::asked() => *refused.config,
        Err(refused) => {
            for e in &refused.errors {
                eprintln!("{e}");
            }
            std::process::exit(1);
        }
    };
    if config::asked() {
        print!("{}", config.table());
        std::process::exit(i32::from(!config.refused().is_empty()));
    }

    tracing_subscriber::fmt()
        .with_env_filter(config.log_filter())
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    tracing::info!(
        "Starting bsv-wallet-mcp → {}",
        config::shown_url(&config.wallet_url)
    );

    let server = WalletMcp::from_config(&config);
    let service = server.serve(stdio()).await.inspect_err(|e| {
        tracing::error!("Failed to start MCP server: {e}");
    })?;

    service.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests;
