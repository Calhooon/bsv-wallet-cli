//! The words a setting is shown and refused in, shared by both binaries'
//! configurations: [`Secret`], which prints `<set>`; [`ConfigError`], a
//! refusal by name; [`shown_url`], a URL with its credentials `<set>`; and
//! [`Raw`], the variables as read. `bsv-wallet-mcp`'s `mcp/src/config.rs`
//! includes this file by its path (#171), so the companion prints and
//! refuses its settings in the main crate's words without depending on the
//! crate; it uses `std` alone, and reads no environment (each crate's
//! config module does, the architecture rule A7).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;

/// A key or a token: its `Debug` and `Display` print `<set>`, so a log
/// line, a panic or `bsv-wallet config` never carries it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// A secret holding `value`.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The value itself, for the one place that sends it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<set>")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<set>")
    }
}

/// A setting refused at start: the variable, the value it holds (a URL as
/// [`shown_url`] shows it), and the shape it must have. A [`Secret`] is
/// refused only for its length, and its value here is `<set>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// The variable's name.
    pub variable: &'static str,
    /// The value it holds (a URL's credentials `<set>`).
    pub value: String,
    /// The shape it must have: a fixed phrase, or a library's own words
    /// for a value it validates (`TRUST_SETTINGS`, the wallet settings
    /// manager's refusal, #331).
    pub expected: Cow<'static, str>,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} is {:?}, which is not {}: set it so, or unset it for the default",
            self.variable, self.value, self.expected
        )
    }
}

impl ConfigError {
    /// The refusal of a variable that is set to bytes that are no text.
    fn not_text(variable: &'static str) -> Self {
        Self {
            variable,
            value: "<set>".to_string(),
            expected: "valid UTF-8 text".into(),
        }
    }
}

impl std::error::Error for ConfigError {}

/// A URL as it may be shown: its userinfo and its query (or fragment) are
/// `<set>`, its scheme, host, port and path as set. Read as text, so a
/// value that does not parse is shown the same way (a credential in a URL
/// is never printed, #80).
#[must_use]
pub fn shown_url(value: &str) -> String {
    let (scheme, rest) = value
        .split_once("://")
        .map_or(("", value), |(scheme, rest)| (scheme, rest));
    let (authority, tail) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let mut shown = String::new();
    if !scheme.is_empty() {
        shown.push_str(scheme);
        shown.push_str("://");
    }
    match authority.rfind('@') {
        Some(at) => {
            shown.push_str("<set>@");
            shown.push_str(&authority[at + 1..]);
        }
        None => shown.push_str(authority),
    }
    match tail.find(['?', '#']) {
        Some(q) => {
            shown.push_str(&tail[..q]);
            shown.push_str(&tail[q..=q]);
            shown.push_str("<set>");
        }
        None => shown.push_str(tail),
    }
    shown
}

/// The environment as it was read at start, by name: what each setting is
/// parsed from, what `Source` and the fleet's uniformity check read. A
/// variable set to bytes that are no text is kept as set, without them:
/// whoever reads it refuses it ([`Raw::refusal`]), never as unset. Its
/// `Debug` prints how many variables it holds, never a name or a value.
#[derive(Clone, Default)]
pub(crate) struct Raw(BTreeMap<String, Option<String>>);

impl fmt::Debug for Raw {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Raw({} variables)", self.0.len())
    }
}

impl Raw {
    /// The variables, by name and value. A name that is no text is none this
    /// program reads.
    pub(crate) fn read<S: Into<OsString>>(vars: impl IntoIterator<Item = (S, S)>) -> Self {
        let named = |(k, v): (S, S)| Some((k.into().into_string().ok()?, v.into()));
        Self(
            vars.into_iter()
                .filter_map(named)
                .map(|(k, v)| (k, v.into_string().ok()))
                .collect(),
        )
    }

    /// The value as set, when it is set to text.
    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name)?.as_deref()
    }

    /// Whether the variable is set, to text or not.
    pub(crate) fn is_set(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    /// The refusal of a variable that is set and is no text.
    pub(crate) fn refusal(&self, name: &'static str) -> Option<ConfigError> {
        (self.is_set(name) && self.get(name).is_none()).then(|| ConfigError::not_text(name))
    }
}
