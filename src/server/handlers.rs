use anyhow::{Context, Result};
use axum::extract::State;
use axum::http::HeaderMap;
use bsv_sdk::wallet::{
    validate_public_key,
    // Batch 4: Transaction types (have serde — pass through)
    AbortActionArgs,
    AbortActionResult,
    // Batch 5: Certificate types (have serde — pass through)
    AcquireCertificateArgs,
    AcquisitionProtocol,
    // Batch 1: Status result types
    AuthenticatedResult,
    // Existing endpoint types
    BasketInsertion,
    // Core types
    Counterparty,
    CreateActionArgs,
    CreateActionInput,
    CreateActionOptions,
    CreateActionOutput,
    CreateHmacArgs,
    CreateSignatureArgs,
    // Batch 3: Crypto arg types (no serde — manual construction)
    DecryptArgs,
    // Batch 6: Discovery types (have serde — pass through)
    DiscoverByAttributesArgs,
    DiscoverByIdentityKeyArgs,
    DiscoverCertificatesResult,
    EncryptArgs,
    // Batch 2: Header types
    GetHeaderArgs,
    GetHeaderResult,
    GetHeightResult,
    GetNetworkResult,
    GetPublicKeyArgs,
    GetVersionResult,
    InternalizeActionArgs,
    InternalizeOutput,
    ListActionsArgs,
    ListCertificatesArgs,
    ListCertificatesResult,
    // Output types
    ListOutputsArgs,
    ListOutputsResult,
    Outpoint,
    Protocol,
    ProveCertificateArgs,
    ProveCertificateResult,
    RelinquishCertificateArgs,
    RelinquishCertificateResult,
    RelinquishOutputArgs,
    RelinquishOutputResult,
    // Key linkage types
    RevealCounterpartyKeyLinkageResult,
    RevealSpecificKeyLinkageResult,
    SecurityLevel,
    SignActionArgs,
    TrustSelf,
    VerifyHmacArgs,
    VerifySignatureArgs,
    WalletCertificate,
    WalletInterface,
    WalletPayment,
    WalletRevealCounterpartyArgs,
    WalletRevealSpecificArgs,
};
use bsv_wallet_toolbox::{Services, StorageSqlx, Wallet, WalletServices};
use serde_json::json;
use std::sync::Arc;

pub use super::error::AppError;
use super::error::Kind;
use super::page_bounds::check_page_bounds;
use super::powers::{Ask, Asker, CERTIFICATE_LIST, IDENTITY_RESOLUTION};
use super::types::*;
use crate::receive_door::TakenIn;
use crate::spend_gate::send_with;
use json_body::Json;

pub mod json_body;

pub type WalletState = Arc<Wallet<StorageSqlx, Services>>;

use super::audit;

/// BRC-43 security level as its number. The enum names are the spec's own
/// meanings: Silent = 0 (never prompts), App = 1 (once per protocol),
/// Counterparty = 2 (once per protocol AND counterparty).
fn cp_str(c: &Counterparty) -> String {
    // The wire spelling, not Rust's Debug. This field exists so a caller can
    // compare a level-2 counterparty against a manifest entry; `Other(PublicKey
    // { compressed: "02…" })` cannot be compared with anything.
    match c {
        Counterparty::Self_ => "self".to_string(),
        Counterparty::Anyone => "anyone".to_string(),
        Counterparty::Other(pk) => pk.to_string().to_lowercase(),
    }
}

fn level_num(l: SecurityLevel) -> u8 {
    match l {
        SecurityLevel::Silent => 0,
        SecurityLevel::App => 1,
        SecurityLevel::Counterparty => 2,
    }
}

/// BRC-100 gives HMAC and signature verification the same result shape.
fn valid_response(valid: bool) -> Json<serde_json::Value> {
    Json(json!({ "valid": valid }))
}

/// The originator a door judges: the `Origin` header's, in the
/// reference's form (`origin_gate::originator_of`: the host lowercased,
/// its port when named, no scheme), which the browser gate admitted before
/// the door (#411). The `Originator` header never stands in for it.
fn extract_originator(headers: &HeaderMap) -> Result<String, AppError> {
    headers
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .and_then(super::origin_gate::originator_of)
        .ok_or_else(|| AppError::new(Kind::Validation, super::origin_gate::NO_ORIGIN))
}

/// BRC-100's privileged keyring (#145, #194): this wallet holds none, so a
/// request with `privileged: true` is refused by its kind (the nine key and
/// crypto calls, `proveCertificate` and a direct `acquireCertificate`), before any key
/// is derived or the call audited; never answered with the everyday key.
/// Absent or `false` is the call as before. `privilegedReason` is read and
/// only logged: it accompanies a privileged request and changes nothing
/// without one.
///
/// The nine request structs carry both as plain fields, not a flattened
/// struct: a flattened field loses serde's path, so a non-boolean
/// `privileged` would be refused without its `privileged:` prefix and a
/// JSON array body an "expected struct" error.
/// They lead the seven calls' structs (an array body's `[0]` is
/// `privileged`) and close the key-linkage calls' as before.
fn refuse_privileged(
    call: &str,
    privileged: Option<bool>,
    reason: Option<&str>,
) -> Result<(), AppError> {
    if privileged != Some(true) {
        return Ok(());
    }
    tracing::info!(call, reason, "privileged request refused");
    Err(AppError::new(
        Kind::PrivilegedNotSupported,
        format!(
            "{call}: privileged is not supported: this wallet holds no privileged keyring, \
             and a privileged request is never answered with the everyday key"
        ),
    ))
}

/// `createAction`'s `noSendChange` (#147), refused by name when it names a
/// coin, before the request is asked, built, stored or posted: the wallet
/// library checks its form and does not use it yet, so passing it on would
/// ignore it silently. Absent, `null` or `[]` is the call as before.
fn refuse_no_send_change(options: Option<&McCreateActionOptions>) -> Result<(), AppError> {
    let absent = options
        .and_then(|o| o.no_send_change.as_ref())
        .is_none_or(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty));
    if absent {
        return Ok(());
    }
    tracing::info!("createAction naming noSendChange refused");
    Err(AppError::new(
        Kind::SendWithNotSupported,
        "createAction: noSendChange is not supported: this wallet does not yet spend a \
         prepared payment's change before that payment is sent. Nothing was built or sent, \
         and every prepared payment is as it was. Send the prepared payment first \
         (options.sendWith naming its txid): its change is then this wallet's to spend \
         without being named",
    ))
}

/// GET /isAuthenticated
pub async fn is_authenticated() -> Json<serde_json::Value> {
    Json(json!({"authenticated": true}))
}

/// POST /getPublicKey
pub async fn get_public_key(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(req): Json<McGetPublicKeyReq>,
) -> Result<Json<McGetPublicKeyRes>, AppError> {
    let originator = extract_originator(&headers)?;
    refuse_privileged(
        "getPublicKey",
        req.privileged,
        req.privileged_reason.as_deref(),
    )?;

    let args = GetPublicKeyArgs {
        identity_key: req.identity_key,
        protocol_id: req.protocol_id.map(|v| parse_protocol_id(&v)).transpose()?,
        key_id: req.key_id,
        counterparty: req
            .counterparty
            .as_deref()
            .map(parse_counterparty)
            .transpose()?,
        for_self: req.for_self,
        privileged: req.privileged,
        privileged_reason: req.privileged_reason,
        seek_permission: None,
    };
    // The identity key's protocol, else the call's (WPM:5142-5188).
    let asked = if args.identity_key {
        Some(Ask::named("identity key retrieval", "identityKey"))
    } else {
        args.protocol_id
            .as_ref()
            .map(|p| Ask::of_protocol(p, args.counterparty.as_ref(), "publicKey"))
    };
    asker
        .ask(
            "/getPublicKey",
            args.privileged_reason.as_deref(),
            asked.into_iter().collect(),
        )
        .await?;

    if let Some(p) = args.protocol_id.as_ref() {
        audit::record(audit::protocol_entry(
            "getPublicKey",
            level_num(p.security_level),
            &p.protocol_name,
            args.counterparty.as_ref().map(cp_str),
            args.key_id.clone(),
            &originator,
        ));
    }
    let result = wallet
        .get_public_key(args, Some(&originator))
        .await
        .map_err(AppError::from)?;

    Ok(Json(McGetPublicKeyRes {
        public_key: result.public_key,
    }))
}

/// POST /createSignature
pub async fn create_signature(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(req): Json<McCreateSignatureReq>,
) -> Result<Json<McCreateSignatureRes>, AppError> {
    let originator = extract_originator(&headers)?;
    refuse_privileged(
        "createSignature",
        req.privileged,
        req.privileged_reason.as_deref(),
    )?;

    // ts-sdk sends exactly one of `data` (hash-then-sign) or
    // `hashToDirectlySign` (sign the 32-byte digest as-is).
    let hash_to_directly_sign = req
        .hash_to_directly_sign
        .map(|h| {
            <[u8; 32]>::try_from(h.as_slice()).map_err(|_| {
                AppError::new(
                    Kind::Validation,
                    "Validation error: hashToDirectlySign must be 32 bytes",
                )
            })
        })
        .transpose()?;
    if req.data.is_none() && hash_to_directly_sign.is_none() {
        return Err(AppError::new(
            Kind::Validation,
            "Validation error: one of data or hashToDirectlySign is required",
        ));
    }

    let args = CreateSignatureArgs {
        data: req.data,
        hash_to_directly_sign,
        protocol_id: parse_protocol_id(&req.protocol_id)?,
        key_id: req.key_id,
        counterparty: Some(parse_counterparty(&req.counterparty)?),
        privileged: req.privileged,
        privileged_reason: req.privileged_reason,
        seek_permission: None,
    };
    asker
        .protocol(
            "/createSignature",
            &args.protocol_id,
            args.counterparty.as_ref(),
            "signing",
        )
        .await?;

    audit::record(audit::protocol_entry(
        "createSignature",
        level_num(args.protocol_id.security_level),
        &args.protocol_id.protocol_name,
        args.counterparty.as_ref().map(cp_str),
        Some(args.key_id.clone()),
        &originator,
    ));
    let result = wallet
        .create_signature(args, Some(&originator))
        .await
        .map_err(AppError::from)?;

    Ok(Json(McCreateSignatureRes {
        signature: result.signature,
    }))
}

/// POST /createAction
///
/// Spending operations are serialized via `SpendingLock` so that concurrent
/// requests queue up ("bus stop" pattern) rather than racing on SQLite's write
/// lock. Non-spending endpoints remain fully concurrent.
pub async fn create_action(
    State(wallet): State<WalletState>,
    axum::Extension(spending_lock): axum::Extension<super::SpendingLock>,
    axum::Extension(verifier): axum::Extension<crate::broadcast_verify::BroadcastVerifier>,
    (axum::Extension(gate), axum::Extension(deferred)): (
        axum::Extension<crate::spend_gate::GateOptions>,
        axum::Extension<send_with::Deferred>,
    ),
    headers: HeaderMap,
    asker: Asker,
    Json(req): Json<McCreateActionReq>,
) -> Result<Json<McCreateActionRes>, AppError> {
    let originator = extract_originator(&headers)?;
    // The request to the toolbox's arguments and the door's `allowPending`
    // word (`create_action_args`; the fuzz target `served_json` calls it).
    let (args, allow_pending) = create_action_args(req)?;
    // Its powers, before the lock (#414 L5b): each output's basket, then
    // each label; the spend is asked inside the lock (L6), below.
    asker
        .ask(
            "/createAction",
            Some(&args.description),
            create_action_asks(&args),
        )
        .await?;

    let named = send_with::named_in(&args).to_vec();
    let sender = asker.sender("/createAction", &named).await?;
    let gate = gate.with_allow_pending(allow_pending).with_sender(sender);

    // The call only sends (#147): nothing is built and no coin is taken, so
    // it takes no lock, asks no spend and leaves no row: the spend was asked
    // and tallied when the payment was prepared. The gate judges the coins of
    // each payment it names.
    if send_with::only_sends(&args) {
        let sent = crate::spend_gate::create_action(&wallet, args, &originator, &gate)
            .await
            .map_err(AppError::from_gate_error)?;
        tracing::info!(originator = %originator, results = ?sent.send_with_results, "createAction sendWith");
        return Ok(Json(McCreateActionRes {
            send_with_results: sent
                .send_with_results
                .and_then(|r| serde_json::to_value(r).ok()),
            ..Default::default()
        }));
    }

    // Whether this request performs an immediate broadcast (vs. no-send /
    // delayed / external-signing). Only immediate broadcasts are verified.
    let (opt_no_send, opt_accept_delayed) = args
        .options
        .as_ref()
        .map(|o| {
            (
                o.no_send.unwrap_or(false),
                o.accept_delayed_broadcast.unwrap_or(false),
            )
        })
        .unwrap_or((false, false));

    let output_count = args.outputs.as_ref().map(|o| o.len()).unwrap_or(0);
    let total_sats = crate::spend_gate::amount_of(&args);

    // Acquire spending lock — queues behind any in-flight createAction.
    // Once the previous tx completes (and its change UTXO exists), we proceed.
    // The spend is judged under it (#414 L6, W6: the outputs' sum against
    // the month's tally and the ceiling), and a spend the owner must answer
    // waits with the lock released.
    let (_guard, tally) = asker
        .spend(
            "/createAction",
            Some(&args.description),
            total_sats,
            &spending_lock,
        )
        .await?;

    // A real wallet prompts here unless the app declared a BRC-73
    // `spendingAuthorization` budget — including for a FEE-ONLY action (an
    // OP_RETURN marker, total_sats == 0) which still costs a miner fee.
    audit::record(audit::spend_entry(
        "createAction",
        total_sats,
        Some(args.description.clone()),
        &originator,
    ));
    // A coin whose transaction drew no accepting word on its immediate post,
    // with no status source holding it, is not selected (`spend_guard`).
    crate::spend_guard::run(wallet.storage())
        .await
        .map_err(|e| AppError::from_pre_door(e, "spend guard"))?;
    // The spend gate (R1 (b), (d), R3 (b)): the toolbox allocates only
    // coins whose creator is mined at SPEND_DEPTH, our own change under
    // SPEND_OWN_CHANGE, or a received pending coin under this action's
    // `allowPending: received`; a named input passes the same judgment; a
    // refusal lists every coin held back.
    // The spend's row opens first (#414 L6): a write the store refuses
    // refuses the call by the store's class, with nothing built.
    let open = tally.open(&wallet).await?;
    let built = crate::spend_gate::create_action(&wallet, args, &originator, &gate).await;
    let result = match built {
        Ok(result) => result,
        Err(e) => {
            open.drop_row(&wallet).await;
            return Err(AppError::from_gate_error(e));
        }
    };
    open.settle(&wallet, &result).await;
    drop(_guard);
    if let Some(template) = &result.signable_transaction {
        deferred.keep(
            crate::spend_gate::reference_string(&template.reference),
            named,
        );
    }

    tracing::info!(
        originator = %originator,
        outputs = output_count,
        total_satoshis = total_sats,
        txid = ?result.txid.as_ref().map(ToString::to_string),
        "createAction"
    );

    // Build AtomicBEEF from result.beef (which has ancestors) + txid.
    // result.tx is raw tx bytes; clients expect AtomicBEEF.
    let atomic_beef = match (result.beef.as_ref(), result.txid.as_ref()) {
        (Some(beef_bytes), Some(txid)) => {
            match bsv_sdk::transaction::Beef::from_binary(beef_bytes) {
                Ok(mut beef) => match beef.to_binary_atomic(*txid) {
                    Ok(ab) => Some(ab),
                    Err(e) => {
                        tracing::warn!(error = %e, "Failed to build AtomicBEEF, falling back to raw tx");
                        result.tx.clone()
                    }
                },
                Err(e) => {
                    tracing::warn!(error = %e, "Failed to parse BEEF, falling back to raw tx");
                    result.tx.clone()
                }
            }
        }
        _ => result.tx.clone(),
    };

    // Post-broadcast follow-up (see `broadcast_follow_up`). From the toolbox
    // 0.7.4 a broadcaster's refusal on the immediate post is a hint, not an
    // error (bsv-stack-lean #66): `create_action` returns the txid with
    // `sending`, the refusal on the request's history, the inputs locked.
    //   * ACCEPTED by the broadcaster (`sendWithResults: unproven`): answer now;
    //     the presence probe runs in the background and records evidence; it
    //     never retires a transaction a broadcaster took.
    //   * No accepting word (`sending`: a refusal, a transient word, no
    //     broadcaster reached): verify inline. A definitive absence of a
    //     transaction no broadcaster took retires it (the host's act on
    //     `built`) when nobody may hold it, and holds it otherwise. Then the
    //     one function says what became of it (`not_settled::read`): not
    //     sent is 502 BROADCAST_REJECTED; not settled is 200 with the reason,
    //     and not to pay again, in `broadcast.notSettled`.
    //   * Not broadcast (noSend / delayed / deferred signing): nothing.
    let disposition =
        super::broadcast_follow_up::disposition(&result, opt_no_send, opt_accept_delayed);
    let mut asked = crate::not_settled::Asked::Nothing;
    if let Some(txid) = result.txid.as_ref() {
        let txid_hex = txid.to_string();
        let probe = verifier.clone();
        let report_wallet = wallet.clone();
        let report_opts = gate.tracker.clone();
        // The unproven ancestors the package carried: network presence of
        // the new tx vouches for them too (the broadcast memory's `seen`).
        let ancestors: Vec<String> = result
            .beef
            .as_deref()
            .map(|beef| bsv_wallet_toolbox::unproven_ancestors_in_beef(beef, &txid_hex))
            .unwrap_or_default();
        let outcome = super::broadcast_follow_up::follow_up(
            disposition,
            txid_hex.clone(),
            move |txid| async move { probe.verify_report(&txid).await },
            move |txid, report| async move {
                super::broadcast_follow_up::apply_presence_report(
                    report_wallet.storage(),
                    report_wallet.services(),
                    &report_opts,
                    &txid,
                    &ancestors,
                    &report,
                )
                .await;
            },
        )
        .await;
        if let super::broadcast_follow_up::FollowUp::Asked(answer) = outcome {
            asked = answer;
        }
    }
    let sent = result.send_with_results.as_deref();
    let broadcast = match post_word_of(&wallet, result.txid.as_ref(), sent, asked).await {
        Ok(broadcast) => broadcast,
        Err(rejected) => {
            // Retired, its inputs released: the spend leaves the tally.
            open.drop_row(&wallet).await;
            return Err(rejected);
        }
    };

    Ok(Json(McCreateActionRes {
        txid: result.txid.map(|t| t.to_string()),
        tx: atomic_beef,
        send_with_results: result
            .send_with_results
            .and_then(|r| serde_json::to_value(r).ok()),
        signable_transaction: result.signable_transaction.map(|st| {
            // BRC-100's Base64String is the storage handle's twelve bytes.
            let reference = crate::spend_gate::reference_string(&st.reference);
            McSignableTransaction {
                tx: st.tx,
                reference,
            }
        }),
        no_send_change: result
            .no_send_change
            .and_then(|v| serde_json::to_value(v).ok()),
        broadcast,
    }))
}

/// `createAction`'s powers before the lock, in the reference's order
/// (WPM:4305-4321): the basket of each output that names one (insertion),
/// then each label (apply). The spend follows them inside the lock
/// (`Asker::spend`), its amount W6's: the requested outputs' sum before the
/// toolbox builds, so an action whose outputs sum to 0 asks no spend here,
/// where the reference asks one for its fee.
fn create_action_asks(args: &CreateActionArgs) -> Vec<Ask> {
    let outputs = args.outputs.as_deref().unwrap_or_default();
    let mut asks = baskets_asked(
        outputs.iter().filter_map(|o| o.basket.as_deref()),
        "insertion",
    );
    asks.extend(labels_asked(args.labels.as_deref(), "apply"));
    asks
}

/// One label power per label named, for `usage` (`apply`, `list`).
fn labels_asked(labels: Option<&[String]>, usage: &'static str) -> Vec<Ask> {
    let labels = labels.unwrap_or_default();
    labels.iter().map(|l| Ask::label(l, usage)).collect()
}

/// One basket power per basket named, in the order first named.
fn baskets_asked<'a>(baskets: impl Iterator<Item = &'a str>, usage: &'static str) -> Vec<Ask> {
    let mut seen: Vec<&str> = Vec::new();
    for basket in baskets {
        if !seen.contains(&basket) {
            seen.push(basket);
        }
    }
    seen.into_iter().map(|b| Ask::basket(b, usage)).collect()
}

/// POST /internalizeAction
pub async fn internalize_action(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(req): Json<McInternalizeActionReq>,
) -> Result<Json<McInternalizeActionRes>, AppError> {
    let originator = extract_originator(&headers)?;
    validate_internalize_instructions(&req)?;
    let args = internalize_args(req);
    // BRC-237, ahead of the door: a proven entry of exactly 64 bytes is
    // refused by name, nothing asked, stored or posted.
    crate::proof_length::screen_beef(&args.tx)
        .map_err(|refused| AppError::new(Kind::Validation, refused.to_string()))?;
    // Each basket insertion's basket, then each label (WPM:4990-5078).
    let baskets = args
        .outputs
        .iter()
        .filter_map(|o| o.insertion_remittance.as_ref().map(|i| i.basket.as_str()));
    let mut asks = baskets_asked(baskets, "insertion");
    asks.extend(labels_asked(args.labels.as_deref(), "apply"));
    asker
        .ask("/internalizeAction", Some(&args.description), asks)
        .await?;

    let output_count = args.outputs.len();
    let subject = super::post_word::atomic_subject(&args.tx);
    let taken =
        crate::receive_door::take_in(wallet.as_ref(), wallet.storage(), args, &originator).await?;

    tracing::info!(
        originator = %originator,
        outputs = output_count,
        recorded = taken.recorded(),
        held = taken.held_words().is_some(),
        "internalizeAction"
    );
    // What stands of the post, where no broadcaster took it.
    let broadcast = match subject {
        Some(txid) => {
            super::post_word::post_word(wallet.storage(), wallet.identity_key(), &txid).await
        }
        None => None,
    };

    let accepted = match taken {
        TakenIn::Accepted => true,
        TakenIn::Declined => false,
        TakenIn::Held(review) => return Err(AppError::payment_held(review, broadcast)),
    };
    Ok(Json(McInternalizeActionRes {
        accepted,
        broadcast,
    }))
}

/// Refuse oversized insertion instructions before any output can be stored.
fn validate_internalize_instructions(req: &McInternalizeActionReq) -> Result<(), AppError> {
    // #157: validate every output before the wallet can store any of them.
    // String::len counts UTF-8 bytes. The reference applies this bound only
    // at internalizeAction, not to createAction's output instructions.
    const CUSTOM_INSTRUCTIONS_MAX_BYTES: usize = 1000;
    for output in &req.outputs {
        if let Some(instructions) = output
            .insertion_remittance
            .as_ref()
            .and_then(|insertion| insertion.custom_instructions.as_deref())
        {
            let bytes = instructions.len();
            if bytes > CUSTOM_INSTRUCTIONS_MAX_BYTES {
                return Err(AppError::new(
                    Kind::Validation,
                    format!(
                        "Validation error: customInstructions: no more than 1000 length. \
                     (UTF-8 bytes: limit {CUSTOM_INSTRUCTIONS_MAX_BYTES}, got {bytes})"
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// The toolbox's `internalizeAction` arguments for a caller's request, the
/// gate's rule label stripped from its labels.
#[must_use]
pub fn internalize_args(req: McInternalizeActionReq) -> InternalizeActionArgs {
    let mut args = InternalizeActionArgs {
        tx: req.tx,
        outputs: req
            .outputs
            .into_iter()
            .map(|o| InternalizeOutput {
                output_index: o.output_index,
                protocol: o.protocol,
                payment_remittance: o.payment_remittance.map(|p| WalletPayment {
                    derivation_prefix: p.derivation_prefix,
                    derivation_suffix: p.derivation_suffix,
                    sender_identity_key: p.sender_identity_key,
                }),
                insertion_remittance: o.insertion_remittance.map(|i| BasketInsertion {
                    basket: i.basket,
                    custom_instructions: i.custom_instructions,
                    tags: i.tags,
                }),
            })
            .collect(),
        description: req.description,
        labels: req.labels,
        seek_permission: None,
    };
    // The rule's label is the gate's to write, never a caller's (F4 of the
    // #44 CLI review): a forged one would read as underRule.
    crate::spend_gate::strip_rule_label(&mut args.labels);
    args
}

/// The toolbox's `createAction` arguments for a caller's request, with the
/// door's `allowPending` word. The handler calls it (then the lock, the
/// guard, the gate); the fuzz target `served_json` calls it with no store.
///
/// # Errors
///
/// A non-empty `noSendChange` (`refuse_no_send_change`, #147), an
/// `allowPending` word the gate does not read, a `sendWith` entry that is
/// no txid, a locking or unlocking script that is not hex, or an input outpoint that does not parse.
pub fn create_action_args(
    req: McCreateActionReq,
) -> Result<(CreateActionArgs, crate::spend_gate::AllowPending), AppError> {
    // Refused ahead of everything (#147).
    refuse_no_send_change(req.options.as_ref())?;
    // R1 (d): the action's word, read here at the door and nowhere else:
    // `"received"`, or the scoped `{"received": ["txid:vout", ...]}` (#63).
    let allow_pending = crate::spend_gate::AllowPending::from_json(req.allow_pending.as_ref())
        .map_err(bsv_wallet_toolbox::Error::InvalidArgument)?;

    let outputs = create_action_outputs(req.outputs)?;
    let inputs = create_action_inputs(req.inputs)?;

    let args = CreateActionArgs {
        description: req.description,
        input_beef: req.input_beef,
        inputs,
        outputs,
        lock_time: req.lock_time,
        version: None,
        labels: req.labels,
        options: req
            .options
            .as_ref()
            .map(create_action_options)
            .transpose()?,
    };
    Ok((args, allow_pending))
}

/// A request's outputs, each locking script decoded from hex.
fn create_action_outputs(
    outputs: Option<Vec<McCreateActionOutput>>,
) -> Result<Option<Vec<CreateActionOutput>>> {
    outputs
        .map(|outs| {
            outs.into_iter()
                .map(|o| {
                    Ok(CreateActionOutput {
                        locking_script: hex::decode(&o.locking_script)?,
                        satoshis: o.satoshis,
                        output_description: o.output_description,
                        basket: o.basket,
                        custom_instructions: o.custom_instructions,
                        tags: o.tags,
                    })
                })
                .collect::<Result<Vec<_>>>()
        })
        .transpose()
}

/// Map caller-provided explicit inputs (e.g. a covenant spend carrying a full
/// unlockingScript). An absent/empty list stays `Some(vec![])` so the wallet
/// auto-selects its own funding UTXOs: the prior behaviour for plain sends.
/// Before this, the handler discarded `inputs`/`inputBEEF`/`lockTime`, so any
/// covenant input was silently dropped and the tx was funded from change.
fn create_action_inputs(
    inputs: Option<Vec<McCreateActionInput>>,
) -> Result<Option<Vec<CreateActionInput>>, AppError> {
    let Some(reqs) = inputs.filter(|reqs| !reqs.is_empty()) else {
        return Ok(Some(vec![]));
    };
    let mut mapped = Vec::with_capacity(reqs.len());
    for i in reqs {
        let outpoint = Outpoint::from_string(&i.outpoint)
            .map_err(|e| anyhow::anyhow!("invalid input outpoint '{}': {e}", i.outpoint))?;
        let unlocking_script = match i.unlocking_script {
            // [SRC] ts-stack `edf6e03`, `packages/sdk/src/wallet/validationHelpers.ts:522-528`.
            Some(h) => {
                // Include JavaScript's U+FEFF trim and count UTF-16 code units.
                // Rust also trims U+0085 via is_whitespace; JavaScript's trim does not.
                let h = h.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
                let length = h.encode_utf16().count();
                if length % 2 != 0 {
                    return Err(AppError::new(
                        Kind::Validation,
                        format!("The unlockingScript parameter must be even length, not {length}."),
                    ));
                }
                Some(hex::decode(h).map_err(|_| {
                    AppError::new(
                        Kind::Validation,
                        "The unlockingScript parameter must be hexadecimal string.",
                    )
                })?)
            }
            None => None,
        };
        mapped.push(CreateActionInput {
            outpoint,
            input_description: i.input_description.unwrap_or_else(|| "input".to_string()),
            unlocking_script,
            unlocking_script_length: i.unlocking_script_length,
            sequence_number: i.sequence_number,
        });
    }
    Ok(Some(mapped))
}

/// A request's options; `trustSelf` is read only as `"known"`, and a
/// `sendWith` that names no txid is the caller's error.
fn create_action_options(o: &McCreateActionOptions) -> Result<CreateActionOptions, AppError> {
    let txids = |named: &Vec<String>| named.iter().map(|t| t.parse()).collect();
    let send_with = o.send_with.as_ref().map(txids).transpose();
    Ok(CreateActionOptions {
        accept_delayed_broadcast: o.accept_delayed_broadcast,
        randomize_outputs: o.randomize_outputs,
        sign_and_process: o.sign_and_process,
        no_send: o.no_send,
        trust_self: match o.trust_self.as_deref() {
            Some("known") => Some(TrustSelf::Known),
            _ => None,
        },
        send_with: send_with.map_err(|_: bsv_sdk::Error| {
            AppError::new(
                Kind::Validation,
                "The sendWith parameter must be a list of 32-byte hexadecimal transaction IDs.",
            )
        })?,
        ..Default::default()
    })
}

// --- Helpers ---

/// Parse [2, "protocol_name"] → Protocol
fn parse_protocol_id(v: &serde_json::Value) -> Result<Protocol> {
    let arr = v.as_array().context("protocolID must be an array")?;
    let level = arr
        .first()
        .and_then(|v| v.as_u64())
        .context("protocolID[0] must be an integer")?;
    let name = arr
        .get(1)
        .and_then(|v| v.as_str())
        .context("protocolID[1] must be a string")?;
    Ok(Protocol::new(
        match level {
            0 => SecurityLevel::Silent,
            1 => SecurityLevel::App,
            2 => SecurityLevel::Counterparty,
            _ => anyhow::bail!("invalid security level: {level}"),
        },
        name,
    ))
}

/// Parse "03abc..." → Counterparty::Other(PublicKey). A caller's key argument
/// (here and at the two linkage doors' `counterparty` and `verifier`) is read
/// by the reference wallet's argument rule (`validatePublicKey`,
/// ts-stack@edf6e03 `sdk/src/wallet/validationHelpers.ts:185-191`) through
/// bsv-rs's helper (0.9.0-beta.6, #579): trimmed, either case, 66
/// characters, `02`/`03`, an x below p that is a point's; a refusal is a
/// `WalletRefusal` of class InvalidParameter in the reference's words. It
/// replaced #377's host strict reader, which read an uncompressed key.
fn parse_counterparty(s: &str) -> Result<Counterparty> {
    match s {
        "self" => Ok(Counterparty::Self_),
        "anyone" => Ok(Counterparty::Anyone),
        hex => Ok(Counterparty::Other(validate_public_key(
            hex,
            "counterparty",
        )?)),
    }
}

// =============================================================================
// Batch 1: Status (GET endpoints)
// =============================================================================

/// GET /getHeight
pub async fn get_height(
    State(wallet): State<WalletState>,
) -> Result<Json<GetHeightResult>, AppError> {
    let result = wallet
        .get_height(Some("localhost"))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

/// GET /getNetwork
pub async fn get_network(
    State(wallet): State<WalletState>,
) -> Result<Json<GetNetworkResult>, AppError> {
    let result = wallet
        .get_network(Some("localhost"))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

/// This wallet's version string (#122 item 6): BRC-100's
/// `[vendor]-[major].[minor].[patch]`, 7 to 30 bytes (`wallet/0100.md:2671`
/// at `5119a9b`), the shape the MetaNet Client answers through its toolbox
/// (`wallet-brc100-1.0.0`, ts-stack `edf6e03` wallet-toolbox `Wallet.ts:1323`):
/// the package's name and its version's core. A pre-release identifier and
/// the toolbox's version have no room in that shape; `bsv-wallet --version`
/// prints the package's whole version.
pub const WALLET_VERSION: &str = concat!(
    env!("CARGO_PKG_NAME"),
    "-",
    env!("CARGO_PKG_VERSION_MAJOR"),
    ".",
    env!("CARGO_PKG_VERSION_MINOR"),
    ".",
    env!("CARGO_PKG_VERSION_PATCH"),
);

/// GET /getVersion: [`WALLET_VERSION`], never the toolbox's own string. Its
/// shape, and that it names nothing of the build (a pre-release, a sha, the
/// toolchain), is pinned by #540's test
/// (`the_version_door_is_brc100s_shape_and_names_nothing_of_the_build`).
pub async fn get_version() -> Json<GetVersionResult> {
    Json(GetVersionResult {
        version: WALLET_VERSION.to_string(),
    })
}

/// GET /waitForAuthentication
pub async fn wait_for_authentication(
    State(wallet): State<WalletState>,
) -> Result<Json<AuthenticatedResult>, AppError> {
    let result = wallet
        .wait_for_authentication(Some("localhost"))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

// =============================================================================
// Batch 2: Header
// =============================================================================

/// POST /getHeaderForHeight
pub async fn get_header_for_height(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    Json(args): Json<GetHeaderArgs>,
) -> Result<Json<GetHeaderResult>, AppError> {
    let originator = extract_originator(&headers)?;
    let result = wallet
        .get_header_for_height(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

// =============================================================================
// Batch 3: Crypto
// =============================================================================

/// POST /verifySignature
pub async fn verify_signature(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(req): Json<McVerifySignatureReq>,
) -> Result<Json<serde_json::Value>, AppError> {
    let originator = extract_originator(&headers)?;
    refuse_privileged(
        "verifySignature",
        req.privileged,
        req.privileged_reason.as_deref(),
    )?;
    let args = VerifySignatureArgs {
        data: req.data,
        hash_to_directly_verify: None,
        signature: req.signature,
        protocol_id: parse_protocol_id(&req.protocol_id)?,
        key_id: req.key_id,
        counterparty: req
            .counterparty
            .as_deref()
            .map(parse_counterparty)
            .transpose()?,
        for_self: req.for_self,
        privileged: req.privileged,
        privileged_reason: req.privileged_reason,
        seek_permission: None,
    };
    asker
        .protocol(
            "/verifySignature",
            &args.protocol_id,
            args.counterparty.as_ref(),
            "signing",
        )
        .await?;
    let result = wallet
        .verify_signature(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(valid_response(result.valid))
}

/// POST /encrypt
pub async fn encrypt(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(req): Json<McEncryptReq>,
) -> Result<Json<serde_json::Value>, AppError> {
    let originator = extract_originator(&headers)?;
    refuse_privileged("encrypt", req.privileged, req.privileged_reason.as_deref())?;
    let args = EncryptArgs {
        plaintext: req.plaintext,
        protocol_id: parse_protocol_id(&req.protocol_id)?,
        key_id: req.key_id,
        counterparty: req
            .counterparty
            .as_deref()
            .map(parse_counterparty)
            .transpose()?,
        privileged: req.privileged,
        privileged_reason: req.privileged_reason,
        seek_permission: None,
    };
    asker
        .protocol(
            "/encrypt",
            &args.protocol_id,
            args.counterparty.as_ref(),
            "encrypting",
        )
        .await?;
    audit::record(audit::protocol_entry(
        "encrypt",
        level_num(args.protocol_id.security_level),
        &args.protocol_id.protocol_name,
        args.counterparty.as_ref().map(cp_str),
        Some(args.key_id.clone()),
        &originator,
    ));
    let result = wallet
        .encrypt(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(json!({ "ciphertext": result.ciphertext })))
}

/// POST /decrypt
pub async fn decrypt(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(req): Json<McDecryptReq>,
) -> Result<Json<serde_json::Value>, AppError> {
    let originator = extract_originator(&headers)?;
    refuse_privileged("decrypt", req.privileged, req.privileged_reason.as_deref())?;
    let args = DecryptArgs {
        ciphertext: req.ciphertext,
        protocol_id: parse_protocol_id(&req.protocol_id)?,
        key_id: req.key_id,
        counterparty: req
            .counterparty
            .as_deref()
            .map(parse_counterparty)
            .transpose()?,
        privileged: req.privileged,
        privileged_reason: req.privileged_reason,
        seek_permission: None,
    };
    asker
        .protocol(
            "/decrypt",
            &args.protocol_id,
            args.counterparty.as_ref(),
            "encrypting",
        )
        .await?;
    audit::record(audit::protocol_entry(
        "decrypt",
        level_num(args.protocol_id.security_level),
        &args.protocol_id.protocol_name,
        args.counterparty.as_ref().map(cp_str),
        Some(args.key_id.clone()),
        &originator,
    ));
    let result = wallet
        .decrypt(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(json!({ "plaintext": result.plaintext })))
}

/// POST /createHmac
pub async fn create_hmac(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(req): Json<McCreateHmacReq>,
) -> Result<Json<serde_json::Value>, AppError> {
    let originator = extract_originator(&headers)?;
    refuse_privileged(
        "createHmac",
        req.privileged,
        req.privileged_reason.as_deref(),
    )?;
    let args = CreateHmacArgs {
        data: req.data,
        protocol_id: parse_protocol_id(&req.protocol_id)?,
        key_id: req.key_id,
        counterparty: req
            .counterparty
            .as_deref()
            .map(parse_counterparty)
            .transpose()?,
        privileged: req.privileged,
        privileged_reason: req.privileged_reason,
        seek_permission: None,
    };
    asker
        .protocol(
            "/createHmac",
            &args.protocol_id,
            args.counterparty.as_ref(),
            "hmac",
        )
        .await?;
    audit::record(audit::protocol_entry(
        "createHmac",
        level_num(args.protocol_id.security_level),
        &args.protocol_id.protocol_name,
        args.counterparty.as_ref().map(cp_str),
        Some(args.key_id.clone()),
        &originator,
    ));
    let result = wallet
        .create_hmac(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(json!({ "hmac": result.hmac.to_vec() })))
}

/// POST /verifyHmac
pub async fn verify_hmac(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(req): Json<McVerifyHmacReq>,
) -> Result<Json<serde_json::Value>, AppError> {
    let originator = extract_originator(&headers)?;
    refuse_privileged(
        "verifyHmac",
        req.privileged,
        req.privileged_reason.as_deref(),
    )?;
    let hmac: [u8; 32] = req
        .hmac
        .try_into()
        .map_err(|_| anyhow::anyhow!("hmac must be exactly 32 bytes"))?;
    let args = VerifyHmacArgs {
        data: req.data,
        hmac,
        protocol_id: parse_protocol_id(&req.protocol_id)?,
        key_id: req.key_id,
        counterparty: req
            .counterparty
            .as_deref()
            .map(parse_counterparty)
            .transpose()?,
        privileged: req.privileged,
        privileged_reason: req.privileged_reason,
        seek_permission: None,
    };
    asker
        .protocol(
            "/verifyHmac",
            &args.protocol_id,
            args.counterparty.as_ref(),
            "hmac",
        )
        .await?;
    let result = wallet
        .verify_hmac(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(valid_response(result.valid))
}

// =============================================================================
// Batch 4: Transaction Workflow
// =============================================================================

/// The gate's judgment of the payments a `signAction` sends beside its own
/// (#147), before anything is signed; `args` then names what the library is
/// handed, whether they were named here or when the action was made.
async fn admit_signed_with(
    wallet: &WalletState,
    gate: &crate::spend_gate::GateOptions,
    args: &mut SignActionArgs,
    named: &[bsv_sdk::Txid],
) -> Result<send_with::Named, AppError> {
    if named.is_empty() {
        return Ok(send_with::Named::default());
    }
    let coins = crate::spend_gate::UserCoins::from_wallet(wallet)
        .await
        .map_err(|e| AppError::from_pre_door(e, "spend gate"))?;
    let admitted = send_with::Named::of(coins, wallet.services(), gate, named)
        .await
        .map_err(AppError::from_gate_error)?;
    args.options.get_or_insert_with(Default::default).send_with = Some(admitted.handed());
    Ok(admitted)
}

/// POST /signAction
///
/// The payments sent with the signed one (its own `sendWith`, else the one
/// its `createAction` named) pass the spend gate first (#147): one that is
/// held refuses the call with nothing signed, and the action stays pending.
pub async fn sign_action(
    State(wallet): State<WalletState>,
    axum::Extension(gate): axum::Extension<crate::spend_gate::GateOptions>,
    axum::Extension(deferred): axum::Extension<send_with::Deferred>,
    headers: HeaderMap,
    asker: Asker,
    Json(mut args): Json<SignActionArgs>,
) -> Result<Json<McSignActionRes>, AppError> {
    let originator = extract_originator(&headers)?;
    let reference = args.reference.clone();
    let named = args.options.as_ref().and_then(|o| o.send_with.clone());
    let named = named.unwrap_or_else(|| deferred.of(&reference));
    let gate = gate.with_sender(asker.sender("/signAction", &named).await?);
    let named = admit_signed_with(&wallet, &gate, &mut args, &named).await?;
    let mut result = wallet
        .sign_action(args, Some(&originator))
        .await
        .map_err(|e| AppError::from_sign_action(named.error(e)))?;
    tracing::info!(originator = %originator, reference = %reference, "signAction");
    deferred.forget(&reference);
    let results = result.send_with_results.as_mut();
    named.sent(wallet.storage(), results).await;
    // The create door's word (#659): the deferred action is signed, so it
    // is `built` from here, its post's take heard.
    if let Some(txid) = result.txid.as_ref() {
        crate::tracker_host::signed_word(wallet.storage(), &txid.to_string()).await;
    }
    // The deferred spend's tally row gains its txid (#414 L6).
    if let Some(txid) = result.txid.as_ref() {
        if let Err(e) =
            crate::store::origin_grants::signed(wallet.storage(), &reference, &txid.to_string())
                .await
        {
            tracing::warn!(reference = %reference, error = %e, "browser gate: the signed spend's txid was not tallied");
        }
    }
    let broadcast = post_word_of(
        &wallet,
        result.txid.as_ref(),
        result.send_with_results.as_deref(),
        crate::not_settled::Asked::Nothing,
    )
    .await?;
    // Same wire shape as create_action: txid as hex, tx (AtomicBEEF) as a
    // number array — see McSignActionRes for why the toolbox struct cannot be
    // serialized directly.
    Ok(Json(McSignActionRes {
        txid: result.txid.map(|t| t.to_string()),
        tx: result.tx,
        send_with_results: result
            .send_with_results
            .and_then(|r| serde_json::to_value(r).ok()),
        broadcast,
    }))
}

/// The broadcast word an action's answer carries when its immediate post drew
/// no accepting word (`sending`), by what became of the payment since
/// ([`crate::not_settled::read`], the network having answered `asked`); none
/// where it was sent. One queued for a later send was not posted, so nothing
/// became of it yet.
///
/// # Errors
///
/// `BROADCAST_REJECTED` where the payment was not sent.
async fn post_word_of(
    wallet: &WalletState,
    txid: Option<&bsv_sdk::Txid>,
    sent: Option<&[bsv_sdk::wallet::SendWithResult]>,
    asked: crate::not_settled::Asked,
) -> Result<Option<super::post_word::PostWord>, AppError> {
    use super::post_word::{payment_word, post_word, was_posted};
    use crate::not_settled::Outcome;
    let Some(txid) = txid.filter(|txid| super::broadcast_follow_up::sending(sent, txid)) else {
        return Ok(None);
    };
    let (storage, identity) = (wallet.storage(), wallet.identity_key());
    let txid = txid.to_string();
    if !was_posted(storage, &txid).await {
        return Ok(post_word(storage, identity, &txid).await);
    }
    match crate::not_settled::read(storage, &txid, asked).await {
        Outcome::Taken => Ok(None),
        Outcome::NotSent(_) => Err(AppError::broadcast_rejected(&txid)),
        Outcome::NotSettled(told) => Ok(Some(payment_word(storage, identity, &txid, &told).await)),
    }
}

/// POST /abortAction
///
/// Refuses a transaction a broadcaster took, including an `unfail` request
/// or any request holding a proof, whatever its status says.
pub async fn abort_action(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    Json(args): Json<AbortActionArgs>,
) -> Result<Json<AbortActionResult>, AppError> {
    let originator = extract_originator(&headers)?;
    let name = args.reference.clone();
    let result = abort_guarded(&wallet, args, &originator).await?;
    // The aborted spend leaves the month's tally (#414 L6): the row its
    // reference or its txid names, of this originator.
    if let Err(e) = crate::store::origin_grants::unspent(wallet.storage(), &originator, &name).await
    {
        tracing::warn!(originator = %originator, reference = %name, error = %e, "browser gate: the aborted spend was not taken from the tally");
    }
    Ok(Json(result))
}

/// `abortAction` as this host makes it, at the served door and at the
/// command line (`bsv-wallet abort-action`, #673): a transaction a
/// broadcaster took is never aborted, whatever the caller knows: it stays
/// until a proof, a node verdict or a competitor's checked proof
/// (bsv-stack-lean #66; #24). One no broadcaster took is the toolbox's to
/// abort, which frees the inputs it holds and writes it `failed`; it refuses
/// one a broadcaster may still hold (a post of it in flight, or one some
/// broadcaster has not refused: [`crate::retire_guard::post_record`], #746).
/// Not one either whose coin an earlier failed payment, which may still be
/// mined, spends too. The library's abort is called in
/// [`crate::retire_guard::door`] alone, behind the guard (rule A12).
///
/// # Errors
///
/// 409 `CONFLICT` for a transaction a broadcaster took or may still hold, one
/// with such a transaction built on it, or
/// a held refused payment (its refusal hold open, whatever the setting); the store busy
/// (503 `STORE_BUSY`) at the guard's read; the wallet's own refusal (an
/// unknown reference, a status it does not abort) by its class.
pub async fn abort_guarded<V: WalletServices + Send + Sync + 'static>(
    wallet: &Wallet<StorageSqlx, V>,
    args: AbortActionArgs,
    originator: &str,
) -> Result<AbortActionResult, AppError> {
    let done = crate::retire_guard::door::abort_by_wallet(wallet, args, originator).await;
    let done = match done.map_err(abort_pre_check_fault)? {
        Ok(done) => done,
        Err(refused) => {
            let road = match &refused {
                crate::retire_guard::AbortRefusal::Held(txid) => {
                    crate::store::refusal_hold::open_hold_of(wallet.storage().pool(), txid)
                        .await
                        .map_err(abort_pre_check_fault)?
                        .map(|(_, road, _)| road)
                }
                _ => None,
            };
            let text = abort_refusal_text(&refused, road.as_deref());
            let refusal = AppError::new(Kind::Conflict, text);
            return Err(match refused {
                crate::retire_guard::AbortRefusal::MayBeHeld(_) => {
                    refusal.with_hint(MAY_STILL_BE_HELD)
                }
                _ => refusal,
            });
        }
    };
    let refused = match done {
        Ok(done) => return Ok(done),
        Err(bsv_sdk::Error::AbortAccepted(refused)) => refused,
        Err(e) => return Err(AppError::from(e)),
    };
    // The reason is the library's own, in the refusal: nothing is read again.
    let may_be_held = refused
        .accepting_word
        .as_deref()
        .is_some_and(|word| word.starts_with(LEFT));
    let refusal = AppError::from(bsv_sdk::Error::AbortAccepted(refused));
    Err(if may_be_held {
        refusal.with_hint(MAY_STILL_BE_HELD)
    } else {
        refusal
    })
}

/// How the library's reason starts where a post of the transaction is not
/// known to be held by nobody (`PostRecord::left`), and no other reason of
/// its refusal of an abort (`tests/prepared_cli/posts.rs` holds both forms of
/// it, from the library's own record).
const LEFT: &str = "handed to ";

/// The hint of an abort refused because a broadcaster may still hold the
/// transaction: how the wait ends.
const MAY_STILL_BE_HELD: &str = "a broadcaster may still hold this transaction, so its coins \
     stay with it. It can be aborted once the wallet has offered it again by itself and every \
     broadcaster that received it has refused it: `bsv-wallet daemon` offers it on its schedule, \
     `bsv-wallet tick` once when an offer is due, `serve` never. One that never refuses it (its \
     calls only time out, or it answers that it keeps it beside another transaction of the same \
     coin) does not end that wait: then `bsv-wallet reconcile-broadcasts --execute` holds the \
     transaction and `bsv-wallet release-held <txid> --execute` ends it, once an offer made \
     TRACKER_AGE_SECS after the last is refused or left unanswered and two status sources do not \
     know it";

/// The 409's text for an abort the host refuses; `road` the held payment's
/// hold's.
fn abort_refusal_text(refused: &crate::retire_guard::AbortRefusal, road: Option<&str>) -> String {
    use crate::refusal_hold::Road;
    use crate::retire_guard::MayBeMined;
    match refused {
        crate::retire_guard::AbortRefusal::Taken(txid) => format!(
            "Invalid operation: a broadcaster took transaction {txid}; it is not aborted. It stays, \
             re-asked, until a proof, a node verdict or a competitor's checked proof decides it"
        ),
        crate::retire_guard::AbortRefusal::MayBeHeld(txid) => format!(
            "Invalid operation: a broadcaster that was sent transaction {txid} has not answered \
             that it keeps nothing of it; it is not aborted"
        ),
        crate::retire_guard::AbortRefusal::KeptAbove(txid, MayBeMined::Held) => format!(
            "Invalid operation: transaction {txid}, which is built on this one, is held and may \
             still be mined, and an abort would end both; this one is not aborted. \
             bsv-wallet release-held {txid} --execute ends that one first, once it may no longer \
             be mined"
        ),
        crate::retire_guard::AbortRefusal::KeptAbove(txid, _) => format!(
            "Invalid operation: a broadcaster took, or may still hold, transaction {txid}, which is \
             built on this one, and an abort would end both; this one is not aborted"
        ),
        crate::retire_guard::AbortRefusal::KeptBeside(txid, why) => {
            let ends = match why.ends_on_its_own() {
                true => format!(
                    "`bsv-wallet release-held {txid} --execute` ends that one, once it is held"
                ),
                false => "only the network's word ends that one: its proof, or that of a \
                          transaction that takes a coin of it"
                    .to_string(),
            };
            format!(
                "Invalid operation: a coin of this transaction is spent by an earlier failed \
                 payment too, and {txid} may still be mined; an abort would offer that coin \
                 again, so this one is not aborted. {ends}"
            )
        }
        crate::retire_guard::AbortRefusal::Held(txid) if road == Some(Road::Beaten.as_str()) => {
            format!(
                "Invalid operation: transaction {txid} is held: another transaction beat it and is \
                 not at this wallet's spend depth yet (SPEND_DEPTH); it is not aborted. Its coins \
                 come free when that one is"
            )
        }
        crate::retire_guard::AbortRefusal::Held(txid) if road == Some(Road::Upgrade.as_str()) => format!(
            "Invalid operation: transaction {txid} is held since the upgrade: retired before the \
             hold setting; its inputs were waiting for the re-check; it is not aborted. It stays \
             until bsv-wallet release-held, or its own proof"
        ),
        crate::retire_guard::AbortRefusal::Held(txid) => format!(
            "Invalid operation: transaction {txid} is held: a broadcaster refused it and no chain \
             index knows it, after its bytes were answered; it is not aborted. It stays until its \
             proof, a competitor's checked proof or the operator's bsv-wallet release-held"
        ),
    }
}

/// The abort's pre-check fault: the store busy by its type
/// ([`crate::store::is_store_busy`]) is 503 `STORE_BUSY` with
/// `Retry-After: 1`, as at every door (#168); any other keeps its word.
fn abort_pre_check_fault(e: anyhow::Error) -> AppError {
    AppError::of_store(&e).unwrap_or_else(|| AppError::from(e))
}

/// POST /listActions
pub async fn list_actions(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(args): Json<ListActionsArgs>,
) -> Result<Json<serde_json::Value>, AppError> {
    let originator = extract_originator(&headers)?;
    check_page_bounds(args.limit)?;
    asker
        .ask(
            "/listActions",
            None,
            labels_asked(Some(&args.labels), "list"),
        )
        .await?;
    let result = wallet
        .list_actions(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    let user = crate::spend_gate::UserCoins::from_wallet(&wallet)
        .await
        .map_err(|e| AppError::new(Kind::Internal, format!("Storage error: {e}")))?;
    let rules = crate::spend_gate::action_rules(wallet.storage(), user.user_id())
        .await
        .map_err(|e| AppError::new(Kind::Internal, format!("Storage error: {e}")))?;
    let result = serde_json::to_value(result)
        .map_err(|e| AppError::new(Kind::Internal, format!("Internal error: {e}")))?;
    Ok(Json(with_rules(result, &rules)))
}

/// Each action created under a rule the action named (R1 (d)) carries it
/// as `underRule`, by its txid or, a template not yet signed, by its
/// reference; the toolbox's shape is otherwise as it gave it.
pub fn with_rules(
    mut actions: serde_json::Value,
    rules: &crate::spend_gate::ActionRules,
) -> serde_json::Value {
    if let Some(list) = actions.get_mut("actions").and_then(|a| a.as_array_mut()) {
        for action in list {
            let txid = action
                .get("txid")
                .and_then(|t| t.as_str())
                .map(str::to_ascii_lowercase);
            let rule = match txid {
                Some(t) if t.bytes().all(|b| b == b'0') => {
                    let key = crate::spend_gate::template_key(
                        action.get("status").and_then(|v| v.as_str()).unwrap_or(""),
                        action
                            .get("description")
                            .and_then(|v| v.as_str())
                            .unwrap_or(""),
                        action.get("satoshis").and_then(|v| v.as_i64()).unwrap_or(0),
                    );
                    rules.by_template.get(&key)
                }
                Some(t) => rules.by_txid.get(&t),
                None => None,
            }
            .cloned();
            if let (Some(rule), Some(obj)) = (rule, action.as_object_mut()) {
                obj.insert("underRule".into(), json!(rule));
            }
        }
    }
    actions
}

/// POST /listOutputs
pub async fn list_outputs(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(args): Json<ListOutputsArgs>,
) -> Result<Json<ListOutputsResult>, AppError> {
    let originator = extract_originator(&headers)?;
    check_page_bounds(args.limit)?;
    asker
        .ask(
            "/listOutputs",
            None,
            vec![Ask::basket(&args.basket, "listing")],
        )
        .await?;
    let result = wallet
        .list_outputs(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

/// POST /relinquishOutput
///
/// Acquires SpendingLock because relinquish modifies UTXO state and can race
/// with createAction on SQLite writes (previously caused SQLITE_BUSY errors).
pub async fn relinquish_output(
    State(wallet): State<WalletState>,
    axum::Extension(spending_lock): axum::Extension<super::SpendingLock>,
    headers: HeaderMap,
    asker: Asker,
    Json(args): Json<RelinquishOutputArgs>,
) -> Result<Json<RelinquishOutputResult>, AppError> {
    let originator = extract_originator(&headers)?;
    asker
        .ask(
            "/relinquishOutput",
            None,
            vec![Ask::basket(&args.basket, "removal")],
        )
        .await?;
    let _guard = spending_lock.lock().await;
    let result = wallet
        .relinquish_output(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

// =============================================================================
// Batch 5: Certificates
// =============================================================================

/// POST /acquireCertificate
pub async fn acquire_certificate(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(args): Json<AcquireCertificateArgs>,
) -> Result<Json<WalletCertificate>, AppError> {
    let originator = extract_originator(&headers)?;
    // A direct acquisition's subject is the privileged identity key when
    // asked (#194): refused by the nine calls' rule. Issuance reads no
    // privileged key, as the reference's does not, and is left as it is.
    if args.acquisition_protocol == AcquisitionProtocol::Direct {
        refuse_privileged(
            "acquireCertificate",
            args.privileged,
            args.privileged_reason.as_deref(),
        )?;
    }
    asker
        .ask(
            "/acquireCertificate",
            None,
            vec![Ask::certificate_protocol(false, &args.certificate_type)],
        )
        .await?;
    let result = wallet
        .acquire_certificate(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

/// POST /listCertificates
pub async fn list_certificates(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(args): Json<ListCertificatesArgs>,
) -> Result<Json<ListCertificatesResult>, AppError> {
    let originator = extract_originator(&headers)?;
    check_page_bounds(args.limit)?;
    asker
        .ask(
            "/listCertificates",
            None,
            vec![Ask::named(CERTIFICATE_LIST, "generic")],
        )
        .await?;
    let result = wallet
        .list_certificates(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

/// POST /proveCertificate
pub async fn prove_certificate(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(args): Json<ProveCertificateArgs>,
) -> Result<Json<ProveCertificateResult>, AppError> {
    let originator = extract_originator(&headers)?;
    // The verifier's keyring under the privileged key (#194): refused by
    // the nine calls' rule, whatever `fieldsToReveal` holds.
    refuse_privileged(
        "proveCertificate",
        args.privileged,
        args.privileged_reason.as_deref(),
    )?;
    asker
        .ask(
            "/proveCertificate",
            None,
            vec![Ask::certificate(
                args.privileged == Some(true),
                &args.certificate.certificate_type,
                &args.verifier,
                &args.fields_to_reveal,
            )],
        )
        .await?;
    let result = wallet
        .prove_certificate(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

/// POST /relinquishCertificate
pub async fn relinquish_certificate(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(args): Json<RelinquishCertificateArgs>,
) -> Result<Json<RelinquishCertificateResult>, AppError> {
    let originator = extract_originator(&headers)?;
    asker
        .ask(
            "/relinquishCertificate",
            None,
            vec![Ask::certificate_protocol(true, &args.certificate_type)],
        )
        .await?;
    let result = wallet
        .relinquish_certificate(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

// =============================================================================
// Batch 6: Discovery + Key Linkage
// =============================================================================

/// POST /discoverByIdentityKey
pub async fn discover_by_identity_key(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(args): Json<DiscoverByIdentityKeyArgs>,
) -> Result<Json<DiscoverCertificatesResult>, AppError> {
    let originator = extract_originator(&headers)?;
    check_page_bounds(args.limit)?;
    asker
        .ask(
            "/discoverByIdentityKey",
            None,
            vec![Ask::named(IDENTITY_RESOLUTION, "generic")],
        )
        .await?;
    let result = wallet
        .discover_by_identity_key(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

/// POST /discoverByAttributes
pub async fn discover_by_attributes(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(args): Json<DiscoverByAttributesArgs>,
) -> Result<Json<DiscoverCertificatesResult>, AppError> {
    let originator = extract_originator(&headers)?;
    check_page_bounds(args.limit)?;
    asker
        .ask(
            "/discoverByAttributes",
            None,
            vec![Ask::named(IDENTITY_RESOLUTION, "generic")],
        )
        .await?;
    let result = wallet
        .discover_by_attributes(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

/// POST /revealCounterpartyKeyLinkage
pub async fn reveal_counterparty_key_linkage(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(req): Json<McRevealCounterpartyKeyLinkageReq>,
) -> Result<Json<RevealCounterpartyKeyLinkageResult>, AppError> {
    let originator = extract_originator(&headers)?;
    refuse_privileged(
        "revealCounterpartyKeyLinkage",
        req.privileged,
        req.privileged_reason.as_deref(),
    )?;
    let args = WalletRevealCounterpartyArgs {
        counterparty: validate_public_key(&req.counterparty, "counterparty")?,
        verifier: validate_public_key(&req.verifier, "verifier")?,
        privileged: req.privileged,
        privileged_reason: req.privileged_reason,
    };
    // The manager's protocol at level 2, the verifier its counterparty
    // (WPM:5190-5201).
    asker
        .ask(
            "/revealCounterpartyKeyLinkage",
            args.privileged_reason.as_deref(),
            vec![Ask::counterparty_linkage(
                &args.counterparty.to_hex(),
                &args.verifier.to_hex(),
            )],
        )
        .await?;
    let result = wallet
        .reveal_counterparty_key_linkage(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

/// POST /revealSpecificKeyLinkage
pub async fn reveal_specific_key_linkage(
    State(wallet): State<WalletState>,
    headers: HeaderMap,
    asker: Asker,
    Json(req): Json<McRevealSpecificKeyLinkageReq>,
) -> Result<Json<RevealSpecificKeyLinkageResult>, AppError> {
    let originator = extract_originator(&headers)?;
    refuse_privileged(
        "revealSpecificKeyLinkage",
        req.privileged,
        req.privileged_reason.as_deref(),
    )?;
    let args = WalletRevealSpecificArgs {
        counterparty: parse_counterparty(&req.counterparty)?,
        verifier: validate_public_key(&req.verifier, "verifier")?,
        protocol_id: parse_protocol_id(&req.protocol_id)?,
        key_id: req.key_id,
        privileged: req.privileged,
        privileged_reason: req.privileged_reason,
    };
    // The manager's protocol at level 2 over the call's protocol name and
    // its key id at level 2, else `all` (WPM:5203-5221).
    let key_id = (args.protocol_id.security_level == SecurityLevel::Counterparty)
        .then_some(args.key_id.as_str());
    asker
        .ask(
            "/revealSpecificKeyLinkage",
            args.privileged_reason.as_deref(),
            vec![Ask::specific_linkage(
                &args.protocol_id.protocol_name,
                key_id,
                &args.verifier.to_hex(),
            )],
        )
        .await?;
    let result = wallet
        .reveal_specific_key_linkage(args, Some(&originator))
        .await
        .map_err(AppError::from)?;
    Ok(Json(result))
}

#[cfg(test)]
mod tests;
