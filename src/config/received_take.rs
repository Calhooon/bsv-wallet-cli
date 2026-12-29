//! From which word a received payment is counted and spent
//! (`RECEIVED_TAKE`): the wallet library's own setting
//! (`WalletOptions::received_take`), read here and handed to it by
//! [`super::WalletSettings::options`]. The store keeps the value, for every
//! process on it, so a process given none hands the library nothing and
//! changes nothing. What each value gives is the library's answer: nothing in
//! this wallet decides by it, and `bsv-wallet config` alone shows what the
//! store keeps ([`crate::store::received`]).

pub use bsv_wallet_toolbox::ReceivedTake;

use super::{ConfigError, Reader};

/// The variable's name.
pub const VARIABLE: &str = "RECEIVED_TAKE";

/// Every value with its word, in the order the refusal names them.
const ALL: [(ReceivedTake, &str); 3] = [
    (ReceivedTake::Node, "node"),
    (ReceivedTake::NodeCounted, "nodeCounted"),
    (ReceivedTake::CheckedProof, "checkedProof"),
];

/// The row's value in `bsv-wallet config` where this process was given none.
pub(super) const NOT_SET: &str = "not set here";

/// The value's word, as it is set and as `bsv-wallet config` shows it.
#[must_use]
pub fn word(value: ReceivedTake) -> &'static str {
    ALL.iter()
        .find(|(v, _)| *v == value)
        .map_or("", |(_, word)| word)
}

/// The value from `RECEIVED_TAKE` (any case, trimmed); unset or blank is
/// none; any other value is refused by name and reads as none.
pub(super) fn read(raw: &Reader) -> Option<ReceivedTake> {
    let value = raw.given(VARIABLE).map(|given| {
        ALL.into_iter()
            .find(|(_, word)| given.eq_ignore_ascii_case(word))
            .map(|(value, _)| value)
            .ok_or_else(|| ConfigError {
                variable: VARIABLE,
                value: given.to_string(),
                expected: format!(
                    "when a received payment is counted and spent: {}",
                    ALL.map(|(_, word)| word).join(", ")
                )
                .into(),
                remedy: "set it so, or unset it to leave the store's value as it is",
            })
    });
    raw.kept(value.transpose())
}

#[cfg(test)]
mod tests {
    use super::super::{Config, Source};
    use super::{ReceivedTake, VARIABLE};

    /// Each value is read, shown and handed to the library's options; unset
    /// and blank hand it nothing.
    #[test]
    fn the_value_is_handed_to_the_library_only_when_it_is_set() {
        for (pairs, value, shown) in [
            (vec![], None, "not set here"),
            (vec![(VARIABLE, " ")], None, "not set here"),
            (vec![(VARIABLE, "node")], Some(ReceivedTake::Node), "node"),
            (
                vec![(VARIABLE, " NODECOUNTED ")],
                Some(ReceivedTake::NodeCounted),
                "nodeCounted",
            ),
            (
                vec![(VARIABLE, "checkedProof")],
                Some(ReceivedTake::CheckedProof),
                "checkedProof",
            ),
        ] {
            let config = Config::from_pairs(&pairs).unwrap();
            assert_eq!(config.wallet.options().received_take, value, "{pairs:?}");
            let row = config.knobs().into_iter().find(|k| k.name == VARIABLE);
            assert_eq!(row.unwrap().value.to_string(), shown, "{pairs:?}");
        }
    }

    /// Another value is refused by name with the words, and never read as one.
    #[test]
    fn another_value_is_refused_by_name() {
        let refused = Config::from_pairs(&[(VARIABLE, "proof")]).unwrap_err();
        let said = refused.to_string();
        let words = "node, nodeCounted, checkedProof";
        assert!(said.contains("RECEIVED_TAKE is \"proof\""), "{said}");
        assert!(said.contains(words), "{said}");
        let knobs = refused.config.knobs();
        let row = knobs.into_iter().find(|k| k.name == VARIABLE).unwrap();
        assert_eq!(
            (row.value.to_string().as_str(), row.source),
            ("proof", Source::Env)
        );
    }
}
