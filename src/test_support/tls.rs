//! The other side of a listener that serves TLS, for the tests that serve it
//! (#753): a certificate made for the test by the `openssl` on `PATH`, and a
//! client that takes the certificate it is shown. Mounted by
//! `src/test_support.rs` and by `tests/connection_cost.rs`, where the `tls`
//! feature is built.

use std::path::Path;
use std::sync::Arc;
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use tokio_rustls::rustls::crypto::cipher::{OutboundChunks, OutboundPlainMessage};
use tokio_rustls::rustls::crypto::{self, aws_lc_rs, CryptoProvider};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::version::TLS13;
use tokio_rustls::rustls::{ClientConfig, ClientConnection, ConnectionTrafficSecrets};
use tokio_rustls::rustls::{ContentType, DigitallySignedStruct, Error, ProtocolVersion};
use tokio_rustls::rustls::{SignatureScheme, SupportedCipherSuite};
use tokio_rustls::TlsConnector;

/// A self-signed certificate for `localhost` and its key, made in `dir`:
/// the two files' paths, as `TLS_CERT_PATH` and `TLS_KEY_PATH` name them.
pub fn certificate(dir: &Path) -> (String, String) {
    let (cert, key) = (dir.join("cert.pem"), dir.join("key.pem"));
    let made = std::process::Command::new("openssl")
        .args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
        ])
        .args(["-subj", "/CN=localhost", "-keyout"])
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .output()
        .expect("the `openssl` on PATH makes this test's certificate");
    let said = String::from_utf8_lossy(&made.stderr);
    assert!(made.status.success(), "openssl: {said}");
    let path = |file: &Path| file.to_str().expect("a temporary path").to_string();
    (path(&cert), path(&key))
}

/// The test's own certificate, made a moment ago: taken as shown, its
/// signatures checked.
#[derive(Debug)]
struct Shown(Arc<CryptoProvider>);

impl ServerCertVerifier for Shown {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        Ok(ServerCertVerified::assertion())
    }

    /// Never asked: this client speaks TLS 1.3 alone.
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General(
            "the test's client speaks TLS 1.3 alone".into(),
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algorithms = &self.0.signature_verification_algorithms;
        crypto::verify_tls13_signature(message, cert, signed, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// A client of the test's own listener, offering HTTP/1.1 and HTTP/2, over
/// TLS 1.3 alone.
pub fn client() -> TlsConnector {
    let shown = Shown(Arc::new(aws_lc_rs::default_provider()));
    let config = ClientConfig::builder_with_protocol_versions(&[&TLS13]).dangerous();
    let config = config.with_custom_certificate_verifier(Arc::new(shown));
    let mut config = config.with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    // For `records`, which writes this side's records itself.
    config.enable_secret_extraction = true;
    TlsConnector::from(Arc::new(config))
}

/// The start of a handshake that is never finished: the first `sent` bytes
/// of one message of the greatest length a peer may declare, in records of
/// the greatest length.
pub fn unfinished_handshake(sent: usize) -> Vec<u8> {
    let mut message = vec![1, 0, 0xff, 0xff];
    message.resize(sent, 0);
    let mut wire = Vec::with_capacity(sent + 32);
    for record in message.chunks(16_384) {
        let length = u16::try_from(record.len()).expect("a record's length");
        wire.extend([22, 3, 1]);
        wire.extend(length.to_be_bytes());
        wire.extend(record);
    }
    wire
}

/// `client`'s side of its connection, its handshake done, written record by
/// record from here on: each call is one record's bytes. The connection's own
/// state is spent on them: the socket is what is left of this side.
pub fn records(client: ClientConnection) -> impl FnMut(ContentType, &[u8]) -> Vec<u8> {
    let Some(SupportedCipherSuite::Tls13(suite)) = client.negotiated_cipher_suite() else {
        panic!("the test's connection is TLS 1.3");
    };
    let secrets = client.dangerous_extract_secrets();
    let (first, secrets) = secrets.expect("extraction is enabled").tx;
    let (key, iv) = match secrets {
        ConnectionTrafficSecrets::Aes128Gcm { key, iv }
        | ConnectionTrafficSecrets::Aes256Gcm { key, iv }
        | ConnectionTrafficSecrets::Chacha20Poly1305 { key, iv } => (key, iv),
        _ => panic!("a suite this test does not know"),
    };
    let mut encrypter = suite.aead_alg.encrypter(key, iv);
    let mut sequence = 0;
    let mut record = move |typ, fragment: &[u8]| {
        let plain = OutboundPlainMessage {
            typ,
            version: ProtocolVersion::TLSv1_3,
            payload: OutboundChunks::Single(fragment),
        };
        let written = encrypter.encrypt(plain, sequence).expect("a record");
        sequence += 1;
        written.encode()
    };
    // The cipher takes its records' numbers in order from the first.
    for _ in 0..first {
        record(ContentType::Handshake, &[]);
    }
    record
}

/// On `client`'s connection, its handshake done: the records of a handshake
/// message that is never finished, the first `sent` bytes of one of the
/// greatest length a peer may declare.
pub fn unfinished_message(client: ClientConnection, sent: usize) -> Vec<u8> {
    let mut record = records(client);
    let mut message = vec![24, 0, 0xff, 0xff];
    message.resize(sent, 0);
    let mut wire = Vec::with_capacity(sent + 128);
    for fragment in message.chunks(16_000) {
        wire.extend(record(ContentType::Handshake, fragment));
    }
    wire
}
