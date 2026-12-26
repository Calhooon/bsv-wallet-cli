//! The relay's settings, read once at its start, before it opens its
//! database or binds: one that does not have its shape is refused by name,
//! with every other that does not.

use super::RelayLimits;
use std::cell::RefCell;
use std::str::FromStr;

/// The fewest characters of the token the relay's admin presents
/// (`RELAY_ADMIN_TOKEN`).
const TOKEN_FLOOR: usize = 16;

/// What the environment sets of the relay.
pub struct RelaySettings {
    /// What a token, a request and a connection may cost.
    pub limits: RelayLimits,
    /// `RELAY_ADMIN_TOKEN`, when not empty: enables `POST /register`. One
    /// under 16 characters is refused at start by name.
    pub admin_token: Option<String>,
}

impl RelaySettings {
    /// The settings of the process's environment.
    ///
    /// # Errors
    ///
    /// Every variable whose value does not have its shape, one line each.
    pub fn load() -> anyhow::Result<Self> {
        Self::read(&|name| std::env::var(name).ok())
    }

    /// The settings of the environment `env` answers by name.
    fn read(env: &dyn Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let raw = Reader {
            env,
            refused: RefCell::default(),
        };
        let settings = Self {
            limits: RelayLimits::read(&raw),
            admin_token: raw.long_secret("RELAY_ADMIN_TOKEN"),
        };
        let refused = raw.refused.into_inner();
        anyhow::ensure!(refused.is_empty(), refused.join("\n"));
        Ok(settings)
    }
}

/// The environment being read, and every refusal so far: a refused setting
/// reads as unset, so one pass finds them all.
pub(super) struct Reader<'a> {
    env: &'a dyn Fn(&str) -> Option<String>,
    refused: RefCell<Vec<String>>,
}

impl Reader<'_> {
    /// A number, `floor` at least: unset or blank is `None`, and any other
    /// value is refused by name (`expected` names its shape), never clamped.
    pub(super) fn number_from<T: FromStr + PartialOrd>(
        &self,
        name: &str,
        expected: &str,
        floor: T,
    ) -> Option<T> {
        let value = (self.env)(name)?;
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        let number = value.parse().ok().filter(|number| *number >= floor);
        if number.is_none() {
            self.refuse(name, &format!("{value:?}"), expected);
        }
        number
    }

    /// A secret another party must not guess: the value as set, when it is
    /// not empty and holds at least [`TOKEN_FLOOR`] characters. A shorter
    /// one is refused by name, its value shown as `<set>`.
    fn long_secret(&self, name: &str) -> Option<String> {
        let secret = (self.env)(name).filter(|value| !value.is_empty())?;
        if secret.chars().count() < TOKEN_FLOOR {
            self.refuse(name, "\"<set>\"", "a token of at least 16 characters");
            return None;
        }
        Some(secret)
    }

    fn refuse(&self, name: &str, shown: &str, expected: &str) {
        self.refused.borrow_mut().push(format!(
            "{name} is {shown}, which is not {expected}: set it so, or unset it for the default"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings of an environment holding `pairs` alone, or the
    /// refusal's lines.
    fn read(pairs: &[(&str, &str)]) -> Result<RelaySettings, Vec<String>> {
        let value = |name: &str| pairs.iter().find(|(n, _)| *n == name);
        RelaySettings::read(&|name| value(name).map(|(_, v)| (*v).to_string()))
            .map_err(|e| e.to_string().lines().map(str::to_string).collect())
    }

    /// The refusal of `pairs`, a line for each variable refused.
    fn refused(pairs: &[(&str, &str)]) -> Vec<String> {
        read(pairs).err().expect("a refusal")
    }

    /// The relay's bounds are read once at start: each its default when
    /// unset or blank, each read when set, and each refused by name when it
    /// is not a number in its range (`RELAY_ROW_MAX_AGE_SECS=0` among them).
    #[test]
    fn the_relay_reads_its_bounds_and_refuses_a_malformed_one_by_name() {
        // The bounds as numbers, in the order of `names`; a time in seconds.
        let bounds = |pairs: &[(&str, &str)]| {
            let l = read(pairs).expect("read").limits;
            let secs =
                [l.row_max_age, l.head_timeout, l.request_timeout, l.conn_max].map(|d| d.as_secs());
            let counts = [l.max_tokens, l.token_max_rows, l.token_max_bytes];
            (
                counts,
                secs[0],
                [l.max_connections, l.max_in_flight],
                [secs[1], secs[2], secs[3]],
            )
        };
        let names = [
            "RELAY_MAX_TOKENS",
            "RELAY_TOKEN_MAX_ROWS",
            "RELAY_TOKEN_MAX_BYTES",
            "RELAY_ROW_MAX_AGE_SECS",
            "RELAY_MAX_CONNECTIONS",
            "RELAY_MAX_IN_FLIGHT",
            "RELAY_HEAD_TIMEOUT_SECS",
            "RELAY_REQUEST_TIMEOUT_SECS",
            "RELAY_CONN_MAX_SECS",
        ];
        let defaults = ([1_000, 1_000, 4_194_304], 604_800, [200, 64], [15, 30, 300]);
        assert_eq!(bounds(&[]), defaults);
        let blank: Vec<_> = names.iter().map(|name| (*name, " ")).collect();
        assert_eq!(bounds(&blank), defaults);

        let values = ["2", "3", "4", "5", "6", "7", "8", "9", "10"];
        let set: Vec<_> = names.iter().copied().zip(values).collect();
        assert_eq!(bounds(&set), ([2, 3, 4], 5, [6, 7], [8, 9, 10]));

        for name in &names {
            for value in ["0", "-1", "many", "1.5"] {
                let lines = refused(&[(name, value)]);
                assert_eq!(lines.len(), 1, "{lines:?}");
                let named = format!("{name} is {value:?}, which is not a number");
                assert!(lines[0].starts_with(&named), "{lines:?}");
            }
        }
        assert_eq!(
            refused(&[("RELAY_ROW_MAX_AGE_SECS", "0")]),
            [
                "RELAY_ROW_MAX_AGE_SECS is \"0\", which is not a number of seconds, at least 1: \
                 set it so, or unset it for the default"
            ]
        );
        let two = [("RELAY_MAX_TOKENS", "many"), ("RELAY_CONN_MAX_SECS", "0")];
        assert_eq!(refused(&two).len(), 2);
    }

    /// A `RELAY_ADMIN_TOKEN` under 16 characters is refused at the relay's
    /// start by name, its value never shown; one of 16 is read, and an empty
    /// one leaves `/register` closed, as before.
    #[test]
    fn a_relay_admin_token_under_16_characters_is_refused_by_name() {
        assert_eq!(
            refused(&[("RELAY_ADMIN_TOKEN", "admin-token-015")]),
            [
                "RELAY_ADMIN_TOKEN is \"<set>\", which is not a token of at least 16 characters: \
                 set it so, or unset it for the default"
            ]
        );
        let admin = |pairs: &[(&str, &str)]| read(pairs).expect("read").admin_token;
        let long = "admin-token-0016";
        assert_eq!(admin(&[("RELAY_ADMIN_TOKEN", long)]).as_deref(), Some(long));
        assert_eq!(admin(&[("RELAY_ADMIN_TOKEN", "")]), None);
        assert_eq!(admin(&[]), None);
    }
}
