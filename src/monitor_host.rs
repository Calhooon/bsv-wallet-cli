//! The wallet library's monitor as this host starts it, for `daemon`,
//! `serve-fleet --daemon` and `tick` alike: which of the library's passes
//! run, and its pace for offering a payment again.
//!
//! Every pass of the library's monitor runs. Two run without the part that
//! could give a coin back while the payment that spends it may yet be mined
//! (#746, the library's #1085):
//!
//! - `unfail` without its re-check of locked inputs. It raises a payment read
//!   as failed that the network holds, opens that payment's own outputs and
//!   asks again for bytes that could not be read.
//! - `review_status` with no give-back. It settles a request that disagrees
//!   with its payment, and ends by the library's rule what is built on an
//!   ended one. A received payment beside another transaction's stored proof
//!   ends only once that proof's root is checked.
//!
//! The coins either leaves locked wait for the re-check under "What this
//! wallet's own timers leave to a person".
//!
//! `purge` runs at the library's own age, 30 days (`PurgeConfig::default`,
//! which its monitor reads and no option of ours sets). It must stay at 2 or
//! more: `unfail` asks about a failed payment once a day at the slowest, by
//! the request the purge would delete.
//!
//! `fail_abandoned` runs: it ends an action that was never signed or sent and
//! frees its coins, and leaves one the library's record says was given to a
//! broadcaster. Every post this wallet makes itself is on that record
//! (`host_post`).
//!
//! `send_waiting` and `check_for_proofs` stay on, and post a waiting payment
//! again at the library's pace, so the tracker's age act posts nothing beside
//! this monitor (`tracker_host::TickOptions::posts_by_age`, #847). A received
//! payment nobody takes is never ended by the count of its offers, until one
//! the library gave up on can be taken again (bsv-wallet-toolbox-rs #1008).
//!
//! # What this wallet's own timers leave to a person
//!
//! With no person asking, this wallet starts nothing of its own that ends a
//! payment or frees a coin (#746): the payment may yet be mined, and its coin
//! would be spent twice. Its timers (the served pass, the holds' close step
//! alone with the pass off, the daemon's 300 s ticker, the relay's poll) ask,
//! announce again, hand over proofs, and hold. Off on them, each with what
//! still does it and what brings it back:
//!
//! - `cleanup_abandoned::reconcile`: `cleanup-abandoned --execute`. Back with
//!   the pull request that hands it to the wallet library.
//! - The library's `recheck_locked_inputs`: `reconcile-broadcasts --execute`.
//!   Back with bsv-wallet-toolbox-rs #989.
//! - The library's `retire_poisoned_chain_from`: the same command, and
//!   `cleanup-abandoned --execute`. Back with the library's change after #989.
//! - The end of an older version's unsent `respend`: the library's
//!   `fail_abandoned`, five minutes old; its coins stay with the payment it
//!   replaces.
//! - The spend guard's release: the next spend (`spend_guard::run`).
//! - The end of a hold on a competitor's proof: `tracker-tick`, a spending
//!   command or `release-held`.
//!
//! One call stays that no person makes at that moment: after a served
//! `createAction` whose every broadcaster refused, the follow-up asks the
//! library to retire that payment, and the library decides
//! (`server::broadcast_follow_up`).

use bsv_wallet_toolbox::monitor::TaskConfig;
use bsv_wallet_toolbox::services::cadence::OfferPace;
use bsv_wallet_toolbox::{Monitor, MonitorOptions, Result, StorageSqlx, WalletServices};
use std::sync::Arc;

/// What `bsv-wallet config` says beside a setting of a timer that does less
/// than its name while the list above stands, and beside `SPEND_DEPTH`, which
/// the wallet library does not read.
#[must_use]
pub fn setting_note(name: &str) -> Option<&'static str> {
    Some(match name {
        "BROADCAST_RECONCILE" => {
            "the served pass asks for proofs, announces again and holds; it ends no payment and \
             frees no coin (`bsv-wallet reconcile-broadcasts --execute` does); under `serve` it \
             also starts the tasks that store the proofs, and with it off none is stored"
        }
        "BROADCAST_ABSENCE_MINUTES" => {
            "read by `reconcile-broadcasts`, `cleanup-abandoned` and `release-held` alone; no \
             timer retires on an absence"
        }
        "RECONCILE_ABANDONED" => {
            "no effect in this version: an action never signed or sent is ended by the wallet \
             library's own pass and its coins come free; an abandoned payment that was sent waits \
             for `bsv-wallet cleanup-abandoned --execute`"
        }
        "SPEND_DEPTH" => {
            "read by the spend gate and this wallet's own holds; the wallet library does not \
             read it yet: the depth at which a competitor's proof ends a payment is one block on \
             this line, whatever this says (bsv-wallet-toolbox-rs issue 1083)"
        }
        "RECONCILE_ABANDONED_MIN_AGE_SECS" => "no effect in this version: see RECONCILE_ABANDONED",
        _ => return None,
    })
}

/// What the library's monitor does in this process that this wallet's own pass
/// then leaves to it. Nothing under `tracker-tick`, which runs none; under
/// `serve` what the tasks the pass starts itself do ([`Beside::served`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Beside {
    /// It follows a `stale` word up at the broadcasters: its reorg and review
    /// tasks each do, right after they demote a proof.
    pub follows_stale: bool,
    /// It posts a waiting payment again: `send_waiting` one no broadcaster has
    /// taken, `check_for_proofs` one that was taken and is forgotten. Neither
    /// does the other's, so it takes both.
    pub posts: bool,
}

impl Beside {
    /// What a monitor started with `options` does.
    #[must_use]
    pub fn of(options: &MonitorOptions) -> Self {
        let tasks = &options.tasks;
        Self {
            follows_stale: tasks.reorg.enabled || tasks.review_proven_txs.enabled,
            posts: tasks.send_waiting.enabled && tasks.check_for_proofs.enabled,
        }
    }

    /// What the library's tasks the served pass starts do
    /// ([`crate::served_tasks`]): its header, reorg, review and proof tasks,
    /// and not its send pass. A waiting payment is then this wallet's to post
    /// by its age, and the proof pass offers again one that was taken and is
    /// forgotten: an aged payment always has one that posts it.
    #[must_use]
    pub fn served() -> Self {
        let mut options = MonitorOptions::default();
        options.tasks.send_waiting = TaskConfig::disabled();
        Self::of(&options)
    }
}

/// The library's default waits, and a count of offers never reached.
fn offer_pace() -> OfferPace {
    OfferPace {
        received_offers: u32::MAX,
        ..OfferPace::default()
    }
}

/// The monitor over `storage`, not started: `options` as they are, and the
/// two passes that could give a coin back run without that part.
pub fn monitor<V: WalletServices + 'static>(
    storage: Arc<StorageSqlx>,
    services: Arc<V>,
    options: MonitorOptions,
) -> Result<Monitor<StorageSqlx, V>> {
    let monitor = Monitor::with_offer_pace(storage, services, options, offer_pace())?;
    Ok(monitor
        .unfail_without_recheck()
        .review_status_without_give_back())
}

#[cfg(test)]
mod passes_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use bsv_wallet_toolbox::monitor::tasks::PurgeConfig;

    /// No pass is off, and the purge's age is one `unfail` can live with.
    #[test]
    fn every_pass_is_on_and_the_purges_age_is_two_days_or_more() {
        let tasks = MonitorOptions::default().tasks;
        assert!(tasks.unfail.enabled);
        assert!(tasks.purge.enabled);
        assert!(tasks.review_status.enabled);
        assert!(tasks.fail_abandoned.enabled);
        assert!(tasks.send_waiting.enabled);
        let own = code(include_str!("monitor_host.rs"));
        let built = &own[own.find("pub fn monitor<").unwrap()..];
        assert!(!built.contains("disabled()"), "{built}");
        assert!(PurgeConfig::default().max_age_days >= 2);
    }

    /// Each fact is read from the tasks that make it so, and from no other.
    #[test]
    fn what_the_monitor_does_is_read_from_the_tasks_that_do_it() {
        let of = |turn_off: fn(&mut MonitorOptions)| {
            let mut options = MonitorOptions::default();
            turn_off(&mut options);
            let beside = Beside::of(&options);
            (beside.follows_stale, beside.posts)
        };
        assert_eq!(of(|_| ()), (true, true));
        assert_eq!(of(|o| o.tasks.send_waiting.enabled = false), (true, false));
        let no_proofs = of(|o| o.tasks.check_for_proofs.enabled = false);
        assert_eq!(no_proofs, (true, false));
        assert_eq!(of(|o| o.tasks.reorg.enabled = false), (true, true));
        let no_demotion = of(|o| {
            o.tasks.reorg.enabled = false;
            o.tasks.review_proven_txs.enabled = false;
        });
        assert_eq!(no_demotion, (false, true));
        // Under `serve` no send pass runs: the wallet's age act posts.
        let served = Beside::served();
        assert_eq!((served.follows_stale, served.posts), (true, false));
        assert_eq!((false, false), {
            let none = Beside::default();
            (none.follows_stale, none.posts)
        });
    }

    #[test]
    fn a_received_payment_is_never_ended_by_a_count_of_offers() {
        let library = OfferPace::default();
        assert_eq!(
            offer_pace(),
            OfferPace {
                threshold: library.threshold,
                cap: library.cap,
                received_offers: u32::MAX,
            }
        );
    }

    /// The code of `source`: its comment lines and its unit tests left out.
    fn code(source: &str) -> String {
        let source = source.split("\n#[cfg(test)]\nmod ").next().unwrap();
        let lines = source.lines();
        lines
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Every `.rs` file under `dir`.
    fn sources(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.push(path);
            }
        }
    }

    /// The one monitor `src/` builds is this module's, giving no coin back. A
    /// unit test's own (`spend_gate/tests.rs`) starts nothing of a person's.
    #[test]
    fn no_command_builds_a_monitor_of_its_own() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        let mut built = Vec::new();
        for file in files {
            let code = code(&std::fs::read_to_string(&file).unwrap());
            assert!(!code.contains("Monitor as "), "{}", file.display());
            for (at, _) in code.match_indices("Monitor::") {
                let before = code[..at].chars().next_back();
                if !before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    let name = file.strip_prefix(&root).unwrap();
                    built.push(name.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        built.sort();
        assert_eq!(built, ["monitor_host.rs", "spend_gate/tests.rs"]);
        let own = code(include_str!("monitor_host.rs"));
        let call = own.split("Monitor::").nth(1).unwrap();
        assert!(call.starts_with("with_offer_pace(storage, services, options, offer_pace())"));
        assert!(call.contains(".unfail_without_recheck()"));
        assert!(call.contains(".review_status_without_give_back()"));
    }

    /// No timer names a call the module's list leaves to a person.
    #[test]
    fn no_timed_road_names_a_call_that_ends_or_frees() {
        let host = include_str!("broadcast_reconcile.rs");
        let from = host
            .find("/// What one pass of the served loop did.")
            .unwrap();
        let to = host.find("/// What a probe report means").unwrap();
        for (road, source) in [
            ("the served loop", &host[from..to]),
            ("daemon", include_str!("commands/daemon_tenant.rs")),
            ("serve", include_str!("commands/serve.rs")),
            ("serve-fleet", include_str!("commands/serve_fleet.rs")),
            ("respend", include_str!("respend.rs")),
        ] {
            let code = code(source);
            for call in [
                "cleanup_abandoned",
                "recheck_locked_inputs",
                "retire_",
                "run_pass(",
                "abort_action",
                "spend_guard::run",
                "close_ended",
                "close_before_spend",
                "RunBy::Person",
            ] {
                assert!(!code.contains(call), "{road} names `{call}`");
            }
        }
    }
}
