//! `respend` is refused (`refused.rs`), and the replacements an older
//! version left do not stop the wallet: one that was never sent is ended by
//! the pass (`old_rows.rs`), one that was posted still settles on its own
//! proof alone (`lost_bound.rs`). Real SQLite, throwaway keys and the #66
//! mock chain and status sources: no live wallet, external HTTP or real
//! coin.

#[path = "../../src/test_support/file_store.rs"]
mod file_store;
mod lost_bound;
mod old_rows;
mod refused;
mod world;

#[path = "../../src/test_support/always_interested.rs"]
mod always_interested;
#[path = "../../src/test_support/chain_tracker.rs"]
mod chain_tracker;

/// The sweep's absence threshold: `BROADCAST_ABSENCE_MINUTES`' default.
const ABSENCE: i64 = bsv_wallet_cli::broadcast_reconcile::DEFAULT_ABSENCE_MINUTES;
