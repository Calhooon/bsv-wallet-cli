//! `bsv-wallet config`: every setting with its effective value and its
//! source (env, flag, default), as a table or, with `--json`, as an array
//! of `{name, value, source}` whose `value` is `null` for no value, a
//! boolean for a switch and a string otherwise. Keys and tokens print as `<set>`
//! (`crate::config::Secret`). A setting refused at start is printed as set
//! and marked (`refused` in the JSON), and the command then exits 1 naming
//! every refused variable. A `.env` that cannot be read whole is a refused
//! row too, the first, and no other row holds anything of it. A row that says more than its value carries it
//! after its source (`note` in the JSON): what
//! `REFUSED_PAYMENT_COINS=release` trades, and who asks afterwards; what a
//! timer's setting leaves to a person (`monitor_host::setting_note`); on
//! `RECEIVED_TAKE`, the value the store keeps, which stands whatever this
//! process was given ([`what_the_store_keeps`]).

use anyhow::Result;

use crate::config::{received_take, Config, Knob};

pub async fn run(config: &Config, json: bool) -> Result<()> {
    let mut knobs = config.knobs();
    if let Some(row) = knobs.iter_mut().find(|k| k.name == received_take::VARIABLE) {
        row.note = Some(what_the_store_keeps(config).await.into());
    }
    if json {
        println!("{}", serde_json::to_string(&knobs)?);
    } else {
        print!("{}", table(&knobs));
    }
    config.clone().checked()?;
    Ok(())
}

/// The value of `RECEIVED_TAKE` the store keeps, in words: read by the
/// library's own read, or why there is none to show.
async fn what_the_store_keeps(config: &Config) -> String {
    let wallet = &config.wallet;
    match crate::store::received::kept_take(&wallet.db, wallet.storage_options()).await {
        Ok(Some(take)) => format!("the store keeps {}", received_take::word(take)),
        Ok(None) => "no store yet".to_string(),
        Err(e) => format!("the store's value could not be read: {e}"),
    }
}

/// The knobs as three aligned columns under a header.
fn table(knobs: &[Knob]) -> String {
    let name_width = knobs.iter().map(|k| k.name.len()).max().unwrap_or(0).max(4);
    let value_width = knobs
        .iter()
        .map(|k| k.value.to_string().len())
        .max()
        .unwrap_or(0)
        .max(5);
    let mut out = format!(
        "{:<name_width$}  {:<value_width$}  SOURCE\n",
        "NAME", "VALUE"
    );
    for k in knobs {
        let line = format!(
            "{:<name_width$}  {:<value_width$}  {}",
            k.name, k.value, k.source
        );
        // After the row: why it was refused, or what its value means.
        out.push_str(&line);
        match (&k.refused, &k.note) {
            (Some(expected), _) => {
                out.push_str("  REFUSED: not ");
                out.push_str(expected);
            }
            (None, Some(note)) => {
                out.push_str("  ");
                out.push_str(note);
            }
            (None, None) => {}
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_names_every_knob_with_its_source_and_hides_secrets() {
        let config = Config::from_pairs(&[
            ("AUTH_TOKEN", "a-token-never-printed"),
            ("SPEND_DEPTH", "3"),
        ])
        .unwrap();
        // A note after a row is not a column of it.
        let mut knobs = config.knobs();
        for knob in &mut knobs {
            knob.note = None;
        }
        let out = table(&knobs);
        assert!(!out.contains("a-token-never-printed"), "{out}");
        let line = |name: &str| {
            out.lines()
                .find(|l| l.split_whitespace().next() == Some(name))
                .unwrap_or_else(|| panic!("no {name} line in {out}"))
                .split_whitespace()
                .collect::<Vec<_>>()
        };
        assert_eq!(line("AUTH_TOKEN"), ["AUTH_TOKEN", "<set>", "env"]);
        assert_eq!(line("SPEND_DEPTH"), ["SPEND_DEPTH", "3", "env"]);
        assert_eq!(line("MIN_UTXOS"), ["MIN_UTXOS", "3", "default"]);
        assert_eq!(line("--db"), ["--db", "wallet.db", "default"]);
        for knob in config.knobs() {
            line(knob.name);
        }
        let source_column = |l: &str| l.rfind(' ').map(|at| at + 1);
        let header = source_column(out.lines().next().unwrap());
        assert!(out.lines().all(|l| source_column(l) == header), "{out}");
    }

    #[tokio::test]
    async fn a_refused_setting_is_marked_and_the_command_exits_non_zero() {
        let refused =
            Config::from_pairs(&[("MIN_UTXOS", "x"), ("RELAY_POLL_SECS", "0")]).unwrap_err();
        let out = table(&refused.config.knobs());
        let line = |name: &str| {
            out.lines()
                .find(|l| l.split_whitespace().next() == Some(name))
                .unwrap()
                .split_whitespace()
                .collect::<Vec<_>>()
        };
        assert_eq!(
            line("MIN_UTXOS"),
            [
                "MIN_UTXOS",
                "x",
                "env",
                "REFUSED:",
                "not",
                "a",
                "whole",
                "number"
            ]
        );
        assert_eq!(line("SPEND_DEPTH")[..3], ["SPEND_DEPTH", "1", "default"]);
        assert_eq!(
            line("RELAY_POLL_SECS"),
            [
                "RELAY_POLL_SECS",
                "0",
                "env",
                "REFUSED:",
                "not",
                "a",
                "number",
                "of",
                "seconds,",
                "at",
                "least",
                "1"
            ]
        );
        let e = run(&refused.config, true).await.unwrap_err().to_string();
        assert!(
            e.contains("MIN_UTXOS") && e.contains("RELAY_POLL_SECS"),
            "{e}"
        );
        assert!(run(&Config::default(), true).await.is_ok());
    }

    /// #800: the shapes of an unusable `AUTH_TOKEN` are marked as any
    /// refused row is, the token's characters never printed.
    #[tokio::test]
    async fn a_refused_auth_token_is_marked_and_never_printed() {
        for (value, shown, which) in [
            ("", "empty", "it is empty"),
            ("  ", "<set>", "it is whitespace only"),
            ("tok-auth ", "<set>", "it ends with whitespace"),
            ("tok-auth\u{1}k", "<set>", "it holds a control character"),
            (
                "tok-auth\u{e9}",
                "<set>",
                "it holds a character outside ASCII",
            ),
        ] {
            let refused = Config::from_pairs(&[("AUTH_TOKEN", value)]).unwrap_err();
            let out = table(&refused.config.knobs());
            let row = out.lines().find(|l| l.starts_with("AUTH_TOKEN ")).unwrap();
            assert!(row.contains(&format!(" {shown} ")), "{row}");
            let mark = format!("env  REFUSED: not a bearer token ({which})");
            assert!(row.ends_with(&mark), "{row}");
            let e = run(&refused.config, true).await.unwrap_err().to_string();
            assert!(!format!("{out}{e}").contains("tok-auth"), "{out}{e}");
        }
    }

    #[test]
    fn a_urls_credentials_are_never_printed() {
        let planted = [
            (
                "CHAINTRACKS_URL",
                "https://u1:secretpw1@headers.example/v1?key=secretq1",
            ),
            (
                "ARC_URL",
                "https://u2:secretpw2@arc.example:8443/arc?token=secretq2",
            ),
            (
                "PUBLIC_CALLBACK_URL",
                "https://cb.example/hook?secret=secretq3",
            ),
            ("RELAY_URL", "http://u4:secretpw4@relay.example"),
            (
                "BANANABLOCKS_BASE",
                "https://u5:secretpw5@bb.example/api?k=secretq5",
            ),
            ("WOC_BASE", "https://woc.example/v1?apikey=secretq6"),
            ("BITAILS_BASE", "https://u7:secretpw7@bitails.example/"),
            (
                "ARC_GORILLAPOOL_URL",
                "https://u8:secretpw8@gp.example/arc#secretf8",
            ),
        ];
        let config = Config::from_pairs(&planted).unwrap();
        let shown = format!("{}\n{}", table(&config.knobs()), config.log_line());
        let mut errors = String::new();
        for (name, value) in planted {
            let refused = value
                .replacen("https://", "ftp://", 1)
                .replacen("http://", "ftp://", 1);
            let e = Config::from_pairs(&[(name, &refused)]).unwrap_err();
            errors.push_str(&format!("{e}\n"));
        }
        for text in [&shown, &errors] {
            for secret in ["secretpw", "secretq", "secretf", "u1:", "u4:"] {
                assert!(!text.contains(secret), "{secret} printed:\n{text}");
            }
        }
        assert!(
            shown.contains("ARC_URL=https://<set>@arc.example:8443/arc?<set>"),
            "{shown}"
        );
        assert!(
            shown.contains("RELAY_URL=http://<set>@relay.example"),
            "{shown}"
        );
        assert!(
            errors.contains("RELAY_URL is \"ftp://<set>@relay.example\""),
            "{errors}"
        );
    }
}
