//! The reading of the environment snapshot into settings: [`Raw`], the
//! snapshot by name, and [`Reader`], which parses a setting's shape and
//! keeps every refusal (#80).

use std::cell::RefCell;
use std::str::FromStr;

use super::words::{bearer, SET_OR_DEFAULT};
use super::{shown_url, ConfigError, Raw, Secret};

/// The fewest characters of the token the relay's admin presents
/// (`RELAY_ADMIN_TOKEN`).
const TOKEN_FLOOR: usize = 16;

/// The environment being parsed into its settings: the snapshot, and every
/// setting refused so far. A refused setting reads as unset (its default),
/// so the reading goes on and every refusal is found in one pass.
pub(crate) struct Reader<'a> {
    raw: &'a Raw,
    refused: RefCell<Vec<ConfigError>>,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(raw: &'a Raw) -> Self {
        Self {
            raw,
            refused: RefCell::new(Vec::new()),
        }
    }

    /// The settings refused, in the order they were read.
    pub(crate) fn into_refused(self) -> Vec<ConfigError> {
        self.refused.into_inner()
    }

    /// `result`'s value, or `None` with its refusal kept.
    pub(super) fn kept<T>(&self, result: Result<Option<T>, ConfigError>) -> Option<T> {
        result.unwrap_or_else(|e| {
            self.refused.borrow_mut().push(e);
            None
        })
    }

    /// The value as set, when it is set. One that is no text is refused by
    /// name, once, whichever reading below asked for it.
    pub(crate) fn get(&self, name: &'static str) -> Option<&'a str> {
        if let Some(refusal) = self.raw.refusal(name) {
            let mut refused = self.refused.borrow_mut();
            if !refused.contains(&refusal) {
                refused.push(refusal);
            }
        }
        self.raw.get(name)
    }

    /// The value when it is set and not blank, trimmed.
    pub(crate) fn given(&self, name: &'static str) -> Option<&'a str> {
        self.get(name).map(str::trim).filter(|v| !v.is_empty())
    }

    /// The value as set, when it is set and not empty (blank is kept).
    pub(crate) fn non_empty(&self, name: &'static str) -> Option<&'a str> {
        self.get(name).filter(|v| !v.is_empty())
    }

    pub(crate) fn secret(&self, name: &'static str) -> Option<Secret> {
        self.non_empty(name).map(Secret::new)
    }

    /// A key: the value trimmed, when it is set and not blank.
    pub(crate) fn key(&self, name: &'static str) -> Option<Secret> {
        self.given(name).map(Secret::new)
    }

    /// A secret another party must not guess: the value as set, when it
    /// holds at least [`TOKEN_FLOOR`] characters. A shorter one is refused
    /// by name, its value shown as `<set>`.
    pub(crate) fn long_secret(&self, name: &'static str) -> Option<Secret> {
        self.kept(match self.secret(name) {
            Some(short) if short.expose().chars().count() < TOKEN_FLOOR => {
                Err(refused(name, "<set>", "a token of at least 16 characters"))
            }
            token => Ok(token),
        })
    }

    /// A bearer token: unset is `None`, anything else must be one a caller
    /// can send ([`bearer`]); blank is refused, never none.
    pub(crate) fn bearer(&self, name: &'static str) -> Option<Secret> {
        self.kept(self.get(name).map(|v| bearer(name, v)).transpose())
    }

    /// A switch: `on(value)` when set, `unset` when not.
    pub(crate) fn switch(&self, name: &'static str, unset: bool, on: fn(&str) -> bool) -> bool {
        self.get(name).map_or(unset, on)
    }

    /// A number: unset or blank is `None`, anything else must parse.
    pub(crate) fn number<T: FromStr>(
        &self,
        name: &'static str,
        expected: &'static str,
    ) -> Option<T> {
        self.kept(
            self.given(name)
                .map(|v| v.parse().map_err(|_| refused(name, v, expected)))
                .transpose(),
        )
    }

    /// A number with a floor: as [`Reader::number`], and a value below
    /// `floor` is refused too (`expected` names the floor), never clamped.
    pub(crate) fn number_from<T: FromStr + PartialOrd>(
        &self,
        name: &'static str,
        expected: &'static str,
        floor: T,
    ) -> Option<T> {
        self.kept(
            self.given(name)
                .map(|v| match v.parse() {
                    Ok(n) if n >= floor => Ok(n),
                    _ => Err(refused(name, v, expected)),
                })
                .transpose(),
        )
    }

    /// A URL: unset or blank is `None`, anything else must be an http or
    /// https URL with a host. The value is kept as set, trimmed.
    pub(crate) fn url(&self, name: &'static str) -> Option<String> {
        self.kept(self.given(name).map(|v| checked_url(name, v)).transpose())
    }

    /// A URL whose empty value means something (off): unset is `None`, set
    /// is the value trimmed, which must be a URL unless it is blank.
    pub(crate) fn present_url(&self, name: &'static str) -> Option<String> {
        self.kept(match self.get(name).map(str::trim) {
            Some(v) if !v.is_empty() => checked_url(name, v).map(Some),
            other => Ok(other.map(str::to_string)),
        })
    }

    /// A list of originators (`host[:port]`, comma-separated, #411): unset
    /// or blank is none. Each entry, trimmed and lowercased, must be an
    /// originator as the reference's `prepareOriginator` reads one
    /// ([`super::originator::checked`]); an entry carrying a scheme, a path
    /// or anything else is refused by its rule and refuses the whole list,
    /// never stripped to its host, so a typo never admits less or more than the
    /// operator wrote.
    pub(crate) fn origins(&self, name: &'static str) -> Vec<String> {
        let Some(value) = self.given(name) else {
            return Vec::new();
        };
        let checked: Result<Vec<String>, ConfigError> = value
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                super::originator::checked(entry).map_err(|rule| refused(name, entry, rule))
            })
            .collect();
        self.kept(checked.map(Some)).unwrap_or_default()
    }

    /// An API base: as [`Reader::url`], the value without its trailing
    /// slashes.
    pub(crate) fn base(&self, name: &'static str) -> Option<String> {
        self.url(name).as_deref().map(without_trailing_slashes)
    }

    /// An API base whose empty value means something (left out): as
    /// [`Reader::present_url`], the value without its trailing slashes.
    pub(crate) fn present_base(&self, name: &'static str) -> Option<String> {
        self.present_url(name)
            .as_deref()
            .map(without_trailing_slashes)
    }
}

fn without_trailing_slashes(value: &str) -> String {
    value.trim_end_matches('/').to_string()
}

fn refused(variable: &'static str, value: &str, expected: &'static str) -> ConfigError {
    ConfigError {
        variable,
        value: value.to_string(),
        expected: expected.into(),
        remedy: SET_OR_DEFAULT,
    }
}

fn checked_url(name: &'static str, value: &str) -> Result<String, ConfigError> {
    match url::Url::parse(value) {
        Ok(u) if matches!(u.scheme(), "http" | "https") && u.has_host() => Ok(value.to_string()),
        _ => Err(refused(name, &shown_url(value), "an http or https URL")),
    }
}
