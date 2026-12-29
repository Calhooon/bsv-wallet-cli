//! The configuration's reading of each setting: the defaults, the switches'
//! words, the refusals, the redaction and the sources.

use super::*;

pub(super) fn config(pairs: &[(&str, &str)]) -> Config {
    Config::from_pairs(pairs).unwrap()
}

/// The knob `name`'s row: its value as the table shows it, and its source.
pub(super) fn row(c: &Config, name: &str) -> (String, Source) {
    let k = c.knobs().into_iter().find(|k| k.name == name).unwrap();
    (k.value.to_string(), k.source)
}

pub(super) fn refusal(pairs: &[(&str, &str)]) -> ConfigError {
    let mut refused = Config::from_pairs(pairs).unwrap_err().errors.0;
    assert_eq!(refused.len(), 1, "{refused:?}");
    refused.remove(0)
}

#[test]
fn an_empty_environment_is_every_default_of_the_wallet_settings() {
    let c = Config::default();
    assert_eq!(c.wallet.db, "wallet.db");
    assert_eq!(c.chain(), Chain::Main);
    assert_eq!(c.wallet.port, 3322);
    assert!(c.wallet.root_key.is_none());
    assert!(c.services.chaintracks_url.is_none());
    assert!(
        c.services.header_service().is_err(),
        "no default header service"
    );
    assert!(
        c.services.arcade(),
        "Arcade is the default broadcaster (#300)"
    );
    assert_eq!(c.services.arc_mode, ArcMode::Arcade);
    assert_eq!(c.host.spend_depth, 1);
    assert!(c.host.spend_own_change);
    assert_eq!(c.host.tracker_age_secs, 600);
    assert_eq!(c.host.tracker_max_asks, 20);
}

#[test]
fn an_empty_environment_is_every_default_of_the_served_settings() {
    let c = Config::default();
    assert!(c.reconcile.enabled);
    assert_eq!(c.reconcile.interval_secs, 60);
    assert_eq!(c.reconcile.absence_minutes, 30);
    assert!(!c.verify.skip);
    assert_eq!(c.verify.attempts, 14);
    assert_eq!(c.verify.delay_ms, 2500);
    assert_eq!(c.server.bind_addr, IpAddr::from([127, 0, 0, 1]));
    assert!(c.server.auth_token.is_none());
    assert_eq!(c.daemon.check_proofs_interval_secs, None);
    assert_eq!(c.daemon.min_utxos, 3);
    assert!(c.daemon.reconcile_abandoned);
    assert_eq!(c.daemon.reconcile_abandoned_min_age_secs, 3600);
    assert_eq!(c.daemon.relay_url, None);
    assert_eq!(c.daemon.relay_poll_secs, 10);
}

#[test]
fn a_relay_poll_of_zero_seconds_is_refused_naming_the_floor() {
    // tokio::time::interval panics on a zero period (#170).
    let e = refusal(&[("RELAY_POLL_SECS", "0")]);
    assert_eq!(e.variable, "RELAY_POLL_SECS");
    assert_eq!(
        e.to_string(),
        "RELAY_POLL_SECS is \"0\", which is not a number of seconds, at least 1: \
         set it so, or unset it for the default"
    );
    let refused = Config::from_pairs(&[("RELAY_POLL_SECS", "0")]).unwrap_err();
    assert_eq!(refused.config.daemon.relay_poll_secs, 10);
    assert_eq!(
        config(&[("RELAY_POLL_SECS", "1")]).daemon.relay_poll_secs,
        1
    );
    assert_eq!(
        config(&[("RELAY_POLL_SECS", " 30 ")])
            .daemon
            .relay_poll_secs,
        30
    );
    assert_eq!(config(&[]).daemon.relay_poll_secs, 10);
    assert_eq!(
        config(&[("RELAY_POLL_SECS", "")]).daemon.relay_poll_secs,
        10
    );
    let e = refusal(&[("RELAY_POLL_SECS", "soon")]);
    assert!(e.to_string().contains("at least 1"), "{e}");
}

#[test]
fn a_malformed_value_is_refused_naming_the_variable_and_the_shape() {
    for (name, value, shape) in [
        ("SPEND_DEPTH", "two", "a block depth"),
        ("TRACKER_AGE_SECS", "-1", "a number of seconds"),
        ("MIN_UTXOS", "3.5", "a whole number"),
        ("BIND_ADDR", "localhost", "an IP address"),
        ("CHAINTRACKS_URL", "headers.example", "an http or https URL"),
        ("ARC_URL", "ftp://arc.example", "an http or https URL"),
        ("WOC_BASE", "not a url", "an http or https URL"),
        ("BANANABLOCKS_BASE", "nope", "an http or https URL"),
        ("RELAY_URL", "relay", "an http or https URL"),
        (
            "BSV_WALLET_BROADCAST_VERIFY_DELAY_MS",
            "soon",
            "milliseconds",
        ),
    ] {
        let e = refusal(&[(name, value)]);
        assert_eq!(e.variable, name);
        let text = e.to_string();
        assert!(text.starts_with(name), "{text}");
        assert!(text.contains(value), "{text}");
        assert!(text.contains(shape), "{text}");
    }
}

#[test]
fn every_malformed_value_is_refused_together() {
    let refused = Config::from_pairs(&[
        ("MIN_UTXOS", "x"),
        ("SPEND_DEPTH", "two"),
        ("RELAY_URL", "relay"),
        ("WOC_BASE", "nope"),
        ("BIND_ADDR", "localhost"),
        ("TRACKER_MAX_ASKS", "7"),
    ])
    .unwrap_err();
    let names: Vec<_> = refused.errors.0.iter().map(|e| e.variable).collect();
    assert_eq!(
        names,
        [
            "WOC_BASE",
            "SPEND_DEPTH",
            "BIND_ADDR",
            "MIN_UTXOS",
            "RELAY_URL"
        ]
    );
    let text = refused.to_string();
    assert_eq!(text.lines().count(), 5, "{text}");
    for name in names {
        assert!(text.lines().any(|l| l.starts_with(name)), "{text}");
    }
    // The configuration beside the refusal: each refused setting at its
    // default, the rest as set, and the refused rows marked.
    let c = &refused.config;
    assert_eq!(c.refused(), refused.errors.0.as_slice());
    assert_eq!((c.daemon.min_utxos, c.host.tracker_max_asks), (3, 7));
    let min_utxos = c
        .knobs()
        .into_iter()
        .find(|k| k.name == "MIN_UTXOS")
        .unwrap();
    assert_eq!(
        (min_utxos.value, min_utxos.source, min_utxos.refused),
        (
            Value::Text("x".to_string()),
            Source::Env,
            Some("a whole number".into())
        )
    );
    let asks = c
        .knobs()
        .into_iter()
        .find(|k| k.name == "TRACKER_MAX_ASKS")
        .unwrap();
    assert_eq!(asks.refused, None);
    assert!(Config::default().refused().is_empty());
}

#[test]
fn unset_or_blank_is_the_default_and_numbers_are_trimmed() {
    assert_eq!(config(&[("SPEND_DEPTH", "  ")]).host.spend_depth, 1);
    assert_eq!(config(&[("SPEND_DEPTH", " 3 ")]).host.spend_depth, 3);
    assert_eq!(
        config(&[("SPEND_DEPTH", "0")]).host.spend_depth,
        1,
        "R3's floor"
    );
    assert_eq!(
        config(&[("TRACKER_AGE_SECS", "0")]).host.tracker_age_secs,
        1
    );
    assert_eq!(
        config(&[("BROADCAST_RECONCILE_INTERVAL_SECS", "1")])
            .reconcile
            .interval_secs,
        5
    );
    assert_eq!(
        config(&[("BSV_WALLET_BROADCAST_VERIFY_ATTEMPTS", "0")])
            .verify
            .attempts,
        14
    );
    assert_eq!(
        config(&[("MONITOR_CHECK_PROOFS_INTERVAL_SECS", "0")])
            .daemon
            .check_proofs_interval_secs,
        None
    );
    assert_eq!(
        config(&[("BIND_ADDR", "0.0.0.0")]).server.bind_addr,
        IpAddr::from([0, 0, 0, 0])
    );
}

#[test]
fn each_switch_keeps_its_words() {
    let own_change = |v| config(&[("SPEND_OWN_CHANGE", v)]).host.spend_own_change;
    for off in ["0", "false", "NO", " off "] {
        assert!(!own_change(off), "{off}");
    }
    assert!(own_change("anything"));
    let reconcile = |v| config(&[("BROADCAST_RECONCILE", v)]).reconcile.enabled;
    assert!(!reconcile("0") && !reconcile("FALSE"));
    assert!(reconcile("no") && reconcile(" 0"));
    let skip = |v| {
        config(&[("BSV_WALLET_SKIP_BROADCAST_VERIFY", v)])
            .verify
            .skip
    };
    assert!(skip("1") && skip(" On ") && !skip("2"));
    let break_glass = |v| {
        config(&[("BREAK_GLASS_EXPLORER_HEADERS", v)])
            .services
            .break_glass_explorer_headers
    };
    for on in ["1", "true", "YES", " yes "] {
        assert!(break_glass(on), "{on:?}");
    }
    for off in ["", "0", "false", "no", "on"] {
        assert!(!break_glass(off), "{off:?}");
    }
    assert!(!Config::default().services.break_glass_explorer_headers);
    let mode = |pairs: &[(&str, &str)]| config(pairs).services.arc_mode;
    assert_eq!(mode(&[("ARC_MODE", "Arcade")]), ArcMode::Arcade);
    assert_eq!(mode(&[("ARCADE", " true ")]), ArcMode::Arcade);
    assert_eq!(mode(&[("ARC_MODE", "classic")]), ArcMode::Classic);
    assert_eq!(mode(&[("ARCADE", "0")]), ArcMode::Classic);
    assert_eq!(
        mode(&[("ARC_MODE", ""), ("ARCADE", "no")]),
        ArcMode::Classic
    );
    assert_eq!(
        mode(&[("ARC_MODE", "arcade"), ("ARCADE", "0")]),
        ArcMode::Arcade
    );
}

#[test]
fn the_services_keep_their_empty_meanings() {
    let s = config(&[("BANANABLOCKS_BASE", ""), ("ARC_GORILLAPOOL_URL", " ")]).services;
    assert_eq!(
        s.explorers.bananablocks_base.as_deref(),
        Some(""),
        "empty is off"
    );
    assert_eq!(s.explorers.bases.gorillapool, None, "empty leaves it out");
    let s = config(&[
        ("WOC_API_KEY", "  "),
        ("TAAL_API_KEY", ""),
        ("CALLBACK_TOKEN", ""),
    ])
    .services;
    assert!(
        s.explorers.woc_api_key.is_none() && s.taal_api_key.is_none() && s.callback_token.is_none()
    );
    // An explorer's key is trimmed; blank is no key.
    let s = config(&[("WOC_API_KEY", " k "), ("BITAILS_API_KEY", "\t")]).services;
    assert_eq!(
        s.explorers.woc_api_key.as_ref().map(Secret::expose),
        Some("k")
    );
    assert!(s.explorers.bitails_api_key.is_none());
    let s = config(&[("CHAINTRACKS_URL", " OFF ")]).services;
    assert_eq!(s.chaintracks_url, Some(HeaderService::Off));
    assert_eq!(s.header_service().unwrap(), None);
    for blank in ["", "   "] {
        let s = config(&[("CHAINTRACKS_URL", blank)]).services;
        assert_eq!(s.chaintracks_url, None, "{blank:?}");
        assert!(s.header_service().is_err(), "{blank:?}");
    }
    let s = config(&[("CHAINTRACKS_URL", "https://headers.example ")]).services;
    assert_eq!(
        s.header_service().unwrap().as_deref(),
        Some("https://headers.example")
    );
}

#[test]
fn a_secret_prints_as_set_everywhere() {
    let c = config(&[
        ("ROOT_KEY", "00ff-root"),
        ("AUTH_TOKEN", "tok-auth"),
        ("CALLBACK_TOKEN", "tok-callback"),
        ("TAAL_API_KEY", "key-taal"),
        ("MAIN_TAAL_API_KEY", "key-main-taal"),
        ("WOC_API_KEY", "key-woc"),
        ("BITAILS_API_KEY", "key-bitails"),
    ]);
    let printed = format!("{c:?} {} {:?}", c.log_line(), c.knobs());
    for secret in [
        "00ff-root",
        "tok-auth",
        "tok-callback",
        "key-taal",
        "key-main-taal",
        "key-woc",
        "key-bitails",
    ] {
        assert!(!printed.contains(secret), "{secret} printed");
    }
    assert!(c.log_line().contains("AUTH_TOKEN=<set>"));
    assert_eq!(c.wallet.root_key().unwrap(), "00ff-root");
    assert_eq!(format!("{}", Secret::new("x")), "<set>");
}

#[test]
fn a_url_is_shown_without_its_userinfo_or_query() {
    for (value, shown) in [
        ("https://h.example", "https://h.example"),
        ("https://h.example:8443/a/b", "https://h.example:8443/a/b"),
        ("ftp://u:secretpw@r", "ftp://<set>@r"),
        (
            "https://u@h.example/p?k=v&w=x",
            "https://<set>@h.example/p?<set>",
        ),
        ("http://[::1]:3390/q?token=t", "http://[::1]:3390/q?<set>"),
        ("u:pw@h.example/p#frag", "<set>@h.example/p#<set>"),
        ("off", "off"),
    ] {
        assert_eq!(shown_url(value), shown, "{value}");
    }
}

#[test]
fn an_empty_secret_shows_empty_and_keeps_its_meaning() {
    let c = config(&[
        ("ROOT_KEY", ""),
        ("CALLBACK_TOKEN", ""),
        ("WOC_API_KEY", "  "),
        ("TAAL_API_KEY", "key-taal"),
    ]);
    let of = |name: &str| row(&c, name);
    for name in ["ROOT_KEY", "CALLBACK_TOKEN", "WOC_API_KEY"] {
        assert_eq!(of(name), ("empty".to_string(), Source::Env), "{name}");
    }
    assert_eq!(of("TAAL_API_KEY"), ("<set>".to_string(), Source::Env));
    assert_eq!(of("MAIN_TAAL_API_KEY"), ("-".to_string(), Source::Default));
    // An empty AUTH_TOKEN shows `empty` too, and is refused (#800).
    let refused = Config::from_pairs(&[("AUTH_TOKEN", "")]).unwrap_err();
    assert_eq!(
        row(&refused.config, "AUTH_TOKEN"),
        ("empty".to_string(), Source::Env)
    );
    // The meaning where it is used is unchanged: an empty root key is read
    // as set.
    assert_eq!(c.wallet.root_key().unwrap(), "");
    assert!(c.services.callback_token.is_none());
    // CALLBACK_TOKEN is read as a key: blank is none and shows `empty`,
    // and a token is trimmed.
    let c = config(&[("CALLBACK_TOKEN", "   ")]);
    assert_eq!(
        row(&c, "CALLBACK_TOKEN"),
        ("empty".to_string(), Source::Env)
    );
    assert!(c.services.callback_token.is_none());
    let c = config(&[("CALLBACK_TOKEN", " t ")]);
    assert_eq!(
        c.services.callback_token.as_ref().map(Secret::expose),
        Some("t")
    );
}

/// #800: a token no caller could ever send is refused by name, the refusal
/// saying which kind it is; it is never read as no token, never trimmed, and
/// its characters are never shown. One a caller can send is taken as set
/// (`server::bearer_tests` sends each kind to the served door).
#[test]
fn an_auth_token_no_wallet_could_serve_is_refused_by_name() {
    for (value, shown, which) in [
        ("", "", "it is empty"),
        (" ", "<set>", "it is whitespace only"),
        ("\t \n", "<set>", "it is whitespace only"),
        ("tok-auth ", "<set>", "it ends with whitespace"),
        (" tok-auth ", "<set>", "it ends with whitespace"),
        ("tok-auth\n", "<set>", "it ends with whitespace"),
        ("tok\u{1}auth", "<set>", "it holds a control character"),
        (
            "tok-auth\u{e9}",
            "<set>",
            "it holds a character outside ASCII",
        ),
    ] {
        assert_eq!(
            refusal(&[("AUTH_TOKEN", value)]).to_string(),
            format!(
                "AUTH_TOKEN is \"{shown}\", which is not a bearer token ({which}): \
                 give it a value a caller can send, or remove it for no token"
            ),
            "{value:?}"
        );
    }
    for good in ["tok-auth", "t", " tok-auth", "tok\tauth", "tok auth"] {
        let c = config(&[("AUTH_TOKEN", good)]);
        assert_eq!(c.server.auth_token.as_ref().map(Secret::expose), Some(good));
    }
    assert!(config(&[]).server.auth_token.is_none());
}

#[test]
fn the_rust_log_row_is_the_filter_in_effect() {
    let row = |c: &Config| row(c, "RUST_LOG");
    let default = (DEFAULT_LOG_FILTER.to_string(), Source::Default);
    assert_eq!(row(&Config::default()), default);
    let c = config(&[("RUST_LOG", "bsv_wallet=trace")]);
    assert_eq!(row(&c), ("bsv_wallet=trace".to_string(), Source::Env));
    // A filter that does not parse is the default in effect, as main reads it.
    let c = config(&[("RUST_LOG", "bsv_wallet=[")]);
    assert_eq!(c.wallet.rust_log.as_deref(), Some("bsv_wallet=["));
    assert_eq!(row(&c), default);
    let verbose = Flags {
        verbose: true,
        ..Flags::default()
    };
    let c = Config::from_vars(&verbose, vars(&[("RUST_LOG", "warn")])).unwrap();
    assert_eq!(row(&c), ("debug".to_string(), Source::Flag));
    assert_eq!(c.wallet.log_filter(), row(&c));
}

/// Every environment variable `bsv-wallet` reads, in the knob list's order.
const VARIABLES: &[&str] = &[
    "ROOT_KEY",
    "E2E_RNG_SEED",
    "RUST_LOG",
    "TRUST_SETTINGS",
    "RECEIVED_TAKE",
    "CHAINTRACKS_URL",
    "BREAK_GLASS_EXPLORER_HEADERS",
    "ARC_URL",
    "ARC_MODE",
    "ARCADE",
    "CALLBACK_TOKEN",
    "PUBLIC_CALLBACK_URL",
    "TAAL_API_KEY",
    "MAIN_TAAL_API_KEY",
    "WOC_API_KEY",
    "BITAILS_API_KEY",
    "BANANABLOCKS_BASE",
    "WOC_BASE",
    "BITAILS_BASE",
    "ARC_GORILLAPOOL_URL",
    "SPEND_DEPTH",
    "SPEND_OWN_CHANGE",
    "TRACKER_AGE_SECS",
    "TRACKER_MAX_ASKS",
    "REFUSED_PAYMENT_COINS",
    "BROADCAST_RECONCILE",
    "BROADCAST_RECONCILE_INTERVAL_SECS",
    "BROADCAST_ABSENCE_MINUTES",
    "BSV_WALLET_SKIP_BROADCAST_VERIFY",
    "BSV_WALLET_BROADCAST_VERIFY_ATTEMPTS",
    "BSV_WALLET_BROADCAST_VERIFY_DELAY_MS",
    "BIND_ADDR",
    "AUTH_TOKEN",
    "ALLOWED_ORIGINS",
    "TLS_CERT_PATH",
    "TLS_KEY_PATH",
    "MONITOR_CHECK_PROOFS_INTERVAL_SECS",
    "MIN_UTXOS",
    "RECONCILE_ABANDONED",
    "RECONCILE_ABANDONED_MIN_AGE_SECS",
    "RELAY_URL",
    "RELAY_POLL_SECS",
];

fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

#[test]
fn every_variable_is_a_knob_with_its_source() {
    let flags = Flags {
        port: 4000,
        given: vec!["--port"],
        ..Flags::default()
    };
    let c = Config::from_vars(&flags, vars(&[("MIN_UTXOS", "7"), ("UNRELATED", "x")])).unwrap();
    let knobs = c.knobs();
    let names: Vec<_> = knobs.iter().map(|k| k.name).collect();
    assert_eq!(&names[..3], FLAG_NAMES);
    assert_eq!(&names[3..], VARIABLES);
    let of = |name| knobs.iter().find(|k| k.name == name).unwrap();
    assert_eq!(
        (of("--port").value.to_string().as_str(), of("--port").source),
        ("4000", Source::Flag)
    );
    assert_eq!(of("--db").source, Source::Default);
    assert_eq!(
        (
            of("MIN_UTXOS").value.to_string().as_str(),
            of("MIN_UTXOS").source
        ),
        ("7", Source::Env)
    );
    assert_eq!(of("RELAY_POLL_SECS").source, Source::Default);
    assert_eq!(c.raw("MIN_UTXOS"), Some("7"));
    let line = c.log_line();
    let words = line.split(' ').filter(|w| w.contains('='));
    assert_eq!(words.count(), knobs.len());
    assert!(line.contains(" ARC_MODE=\"arcade (default)\" "), "{line}");
    assert!(
        !format!("{c:?}").contains("UNRELATED"),
        "the snapshot's names stay out of Debug"
    );
}

#[test]
fn a_missing_root_key_is_the_refusal_it_always_was() {
    let e = Config::default().wallet.root_key().unwrap_err();
    assert_eq!(
        e.to_string(),
        "ROOT_KEY not set. Run `bsv-wallet init` first."
    );
    assert_eq!(
        format!("{e:#}"),
        "ROOT_KEY not set. Run `bsv-wallet init` first.: environment variable not found"
    );
}

#[test]
fn the_relay_reads_its_own_settings() {
    let r = RelaySettings::from_vars([]).unwrap();
    assert_eq!((r.db.as_str(), r.port), ("relay.db", 3390));
    assert_eq!(r.bind_addr, IpAddr::from([0, 0, 0, 0]));
    assert!(r.admin_token.is_none() && !r.require_register);
    let r = RelaySettings::from_vars(vars(&[
        ("RELAY_ADMIN_TOKEN", "admin-token-0123"),
        ("RELAY_REQUIRE_REGISTER", "TRUE"),
    ]))
    .unwrap();
    assert_eq!(
        r.admin_token.map(|t| t.expose().to_string()).as_deref(),
        Some("admin-token-0123")
    );
    assert!(r.require_register);
    let e = RelaySettings::from_vars(vars(&[("RELAY_PORT", "99999")])).unwrap_err();
    assert_eq!(e.0[0].variable, "RELAY_PORT");
    let e = RelaySettings::from_vars(vars(&[("RELAY_PORT", "x"), ("BIND_ADDR", "y")])).unwrap_err();
    let names: Vec<_> = e.0.iter().map(|e| e.variable).collect();
    assert_eq!(names, ["RELAY_PORT", "BIND_ADDR"]);
}

/// A configured `CALLBACK_TOKEN` no relay would register is read as set,
/// refuses nothing, and is said once at warn, by the variable's name and
/// never its value, by a wallet that names a relay or a public webhook and
/// by no other. One of a relay's shape, and none at all, say nothing.
#[test]
fn a_callback_token_no_relay_registers_is_said_at_warn_and_kept() {
    let said_with = |token: &str, more: &[(&str, &str)]| {
        let (markers, _capture) = crate::test_support::Markers::capture();
        let set = [&[("CALLBACK_TOKEN", token)], more].concat();
        let config = config(&set);
        let kept = config.services.callback_token.as_ref().map(Secret::expose);
        assert_eq!(kept, Some(token.trim()).filter(|t| !t.is_empty()));
        config.warn_of_callback_token();
        markers.all()
    };
    let relay = [("RELAY_URL", "http://relay.example")];
    let webhook = [("PUBLIC_CALLBACK_URL", "https://hook.example/arc-callback")];
    let said = |token: &str| said_with(token, &relay);
    assert_eq!(said_with("short-token-015", &webhook).len(), 1);
    for none in [&[][..], &[("RELAY_URL", ""), ("PUBLIC_CALLBACK_URL", " ")]] {
        let lines = said_with("short-token-015", none);
        assert!(lines.is_empty(), "{lines:?}");
    }
    let lines = said(" short-token-015 ");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].level, Some(tracing::Level::WARN));
    let message = lines[0].message.as_deref().unwrap();
    assert!(
        message.starts_with("CALLBACK_TOKEN: token too short (min 16 chars): a relay"),
        "{message}"
    );
    assert!(!format!("{lines:?}").contains("short-token-015"));
    for quiet in ["token-of-16-char", "", "  "] {
        assert!(said(quiet).is_empty(), "{quiet:?}");
    }
}

/// A `RELAY_ADMIN_TOKEN` under 16 characters is refused at the relay's
/// start by name, its value never shown; one of 16 is read, and an empty
/// one leaves `/register` closed, as before.
#[test]
fn a_relay_admin_token_under_16_characters_is_refused_by_name() {
    let e =
        RelaySettings::from_vars(vars(&[("RELAY_ADMIN_TOKEN", "admin-token-015")])).unwrap_err();
    assert_eq!(e.0.len(), 1, "{e:?}");
    assert_eq!(e.0[0].variable, "RELAY_ADMIN_TOKEN");
    assert!(!e.to_string().contains("admin-token-015"), "{e}");
    assert!(e.to_string().contains("at least 16 characters"), "{e}");
    let r = RelaySettings::from_vars(vars(&[("RELAY_ADMIN_TOKEN", "admin-token-0016")])).unwrap();
    assert_eq!(
        r.admin_token.as_ref().map(Secret::expose),
        Some("admin-token-0016")
    );
    let r = RelaySettings::from_vars(vars(&[("RELAY_ADMIN_TOKEN", "")])).unwrap();
    assert!(r.admin_token.is_none());
}

/// The relay's bounds are read once with its other settings: each its
/// default when unset or blank, each read when set, and each refused by
/// name when it is not a number in its range (`RELAY_ROW_MAX_AGE_SECS=0`
/// among them).
#[test]
fn the_relay_reads_its_bounds_and_refuses_a_malformed_one_by_name() {
    // The bounds as numbers, in the order of `names`; a time in seconds.
    let read = |pairs: &[(&str, &str)]| {
        let l = RelaySettings::from_vars(vars(pairs)).unwrap().limits;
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
    assert_eq!(read(&[]), defaults);
    let blank: Vec<_> = names.iter().map(|name| (*name, " ")).collect();
    assert_eq!(read(&blank), defaults);
    assert_eq!(
        RelaySettings::from_vars([]).unwrap().limits,
        crate::relay::RelayLimits::default()
    );

    let values = ["2", "3", "4", "5", "6", "7", "8", "9", "10"];
    let set: Vec<_> = names.iter().copied().zip(values).collect();
    assert_eq!(read(&set), ([2, 3, 4], 5, [6, 7], [8, 9, 10]));

    for name in &names {
        for value in ["0", "-1", "many", "1.5"] {
            let e = RelaySettings::from_vars(vars(&[(name, value)])).unwrap_err();
            let refused: Vec<_> = e.0.iter().map(|e| e.variable).collect();
            assert_eq!(refused, [*name], "{name}={value}");
        }
    }
    let e = RelaySettings::from_vars(vars(&[("RELAY_ROW_MAX_AGE_SECS", "0")])).unwrap_err();
    assert_eq!(
        e.0[0].to_string(),
        "RELAY_ROW_MAX_AGE_SECS is \"0\", which is not a number of seconds, at least 1: \
         set it so, or unset it for the default"
    );
}

/// The knobs as `bsv-wallet config --json` prints them, parsed back.
fn json_rows(c: &Config) -> Vec<serde_json::Value> {
    serde_json::from_str(&serde_json::to_string(&c.knobs()).unwrap()).unwrap()
}

fn json_row(rows: &[serde_json::Value], name: &str) -> serde_json::Value {
    rows.iter()
        .find(|r| r["name"] == name)
        .unwrap_or_else(|| panic!("no {name}"))
        .clone()
}

/// The exit test of #172: `--json` parses, no value is `null`, a switch is
/// a boolean, every other value a string, and `BananaBlocks`' base is the
/// one in effect.
#[test]
fn the_json_carries_null_for_no_value_and_booleans_for_switches() {
    let rows = json_rows(&Config::default());
    assert_eq!(rows.len(), Config::default().knobs().len());
    for row in &rows {
        let mut keys: Vec<_> = row.as_object().unwrap().keys().cloned().collect();
        // A timer's setting says what it leaves to a person, SPEND_DEPTH that
        // the wallet library does not read it, and no other row says anything.
        let note = crate::monitor_host::setting_note(row["name"].as_str().unwrap());
        assert_eq!(row.get("note").and_then(|n| n.as_str()), note, "{row}");
        keys.retain(|key| key != "note");
        assert_eq!(keys, ["name", "source", "value"], "{row}");
    }
    let noted = rows.iter().filter(|row| row.get("note").is_some());
    let names: Vec<_> = noted.map(|row| row["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "SPEND_DEPTH",
            "BROADCAST_RECONCILE",
            "BROADCAST_ABSENCE_MINUTES",
            "RECONCILE_ABANDONED",
            "RECONCILE_ABANDONED_MIN_AGE_SECS",
        ]
    );
    for name in [
        "ROOT_KEY",
        "CHAINTRACKS_URL",
        "ARCADE",
        "PUBLIC_CALLBACK_URL",
        "TLS_CERT_PATH",
        "MONITOR_CHECK_PROOFS_INTERVAL_SECS",
        "RELAY_URL",
    ] {
        assert_eq!(
            json_row(&rows, name)["value"],
            serde_json::Value::Null,
            "{name}"
        );
    }
    for (name, on) in [
        ("--testnet", false),
        ("BREAK_GLASS_EXPLORER_HEADERS", false),
        ("SPEND_OWN_CHANGE", true),
        ("BROADCAST_RECONCILE", true),
        ("BSV_WALLET_SKIP_BROADCAST_VERIFY", false),
        ("RECONCILE_ABANDONED", true),
    ] {
        assert_eq!(json_row(&rows, name)["value"], on, "{name}");
    }
    assert_eq!(json_row(&rows, "MIN_UTXOS")["value"], "3");
    assert_eq!(json_row(&rows, "MIN_UTXOS")["source"], "default");
    assert_eq!(
        json_row(&rows, "BANANABLOCKS_BASE")["value"],
        "https://bananablocks.com/api/v1"
    );
}

/// A variable set to nothing is `null` with its source `env`; a set secret
/// is `<set>`; a refused value is the string as set, marked.
#[test]
fn the_json_of_set_empty_and_refused_values() {
    let rows = json_rows(&config(&[
        ("BANANABLOCKS_BASE", ""),
        ("ARC_GORILLAPOOL_URL", ""),
        ("TAAL_API_KEY", "key-taal"),
        ("ARCADE", "yes"),
    ]));
    // An empty AUTH_TOKEN is null from `env` too, and marked refused (#800).
    let refused = Config::from_pairs(&[("AUTH_TOKEN", "")]).unwrap_err();
    let token = json_row(&json_rows(&refused.config), "AUTH_TOKEN");
    assert_eq!(token["value"], serde_json::Value::Null);
    assert_eq!(token["source"], "env");
    assert_eq!(token["refused"], "a bearer token (it is empty)");
    for name in ["BANANABLOCKS_BASE", "ARC_GORILLAPOOL_URL"] {
        assert_eq!(
            json_row(&rows, name)["value"],
            serde_json::Value::Null,
            "{name}"
        );
        assert_eq!(json_row(&rows, name)["source"], "env", "{name}");
    }
    assert_eq!(json_row(&rows, "TAAL_API_KEY")["value"], "<set>");
    assert_eq!(json_row(&rows, "ARCADE")["value"], "yes");
    // A blank ARCADE is no value; CHAINTRACKS_URL=off is a value (the
    // header service set off), apart from blank, which is none. A blank
    // ARC_MODE is unset: the mode in effect is the default (#300).
    for blank in ["", "  "] {
        let c = config(&[
            ("ARC_MODE", blank),
            ("ARCADE", blank),
            ("CHAINTRACKS_URL", blank),
        ]);
        let rows = json_rows(&c);
        for name in ["ARCADE", "CHAINTRACKS_URL"] {
            let row = json_row(&rows, name);
            assert_eq!(row["value"], serde_json::Value::Null, "{name}={blank:?}");
            assert_eq!(row["source"], "env", "{name}={blank:?}");
        }
        assert_eq!(row(&c, "ARCADE").0, "empty", "{blank:?}");
        assert_eq!(json_row(&rows, "ARC_MODE")["value"], "arcade (default)");
    }
    let rows = json_rows(&config(&[
        ("ARC_MODE", "classic"),
        ("CHAINTRACKS_URL", "off"),
    ]));
    assert_eq!(json_row(&rows, "ARC_MODE")["value"], "classic");
    assert_eq!(json_row(&rows, "CHAINTRACKS_URL")["value"], "off");
    assert_eq!(json_row(&rows, "CHAINTRACKS_URL")["source"], "env");
    let refused = Config::from_pairs(&[("MIN_UTXOS", "x")]).unwrap_err();
    let row = json_row(&json_rows(&refused.config), "MIN_UTXOS");
    assert_eq!(row["value"], "x");
    assert_eq!(row["refused"], "a whole number");
}

fn testnet(pairs: &[(&str, &str)]) -> Config {
    let flags = Flags {
        testnet: true,
        given: vec!["--testnet"],
        ..Flags::default()
    };
    Config::from_vars(&flags, vars(pairs)).unwrap()
}

/// `--testnet`: the test chain's bases, `GorillaPool` left out as the
/// toolbox's testnet options leave it, `BananaBlocks` at its test base.
#[test]
fn the_testnet_defaults_are_the_test_bases_with_gorillapool_off() {
    let c = testnet(&[]);
    assert_eq!(c.chain(), Chain::Test);
    let bases = &c.services.explorers.bases;
    let (test, main) = (
        crate::services_env::ExplorerBases::defaults(Chain::Test),
        crate::services_env::ExplorerBases::defaults(Chain::Main),
    );
    assert_eq!(*bases, test);
    assert!(bases.woc.ends_with("/bsv/test"), "{}", bases.woc);
    assert!(
        bases.bitails.starts_with("https://test-"),
        "{}",
        bases.bitails
    );
    assert_ne!((&bases.woc, &bases.bitails), (&main.woc, &main.bitails));
    assert_eq!(bases.gorillapool, None);
    let row = |name: &str| row(&c, name);
    assert_eq!(row("--testnet"), ("on".to_string(), Source::Flag));
    assert_eq!(
        row("ARC_GORILLAPOOL_URL"),
        ("off".to_string(), Source::Default)
    );
    assert_eq!(
        row("BANANABLOCKS_BASE"),
        (
            "https://test.bananablocks.com/api/v1".to_string(),
            Source::Default
        )
    );
    // Arcade has no testnet default (#300): refused where services are
    // built; classic is the chain's TAAL testnet ARC.
    assert_eq!(row("ARC_URL"), ("unset".to_string(), Source::Default));
    assert_eq!(
        super::tests::row(&testnet(&[("ARC_MODE", "classic")]), "ARC_URL"),
        ("https://arc-test.taal.com".to_string(), Source::Default)
    );
    // A URL still moves GorillaPool on the test chain.
    let c = testnet(&[("ARC_GORILLAPOOL_URL", "https://gp.example/")]);
    assert_eq!(
        c.services.explorers.bases.gorillapool.as_deref(),
        Some("https://gp.example")
    );
}

/// `RECONCILE_ABANDONED`: `0` or `false` (any case) turn it off, untrimmed;
/// any other word, or unset, leaves it on.
#[test]
fn reconcile_abandoned_is_off_only_for_zero_or_false() {
    let on = |v| {
        config(&[("RECONCILE_ABANDONED", v)])
            .daemon
            .reconcile_abandoned
    };
    for off in ["0", "false", "FALSE", "False"] {
        assert!(!on(off), "{off:?}");
    }
    for still_on in ["1", "true", "no", "off", " 0", "false ", ""] {
        assert!(on(still_on), "{still_on:?}");
    }
    assert!(Config::default().daemon.reconcile_abandoned);
}

/// A URL setting that is set, not blank and not an http or https URL with a
/// host is refused naming the variable; the setting reads as its default.
#[test]
fn the_callback_bitails_and_gorillapool_urls_are_refused_when_malformed() {
    for name in ["PUBLIC_CALLBACK_URL", "BITAILS_BASE", "ARC_GORILLAPOOL_URL"] {
        for value in [
            "not a url",
            "ftp://host.example",
            "https://",
            "host.example/path",
        ] {
            let e = refusal(&[(name, value)]);
            assert_eq!(
                (e.variable, e.expected.clone()),
                (name, "an http or https URL".into()),
                "{name}={value:?}"
            );
            assert!(e.to_string().starts_with(name), "{e}");
        }
    }
    let refused = Config::from_pairs(&[
        ("PUBLIC_CALLBACK_URL", "nope"),
        ("BITAILS_BASE", "nope"),
        ("ARC_GORILLAPOOL_URL", "nope"),
    ])
    .unwrap_err();
    let s = &refused.config.services;
    assert_eq!(s.public_callback_url, None);
    assert_eq!(
        s.explorers.bases,
        crate::services_env::ExplorerBases::defaults(Chain::Main)
    );
    // Blank is no value, never refused: GorillaPool's empty leaves it out.
    let s = config(&[
        ("PUBLIC_CALLBACK_URL", " "),
        ("BITAILS_BASE", " "),
        ("ARC_GORILLAPOOL_URL", " "),
    ])
    .services;
    assert_eq!(s.public_callback_url, None);
    assert_eq!(
        s.explorers.bases.bitails,
        crate::services_env::ExplorerBases::defaults(Chain::Main).bitails
    );
    assert_eq!(s.explorers.bases.gorillapool, None);
}

/// The bases of the CLI's rungs and `GorillaPool`'s are trimmed of
/// whitespace and of trailing slashes; the knob rows show them so.
/// `BananaBlocks`' base is the toolbox's, trimmed of whitespace only.
#[test]
fn the_bases_are_trimmed_of_trailing_slashes() {
    let c = config(&[
        ("WOC_BASE", " https://woc.example/v1/ "),
        ("BITAILS_BASE", "https://bitails.example//"),
        ("ARC_GORILLAPOOL_URL", " https://gp.example/arc/ "),
        ("BANANABLOCKS_BASE", " https://bb.example/api/ "),
    ]);
    let bases = &c.services.explorers.bases;
    assert_eq!(bases.woc, "https://woc.example/v1");
    assert_eq!(bases.bitails, "https://bitails.example");
    assert_eq!(bases.gorillapool.as_deref(), Some("https://gp.example/arc"));
    let line = c.log_line();
    for shown in [
        "WOC_BASE=https://woc.example/v1 ",
        "BITAILS_BASE=https://bitails.example ",
        "ARC_GORILLAPOOL_URL=https://gp.example/arc ",
        "BANANABLOCKS_BASE=https://bb.example/api/ ",
    ] {
        assert!(line.contains(shown), "{shown} in {line}");
    }
    // The defaults carry no trailing slash on either chain.
    for chain in [Chain::Main, Chain::Test] {
        let d = crate::services_env::ExplorerBases::defaults(chain);
        assert!(!d.woc.ends_with('/') && !d.bitails.ends_with('/'), "{d:?}");
    }
}

/// A value that is no text: Latin-1's `Zq7Xvé`.
#[cfg(unix)]
fn no_text() -> std::ffi::OsString {
    std::os::unix::ffi::OsStringExt::from_vec(b"Zq7Xv\xe9".to_vec())
}

#[cfg(unix)]
#[test]
fn every_variable_that_is_no_text_is_refused_by_name_once() {
    for &name in VARIABLES {
        let raw = Raw::read([(name.into(), no_text())]);
        let e = Config::read(&Flags::default(), raw).checked().unwrap_err();
        assert_eq!(
            e.to_string(),
            format!(
                "{name} is \"<set>\", which is not valid UTF-8 text: set it so, or unset it \
                 for the default"
            )
        );
        assert_eq!(e.errors.0.len(), 1, "{name}");
        let knobs = e.config.knobs();
        let row = knobs.iter().find(|k| k.name == name).unwrap();
        assert_eq!(
            (row.value.to_string().as_str(), row.source),
            ("<set>", Source::Env)
        );
        assert_eq!(row.refused.as_deref(), Some("valid UTF-8 text"));
        assert!(!format!("{e:?}{knobs:?}").contains("Zq7Xv"), "{name}");
    }
    // Another program's variable is none of ours, nor is a name that is no
    // text.
    let raw = Raw::read([("LS_COLORS".into(), no_text()), (no_text(), "x".into())]);
    assert!(Config::read(&Flags::default(), raw).checked().is_ok());
}

#[cfg(unix)]
#[test]
fn the_older_mode_switch_is_refused_whichever_decides() {
    let raw = Raw::read([
        ("ARC_MODE".into(), "arcade".into()),
        ("ARCADE".into(), no_text()),
    ]);
    let e = Config::read(&Flags::default(), raw).checked().unwrap_err();
    assert_eq!(e.errors.0[0].variable, "ARCADE");
}

#[cfg(unix)]
#[test]
fn a_relay_setting_that_is_no_text_is_refused_by_name() {
    for name in [
        "RELAY_DB",
        "RELAY_PORT",
        "BIND_ADDR",
        "RELAY_ADMIN_TOKEN",
        "RELAY_REQUIRE_REGISTER",
        "RUST_LOG",
        "RELAY_MAX_TOKENS",
    ] {
        let e = RelaySettings::read(&Raw::read([(name.into(), no_text())])).unwrap_err();
        assert_eq!(e.0.len(), 1, "{name}");
        assert_eq!((e.0[0].variable, &*e.0[0].value), (name, "<set>"));
    }
}
