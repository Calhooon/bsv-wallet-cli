//! The row's open, in a task of its own (#552): a call's [`Asking`] owned
//! by the task that commits its row and enters its guard, which the
//! caller's drop does not cut; and the test build's seams, none of them in
//! the served build: the pauses between the two and before the open (#534),
//! the signal a test waits on ([`told`]) and the window's end a test says
//! itself ([`Window`], #766).

use std::future::Future;
#[cfg(not(test))]
use std::future::Ready;
use std::time::Duration;

use crate::store::origin_grants::{Asking, Power};

/// A call's [`Asking`], owned by the task that opens its row.
pub(super) struct Opening {
    originator: String,
    power: Power,
    usage: Option<String>,
    pub(super) call: String,
    reason: Option<String>,
    amount: Option<i64>,
    renewal: bool,
}

impl Opening {
    pub(super) fn of(asking: &Asking<'_>) -> Self {
        Self {
            originator: asking.originator.to_string(),
            power: asking.power.clone(),
            usage: asking.usage.map(str::to_string),
            call: asking.call.to_string(),
            reason: asking.reason.map(str::to_string),
            amount: asking.amount,
            renewal: asking.renewal,
        }
    }

    pub(super) fn asking(&self) -> Asking<'_> {
        Asking {
            originator: &self.originator,
            power: &self.power,
            usage: self.usage.as_deref(),
            call: &self.call,
            reason: self.reason.as_deref(),
            amount: self.amount,
            renewal: self.renewal,
        }
    }
}

/// Where a test build's pause is planted in a held call's way: after
/// `origin_grants::abandoned`'s read and the call's place, before the open
/// (#534's race of a resume that read missed); or between the open's commit
/// and the guard's entry (#552).
#[derive(Clone, Copy)]
pub(crate) enum At {
    Read = 0,
    Open = 1,
}

/// The served build plants nothing: the open runs straight through.
#[cfg(not(test))]
#[derive(Default)]
pub(super) struct Planted(());

/// The served build's pause: none.
#[cfg(not(test))]
pub(super) fn paused(held: &super::Held, at: At, _: impl Future<Output = ()>) -> Ready<()> {
    let (Planted(()), _) = (held.planted(), at);
    std::future::ready(())
}

/// The served build tells no one.
#[cfg(not(test))]
pub(super) const fn told() {}

/// Tell the waiting tests that a place, a held call or a row the gate
/// writes has changed (after its commit): each reads again what it waits
/// for (#766). One signal for the process: another test's change costs a
/// waiter one more read, never a missed one.
#[cfg(test)]
pub(super) fn told() {
    CHANGED.send_replace(());
}

#[cfg(test)]
static CHANGED: std::sync::LazyLock<tokio::sync::watch::Sender<()>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::channel(()).0);

/// The signal [`told`] gives, for a test's wait.
#[cfg(test)]
pub(crate) fn changes() -> tokio::sync::watch::Receiver<()> {
    CHANGED.subscribe()
}

/// One disconnect's window (#534): its timer, or in the test build the
/// test's own word ([`super::Held::end_windows`], #766).
pub(super) struct Window {
    length: Duration,
    #[cfg(test)]
    word: Option<tokio::sync::watch::Receiver<()>>,
}

impl Window {
    /// Taken before the rows are marked, so a word a test says once it
    /// reads the mark is never missed; the timer starts at [`Self::ended`].
    pub(super) fn of(held: &super::Held) -> Self {
        Self {
            length: held.window(),
            #[cfg(test)]
            word: held
                .planted()
                .word
                .as_ref()
                .map(tokio::sync::watch::Sender::subscribe),
        }
    }

    /// Waits the window out.
    pub(super) async fn ended(self) {
        #[cfg(test)]
        if let Some(mut word) = self.word {
            // The sender lives in the `Held` this wait's task holds.
            word.changed().await.unwrap();
            return;
        }
        tokio::time::sleep(self.length).await;
    }
}

/// The test build's pauses, one per [`At`], each taken by the next call
/// that reaches it; and the windows' end on a test's word, when it says it.
#[cfg(test)]
#[derive(Default)]
pub(super) struct Planted {
    pauses: std::sync::Mutex<[Option<Pause>; 2]>,
    word: Option<tokio::sync::watch::Sender<()>>,
}

#[cfg(test)]
impl Planted {
    /// Every window waits for [`super::Held::end_windows`].
    pub(super) fn on_word() -> Self {
        Self {
            word: Some(tokio::sync::watch::channel(()).0),
            ..Self::default()
        }
    }
}

/// A planted pause: the call signals `reached` at its place and waits on
/// `release` before it goes on; between the open and the guard's entry it
/// waits for its caller to be gone too, so the page has left by then.
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct Pause {
    pub(crate) reached: std::sync::Arc<tokio::sync::Notify>,
    pub(crate) release: std::sync::Arc<tokio::sync::Notify>,
}

/// The planted pause at `at`, if any: signalled, then waited out, and
/// `after` with it.
#[cfg(test)]
pub(super) async fn paused(held: &super::Held, at: At, after: impl Future<Output = ()>) {
    let taken = held
        .planted()
        .pauses
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)[at as usize]
        .take();
    if let Some(pause) = taken {
        pause.reached.notify_one();
        pause.release.notified().await;
        after.await;
    }
}

#[cfg(test)]
impl super::Held {
    /// The end of every window begun so far, by the test's word.
    pub(crate) fn end_windows(&self) {
        let word = self.planted().word.as_ref();
        word.expect("windows on a timer").send_replace(());
    }

    /// Plant a pause for the next call that opens a row.
    pub(crate) fn pause_after_open(&self) -> Pause {
        self.pause_at(At::Open)
    }

    /// Plant a pause for the next held call, after its read of the
    /// abandoned row and its place, before its open (#534).
    pub(crate) fn pause_after_read(&self) -> Pause {
        self.pause_at(At::Read)
    }

    fn pause_at(&self, at: At) -> Pause {
        let pause = Pause::default();
        self.planted()
            .pauses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[at as usize] = Some(pause.clone());
        pause
    }
}
