//! The wallet library's monitor as this host starts it, for `daemon`,
//! `serve-fleet --daemon` and `tick` alike: which of the library's passes
//! run, and its pace for offering a payment again.
//!
//! Four passes are off. `unfail`, `purge`, `review_status` and
//! `fail_abandoned` can each still end a payment, or free a coin it spends,
//! while the payment may yet be mined. Each comes back on with the library
//! commit that makes it safe (#746).
//!
//! `send_waiting` stays on, and a received payment nobody takes is never
//! ended by the count of its offers: with `unfail` off nothing would bring it
//! back were it mined later (bsv-wallet-toolbox-rs #1008).

use bsv_wallet_toolbox::monitor::TaskConfig;
use bsv_wallet_toolbox::services::cadence::OfferPace;
use bsv_wallet_toolbox::{Monitor, MonitorOptions, Result, Services, StorageSqlx};
use std::sync::Arc;

/// The library's default waits, and a count of offers never reached.
fn offer_pace() -> OfferPace {
    OfferPace {
        received_offers: u32::MAX,
        ..OfferPace::default()
    }
}

/// `options` with the four passes off.
fn with_passes_off(mut options: MonitorOptions) -> MonitorOptions {
    let tasks = &mut options.tasks;
    for task in [
        &mut tasks.unfail,
        &mut tasks.purge,
        &mut tasks.review_status,
        &mut tasks.fail_abandoned,
    ] {
        *task = TaskConfig::disabled();
    }
    options
}

/// The monitor over `storage`, not started.
pub fn monitor(
    storage: Arc<StorageSqlx>,
    services: Arc<Services>,
    options: MonitorOptions,
) -> Result<Monitor<StorageSqlx, Services>> {
    Monitor::with_offer_pace(storage, services, with_passes_off(options), offer_pace())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_four_passes_are_off_and_every_other_is_as_the_library_sets_it() {
        let ours = with_passes_off(MonitorOptions::default()).tasks;
        assert!(!ours.unfail.enabled);
        assert!(!ours.purge.enabled);
        assert!(!ours.review_status.enabled);
        assert!(!ours.fail_abandoned.enabled);

        // The four put back, nothing else differs: `send_waiting` is on.
        let library = MonitorOptions::default().tasks;
        let mut back = ours;
        back.unfail = library.unfail.clone();
        back.purge = library.purge.clone();
        back.review_status = library.review_status.clone();
        back.fail_abandoned = library.fail_abandoned.clone();
        assert_eq!(format!("{back:?}"), format!("{library:?}"));
        assert!(back.send_waiting.enabled);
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

    /// Each command that runs a monitor takes it from here.
    #[test]
    fn no_command_builds_a_monitor_of_its_own() {
        for (file, source) in [
            (
                "daemon_tenant.rs",
                include_str!("commands/daemon_tenant.rs"),
            ),
            ("tick.rs", include_str!("commands/tick.rs")),
        ] {
            assert_eq!(
                source.matches("monitor_host::monitor(").count(),
                1,
                "{file}"
            );
            for own in ["Monitor::new(", "Monitor::with_"] {
                assert!(!source.contains(own), "{file}: {own}");
            }
        }
    }
}
