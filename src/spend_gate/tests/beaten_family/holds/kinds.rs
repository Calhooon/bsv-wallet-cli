//! The state is built through the hold's own writer (`open_seen`, then the
//! sweep's judge): no production road names a competitor of a payment that
//! spends no coin of this wallet. What keeps a hold of no coin open must be
//! what a door could offer were the hold not there (#790): an unspent output
//! of ours in a basket, or one in no basket whose column reads spendable,
//! which the named door offers. On a store in a file.

use super::no_coin::alone;
use super::unread::Left;
use super::{Family, BEATEN_AT};
use crate::spend_gate::tests::{opts, UserCoins};
use crate::spend_gate::{assess_named, HeldCoin};

/// What the two doors say of the payment's output: whether the plain offer
/// lists it, and why the named door, or the library behind it, refuses it
/// (`None`: it is offered).
type Doors = (bool, Option<String>);

/// One kind of output, as the table reads it.
#[derive(Debug, PartialEq, Eq)]
struct Row {
    /// The doors with no hold on record.
    before: Doors,
    /// The hold of no coin stayed open.
    keeps: bool,
    /// The doors once the competitor is named, the hold open or written ended.
    after: Doors,
}

/// Why a hold of the road keeps an output.
const PRODUCED: &str = "held: produced by";
/// Why the record alone keeps an outsider's output: marked not spendable, it is
/// the wallet library's to refuse (#746), so the named door holds nothing.
const LOST: &str = "lost";

impl Family {
    /// The payment's one output put in a basket or in none, its column as
    /// `spendable`; its output id.
    async fn output_as(&self, basket: bool, spendable: bool, change: i64) {
        let sql = if basket {
            "UPDATE outputs SET spendable = ?2 WHERE txid = ?1"
        } else {
            "UPDATE outputs SET basket_id = NULL, change = 0, spendable = ?2 WHERE txid = ?1"
        };
        let flag = i64::from(spendable).to_string();
        super::write(&self.storage, sql, &[&self.parent, &flag]).await;
        let read = "SELECT basket_id IS NOT NULL, spendable = 1 FROM outputs WHERE output_id = ?";
        let row: (bool, bool) = sqlx::query_as(read)
            .bind(change)
            .fetch_one(self.storage.pool())
            .await
            .unwrap();
        assert_eq!(row, (basket, spendable));
    }

    /// What the plain offer and the named door say of the output `change`.
    async fn doors(&self, change: i64) -> Doors {
        let short = self.services(BEATEN_AT, false);
        let plain = self.offered_at(&short, 2).await.contains(&change);
        let coins = UserCoins::new(&self.storage, self.user);
        let named = [(self.parent.clone(), 0).into()];
        let held = assess_named(coins, &short, &opts(2, true), &named, false).await;
        let held: Vec<HeldCoin> = held.unwrap();
        let read = "SELECT spendable = 0 FROM outputs WHERE output_id = ?";
        let off: bool = sqlx::query_scalar(read)
            .bind(change)
            .fetch_one(self.storage.pool())
            .await
            .unwrap();
        let why = held.into_iter().next().map(|coin| {
            if coin.reason.starts_with(PRODUCED) {
                PRODUCED.to_string()
            } else {
                coin.reason
            }
        });
        let why = why.or_else(|| off.then(|| LOST.to_string()));
        (plain, why)
    }
}

/// The row of one kind of output.
async fn row_of(basket: bool, spendable: bool) -> Row {
    let (_dir, family, change) = alone().await;
    family.output_as(basket, spendable, change).await;
    let before = family.doors(change).await;
    family.name_unread().await;
    let keeps = family.left().await == Left::Open;
    let after = family.doors(change).await;
    Row {
        before,
        keeps,
        after,
    }
}

/// The four kinds. An output a door could offer keeps the hold open and is
/// offered by neither door while it is; the outsider's, which the record
/// alone refuses, keeps none, and the hold written ended changes nothing.
#[tokio::test]
async fn what_keeps_a_hold_of_no_coin_open_is_what_a_door_could_offer() {
    let produced = Some(PRODUCED.to_string());
    let lost = Some(LOST.to_string());
    let table = [
        (
            (true, true),
            ((true, None), true, (false, produced.clone())),
        ),
        (
            (true, false),
            ((false, lost.clone()), true, (false, produced.clone())),
        ),
        ((false, true), ((false, None), true, (false, produced))),
        (
            (false, false),
            ((false, lost.clone()), false, (false, lost)),
        ),
    ];
    for ((basket, spendable), (before, keeps, after)) in table {
        let row = row_of(basket, spendable).await;
        let case = format!("basket {basket}, spendable {spendable}: {row:?}");
        // No row reads "offered while a hold would have held it".
        let offered = row.before.0 || row.before.1.is_none();
        assert!(row.keeps || !offered, "{case}");
        assert!(row.keeps || row.after == row.before, "{case}");
        let expected = Row {
            before,
            keeps,
            after,
        };
        assert_eq!(row, expected, "{case}");
    }
}

/// The hold ended at the depth, the caller relinquishes the change (the
/// wallet library's `relinquishOutput` writes `basket_id = NULL` and leaves
/// `spendable`), the competitor's block is replaced and the hold opened again:
/// it stays open for that output, and the named door holds it.
#[tokio::test]
async fn a_relinquished_change_keeps_the_hold_opened_again() {
    let (_dir, family, change) = alone().await;
    family.name_with_no_header().await;
    family.ended_by_the_competitor().await;
    let relinquish = "UPDATE outputs SET basket_id = NULL WHERE txid = ?";
    super::write(&family.storage, relinquish, &[&family.parent]).await;

    let replaced = family.services(BEATEN_AT + 60, true);
    family.close_in(&replaced, 12).await;
    assert_eq!(family.left().await, Left::Open);
    let (plain, named) = family.doors(change).await;
    assert_eq!((plain, named.as_deref()), (false, Some(PRODUCED)));
}
