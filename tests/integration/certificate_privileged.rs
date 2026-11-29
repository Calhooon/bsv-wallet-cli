//! BRC-100's privileged keyring on the two certificate calls (#194): this
//! wallet holds no privileged key, so `proveCertificate` and a direct
//! `acquireCertificate` with `privileged: true` are refused by name at the
//! host's door with the nine calls' answer (#145), 501
//! `PRIVILEGED_NOT_SUPPORTED`, whatever `fieldsToReveal` holds. Issuance
//! reads no privileged key (as the reference's does not) and is the call as
//! without the flag. `privileged: false` and an absent flag are the call as
//! before.
//!
//! The helper's wallet is built over the concrete mainnet `Services`; these
//! tests call only the two certificate doors (local keys and the store) and
//! an issuance body its own validation refuses before any request is made,
//! so nothing here reaches a service (#637).

use crate::certificates::signed_acquisition;
use crate::privileged::{call, with};
use crate::support::setup;
use reqwest::Client;
use serde_json::{json, Value};
use tempfile::TempDir;

const G: &str = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
const REASON: &str = "a reason for it";

/// The nine calls' refusal, named by `call`: 501
/// `PRIVILEGED_NOT_SUPPORTED`, `{code, message}`, the message the shared
/// refusal's with the call's name.
fn assert_refused(call: &str, (status, served): &(u16, Value)) {
    assert_eq!(*status, 501, "{call}: {served}");
    let message = format!(
        "{call}: privileged is not supported: this wallet holds no privileged keyring, \
         and a privileged request is never answered with the everyday key"
    );
    let refusal = json!({"code": "PRIVILEGED_NOT_SUPPORTED", "message": message});
    assert_eq!(*served, refusal, "{call}");
}

/// The privileged asks: with a reason and without one.
fn privileged_asks() -> [Value; 2] {
    [
        json!({"privileged": true, "privilegedReason": REASON}),
        json!({"privileged": true}),
    ]
}

/// A served wallet holding one certificate of serial `[serial; 32]`, the
/// proof's URL, and the proof's body for each `fieldsToReveal`: a field,
/// and none.
async fn held_proofs(serial: u8) -> (Client, TempDir, String, Vec<Value>) {
    let (base, client, tmp) = setup().await;
    let acquire = signed_acquisition(&client, &base, [serial; 32]).await;
    let (status, certificate) = call(&client, &format!("{base}/acquireCertificate"), acquire).await;
    assert_eq!(status, 200, "{certificate}");
    let bodies = [json!(["name"]), json!([])]
        .into_iter()
        .map(|fields| json!({"certificate": certificate, "verifier": G, "fieldsToReveal": fields}))
        .collect();
    (client, tmp, format!("{base}/proveCertificate"), bodies)
}

/// `proveCertificate` with `privileged: true` is the nine calls' refusal,
/// with a field to reveal and with none, with a reason and without one.
/// At the base it was 500 `INTERNAL_ERROR` ("Failed to decrypt certificate
/// field!") with a field, and 200 with an empty keyring with none.
#[tokio::test]
async fn prove_certificate_privileged_is_the_nine_calls_refusal() {
    let (client, _tmp, url, bodies) = held_proofs(21).await;
    for body in &bodies {
        for extra in privileged_asks() {
            let served = call(&client, &url, with(body, &extra)).await;
            assert_refused("proveCertificate", &served);
        }
    }
}

/// `proveCertificate` with `privileged: false` or none is the call as
/// before: 200, and the keyring names the fields asked (the one field, or
/// none: then the same bytes, an empty keyring).
#[tokio::test]
async fn prove_certificate_without_privilege_is_the_call_as_before() {
    let (client, _tmp, url, bodies) = held_proofs(22).await;
    let names = |v: &Value| {
        let keyring = v["keyringForVerifier"].as_object().unwrap();
        keyring.keys().cloned().collect::<Vec<_>>()
    };
    for body in &bodies {
        let (status, plain) = call(&client, &url, body.clone()).await;
        assert_eq!(status, 200, "{plain}");
        let asked: Vec<String> = serde_json::from_value(body["fieldsToReveal"].clone()).unwrap();
        assert_eq!(names(&plain), asked, "{plain}");
        for extra in [
            json!({"privileged": false}),
            json!({"privileged": null}),
            json!({"privileged": false, "privilegedReason": REASON}),
        ] {
            let (status, served) = call(&client, &url, with(body, &extra)).await;
            assert_eq!(status, 200, "{extra}: {served}");
            assert_eq!(names(&served), asked, "{extra}: {served}");
            if asked.is_empty() {
                assert_eq!(served, plain, "{extra}");
            }
        }
    }
}

/// A direct `acquireCertificate` with `privileged: true` is the nine calls'
/// refusal and stores nothing; at the base it was the library's 501
/// `NOT_IMPLEMENTED`. `privileged: false` and none store and answer the
/// certificate as before (the answer is the body's certificate).
#[tokio::test]
async fn direct_acquire_privileged_is_the_nine_calls_refusal() {
    let (base, client, _tmp) = setup().await;
    let url = format!("{base}/acquireCertificate");
    let body = signed_acquisition(&client, &base, [23; 32]).await;
    for extra in privileged_asks() {
        let served = call(&client, &url, with(&body, &extra)).await;
        assert_refused("acquireCertificate", &served);
    }
    let list = json!({"certifiers": [], "types": []});
    let listed = call(&client, &format!("{base}/listCertificates"), list).await;
    assert_eq!(listed.0, 200, "{}", listed.1);
    assert_eq!(listed.1["totalCertificates"], 0, "{}", listed.1);

    let mut answers = Vec::new();
    for (serial, extra) in [
        (24u8, json!({})),
        (25, json!({"privileged": false})),
        (26, json!({"privileged": null})),
    ] {
        let body = signed_acquisition(&client, &base, [serial; 32]).await;
        let (status, mut served) = call(&client, &url, with(&body, &extra)).await;
        assert_eq!(status, 200, "{extra}: {served}");
        assert_eq!(served["serialNumber"], body["serialNumber"], "{extra}");
        for own in ["serialNumber", "signature", "fields"] {
            served.as_object_mut().unwrap().remove(own);
        }
        answers.push(served);
    }
    assert_eq!(answers[1], answers[0]);
    assert_eq!(answers[2], answers[0]);
}

/// Issuance reads no privileged key (the reference's does not), so the host
/// does not refuse `privileged: true` there: the answer is the call's as
/// without the flag. The body names no `certifierUrl`, which issuance's
/// own validation refuses before any request is made.
#[tokio::test]
async fn issuance_acquire_privileged_is_the_call_as_without_the_flag() {
    let (base, client, _tmp) = setup().await;
    let url = format!("{base}/acquireCertificate");
    let body = json!({
        "type": "BgYGBgYGBgYGBgYGBgYGBgYGBgYGBgYGBgYGBgYGBgY=",
        "certifier": G,
        "acquisitionProtocol": "issuance",
        "fields": {"name": "test"}
    });
    let plain = call(&client, &url, body.clone()).await;
    assert_eq!(plain.0, 400, "{}", plain.1);
    assert_ne!(plain.1["code"], "PRIVILEGED_NOT_SUPPORTED");
    let privileged = json!({"privileged": true, "privilegedReason": REASON});
    let served = call(&client, &url, with(&body, &privileged)).await;
    assert_eq!(served, plain);
}
