//! #800: a token is refused at start exactly when no caller could ever send
//! it, each token sent byte for byte on the served socket.

use super::owner_door_tests::wallet;
use super::powers_tests::serve_at;
use super::*;
use crate::config::Config;
use crate::test_support::read_to_the_close;

/// What the served door answers a caller that sends `token` exactly: its
/// status, a token the configuration refuses put at the door past it.
async fn sent_exactly(wallet: &WalletState, token: &str) -> String {
    let config = ServerConfig {
        auth_token: Some(token.to_string()),
        ..ServerConfig::admitting(["app.example"]).unwrap()
    };
    let addr = serve_at(wallet, config).await;
    let head = format!(
        "GET /getVersion HTTP/1.1\r\nhost: {addr}\r\norigin: http://app.example\r\n\
         authorization: Bearer {token}\r\nconnection: close\r\n\r\n"
    );
    let read = read_to_the_close(addr, &head).await.unwrap();
    read.split(' ').nth(1).unwrap_or("closed").to_string()
}

/// Every ASCII character inside a token (NUL cannot stand in a variable),
/// then each other kind.
#[tokio::test]
async fn a_token_is_refused_at_start_exactly_when_no_caller_could_send_it() {
    let (_dir, wallet) = wallet().await;
    let inside = ('\u{1}'..='\u{7f}').map(|c| {
        let answer = match c {
            '\t' | ' '..='~' => "200",
            _ => "400",
        };
        (format!("to{c}k"), answer)
    });
    let others = [
        (" tok", "200"),
        ("\ttok", "200"),
        ("  t k", "200"),
        ("", "401"),
        (" ", "401"),
        ("\t", "401"),
        ("tok ", "401"),
        (" tok ", "401"),
        ("tok\t", "401"),
        ("tok\u{a0}", "401"),
        ("to\u{80}k", "401"),
        ("to\u{e9}k", "401"),
        ("to\u{1f511}k", "401"),
    ]
    .map(|(token, answer)| (token.to_string(), answer));
    for (token, answer) in inside.chain(others) {
        assert_eq!(sent_exactly(&wallet, &token).await, answer, "{token:?}");
        let starts = Config::from_pairs(&[("AUTH_TOKEN", &token)]).is_ok();
        assert_eq!(starts, answer == "200", "{token:?} answered {answer}");
    }
}
