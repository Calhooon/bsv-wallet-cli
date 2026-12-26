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
/// [`shown_url`] shows it), the shape it must have, and what to do. A
/// [`Secret`] is refused only for its length, or as a token no caller could
/// send ([`bearer`]), and its value here is `<set>`, or empty when it is.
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
    /// What to do about it: [`SET_OR_DEFAULT`], or the setting's own words.
    pub remedy: &'static str,
}

/// The remedy of a setting whose default stands when it is unset.
pub const SET_OR_DEFAULT: &str = "set it so, or unset it for the default";

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} is {:?}, which is not {}: {}",
            self.variable, self.value, self.expected, self.remedy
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
            remedy: SET_OR_DEFAULT,
        }
    }
}

impl std::error::Error for ConfigError {}

/// A bearer token as set (`AUTH_TOKEN`, and the companion's
/// `WALLET_AUTH_TOKEN`), or its refusal by name when no caller could ever
/// send it (#800): an empty value or one of whitespace only; one that ends
/// with whitespace, which HTTP strips from a header's end; one that holds a
/// control character other than a tab, on which the HTTP parser refuses the
/// call; one that holds a character outside ASCII, which the door never
/// reads as a token. Whitespace before or inside it can be sent, so such a
/// token is taken as set. Never read as no token, which would open a wallet
/// its owner meant to close, and never trimmed.
pub(crate) fn bearer(variable: &'static str, value: &str) -> Result<Secret, ConfigError> {
    let (shown, expected) = if value.is_empty() {
        ("", "a bearer token (it is empty)")
    } else if value.trim().is_empty() {
        ("<set>", "a bearer token (it is whitespace only)")
    } else if value.trim_end() != value {
        ("<set>", "a bearer token (it ends with whitespace)")
    } else if value.contains(|c: char| c.is_ascii_control() && c != '\t') {
        ("<set>", "a bearer token (it holds a control character)")
    } else if !value.is_ascii() {
        (
            "<set>",
            "a bearer token (it holds a character outside ASCII)",
        )
    } else {
        return Ok(Secret::new(value));
    };
    Err(ConfigError {
        variable,
        value: shown.to_string(),
        expected: expected.into(),
        remedy: "give it a value a caller can send, or remove it for no token",
    })
}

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
