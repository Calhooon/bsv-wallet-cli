//! BRC-100's privileged keyring on the two certificate calls (#194), after
//! every existing fixture number: this wallet holds no privileged key, so
//! `proveCertificate` (with a field to reveal and with none) and a direct
//! `acquireCertificate` with `privileged: true` take the nine calls'
//! refusal (#145) at the host's door. Issuance reads no privileged key, as
//! the reference's does not: its answer is the call's without the flag
//! (here issuance's own refusal of a body with no `certifierUrl`, before
//! any request is made).
use super::recorder::{post, Recorder, CERT_TYPE, G};
use crate::wire_support::BOUND;
use serde_json::json;

const REASON: &str = "wire privileged";

pub(crate) async fn record(r: &mut Recorder) {
    let acquired = r
        .case(
            "acquireCertificate.forPrivileged",
            "certificate-privacy",
            post(
                "/acquireCertificate",
                super::certificate_material::body(12, b"privileged"),
            ),
        )
        .await;
    assert_eq!(acquired.value("/type"), CERT_TYPE);
    for (name, fields) in [
        ("proveCertificate.privileged", json!(["name"])),
        ("proveCertificate.privilegedEmptyFields", json!([])),
    ] {
        let refused = r
            .case(
                name,
                "certificate-privacy",
                post(
                    "/proveCertificate",
                    json!({
                        "certificate": BOUND, "verifier": G, "fieldsToReveal": fields,
                        "privileged": true, "privilegedReason": REASON
                    }),
                )
                .bind("/certificate", &acquired, ""),
            )
            .await;
        assert_eq!(refused.value("/code"), "PRIVILEGED_NOT_SUPPORTED");
    }
    let mut direct = super::certificate_material::body(13, b"privileged");
    direct["privileged"] = json!(true);
    direct["privilegedReason"] = json!(REASON);
    let refused = r
        .case(
            "acquireCertificate.directPrivileged",
            "certificate-privacy",
            post("/acquireCertificate", direct),
        )
        .await;
    assert_eq!(refused.value("/code"), "PRIVILEGED_NOT_SUPPORTED");
    let issuance = r
        .case(
            "acquireCertificate.issuancePrivileged",
            "certificate-privacy",
            post(
                "/acquireCertificate",
                json!({
                    "type": CERT_TYPE, "certifier": G, "acquisitionProtocol": "issuance",
                    "fields": {"name": "wire"}, "privileged": true, "privilegedReason": REASON
                }),
            ),
        )
        .await;
    assert_eq!(issuance.value("/code"), "VALIDATION_ERROR");
}
