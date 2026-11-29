// The doc comments in this file are clap's `--help` text, read in a
// terminal: `<seat-dir>:<port>` is a placeholder there, not an HTML tag.
#![allow(rustdoc::invalid_html_tags)]

use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(name = "bsv-wallet", about = "Self-contained BSV wallet", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,

    /// Use testnet instead of mainnet
    #[arg(long, global = true)]
    pub testnet: bool,

    /// SQLite database path
    #[arg(long, global = true, default_value = "wallet.db")]
    pub db: String,

    /// HTTP server port
    #[arg(long, global = true, default_value_t = 3322)]
    pub port: u16,

    /// Output JSON instead of tables
    #[arg(long, global = true)]
    pub json: bool,

    /// Enable debug logging
    #[arg(short, long, global = true)]
    pub verbose: bool,
}

/// The four kinds a grant row names (#414, the design's W1 (a)).
const KINDS: [&str; 4] = ["protocol", "basket", "certificate", "spending"];

/// A power as `origin-grant` and `origin-revoke` name it: a kind, and the
/// key of one power of it.
#[derive(Args, Debug, Clone)]
pub struct PowerArgs {
    /// The power's kind (a direct grant names one; a pending request names
    /// its own)
    #[arg(long, value_name = "KIND", value_parser = KINDS)]
    pub kind: Option<String>,
    /// The power's key, the canonical text `origins` prints (copy it from
    /// a listing): `[false,2,"todo list","self"]`, `["todo items"]`; a
    /// grant names it but for spending
    #[arg(long, value_name = "KEY", requires = "kind")]
    pub key: Option<String>,
}

impl PowerArgs {
    /// The kind's word and the key, as given.
    #[must_use]
    pub fn named(&self) -> (Option<&str>, Option<&str>) {
        (self.kind.as_deref(), self.key.as_deref())
    }
}

#[derive(Subcommand)]
pub enum Commands {
    /// Generate/import identity, create wallet database
    Init {
        /// Import existing root key (hex)
        #[arg(long)]
        key: Option<String>,
        /// Overwrite existing .env (DESTROYS the existing wallet's key)
        #[arg(long)]
        force: bool,
    },
    /// Show public key and address
    Identity,
    /// Check every stored certificate's signature, without changing any
    Certificates {
        /// Reverify every stored certificate and report checked and failed
        /// counts; exits non-zero when any fails
        #[arg(long, required = true)]
        reverify: bool,
    },
    /// Show spendable balance
    Balance,
    /// Show BRC-29 funding address
    Address,
    /// Send BSV to a P2PKH address. A send to this wallet's own address keeps
    /// its sats: the payment is internalized back, the fee the only cost
    Send {
        /// Destination address; or this wallet's own identity or deposit key
        /// (hex), which pays its own address
        address: String,
        /// Amount in satoshis
        satoshis: u64,
        /// R1 (d): offer a received coin whose creator is not yet mined (its
        /// ancestry proven at internalize) for this one action, recorded on it.
        /// The one value is `received`; off by default. If the sender
        /// double-spends, this action is conflicted
        #[arg(long, value_name = "WORD", value_parser = ["received"])]
        allow_pending: Option<String>,
        /// With `--allow-pending received`: offer only this received coin under
        /// the word (repeatable; `txid:vout`). Every other received coin without
        /// a proof is held as without the word
        #[arg(long = "coin", value_name = "TXID:VOUT", requires = "allow_pending")]
        coins: Vec<String>,
        /// Spend this managed coin (repeatable). --coin only scopes the
        /// received rule; --from selects the coins to spend. An unmined
        /// receipt still needs --allow-pending received
        #[arg(long, value_name = "TXID:VOUT")]
        from: Vec<String>,
    },
    /// Cancel a payment: sign a spend of its inputs back to this wallet.
    ///
    /// Needs the word `--cancel`; without it nothing is read, built or posted.
    /// If the cancel is mined the payment never is, and its payee receives
    /// nothing from it. From a payment a broadcaster took (`announced`) every
    /// status source must answer and none may hold it. Refused from a payment
    /// no broadcaster has answered for (`built`: its bytes may be queued or
    /// held by a broadcaster that did not answer; a prepared action never
    /// sent is freed by `abort-action`. `abort-action` is only for an action
    /// that was never handed to any broadcaster. A post that ended in a fault
    /// may have been received, so the inputs of such a payment are not safe to
    /// free), once the network has seen the payment
    /// (its word `seen`, or this wallet ever recorded it held), from `stale`,
    /// and while a proof stands for it. The cancel, the payment's word
    /// then and the second the word was said are recorded; the payment's
    /// inputs stay reserved until a proof decides between the two.
    Respend {
        /// The payment's transaction id (hex)
        txid: String,
        /// The word that says the cancel (required)
        #[arg(long)]
        cancel: bool,
    },
    /// Send a time-locked BSV gift to a recipient's public key
    GiftSend {
        /// Recipient's 33-byte compressed public key (hex)
        recipient: String,
        /// Gift amount in satoshis
        satoshis: u64,
        /// Unlock time: unix timestamp, YYYY-MM-DD, or RFC-3339
        #[arg(long)]
        unlock: String,
        /// Recipient-owned fee UTXO (sats) bundled so the claim self-funds its fee
        #[arg(long, default_value_t = 1000)]
        fee_utxo: u64,
        /// R1 (d): offer a received coin whose creator is not yet mined (its
        /// ancestry proven at internalize) for this one action, recorded on it.
        /// The one value is `received`; off by default. If the sender
        /// double-spends, this action is conflicted
        #[arg(long, value_name = "WORD", value_parser = ["received"])]
        allow_pending: Option<String>,
        /// With `--allow-pending received`: offer only this received coin under
        /// the word (repeatable; `txid:vout`). Every other received coin without
        /// a proof is held as without the word
        #[arg(long = "coin", value_name = "TXID:VOUT", requires = "allow_pending")]
        coins: Vec<String>,
    },
    /// Inspect a time-locked gift (prove it's yours + when it unlocks; no claim)
    GiftInspect {
        /// The gift (deposit) transaction id
        txid: String,
    },
    /// Claim a time-locked gift after its unlock time
    GiftClaim {
        /// The gift (deposit) transaction id
        txid: String,
        /// Hand the claim over before unlock. A broadcaster that takes it holds
        /// it until the unlock; one that calls it not final is not a failure:
        /// the claim is kept and announced again at the unlock time by the
        /// tracker's pass (`serve`, or `tracker-tick`)
        #[arg(long)]
        force: bool,
    },
    /// Send all spendable funds to one address (no change)
    Drain {
        /// Destination address
        address: String,
        /// R1 (d): offer a received coin whose creator is not yet mined (its
        /// ancestry proven at internalize) for this one action, recorded on it.
        /// The one value is `received`; off by default. If the sender
        /// double-spends, this action is conflicted
        #[arg(long, value_name = "WORD", value_parser = ["received"])]
        allow_pending: Option<String>,
        /// With `--allow-pending received`: offer only this received coin under
        /// the word (repeatable; `txid:vout`). Every other received coin without
        /// a proof is held as without the word
        #[arg(long = "coin", value_name = "TXID:VOUT", requires = "allow_pending")]
        coins: Vec<String>,
    },
    /// Internalize a BEEF transaction (receive funds): the routine way to receive, with the
    /// BEEF the payer hands over; checked against headers, no explorer asked
    Fund {
        /// BEEF transaction in hex (standard or AtomicBEEF)
        beef_hex: String,
        /// Output index to internalize (default: 0)
        #[arg(long, default_value_t = 0)]
        vout: u32,
    },
    /// Break-glass courier: fetch a transaction's BEEF by txid and internalize it
    ///
    /// For a payment to our bare address that came with no BEEF from its sender. The BEEF
    /// is fetched from a courier (WhatsOnChain's BEEF route, then the wallet's own
    /// services) and then checked like any other: its proofs must meet the header
    /// service's roots. The routine path is `fund` with the BEEF the payer hands over.
    Receive {
        /// Transaction id (hex)
        txid: String,
        /// Output index; if omitted, auto-selects the vout matching our deposit address
        #[arg(long)]
        vout: Option<u32>,
    },
    /// List unspent outputs
    Outputs {
        /// Filter by basket name
        #[arg(long)]
        basket: Option<String>,
        /// Filter by tag
        #[arg(long)]
        tag: Option<String>,
    },
    /// List transaction history. A prepared, unsent action (`noSend`:
    /// signed, never sent) is marked with its age, its txid, its reference
    /// and the sats its inputs hold, and a line totals them: it keeps those
    /// coins until it is sent or aborted (`abort-action`). A held refused
    /// payment is marked with the sats its hold keeps and the command that
    /// ends it (`release-held`), and a line totals the holds
    Actions {
        /// Filter by label
        #[arg(long, conflicts_with = "prepared")]
        label: Option<String>,
        /// List only the prepared, unsent actions, every one, from the oldest
        #[arg(long, conflicts_with = "held")]
        prepared: bool,
        /// List only the refused payments' open holds, every one, from the
        /// oldest, with their total (`release-held` ends one)
        #[arg(long, conflicts_with = "label")]
        held: bool,
    },
    /// Abort one action this wallet built and never sent, by its txid or
    /// its reference (`actions --prepared` lists them), freeing the coins
    /// its inputs hold; this wallet then never sends it. A transaction a
    /// broadcaster took is never aborted. An abort frees this wallet's coins
    /// only: a prepared transaction whose bytes were handed to someone else
    /// can still be posted by them, so abort only a payment that was not
    /// handed over
    AbortAction {
        /// The action's txid (hex) or reference
        action: String,
    },
    /// List the per-origin grant rows and the open pending requests (#414).
    /// The served doors still admit by `ALLOWED_ORIGINS`; these rows are the
    /// store's record. Times print in UTC; --json prints unix seconds
    Origins {
        /// Also list the pending requests already answered
        #[arg(long)]
        all: bool,
    },
    /// Grant an originator one power directly (a kind and its key), or
    /// answer a pending request (#7) with a grant. Prints the row as
    /// `origins` does
    OriginGrant {
        /// An originator in the reference's form (`app.example`,
        /// `app.example:8443`: a host with an optional port, no scheme), or a
        /// pending request's id (`#7`, or `7`: a shell reads an unquoted `#`
        /// as a comment)
        target: String,
        #[command(flatten)]
        power: PowerArgs,
        /// The spending kind's ceiling in satoshis a calendar month (UTC);
        /// required for spending unless --once
        #[arg(long, value_name = "SATS", conflicts_with = "once")]
        amount: Option<u64>,
        /// Seconds from now until the grant expires, or `never` (the
        /// default); a spending grant never expires
        #[arg(long, value_name = "SECONDS|never", conflicts_with = "once")]
        expires: Option<String>,
        /// Admit the one pending spending request alone, writing no grant
        #[arg(long)]
        once: bool,
    },
    /// Deny a pending request (#7)
    OriginDeny {
        /// The pending request's id (`#7`, or `7`)
        pending: String,
    },
    /// Revoke an originator's live grant rows: one power (--kind and
    /// --key), every row of a kind (--kind), or every row; exits 1 when it
    /// holds none. Nothing is deleted
    OriginRevoke {
        /// An originator in the reference's form; any port of its host
        originator: String,
        // `--kind` alone revokes the kind's rows; with `--key`, the one
        // power's row.
        #[command(flatten)]
        power: PowerArgs,
    },
    /// Break-glass chain scan: ask an explorer for the unspent outputs at our deposit
    /// address and internalize new ones
    ///
    /// This is a chain scan (an address lookup at WhatsOnChain, one explorer), kept for
    /// one case: finding a payment nobody handed us. It is not the routine way to
    /// receive, and no daemon path runs it. The routine path is `fund` with the BEEF the
    /// payer hands over: that answer is checked against headers and asks no explorer.
    /// An empty list from the explorer means "it lists nothing", not "nothing was paid".
    Sync {
        /// Also RECONCILE: every DB-unspent output missing from the chain's
        /// unspent set is put to the spend probe (the one `cleanup-abandoned`
        /// and `reconcile-outputs` use), and an output spent by a transaction
        /// we hold a merkle proof of is relinquished. A spender not proven yet,
        /// or an answer the probe could not get, leaves the output alone (heals
        /// a restored-from-backup wallet whose stale rows otherwise produce
        /// double-spend inputs).
        #[arg(long)]
        reconcile_spent: bool,
    },
    /// Run all monitor tasks once and exit (one-shot equivalent of `daemon`). The
    /// header task's state and the proof gate persist in the wallet database, so
    /// the FIRST run queues the chain tip and the SECOND run (one that still sees
    /// that tip) processes it and opens the proof gate: no proof is stored before
    /// the second run, exactly as the daemon accepts nothing before a header has
    /// stayed the tip for a full cycle. Refused (non-zero exit) when
    /// CHAINTRACKS_URL=off: with no header service every proof is refused
    Tick,
    /// Run one pass of the transaction tracker and exit: each of this wallet's
    /// unproven transactions holds a word (built, announced, seen, mined); a
    /// broadcaster's word is a hint; a merkle proof is asked for one named
    /// transaction when a hint disagrees or its age is due (TRACKER_AGE_SECS,
    /// default 600), and only a proof checked against the header service
    /// writes `mined`. Asks no chain index. `serve` runs the same pass every
    /// 60 s. Refused (non-zero exit) when CHAINTRACKS_URL=off
    TrackerTick,
    /// Run monitor + HTTP server (foreground)
    Daemon {
        /// Bind beyond loopback (BIND_ADDR) with no AUTH_TOKEN set: without
        /// this flag such a bind is refused at startup
        #[arg(long)]
        allow_no_token: bool,
    },
    /// Run HTTP server only (no monitor)
    Serve {
        /// Bind beyond loopback (BIND_ADDR) with no AUTH_TOKEN set: without
        /// this flag such a bind is refused at startup
        #[arg(long)]
        allow_no_token: bool,
    },
    /// ONE process serving MANY wallets (fleet mode): each --wallet
    /// <seat-dir>:<port> serves <seat-dir>/wallet.db on its own port with the
    /// ROOT_KEY read from <seat-dir>/.env (never process env). Per-seat port
    /// contract unchanged; any tenant exiting ends the whole process.
    ServeFleet {
        /// Repeated: <seat-dir>:<port> (dir holds wallet.db + .env)
        #[arg(long = "wallet", required = true)]
        wallet: Vec<String>,
        /// Run each tenant's FULL daemon (monitor + auto-reconcile), not bare
        /// HTTP — what a fleet playing back-to-back hands needs (bare serve
        /// never proves 0-conf ancestry; the createAction-502 class returns).
        #[arg(long)]
        daemon: bool,
        /// Bind beyond loopback (BIND_ADDR) with no AUTH_TOKEN set: without
        /// this flag such a bind is refused at startup
        #[arg(long)]
        allow_no_token: bool,
    },
    /// Split UTXOs into multiple outputs for concurrency
    Split {
        /// Number of output UTXOs to create
        #[arg(long, default_value_t = 3)]
        count: u32,
        /// R1 (d): offer a received coin whose creator is not yet mined (its
        /// ancestry proven at internalize) for this one action, recorded on it.
        /// The one value is `received`; off by default. If the sender
        /// double-spends, this action is conflicted
        #[arg(long, value_name = "WORD", value_parser = ["received"])]
        allow_pending: Option<String>,
        /// With `--allow-pending received`: offer only this received coin under
        /// the word (repeatable; `txid:vout`). Every other received coin without
        /// a proof is held as without the word
        #[arg(long = "coin", value_name = "TXID:VOUT", requires = "allow_pending")]
        coins: Vec<String>,
        /// Split these managed coins (repeatable). --coin only scopes the
        /// received rule; --from selects the coins to spend. An unmined
        /// receipt still needs --allow-pending received
        #[arg(long, value_name = "TXID:VOUT")]
        from: Vec<String>,
    },
    /// Show blockchain service status
    Services,
    /// Print every setting with its effective value and its source (env,
    /// flag, default); keys and tokens print as <set>
    Config,
    /// Open database inspector UI in browser
    Ui {
        /// UI server port (default: 9321)
        #[arg(long, default_value_t = 9321)]
        ui_port: u16,
    },
    /// Compact stored BEEF blobs to reduce transaction proof sizes
    Compact,
    /// Bundle .env + wallet.db into a tar.gz for off-machine backup
    Backup {
        /// Output path (default: ./bsv-wallet-backup-<timestamp>.tar.gz)
        #[arg(long)]
        to: Option<std::path::PathBuf>,
    },
    /// Write a BEEF file for every unspent UTXO, built from the proofs and transactions
    /// the wallet already holds (no explorer is asked)
    ExportBeefs {
        /// Output directory (will be created if missing)
        #[arg(long)]
        to: std::path::PathBuf,
    },
    /// Find unproven txs that aren't on chain. Under `REFUSED_PAYMENT_COINS=hold` (the
    /// default) a payment no broadcaster took, refused by the broadcaster and absent
    /// from every chain index, is held: its inputs stay locked until its proof, a
    /// competitor's checked proof or `release-held` (`actions --held` lists the holds);
    /// under `release` it is marked failed and its inputs restored. An open hold is
    /// never retired here under either value. A tx whose input another confirmed tx
    /// spent is marked failed under either value
    CleanupAbandoned {
        /// Apply changes (default is dry-run)
        #[arg(long)]
        execute: bool,
    },
    /// End a refused payment's hold by the operator's act (`actions --held`
    /// lists them). Without --execute it prints each hold and what releasing
    /// it means, and writes nothing. With --execute, at its moment: a proof
    /// present closes the hold and frees nothing; a post in flight, a
    /// broadcaster's take since the hold, or anything short of the
    /// broadcaster's own negative and every voting chain index's clean 404
    /// asked again now, refuses (the hold stays); otherwise the payment is
    /// retired as `REFUSED_PAYMENT_COINS=release` would have retired it and
    /// its coins come back on the retire's rules. Two of the retire's own
    /// answers are reported by the nearest code: a store holding no
    /// transaction of that txid is `not_absent`, and a status service that
    /// knows it (in a mempool or on chain) is `seen`. It cannot be undone
    ReleaseHeld {
        /// The held payment's txid
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        txid: Option<String>,
        /// Every open hold, each judged on its own
        #[arg(long)]
        all: bool,
        /// Release (default is dry-run)
        #[arg(long)]
        execute: bool,
    },
    /// Probe unproven txs for network presence (broadcaster, chain index) and credit the
    /// broadcast memory. A tx no broadcaster took, REJECTED by the broadcaster and absent
    /// from every chain index, is held under `REFUSED_PAYMENT_COINS=hold` (the default):
    /// its inputs stay locked until its proof, a competitor's checked proof or
    /// `release-held` (`actions --held` lists the holds); under `release` it is retired
    /// with every unproven descendant (inputs released only on chain verification). An
    /// open hold is never retired here under either value; one a broadcaster took, or an
    /// absence past BROADCAST_ABSENCE_MINUTES, is named and kept
    ReconcileBroadcasts {
        /// Apply changes (default is dry-run; probes run either way)
        #[arg(long)]
        execute: bool,
        /// Unproven transactions to probe this pass (run again to continue)
        #[arg(long, default_value_t = 200)]
        max_probes: usize,
    },
    /// Re-mark spent every output a LIVE tx of this wallet already spends (DB-only), then
    /// chain-check the remaining spendable outputs per outpoint: relinquish when a confirmed
    /// tx spent them, keep untouched when unknown (an unknown never moves money)
    ReconcileOutputs {
        /// Apply changes (default is dry-run)
        #[arg(long)]
        execute: bool,
        /// Spendable outputs to chain-check per pass (run again to continue)
        #[arg(long, default_value_t = 200)]
        max_chain_checks: usize,
    },
    /// Set the store's chain word to this command's chain (--testnet: test), with the
    /// store's evidence: the chain the header service serves (its block 0 against the
    /// two genesis hashes), then the newest stored proofs (three at most; the oldest
    /// three too when none of those is on it) against the header at each proof's
    /// height. agrees: a proof is on this chain's service; disagrees: a proof is on the
    /// other chain's service; none: nothing positive, with its reason. Dry-run by
    /// default. --execute writes the word on agrees; on none only with --unchecked
    /// too; never on disagrees. Asks no service but the header service and builds no
    /// wallet (#682)
    RepairChain {
        /// Write the chain word (default is dry-run)
        #[arg(long)]
        execute: bool,
        /// With --execute, write the word when the evidence is none (never when it
        /// disagrees): the owner's own word, with no evidence
        #[arg(long)]
        unchecked: bool,
    },
    /// Re-prove stored merkle proofs the chain no longer confirms (after a reorg).
    /// Reads the header at every stored proof's height in the window and lists the
    /// proofs whose root is not the active header's. Dry-run by default (no storage
    /// write). With --execute, at most four a run (the rest postponed): the header is
    /// read again and a kept root moves nothing; a provider's path for the active
    /// block replaces the stored proof; otherwise the proof is demoted and the action
    /// reads confirming (unproven, its coins kept, nothing released or failed), and
    /// the courier is asked once, announced only when no broadcaster knows it.
    /// --execute raises the persisted proof gate to tip - 1, before any re-prove, when it is closed
    /// or below that, and is refused when CHAINTRACKS_URL=off (no headers to read).
    Reproof {
        /// Only proofs at or above this height (default: the last 288 blocks). The
        /// window includes the un-aged tip: a replacement there is not stored now,
        /// so the proof is demoted and the proof pass stores it once aged
        #[arg(long)]
        since_height: Option<u32>,
        /// Every stored proof, whatever its height: one chaintracks read per distinct
        /// height with no bound (progress every 50 heights on stderr)
        #[arg(long)]
        all: bool,
        /// Apply changes (default is dry-run)
        #[arg(long)]
        execute: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn help_of(name: &str) -> String {
        let mut cli = Cli::command();
        let sub = cli.find_subcommand_mut(name).expect("the subcommand");
        sub.render_long_help().to_string()
    }

    /// C4 (Rule 28): `sync --help` says what the command is, a chain scan
    /// and a break-glass read, and names the routine path. Red at the base:
    /// "Scan WhatsOnChain for unspent UTXOs at our deposit address and
    /// internalize new ones", and nothing else.
    #[test]
    fn sync_help_says_it_is_a_break_glass_chain_scan_and_names_fund() {
        let help = help_of("sync");
        for words in ["chain scan", "Break-glass", "`fund`", "BEEF"] {
            assert!(help.contains(words), "sync --help lacks `{words}`:\n{help}");
        }
    }
}
