//! What a read of the creators asks the header service for, read by read
//! (#788), and that it decides as the header service would.

use std::time::Duration;

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::{StorageSqlx, WalletStorageWriter};

use super::*;
use crate::test_support::slow_headers::SlowHeaders;
use crate::test_support::{fixture_txid, mock_services, Fixture};
use crate::tracker_host::tests::{header_with_hash, insert_tx, opts, path_of, stale_row};
use crate::tracker_host::{
    deliver_chain_event, read_creators, CreatorReading, SystemClock, TickOptions, ASKED_TOGETHER,
};

/// Settled under the first tip, 1000: more than twelve blocks deep.
const DEEP: Height = 900;
/// Within the ring's depth of it.
const SHALLOW: Height = 995;

/// No header asked for.
const NONE: [Height; 0] = [];

/// A wallet in a file, a header service, and one process's options. The
/// creator of the block at `h` is `txid(h)`, alone in it: its root.
struct World {
    storage: StorageSqlx,
    services: MockWalletServices,
    opts: TickOptions,
    _dir: tempfile::TempDir,
}

fn txid(height: Height) -> String {
    fixture_txid(u8::try_from(height % 200).unwrap() + 1)
}

impl World {
    /// The header service at 1000 with the creators' blocks at `heights`.
    async fn with(heights: &[Height]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wallet.db");
        let storage = StorageSqlx::open(path.to_str().unwrap()).await.unwrap();
        let identity = "02".to_string() + &"ab".repeat(32);
        storage.migrate("header-memory", &identity).await.unwrap();
        storage.make_available().await.unwrap();
        let user = storage.find_or_insert_user(&identity).await.unwrap().0;
        let services = MockWalletServices::new();
        for height in heights {
            insert_tx(&storage, user.user_id, &txid(*height), "completed").await;
            services.set_header_for_height(header_with_hash(*height, &txid(*height), 0));
        }
        let world = Self {
            storage,
            services,
            opts: opts(),
            _dir: dir,
        };
        world.tip(1000, 0);
        world
    }

    /// The tip is at `height` on the branch `branch`.
    fn tip(&self, height: Height, branch: u32) {
        let tip = header_with_hash(height, &"0c".repeat(32), branch);
        self.services.set_header_for_height(tip.clone());
        self.services.set_tip_header(tip);
    }

    /// One read of the creators at `heights`: each one's reading, and the
    /// heights the service was asked for, lowest first.
    async fn read(&self, heights: &[Height]) -> (Vec<CreatorReading>, Vec<Height>) {
        self.services.reset_history();
        let pairs: Vec<_> = heights
            .iter()
            .map(|h| (txid(*h), Some(hex::decode(path_of(&txid(*h), *h)).unwrap())))
            .collect();
        let mut readings = read_creators(&self.storage, &self.services, &self.opts, &pairs)
            .await
            .unwrap();
        assert_eq!(self.services.call_count("get_chain_tip_header"), 1);
        let mut asked: Vec<Height> = self
            .services
            .call_history()
            .iter()
            .filter(|call| call.method == "get_header_for_height")
            .map(|call| call.args[0].parse().unwrap())
            .collect();
        asked.sort_unstable();
        let readings = pairs.iter().map(|(txid, _)| readings.remove(txid).unwrap());
        (readings.collect(), asked)
    }

    async fn deliver(&self, cursor: u64, envelope: serde_json::Value) {
        let event = bsv_tracker::decode_envelope(envelope.to_string().as_bytes()).unwrap();
        deliver_chain_event(
            &self.storage,
            &self.services,
            &SystemClock,
            &self.opts,
            cursor,
            event,
        )
        .await
        .unwrap();
    }
}

fn all_offered(readings: &[CreatorReading]) -> bool {
    readings.iter().all(CreatorReading::offered)
}

#[tokio::test]
async fn a_deep_header_is_asked_once_for_many_reads() {
    let world = World::with(&[DEEP, DEEP + 1]).await;
    let (read, asked) = world.read(&[DEEP, DEEP + 1]).await;
    assert!(all_offered(&read), "{read:?}");
    assert_eq!(asked, [DEEP, DEEP + 1]);
    for _ in 0..3 {
        let (again, asked) = world.read(&[DEEP, DEEP + 1]).await;
        assert_eq!((again, asked), (read.clone(), vec![]), "in the same block");
    }
    // A new block: the header at the last tip alone, which says that nothing
    // under it was replaced.
    world.tip(1001, 0);
    let (read, asked) = world.read(&[DEEP, DEEP + 1]).await;
    assert!(all_offered(&read), "{read:?}");
    assert_eq!(asked, [1000]);
    assert_eq!(world.read(&[DEEP, DEEP + 1]).await.1, NONE);
    // Another process's memory is its own.
    let other = World {
        opts: opts(),
        ..world
    };
    assert_eq!(other.read(&[DEEP]).await.1, [DEEP]);
}

#[tokio::test]
async fn a_header_within_the_rings_depth_is_asked_again_once_the_tip_moved() {
    // 988 has thirteen blocks from itself to the tip, 989 twelve.
    let heights = [DEEP, 988, 989, SHALLOW, 1000];
    let world = World::with(&heights[..4]).await;
    world.read(&heights[..4]).await;
    assert_eq!(world.read(&heights[..4]).await.1, NONE, "the same tip");
    world.tip(1001, 0);
    let (read, asked) = world.read(&heights[..4]).await;
    assert!(all_offered(&read), "{read:?}");
    assert_eq!(asked, [989, SHALLOW, 1000]);
}

/// Whether the tip rose, stayed at its height or fell, and with no word from a
/// feed: the read decides on the branch the service follows now.
#[tokio::test]
async fn a_replaced_block_is_never_answered_from_the_memory() {
    for tip in [1001, 1000, 999] {
        let world = World::with(&[DEEP, DEEP + 1]).await;
        assert!(all_offered(&world.read(&[DEEP, DEEP + 1]).await.0));
        // From 901 up another branch: its blocks hold other transactions.
        let replaced = header_with_hash(DEEP + 1, &"ee".repeat(32), 1);
        world.services.set_header_for_height(replaced);
        world.tip(1000, 1);
        world.tip(tip, 1);
        let (read, asked) = world.read(&[DEEP, DEEP + 1]).await;
        assert!(read[0].offered(), "tip {tip}: {read:?}");
        assert_ne!(read[1].word, "mined", "tip {tip}: {read:?}");
        assert!(
            asked.contains(&DEEP) && asked.contains(&(DEEP + 1)),
            "tip {tip}: {asked:?}"
        );
    }
}

/// The last tip's header not answered: could not look, so what is remembered
/// is not used, and it is still there for the next read.
#[tokio::test]
async fn an_unanswered_look_at_the_last_tip_uses_nothing_remembered() {
    let world = World::with(&[DEEP]).await;
    world.read(&[DEEP]).await;
    world.tip(1001, 0);
    let none = MockWalletServices::new();
    none.set_tip_header(header_with_hash(1001, &"0c".repeat(32), 0));
    let none = SlowHeaders::silent_at(none, &[1000, DEEP]);
    let pairs = [(
        txid(DEEP),
        Some(hex::decode(path_of(&txid(DEEP), DEEP)).unwrap()),
    )];
    let read = read_creators(&world.storage, &none, &world.opts, &pairs)
        .await
        .unwrap();
    let read = &read[&txid(DEEP)];
    assert!(read.headers_fault && !read.offered(), "{read:?}");
    assert_eq!(world.read(&[DEEP]).await.1, [1000]);
}

#[tokio::test]
async fn a_fault_is_not_remembered() {
    let world = World::with(&[DEEP, DEEP + 1]).await;
    let failing = MockWalletServices::new();
    failing.set_tip_header(header_with_hash(1000, &"0c".repeat(32), 0));
    failing.set_header_for_height(header_with_hash(DEEP + 1, &txid(DEEP + 1), 0));
    let failing = SlowHeaders::silent_at(failing, &[DEEP]);
    let pairs = [DEEP, DEEP + 1].map(|h| {
        let path = hex::decode(path_of(&txid(h), h)).unwrap();
        (txid(h), Some(path))
    });
    for _ in 0..2 {
        let read = read_creators(&world.storage, &failing, &world.opts, &pairs)
            .await
            .unwrap();
        let (failed, answered) = (&read[&txid(DEEP)], &read[&txid(DEEP + 1)]);
        assert!(failed.headers_fault && !failed.offered(), "{failed:?}");
        assert!(answered.offered(), "{answered:?}");
    }
    let (read, asked) = world.read(&[DEEP, DEEP + 1]).await;
    assert!(all_offered(&read), "{read:?}");
    assert_eq!(asked, [DEEP], "the answered one alone was remembered");
}

/// A tip not read: nothing is remembered under it and nothing recalled.
#[tokio::test]
async fn a_read_with_no_tip_asks_for_everything_and_keeps_nothing() {
    let world = World::with(&[DEEP, DEEP + 1]).await;
    world.read(&[DEEP]).await;
    world.services.set_tip_unavailable();
    let (read, asked) = world.read(&[DEEP, DEEP + 1]).await;
    assert!(!read.iter().any(CreatorReading::offered), "{read:?}");
    assert_eq!(asked, [DEEP, DEEP + 1]);
    world.tip(1000, 0);
    assert_eq!(world.read(&[DEEP, DEEP + 1]).await.1, [DEEP + 1]);
}

#[tokio::test]
async fn an_open_split_keeps_the_memory_out_at_and_above_it() {
    let world = World::with(&[DEEP, DEEP + 1, DEEP + 2]).await;
    let heights = [DEEP, DEEP + 1, DEEP + 2];
    world.read(&heights).await;
    let key = format!("split:{}", "a1".repeat(32));
    let tips = [("a2", "x"), ("a3", "y")].map(|(hash, rung)| {
        serde_json::json!({
            "hash": hash.repeat(32), "height": 1000,
            "chainWork": format!("{}c4", "00".repeat(31)), "rungs": [rung],
        })
    });
    let split = serde_json::json!({
        "v": 2, "kind": "split", "key": key, "forkHeight": DEEP + 1, "tips": tips,
    });
    world.deliver(1, split).await;
    for _ in 0..2 {
        let (read, asked) = world.read(&heights).await;
        assert!(read[0].offered(), "{read:?}");
        assert!(read[1].suspect && read[2].suspect, "{read:?}");
        assert_eq!(asked, [DEEP + 1, DEEP + 2]);
    }
    let resolved = serde_json::json!({
        "v": 2, "kind": "splitResolved", "key": key, "forkHeight": DEEP + 1,
    });
    world.deliver(2, resolved).await;
    let (read, asked) = world.read(&heights).await;
    assert!(all_offered(&read), "{read:?}");
    assert_eq!(asked, [DEEP + 1, DEEP + 2], "none was kept under the split");
    assert_eq!(world.read(&heights).await.1, NONE);
}

/// A row that keeps a chain event has its height asked at every read.
#[tokio::test]
async fn a_height_a_row_doubts_is_asked_at_every_read() {
    let world = World::with(&[DEEP, DEEP + 1]).await;
    world.read(&[DEEP, DEEP + 1]).await;
    stale_row(&world.storage, &txid(DEEP), DEEP).await;
    for _ in 0..2 {
        assert_eq!(world.read(&[DEEP, DEEP + 1]).await.1, [DEEP]);
    }
}

/// The lowest go first, and the memory never holds more than [`MOST`].
#[tokio::test]
async fn the_memory_is_bounded() {
    let memory = HeaderMemory::default();
    let services = MockWalletServices::new();
    let most = Height::try_from(MOST).unwrap();
    services.set_tip_header(header_with_hash(most + 100, &"0c".repeat(32), 0));
    for heights in [1..=most, most + 1..=most + 5] {
        let read = memory
            .read(&services, heights.collect(), &BTreeSet::new())
            .await;
        read.judged(&services, None).await;
    }
    let kept = memory.kept();
    assert_eq!(kept.headers.len(), MOST);
    assert_eq!(kept.headers.first_key_value().unwrap().0, &6);
}

/// A slower read of an older tip does not write over a newer one's word.
#[tokio::test]
async fn a_read_overtaken_by_another_keeps_nothing() {
    let world = World::with(&[DEEP, DEEP + 1]).await;
    let memory = &world.opts.headers;
    let none = BTreeSet::new();
    let slow = memory
        .read(&world.services, BTreeSet::from([DEEP]), &none)
        .await;
    world.tip(1000, 1);
    world.read(&[DEEP + 1]).await;
    slow.judged(&world.services, None).await;
    let kept = memory.kept().headers.keys().copied().collect::<Vec<_>>();
    assert_eq!(kept, [DEEP + 1]);
}

/// Together, and no more than the bound at once: the first
/// [`ASKED_TOGETHER`] wait for each other, as do the next.
#[tokio::test]
async fn the_headers_of_one_read_are_asked_for_together_within_the_bound() {
    let together = SlowHeaders::in_groups_of(MockWalletServices::new(), ASKED_TOGETHER);
    let heights = 1..=Height::try_from(2 * ASKED_TOGETHER).unwrap();
    let read = HeaderSnapshot::take(&together, heights);
    let read = tokio::time::timeout(Duration::from_secs(20), read).await;
    let read = read.expect("the asks wait for each other: one after another never ends");
    assert_eq!(read.headers.len(), 2 * ASKED_TOGETHER);
    assert_eq!(together.most_at_once(), ASKED_TOGETHER);
}

/// A 429 closes the header service's rung for what is not yet asked and for
/// the next read: no request leaves inside its window, and nothing is
/// remembered of it.
#[tokio::test]
async fn the_asks_honour_the_rate_gate() {
    let tip = serde_json::json!({"status": "success", "value": {
        "version": 1, "previousHash": "00".repeat(32), "merkleRoot": "0c".repeat(32),
        "time": 1_700_000_000, "bits": 0x1d00_ffff, "nonce": 0, "height": 1000,
        "hash": "0d".repeat(32),
    }});
    let tip = tip.to_string();
    let path = "/findChainTipHeaderHex";
    let refused = "/findHeaderHexForHeight?height=";
    let heights: BTreeSet<Height> = (1..=200).collect();
    let paths: Vec<String> = heights.iter().map(|h| format!("{refused}{h}")).collect();
    let wait = [("Retry-After", "600")];
    let mut routes = vec![(path, 200, tip.as_str(), &[][..])];
    routes.extend(paths.iter().map(|p| (p.as_str(), 429, "", &wait[..])));
    let stub = Fixture::start_with_headers(&routes, 404).await;
    let services = mock_services(&stub.base);
    let memory = HeaderMemory::default();
    let none = BTreeSet::new();
    let read = memory.read(&services, heights.clone(), &none).await;
    let read = read.judged(&services, None).await;
    assert_eq!(read.tip().map(|(height, _)| height), Some(1000));
    assert!(heights.iter().all(|h| read.header_at(*h).is_err()));
    let asked = stub.hits().len();
    assert!((2..=1 + ASKED_TOGETHER).contains(&asked), "{asked}");
    let read = memory.read(&services, heights, &none).await;
    assert!(read.snapshot.tip().is_none());
    assert_eq!(stub.hits().len(), asked, "inside the window none leaves");
    assert!(memory.kept().headers.is_empty());
}
