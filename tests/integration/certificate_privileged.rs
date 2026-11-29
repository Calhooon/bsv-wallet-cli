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
use crate::support::{post_json, setup};
use reqwest::Client;
use serde_json::{json, Value};

const G: &str = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
const REASON: &str = "a reason for it";

/// The status and the body of one call.
async fn call(client: &Client, url: &str, body: Value) -> (u16, Value) {
    let resp = post_json(client, url, body).await;
    let status = resp.status().as_u16();
    (status, resp.json().await.unwrap())
}

/// `body` with `extra` merged in.
fn with(body: &Value, extra: &Value) -> Value {
    let mut body = body.clone();
    body.as_object_mut()
        .unwrap()
        .extend(extra.as_object().cloned().unwrap_or_default());
    body
}

/// The nine calls' refusal, named by `call`: 501
/// `PRIVILEGED_NOT_SUPPORTED`, `{code, message}`, the message led by the
/// call's name.
fn assert_refused(call: &str, (status, served): &(u16, Value)) {
    assert_eq!(*status, 501, "{call}: {served}");
    assert_eq!(
        served["code"], "PRIVILEGED_NOT_SUPPORTED",
        "{call}: {served}"
    );
    let keys: Vec<_> = served.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["code", "message"], "{call}: {served}");
    let message = served["message"].as_str().unwrap();
    assert_eq!(
        message,
        format!(
            "{call}: privileged is not supported: this wallet holds no privileged keyring, \
             and a privileged request is never answered with the everyday key"
        ),
        "{call}"
    );
}

/// `proveCertificate` with `privileged: true` is the nine calls' refusal,
/// with a field to reveal and with none, with a reason and without one.
/// At the base it was 500 `INTERNAL_ERROR` ("Failed to decrypt certificate
/// field!") with a field, and 200 with an empty keyring with none.
#[tokio::test]
async fn prove_certificate_privileged_is_the_nine_calls_refusal() {
    let (base, client, _tmp) = setup().await;
    let acquire = signed_acquisition(&client, &base, [21; 32]).await;
    let (status, certificate) = call(&client, &format!("{base}/acquireCertificate"), acquire).await;
    assert_eq!(status, 200, "{certificate}");
    let url = format!("{base}/proveCertificate");
    for fields in [json!(["name"]), json!([])] {
        let body = json!({"certificate": certificate, "verifier": G, "fieldsToReveal": fields});
        for extra in [
            json!({"privileged": true, "privilegedReason": REASON}),
            json!({"privileged": true}),
        ] {
            let served = call(&client, &url, with(&body, &extra)).await;
            assert_refused("proveCertificate", &served);
        }
    }
}

/// `proveCertificate` with `privileged: false` or none is the call as
/// before: 200, the same keys, and with no field to reveal the same bytes
/// (an empty keyring); with a field each keyring holds that one field.
#[tokio::test]
async fn prove_certificate_without_privilege_is_the_call_as_before() {
    let (base, client, _tmp) = setup().await;
    let acquire = signed_acquisition(&client, &base, [22; 32]).await;
    let (status, certificate) = call(&client, &format!("{base}/acquireCertificate"), acquire).await;
    assert_eq!(status, 200, "{certificate}");
    let url = format!("{base}/proveCertificate");
    for fields in [json!(["name"]), json!([])] {
        let body = json!({"certificate": certificate, "verifier": G, "fieldsToReveal": fields});
        let (status, plain) = call(&client, &url, body.clone()).await;
        assert_eq!(status, 200, "{plain}");
        for extra in [
            json!({"privileged": false}),
            json!({"privileged": null}),
            json!({"privileged": false, "privilegedReason": REASON}),
        ] {
            let (status, served) = call(&client, &url, with(&body, &extra)).await;
            assert_eq!(status, 200, "{extra}: {served}");
            if fields == json!([]) {
                assert_eq!(served, plain, "{extra}");
            } else {
                let names = |v: &Value| {
                    v["keyringForVerifier"]
                        .as_object()
                        .unwrap()
                        .keys()
                        .cloned()
                        .collect::<Vec<_>>()
                };
                assert_eq!(names(&served), ["name"], "{extra}: {served}");
                assert_eq!(names(&served), names(&plain), "{extra}");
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
    for extra in [
        json!({"privileged": true, "privilegedReason": REASON}),
        json!({"privileged": true}),
    ] {
        let served = call(&client, &url, with(&body, &extra)).await;
        assert_refused("acquireCertificate", &served);
    }
    let listed = call(
        &client,
        &format!("{base}/listCertificates"),
        json!({"certifiers": [], "types": []}),
    )
    .await;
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
        served.as_object_mut().unwrap().remove("serialNumber");
        served.as_object_mut().unwrap().remove("signature");
        served.as_object_mut().unwrap().remove("fields");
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
    let served = call(
        &client,
        &url,
        with(
            &body,
            &json!({"privileged": true, "privilegedReason": REASON}),
        ),
    )
    .await;
    assert_eq!(served, plain);
}
