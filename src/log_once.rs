//! A process's memory of the lines it logged once: a subject's line is
//! logged once a process, and again only when its value changes. One
//! memory a process, one a test thread under the unit tests (whose tests
//! share one process and their fixtures' txids). The proof-length check's
//! refusals ([`crate::proof_length::bind`]), the hold record's breach
//! line ([`crate::refusal_hold::close_ended`]) and its share line
//! ([`crate::refusal_hold::alarm_at_share`]) each keep one.

use std::collections::HashMap;

/// The most subjects a memory keeps; past it the memory starts again, and
/// a subject's line is logged once more.
pub const AT_MOST: usize = 4_096;

/// Each subject's value last logged.
#[derive(Debug)]
pub struct Memory<V> {
    logged: HashMap<String, V>,
}

impl<V> Default for Memory<V> {
    fn default() -> Self {
        Self {
            logged: HashMap::new(),
        }
    }
}

impl<V: PartialEq> Memory<V> {
    /// `value` of `subject` is not the one last logged: remember it and
    /// answer `true` (the caller logs the line).
    pub fn newly(&mut self, subject: &str, value: V) -> bool {
        if self.logged.get(subject) == Some(&value) {
            return false;
        }
        if self.logged.len() >= AT_MOST {
            self.logged.clear();
        }
        self.logged.insert(subject.to_string(), value);
        true
    }

    /// The value of `subject` last logged, if any.
    #[must_use]
    pub fn last(&self, subject: &str) -> Option<&V> {
        self.logged.get(subject)
    }

    /// Forget `subject`, so its next line is logged.
    pub fn forget(&mut self, subject: &str) {
        self.logged.remove(subject);
    }
}

/// `memory!(fn name: Value)` declares `fn name<R>(f: impl FnOnce(&mut
/// Memory<Value>) -> R) -> R`, the module's one memory: a process's, or the
/// test thread's under the unit tests.
macro_rules! memory {
    ($(#[$meta:meta])* fn $name:ident: $value:ty) => {
        $(#[$meta])*
        fn $name<R>(f: impl FnOnce(&mut $crate::log_once::Memory<$value>) -> R) -> R {
            #[cfg(not(test))]
            {
                static MEMORY: std::sync::LazyLock<
                    std::sync::Mutex<$crate::log_once::Memory<$value>>,
                > = std::sync::LazyLock::new(Default::default);
                let mut memory = MEMORY
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                f(&mut memory)
            }
            #[cfg(test)]
            {
                thread_local! {
                    static MEMORY: std::cell::RefCell<$crate::log_once::Memory<$value>> =
                        std::cell::RefCell::default();
                }
                MEMORY.with(|memory| f(&mut memory.borrow_mut()))
            }
        }
    };
}
pub(crate) use memory;
