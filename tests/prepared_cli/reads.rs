//! What a command that reads leaves of the store: as it found it.

use super::{cli, on_runtime, prepared, Prepared};

/// Every table of the store and every row of each, but the store's own
/// settings and sync rows.
async fn everything(p: &Prepared) -> Vec<(String, i64)> {
    let storage = p.store().await;
    let names: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .fetch_all(storage.pool())
            .await
            .unwrap();
    let mut rows = Vec::new();
    for name in names {
        let count = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM \"{name}\""
        )))
        .fetch_one(storage.pool())
        .await
        .unwrap();
        rows.push((name, count));
    }
    rows
}

/// A read writes nothing: on a store no writer of this version has opened,
/// the commands that read and the dry runs create no table and write no row.
/// The first command that writes makes the holds' record, with its first open.
#[test]
fn a_command_that_reads_creates_no_table_and_writes_no_row() {
    on_runtime(|| async {
        let p = prepared().await;
        let before = everything(&p).await;
        assert!(!before.iter().any(|(name, _)| name.starts_with("refusal_")));
        for args in [
            &["balance"][..],
            &["--json", "balance"],
            &["actions"],
            &["actions", "--held"],
            &["outputs"],
            &["identity"],
            &["release-held", "--all"],
            &["cleanup-abandoned"],
            &["reconcile-outputs"],
        ] {
            let (_, out, err) = cli(&p, args);
            assert_eq!(everything(&p).await, before, "{args:?}: {out}{err}");
        }
        let (_, out, err) = cli(&p, &["release-held", "--all", "--execute"]);
        let after = everything(&p).await;
        // The two marks of the first open: `beaten_from` and `offered_from`.
        let meta = ("refusal_hold_meta".to_string(), 2);
        assert!(after.contains(&meta), "{after:?}: {out}{err}");
    });
}
