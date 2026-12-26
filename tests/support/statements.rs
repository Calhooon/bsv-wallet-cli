//! The statements sqlx ran, heard from what it logs of each: one listener for
//! the tests that count them and the benches that name their times (#757).
//! SQLite's worker says a statement after it answers it, and on a thread of
//! its own, so a listener is the process's one subscriber.

use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer};

/// One statement as it ran.
#[derive(Default)]
pub struct Ran {
    whole: String,
    summary: String,
    /// Its time, in seconds.
    pub secs: f64,
}

impl Ran {
    /// Its text: sqlx gives a long one beside its summary, a short one as it.
    pub fn text(&self) -> &str {
        let whole = self.whole.trim();
        if whole.is_empty() {
            &self.summary
        } else {
            whole
        }
    }
}

impl Visit for Ran {
    fn record_f64(&mut self, field: &Field, value: f64) {
        if field.name() == "elapsed_secs" {
            self.secs = value;
        }
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "db.statement" => self.whole = value.to_string(),
            "summary" => self.summary = value.to_string(),
            _ => {}
        }
    }
    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

/// Calls its function with each statement.
pub struct Each(pub fn(&Ran));

impl<S: tracing::Subscriber> Layer<S> for Each {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() == "sqlx::query" {
            let mut ran = Ran::default();
            event.record(&mut ran);
            (self.0)(&ran);
        }
    }
}

/// Hear every statement of this process from here on.
pub fn listen(each: fn(&Ran)) {
    use tracing_subscriber::layer::SubscriberExt;
    let subscriber = tracing_subscriber::registry().with(Each(each));
    tracing::subscriber::set_global_default(subscriber).unwrap();
}
