//! The worlds' names: a fixture names one, and the replay refuses any other.

/// The names of the worlds (see [`super::worlds::World::build`]).
pub(crate) const WORLDS: [&str; 36] = [
    "fresh",
    "certificate-privacy",
    "auth",
    "callback",
    "tracked",
    "received",
    "headers-down",
    "broken",
    "broken-host",
    "busy",
    "busy-read",
    "funded",
    "pin-spend",
    "review-race",
    "named-change",
    "abort-unproven",
    "tracker-fault",
    "trusted",
    "stranger",
    "pages",
    "shutdown",
    "spending",
    "internalize",
    "internalize-held",
    "internalize-untaken",
    "internalize-beside",
    "received-rule",
    "received-default",
    "not-spendable",
    "failed-creator",
    "refusal-held",
    "broken-holds",
    "one-offered",
    "one-offered-proof-gone",
    "payment-fails",
    "failed-here",
];

/// A world's name is one of [`WORLDS`]; any other is a panic naming it.
pub(crate) fn known_world(name: &str) {
    assert!(
        WORLDS.contains(&name),
        "unknown world `{name}`: the worlds are {}",
        WORLDS.join(", ")
    );
}
