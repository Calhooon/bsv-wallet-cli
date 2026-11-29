//! `repair-chain`'s evidence by the chain its header service serves
//! (#682): block 0 against the two genesis hashes, then the samples. Every
//! header service is `tests.rs`'s mock ([`serving`]: the toolbox's
//! `MockWalletServices`, its block 0 a test's), a wrapper of it that
//! faults, or the production client at a closed loopback port with the
//! process sealed: no test reaches any service (#637).

use super::tests::*;
use super::*;
use crate::test_support::{seal_network, temp_db};
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use serde_json::json;

/// The reason of a service that is the other chain's, for a testnet
/// target.
const OTHER_REASON: &str = "the header service at CHAINTRACKS_URL serves mainnet, not \
     testnet: nothing could be compared on testnet; point CHAINTRACKS_URL at a testnet header \
     service, or state it yourself with --unchecked";

/// (a), F1's state: the store's proofs verify on the service, and the
/// service is MAINNET's (block 0 is mainnet's genesis): positive proof the
/// store holds a mainnet transaction. `disagrees`, refused under every
/// flag (`--unchecked` too), the word unmoved, the text naming the
/// store's real chain. (At the base: `agrees`, and `--execute` wrote
/// `test` into it.)
#[tokio::test]
async fn proofs_on_the_other_chains_service_are_refused_under_every_flag() {
    let headers = serving(Block0::Main, &three());
    let refused = "repair-chain refused: the stored proofs at height 1600020, 1600010, 1600000 \
                   carry the roots of mainnet's headers at those heights (the header service at \
                   CHAINTRACKS_URL serves mainnet): this store holds a transaction mined on \
                   mainnet: it is a mainnet wallet's store; run it without --testnet. No flag \
                   writes the word against this evidence";
    for flags in [(true, false), (true, true), (false, false), (false, true)] {
        let run = Run::of("mainnet", &three(), Some(&headers), flags).await;
        assert_eq!(run.word().await, "mainnet", "{flags:?}");
        assert_eq!(run.evidence().verdict, Verdict::Disagrees, "{flags:?}");
        assert_eq!(run.json()["evidence"]["header_service_chain"], "main");
        let outcome = if flags.0 {
            Outcome::Refused
        } else {
            Outcome::WouldRefuse
        };
        assert_eq!(run.report.outcome, outcome);
        assert!(!run.report.applied);
        assert_eq!(run.report.refusal.as_deref(), Some(refused));
    }
}

/// (a)'s mirror: a testnet store's proofs, a mainnet target, the
/// service testnet's: refused naming `--testnet`.
#[tokio::test]
async fn the_mirror_names_testnet() {
    let (_dir, db) = temp_db();
    let storage = store(&db, "test", &three()).await;
    let headers = serving(Block0::Test, &three());
    let report = repair(&storage, &db, Chain::Main, Some(&headers), true, true)
        .await
        .unwrap();
    assert_eq!(report.outcome, Outcome::Refused);
    let refusal = report.refusal.unwrap();
    assert!(
        refusal.contains(
            "this store holds a transaction mined on testnet: it is a testnet wallet's store; \
             run it with --testnet"
        ),
        "{refusal}"
    );
    assert_eq!(raw_word(&db).await, "test");
}

/// (b) The service is mainnet's and nothing verifies there: `none` with
/// the other chain's reason; refused without `--unchecked`, written with
/// it. Both samples are read there (six headers and block 0).
#[tokio::test]
async fn nothing_on_the_other_chains_service_is_none_with_its_reason() {
    let proofs: Vec<(u32, String)> = (0..6u8).map(|i| (H1 + u32::from(i), root(i + 1))).collect();
    for (flags, outcome, word) in [
        ((true, false), Outcome::Refused, "mainnet"),
        ((true, true), Outcome::WrittenUnchecked, "test"),
    ] {
        let headers = serving(Block0::Main, &[]);
        let run = Run::of("mainnet", &proofs, Some(&headers), flags).await;
        assert_eq!(run.evidence().verdict, Verdict::None);
        assert_eq!(run.evidence().reason.as_deref(), Some(OTHER_REASON));
        assert_eq!(run.report.outcome, outcome);
        assert_eq!(run.word().await, word);
        assert_eq!(headers.call_count("get_header_for_height"), 7);
    }
}

/// (c) The lane's own `disagreeing_evidence_is_refused_under_every_flag`
/// state, REWRITTEN: the service is the target's (testnet's genesis), one
/// of three proofs is on it and two differ (stale after a reorg). At the
/// base it was refused under every flag; now one positive is `agrees`, the
/// word is written, and the two heights are named with `reproof`. Its old
/// claim stays true where it holds: a `disagrees` is refused under every
/// flag (`proofs_on_the_other_chains_service_are_refused_under_every_flag`).
#[tokio::test]
async fn one_proof_on_the_targets_service_agrees_and_names_the_others_for_reproof() {
    let headers = mock(&[(H1, root(0x99)), (H2, root(0x22)), (H3, root(0x98))]);
    let run = Run::of("mainnet", &three(), Some(&headers), (true, false)).await;
    assert_eq!(run.evidence().verdict, Verdict::Agrees);
    assert_eq!(run.report.outcome, Outcome::Written);
    assert_eq!(run.word().await, "test");
    let answers: Vec<&str> = run.evidence().proofs.iter().map(|p| p.answer).collect();
    assert_eq!(answers, ["differs", "matches", "differs"]);
    let note = format!(
        "The proofs at height 1600020, 1600000 are not on this chain as its header service sees \
         it (stale after a reorg, or not this chain's): run `{}` after the repair.",
        run.command("reproof --since-height 1600000")
    );
    let notes = &run.json()["notes"];
    assert!(notes.as_array().unwrap().contains(&json!(note)), "{notes}");
    assert!(run.printed().contains(&note));
    assert_eq!(headers.call_count("get_header_for_height"), 4, "one sample");
}

/// (d) The newest three all differ (a reorg) and an oldest one is on the
/// target: `agrees` by the second sample, which the output names.
#[tokio::test]
async fn an_oldest_proof_on_the_target_agrees_when_the_newest_do_not() {
    let proofs: Vec<(u32, String)> = (0..6u8).map(|i| (H1 + u32::from(i), root(i + 1))).collect();
    // On the service: only the oldest proof's root, at H1.
    let headers = mock(&proofs[..1]);
    let run = Run::of("mainnet", &proofs, Some(&headers), (false, false)).await;
    assert_eq!(run.evidence().verdict, Verdict::Agrees);
    assert_eq!(
        run.json()["evidence"]["sample"],
        "the newest 3 stored proofs and the oldest 3"
    );
    let heights: Vec<u32> = run.evidence().proofs.iter().map(|p| p.height).collect();
    assert_eq!(heights, [H1 + 5, H1 + 4, H1 + 3, H1, H1 + 1, H1 + 2]);
    assert!(run
        .printed()
        .contains("Sample: the newest 3 stored proofs and the oldest 3"));
}

/// (e) The service is the target's and nothing is on it in either sample:
/// `none` with its reason; a store of fewer proofs is read once.
#[tokio::test]
async fn nothing_on_the_targets_service_is_none_with_its_reason() {
    let proofs: Vec<(u32, String)> = (0..4u8).map(|i| (H1 + u32::from(i), root(i + 1))).collect();
    let run = Run::of("mainnet", &proofs, Some(&mock(&[])), (true, false)).await;
    assert_eq!(run.evidence().verdict, Verdict::None);
    assert_eq!(
        run.evidence().reason.as_deref(),
        Some(
            "4 compared, none is on testnet: stale proofs after a reorg, or this is not a \
             testnet store"
        )
    );
    assert_eq!(
        run.evidence().proofs.len(),
        4,
        "the oldest beyond the newest"
    );
    assert_eq!(run.report.outcome, Outcome::Refused);
    assert_eq!(run.word().await, "mainnet");
}

/// Block 0 faults, the production client at a closed port included.
struct Block0Down(MockWalletServices);

impl HeaderSource for Block0Down {
    async fn header_at(&self, height: u32) -> Result<Vec<u8>> {
        if height == 0 {
            bail!("mock: the header service is down");
        }
        self.0.header_at(height).await
    }
}

/// The evidence's verdict, reason and service fields of a run.
fn unknown_fields(run: &Run) -> (Verdict, serde_json::Value, serde_json::Value) {
    let evidence = &run.json()["evidence"];
    (
        run.evidence().verdict,
        evidence["header_service_chain"].clone(),
        evidence["reason"].clone(),
    )
}

/// (f) Block 0 is neither genesis, block 0 faults, the production client
/// at a closed loopback port, `CHAINTRACKS_URL=off`: `none`, each with its
/// reason, never an answer; no proof is compared (even where the proofs
/// would match); `--json`'s `header_service_chain` is `unknown` with its
/// reason.
#[tokio::test]
async fn an_unknown_service_is_none_with_its_reason() {
    seal_network();
    let neither = serving(Block0::Neither, &three());
    let run = Run::of("mainnet", &three(), Some(&neither), (true, false)).await;
    assert_eq!(
        unknown_fields(&run),
        (
            Verdict::None,
            json!("unknown"),
            json!(format!(
                "the header service's chain is unknown ({}): nothing could be compared",
                "its block 0 is neither mainnet's nor testnet's genesis (hash \
                 67f6c834dd1fb03ee915d3a3e9f495432cec7f600c149fa119dbfa1078ef15d3)"
            ))
        )
    );
    assert!(run.evidence().proofs.is_empty());
    assert_eq!(neither.call_count("get_header_for_height"), 1);
    assert_eq!(run.report.outcome, Outcome::Refused);

    let down = Block0Down(mock(&three()));
    let run = Run::of("mainnet", &three(), Some(&down), (true, false)).await;
    let reason = "the header service's chain is unknown (its block 0 could not be read: mock: \
                  the header service is down): nothing could be compared";
    assert_eq!(
        unknown_fields(&run),
        (Verdict::None, json!("unknown"), json!(reason))
    );
    assert_eq!(
        run.json()["evidence"]["header_service_reason"],
        "its block 0 could not be read: mock: the header service is down"
    );

    let closed = ChaintracksServiceClient::from_url("http://127.0.0.1:9");
    let run = Run::of("mainnet", &three(), Some(&closed), (true, false)).await;
    let (verdict, chain, reason) = unknown_fields(&run);
    assert_eq!((verdict, chain), (Verdict::None, json!("unknown")));
    let reason = reason.as_str().unwrap().to_string();
    assert!(
        reason
            .starts_with("the header service's chain is unknown (its block 0 could not be read: "),
        "{reason}"
    );
    assert_eq!(run.word().await, "mainnet");

    let run = Run::of::<MockWalletServices>("mainnet", &three(), None, (true, false)).await;
    let off = "no header service is configured (CHAINTRACKS_URL=off)";
    assert_eq!(
        unknown_fields(&run),
        (Verdict::None, json!("unknown"), json!(off))
    );
    assert_eq!(run.json()["evidence"]["header_service_reason"], off);
    assert_eq!(run.report.outcome, Outcome::Refused);
    assert_eq!(run.word().await, "mainnet");
}

/// (g) The mock's genesis headers are the published 80 bytes, and those
/// hash to each chain's genesis hash.
#[test]
fn genesis_headers_are_the_published_ones() {
    for (block, published, hash) in [
        (
            Block0::Main,
            MAIN_GENESIS_HEADER,
            "000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f",
        ),
        (
            Block0::Test,
            TEST_GENESIS_HEADER,
            "000000000933ea01ad0ee984209779baaec3ced90fa3f408719526f8d77f4943",
        ),
    ] {
        let bytes = hex::decode(published).unwrap();
        assert_eq!(block0(block).to_binary(), bytes);
        let mut digest = bsv_sdk::primitives::hash::sha256d(&bytes).to_vec();
        digest.reverse();
        assert_eq!(hex::encode(digest), hash);
    }
}

/// (h) The refusal at open and the repair's lines carry `--db <path>`
/// exactly when the store is not the default `wallet.db`, quoted for a
/// shell when the path holds a space.
#[tokio::test]
async fn the_command_lines_carry_the_db_as_given() {
    for (db, flag) in [
        ("wallet.db", ""),
        ("tenants/a.db", " --db tenants/a.db"),
        ("my wallets/a.db", " --db 'my wallets/a.db'"),
    ] {
        let refusal = crate::store::ChainMismatch {
            db: db.to_string(),
            stored: "main".to_string(),
            asked: "test",
        }
        .to_string();
        let repair_line = format!("`bsv-wallet --testnet{flag} repair-chain`");
        assert!(refusal.contains(&repair_line), "{refusal}");

        let (_dir, path) = temp_db();
        let storage = store(&path, "mainnet", &three()).await;
        let report = on_testnet(&storage, db, Some(&mock(&three())), false, false).await;
        let printed = lines(&report).join("\n");
        assert!(printed.starts_with(&format!("Wallet database: {db}\n")));
        assert!(
            printed.contains(&format!(
                "`bsv-wallet --testnet{flag} repair-chain --execute`"
            )),
            "{printed}"
        );
    }
}
