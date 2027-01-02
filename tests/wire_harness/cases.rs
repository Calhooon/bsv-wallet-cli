//! The cases (record only), in order, and the wallet's endpoints against the
//! worlds without coins. Replay reads the fixtures, never these.

use super::cases_routes::{
    record_arc_callback, record_bearer, record_host_routes, record_host_store_busy,
    record_preflights,
};
use super::cases_spending::{
    record_abort_store_busy, record_carried_signer_refusals, record_empty_signer_refusals,
    record_funded_abort_and_broadcast, record_funded_relinquish_and_caller_input,
    record_funded_sign, record_gate_refusals, record_internalize_at_bound,
    record_internalize_bound, record_named_change, record_payments_and_listings,
    record_store_faults,
};
use super::recorder::{get, post, Recorder, CERT_TYPE, DECRYPT_CIPHERTEXT, G};
use super::worlds::{FEE_1_IN_1_OUT, FUNDED_COINS, MINED_AT, P2PKH, UNKNOWN};

/// Every case, in order: the order is the files' (and a world's state
/// runs through it).
pub(crate) async fn record_all(r: &mut Recorder) {
    record_status_keys_and_crypto(r).await;
    record_malformed_and_empty_wallet(r).await;
    record_certificate_cases(r).await;
    record_host_routes_and_callback(r).await;
    record_refusals_and_faults(r).await;
    record_funded_world(r).await;
    record_privileged_and_busy(r).await;
    record_named_input_cases(r).await;
    record_internalize_bound(r).await;
    r.case(
        "abortAction.acceptingStatus",
        "abort-unproven",
        post(
            "/abortAction",
            serde_json::json!({"reference": format!("ref-{}", &super::worlds::PENDING[..8])}),
        ),
    )
    .await;
    record_empty_signer_refusals(r).await;
    record_internalize_at_bound(r).await;
    super::cases_page_bounds::record_page_bounds(r).await;
    super::cases_beta2::record(r).await;
    super::cases_beta3::record(r).await;
    super::cases_beta4::record(r).await;
    super::cases_divergences::record(r).await;
    super::cases_beta6::record(r).await;
    record_gate(r).await;
    super::cases_internalize_rules::record(r).await;
    super::cases_received_rule::record(r).await;
    super::cases_scripts::record(r).await;
    record_after_the_scripts(r).await;
}

/// The rows recorded after the scripts' rows, in their recorded order: the
/// not-spendable coin (#646), `sendWith` and `noSendChange` (#147),
/// the route after the door (#645), the 64-byte rule (BRC-237), the
/// doors beside an open hold of a refused payment's coins, the
/// certificate calls' privileged ask (#194), a received payment no
/// broadcaster took (held), a prepared payment sent (#147), and the named
/// inputs the wallet library refuses, a received coin spent at the default, and
/// a payment held beside another transaction's proof, what a bundle brought to
/// the wallet may do, and the one offered of two payments (#746).
async fn record_after_the_scripts(r: &mut Recorder) {
    super::cases_not_spendable::record(r).await;
    super::cases_send_with::record(r).await;
    super::cases_received_rule::record_door_word(r).await;
    super::cases_proof_64::record(r).await;
    super::cases_refusal_hold::record(r).await;
    super::cases_certificate_privileged::record(r).await;
    super::cases_received_held::record(r).await;
    super::cases_send_with::record_prepared(r).await;
    super::cases_received_held::record_named(r).await;
    super::cases_named_refusals::record(r).await;
    super::cases_received_rule::record_default(r).await;
    super::cases_received_held::record_beside(r).await;
    super::cases_bundles::record(r).await;
    super::cases_one_offered::record(r).await;
}

/// The browser gate's rows, in their recorded order: the gate, the owner's
/// door, the switch, the probe record, the open doors' bound, the spending
/// power and the brief reconnect's window (#411, #414, #539, #541, #534).
async fn record_gate(r: &mut Recorder) {
    super::cases_origin_gate::record(r).await;
    super::cases_owner_door::record(r).await;
    super::cases_switch::record(r).await;
    super::cases_probes::record(r).await;
    super::cases_bounds::record(r).await;
    super::cases_spending_power::record(r).await;
    super::cases_window::record(r).await;
}

/// Status and public keys, signatures, crypto and key linkage.
async fn record_status_keys_and_crypto(r: &mut Recorder) {
    record_status_and_keys(r).await;
    record_signatures(r).await;
    record_crypto(r).await;
    record_linkage(r).await;
}

/// Malformed requests, empty wallets and unknown action references.
async fn record_malformed_and_empty_wallet(r: &mut Recorder) {
    record_malformed(r).await;
    record_empty_wallet(r).await;
    record_unknown_references(r).await;
}

/// Certificate spelling, held and unknown certificates, and discovery.
async fn record_certificate_cases(r: &mut Recorder) {
    record_certificate_spelling(r).await;
    record_certificates(r).await;
    record_unknown_certificates_and_discovery(r).await;
}

/// Host routes, the ARC callback, bearer checks and preflights.
async fn record_host_routes_and_callback(r: &mut Recorder) {
    record_host_routes(r).await;
    record_arc_callback(r).await;
    record_bearer(r).await;
    record_preflights(r).await;
}

/// The spend gate's refusals and the store's faults.
async fn record_refusals_and_faults(r: &mut Recorder) {
    record_gate_refusals(r).await;
    record_store_faults(r).await;
}

/// The funded world's spends, payments and listings.
async fn record_funded_world(r: &mut Recorder) {
    record_funded_sign(r).await;
    record_funded_abort_and_broadcast(r).await;
    record_funded_relinquish_and_caller_input(r).await;
    record_payments_and_listings(r).await;
}

/// Privileged-key refusals, then the busy worlds.
async fn record_privileged_and_busy(r: &mut Recorder) {
    record_privileged(r).await;
    record_abort_store_busy(r).await;
    record_host_store_busy(r).await;
}

/// Named change, then the caller's carried-input signer refusals.
async fn record_named_input_cases(r: &mut Recorder) {
    record_named_change(r).await;
    record_carried_signer_refusals(r).await;
}

/// A key derivation request: `protocol` at level 2, `key_id`, counterparty
/// [`G`].
fn pk(protocol: &str, key_id: &str) -> serde_json::Value {
    serde_json::json!({"protocolID": [2, protocol], "keyID": key_id, "counterparty": G})
}

/// A certificate request's body: the certificate's type under `type_key`
/// (BRC-100's `type`, or the server's `certificateType`), then `rest`.
fn typed(type_key: &str, rest: &serde_json::Value) -> serde_json::Value {
    let mut body = serde_json::Map::new();
    body.insert(type_key.to_string(), CERT_TYPE.into());
    body.extend(rest.as_object().cloned().unwrap_or_default());
    body.into()
}

/// An `acquireCertificate` body, the `direct` protocol.
fn acquire_body(type_key: &str) -> serde_json::Value {
    let mut body = super::certificate_material::body(7, b"wire");
    if type_key != "type" {
        let kind = body.as_object_mut().unwrap().remove("type").unwrap();
        body[type_key] = kind;
    }
    body
}

/// A `relinquishCertificate` body.
fn relinquish_body(type_key: &str) -> serde_json::Value {
    typed(
        type_key,
        &serde_json::json!({"serialNumber": "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=", "certifier": G}),
    )
}

/// A `proveCertificate` body for a certificate the wallet does not hold.
fn prove_unheld_body(type_key: &str) -> serde_json::Value {
    let rest = serde_json::json!({"subject": G, "serialNumber": "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=", "certifier": G,
        "revocationOutpoint": format!("{UNKNOWN}.0"), "signature": "3006020101020101",
        "fields": {"name": "d2lyZQ=="}});
    serde_json::json!({"certificate": typed(type_key, &rest), "fieldsToReveal": ["name"], "verifier": G})
}

/// A funded coin's satoshis less the fee for spending it alone into one
/// output ([`FEE_1_IN_1_OUT`]).
pub(crate) fn exact(i: usize) -> u64 {
    FUNDED_COINS[i].2 - FEE_1_IN_1_OUT
}

/// Status (each served on GET and POST), and the public keys.
async fn record_status_and_keys(r: &mut Recorder) {
    use serde_json::json;
    for (path, name) in [
        ("/isAuthenticated", "isAuthenticated"),
        ("/getHeight", "getHeight"),
        ("/getNetwork", "getNetwork"),
        ("/getVersion", "getVersion"),
        ("/waitForAuthentication", "waitForAuthentication"),
    ] {
        r.case(&format!("{name}.get"), "fresh", get(path)).await;
        r.case(&format!("{name}.post"), "fresh", post(path, json!({})))
            .await;
    }
    r.case(
        "getHeaderForHeight.ok",
        "fresh",
        post("/getHeaderForHeight", json!({"height": MINED_AT})),
    )
    .await;

    // --- Keys and crypto.
    r.case(
        "getPublicKey.identity",
        "fresh",
        post("/getPublicKey", json!({"identityKey": true})),
    )
    .await;
    r.case(
        "getPublicKey.derived",
        "fresh",
        post("/getPublicKey", pk("wire test", "1")),
    )
    .await;
    r.case(
        "getPublicKey.forSelf",
        "fresh",
        post(
            "/getPublicKey",
            json!({"protocolID": [1, "wire test"], "keyID": "1", "counterparty": "self", "forSelf": true}),
        ),
    )
    .await;
}

/// Signatures: made over data and over a hash, then verified.
async fn record_signatures(r: &mut Recorder) {
    use serde_json::json;
    let data = b"wire".to_vec();
    let mut sign = pk("wire test", "1");
    sign["data"] = json!(data);
    let sig = r
        .case(
            "createSignature.data",
            "fresh",
            post("/createSignature", sign),
        )
        .await;
    let mut sign = pk("wire test", "1");
    sign["hashToDirectlySign"] = json!(vec![7u8; 32]);
    r.case(
        "createSignature.hashToDirectlySign",
        "fresh",
        post("/createSignature", sign),
    )
    .await;
    let mut verify =
        json!({"protocolID": [2, "wire test"], "keyID": "1", "counterparty": G, "forSelf": true});
    verify["data"] = json!(data);
    verify["signature"] = sig.value("/signature");
    r.case(
        "verifySignature.valid",
        "fresh",
        post("/verifySignature", verify.clone()),
    )
    .await;
    verify["data"] = json!(b"other".to_vec());
    r.case(
        "verifySignature.invalid",
        "fresh",
        post("/verifySignature", verify),
    )
    .await;
}

/// Encryption, decryption and HMACs.
async fn record_crypto(r: &mut Recorder) {
    use serde_json::json;
    let data = b"wire".to_vec();
    let mut enc = pk("wire test", "1");
    enc["plaintext"] = json!(data);
    r.case("encrypt.ok", "fresh", post("/encrypt", enc)).await;
    // A ciphertext of `wire` under the fixed key (one encrypt's answer, kept:
    // a new one carries a new IV, and the fixture would move on every
    // recording).
    let mut dec = pk("wire test", "1");
    dec["ciphertext"] = json!(DECRYPT_CIPHERTEXT.to_vec());
    r.case("decrypt.ok", "fresh", post("/decrypt", dec)).await;
    let mut hmac = pk("wire test", "1");
    hmac["data"] = json!(data);
    let made = r
        .case("createHmac.ok", "fresh", post("/createHmac", hmac.clone()))
        .await;
    hmac["hmac"] = made.value("/hmac");
    r.case(
        "verifyHmac.valid",
        "fresh",
        post("/verifyHmac", hmac.clone()),
    )
    .await;
    hmac["data"] = json!(b"other".to_vec());
    r.case("verifyHmac.invalid", "fresh", post("/verifyHmac", hmac))
        .await;
    let mut short = pk("wire test", "1");
    short["data"] = json!(data);
    short["hmac"] = json!([1, 2, 3]);
    r.case("verifyHmac.short", "fresh", post("/verifyHmac", short))
        .await;
}

/// Key linkage revealed, and a counterparty key that is not one.
async fn record_linkage(r: &mut Recorder) {
    use serde_json::json;
    r.case(
        "revealCounterpartyKeyLinkage.ok",
        "fresh",
        post(
            "/revealCounterpartyKeyLinkage",
            json!({"counterparty": G, "verifier": G}),
        ),
    )
    .await;
    r.case(
        "revealCounterpartyKeyLinkage.badKey",
        "fresh",
        post(
            "/revealCounterpartyKeyLinkage",
            json!({"counterparty": "02zz", "verifier": G}),
        ),
    )
    .await;
    r.case(
        "revealSpecificKeyLinkage.ok",
        "fresh",
        post(
            "/revealSpecificKeyLinkage",
            json!({"counterparty": G, "verifier": G, "protocolID": [2, "wire test"], "keyID": "1"}),
        ),
    )
    .await;
}

/// The caller's malformed requests.
async fn record_malformed(r: &mut Recorder) {
    use serde_json::json;
    let data = b"wire".to_vec();
    let mut no_origin = pk("wire test", "1");
    no_origin["plaintext"] = json!(data);
    r.case(
        "encrypt.noOrigin",
        "fresh",
        post("/encrypt", no_origin).without("origin"),
    )
    .await;
    let mut bad_protocol = pk("wire test", "1");
    bad_protocol["protocolID"] = json!("wire test");
    bad_protocol["data"] = json!(data);
    r.case(
        "createSignature.badProtocolID",
        "fresh",
        post("/createSignature", bad_protocol),
    )
    .await;
    r.case(
        "createSignature.noData",
        "fresh",
        post("/createSignature", pk("wire test", "1")),
    )
    .await;
    r.case(
        "createSignature.missingField",
        "fresh",
        post("/createSignature", json!({"data": [1]})),
    )
    .await;
    r.case(
        "createSignature.malformedJson",
        "fresh",
        post("/createSignature", json!({})).raw("{\"data\": [1"),
    )
    .await;
    r.case(
        "getPublicKey.loneSurrogate",
        "fresh",
        post("/getPublicKey", json!({})).raw(
            "{\"protocolID\":[2,\"wire test\"],\"keyID\":\"ab \\ud83d cd\",\"counterparty\":\"self\"}",
        ),
    )
    .await;
    r.case("unknownRoute", "fresh", post("/noSuchCall", json!({})))
        .await;
}

/// Actions and outputs, an empty wallet.
async fn record_empty_wallet(r: &mut Recorder) {
    use serde_json::json;
    r.case(
        "listActions.empty",
        "fresh",
        post("/listActions", json!({"labels": []})),
    )
    .await;
    r.case(
        "listOutputs.empty",
        "fresh",
        post("/listOutputs", json!({"basket": "default"})),
    )
    .await;
    r.case(
        "createAction.insufficientFunds",
        "fresh",
        post(
            "/createAction",
            json!({"description": "wire unfunded", "outputs": [
                {"lockingScript": P2PKH, "satoshis": 1000, "outputDescription": "an output"}]}),
        ),
    )
    .await;
    r.case(
        "createAction.badAllowPending",
        "fresh",
        post(
            "/createAction",
            json!({"description": "wire bad word", "allowPending": "everything", "outputs": [
                {"lockingScript": P2PKH, "satoshis": 1000, "outputDescription": "an output"}]}),
        ),
    )
    .await;
    r.case(
        "createAction.scopeNamesForeignCoin",
        "fresh",
        post(
            "/createAction",
            json!({"description": "wire foreign coin", "allowPending": {"received": [format!("{UNKNOWN}:0")]}, "outputs": [
                {"lockingScript": P2PKH, "satoshis": 1000, "outputDescription": "an output"}]}),
        ),
    )
    .await;
}

/// Actions and outputs the wallet does not know, and a BEEF that is not one.
async fn record_unknown_references(r: &mut Recorder) {
    use serde_json::json;
    r.case(
        "signAction.unknownReference",
        "fresh",
        post(
            "/signAction",
            json!({"spends": {}, "reference": "bm8tc3VjaC1yZWZlcmVuY2U="}),
        ),
    )
    .await;
    r.case(
        "abortAction.unknownReference",
        "fresh",
        post(
            "/abortAction",
            json!({"reference": "bm8tc3VjaC1yZWZlcmVuY2U="}),
        ),
    )
    .await;
    r.case(
        "relinquishOutput.unknown",
        "fresh",
        post(
            "/relinquishOutput",
            json!({"basket": "default", "output": format!("{UNKNOWN}.0")}),
        ),
    )
    .await;
    r.case(
        "internalizeAction.invalidBeef",
        "fresh",
        post(
            "/internalizeAction",
            json!({"tx": [0xde, 0xad, 0xbe, 0xef], "outputs": [{"outputIndex": 0, "protocol": "wallet payment",
                "paymentRemittance": {"derivationPrefix": "d2lyZQ==", "derivationSuffix": "d2lyZQ==", "senderIdentityKey": G}}],
                "description": "wire invalid beef"}),
        ),
    )
    .await;
}

/// Certificates. BRC-100 names the certificate's type `type`; the
/// beta.2 types now take `type` too (#268, #105). These requests record
/// the same spelling at all four doors, in order:
/// acquire, list, prove, relinquish.
async fn record_certificate_spelling(r: &mut Recorder) {
    for (path, body) in [
        ("/acquireCertificate", {
            let mut body = acquire_body("type");
            body["serialNumber"] = "AQID".into();
            body
        }),
        ("/relinquishCertificate", relinquish_body("type")),
        ("/proveCertificate", prove_unheld_body("type")),
    ] {
        r.case(
            &format!("{}.brc100Type", &path[1..]),
            "fresh",
            post(path, body),
        )
        .await;
    }
}

/// A certificate acquired, then listed, proven and relinquished.
async fn record_certificates(r: &mut Recorder) {
    use serde_json::json;
    let acquired = r
        .case(
            "acquireCertificate.direct",
            "fresh",
            post("/acquireCertificate", acquire_body("type")),
        )
        .await;
    assert_eq!(acquired.value("/type"), CERT_TYPE);
    r.case(
        "listCertificates.one",
        "fresh",
        post(
            "/listCertificates",
            json!({"certifiers": [G], "types": [CERT_TYPE]}),
        ),
    )
    .await;
    let certificate = acquired
        .body
        .as_ref()
        .map(|c| serde_json::to_value(c).unwrap())
        .unwrap_or_default();
    r.case(
        "proveCertificate.held",
        "fresh",
        post(
            "/proveCertificate",
            json!({"certificate": certificate, "fieldsToReveal": ["name"], "verifier": G}),
        ),
    )
    .await;
    r.case(
        "relinquishCertificate.held",
        "fresh",
        post("/relinquishCertificate", relinquish_body("type")),
    )
    .await;
}

/// Certificates the wallet does not hold, and discovery.
async fn record_unknown_certificates_and_discovery(r: &mut Recorder) {
    use serde_json::json;
    r.case(
        "relinquishCertificate.unknown",
        "fresh",
        post("/relinquishCertificate", relinquish_body("type")),
    )
    .await;
    r.case(
        "proveCertificate.unknown",
        "fresh",
        post("/proveCertificate", prove_unheld_body("type")),
    )
    .await;
    r.case(
        "discoverByIdentityKey.ok",
        "fresh",
        post("/discoverByIdentityKey", json!({"identityKey": G})),
    )
    .await;
    r.case(
        "discoverByAttributes.ok",
        "fresh",
        post(
            "/discoverByAttributes",
            json!({"attributes": {"name": "wire"}}),
        ),
    )
    .await;
}

/// BRC-100's privileged keyring asked for (#145): each of the nine calls
/// that name `privileged` refuses `privileged: true`, this wallet holding
/// no privileged key; the refusal comes before any field past the
/// originator is read, so the bodies carry what a caller would send.
async fn record_privileged(r: &mut Recorder) {
    use serde_json::json;
    let data = json!(b"wire".to_vec());
    let privileged = |mut body: serde_json::Value| {
        body["privileged"] = json!(true);
        body["privilegedReason"] = json!("wire privileged");
        body
    };
    let mut cases = vec![("getPublicKey", pk("wire test", "1"))];
    for (path, field) in [
        ("createSignature", "data"),
        ("encrypt", "plaintext"),
        ("decrypt", "ciphertext"),
        ("createHmac", "data"),
    ] {
        let mut body = pk("wire test", "1");
        body[field] = if path == "decrypt" {
            json!(DECRYPT_CIPHERTEXT.to_vec())
        } else {
            data.clone()
        };
        cases.push((path, body));
    }
    let mut verify = pk("wire test", "1");
    verify["data"] = data.clone();
    verify["signature"] = json!([48, 6, 2, 1, 1, 2, 1, 1]);
    cases.push(("verifySignature", verify));
    let mut verify = pk("wire test", "1");
    verify["data"] = data;
    verify["hmac"] = json!(vec![0u8; 32]);
    cases.push(("verifyHmac", verify));
    cases.push((
        "revealCounterpartyKeyLinkage",
        json!({"counterparty": G, "verifier": G}),
    ));
    let mut specific = pk("wire test", "1");
    specific["verifier"] = json!(G);
    cases.push(("revealSpecificKeyLinkage", specific));
    for (path, body) in cases {
        r.case(
            &format!("{path}.privileged"),
            "fresh",
            post(&format!("/{path}"), privileged(body)),
        )
        .await;
    }
}
