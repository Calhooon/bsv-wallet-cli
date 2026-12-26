//! What a refused payment's coins do (`REFUSED_PAYMENT_COINS`): `hold`, the
//! default by the owner's word of 2026-11-28, or `release`. Under `hold` a
//! refused payment's inputs stay held until a proof or the operator's act
//! ends the hold; the record is [`crate::refusal_hold`].

use super::{ConfigError, Reader};

#[cfg(test)]
mod tests;

/// The variable's name.
pub const VARIABLE: &str = "REFUSED_PAYMENT_COINS";

/// What the host does with a refused payment's coins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusedPaymentCoins {
    /// The payment's inputs stay held until its proof, a competitor's
    /// checked proof or the operator's release.
    Hold,
    /// The behaviour before the hold: the payment is retired and its inputs
    /// returned on their rules.
    Release,
}

/// What `release` trades and who asks afterwards, on its row of
/// `bsv-wallet config`: under it no person decides that a refused payment's
/// coins come free.
pub const RELEASE_TRADES: &str = "coins come free on an absence, with no person acting, and a \
     payment mined later is taken back; afterwards its proof is asked for only while \
     `bsv-wallet daemon` runs (under `serve` nothing asks)";

/// The one default: every "(default)" and "(the default)" the row and the
/// refusal print is computed from it.
pub const DEFAULT_REFUSED_PAYMENT_COINS: RefusedPaymentCoins = RefusedPaymentCoins::Hold;

impl RefusedPaymentCoins {
    /// Both values, in the order the refusal names them.
    const ALL: [Self; 2] = [Self::Hold, Self::Release];

    /// The value's word, as it is set.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Hold => "hold",
            Self::Release => "release",
        }
    }

    /// The value as `bsv-wallet config` shows it: the default's word with
    /// ` (default)` after it.
    #[must_use]
    pub fn shown(self) -> String {
        if self == DEFAULT_REFUSED_PAYMENT_COINS {
            format!("{} (default)", self.word())
        } else {
            self.word().to_string()
        }
    }

    /// What the value's row of `bsv-wallet config` says beside it: what
    /// `release` trades ([`RELEASE_TRADES`]); nothing for `hold`.
    #[must_use]
    pub const fn note(self) -> Option<&'static str> {
        match self {
            Self::Hold => None,
            Self::Release => Some(RELEASE_TRADES),
        }
    }

    /// The shape the value must have, as the refusal names it.
    fn expected() -> String {
        let values: Vec<String> = Self::ALL
            .iter()
            .map(|v| {
                if *v == DEFAULT_REFUSED_PAYMENT_COINS {
                    format!("`{}` (the default)", v.word())
                } else {
                    format!("`{}`", v.word())
                }
            })
            .collect();
        format!("what a refused payment's coins do: {}", values.join(" or "))
    }

    /// The value from `REFUSED_PAYMENT_COINS`: `hold` or `release` (any
    /// case, trimmed); unset or blank is the default; any other value is
    /// refused by name and reads as the default.
    pub(super) fn read(raw: &Reader) -> Self {
        let value = raw.given(VARIABLE).map(|given| {
            Self::ALL
                .into_iter()
                .find(|v| given.eq_ignore_ascii_case(v.word()))
                .ok_or_else(|| ConfigError {
                    variable: VARIABLE,
                    value: given.to_string(),
                    expected: Self::expected().into(),
                    remedy: super::SET_OR_DEFAULT,
                })
        });
        raw.kept(value.transpose())
            .unwrap_or(DEFAULT_REFUSED_PAYMENT_COINS)
    }
}
