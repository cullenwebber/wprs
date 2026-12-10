//! End-to-end HTTP regression test harness for WPRS.
//!
//! Spawns real compiled `wprs` HTTP servers against isolated temporary SQLite
//! site roots on ephemeral loopback ports with zero external network
//! dependencies, plus loopback mock HTTP servers for outbound webhooks,
//! updater feeds, deploy hooks, and redirect traps.

pub mod client;
pub mod harness;
pub mod mock;
pub mod wasm_builder;
pub mod zip_builder;

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// Result type returned by every E2E suite and individual check.
pub type E2eResult<T = ()> = Result<T, String>;

/// Tracks passed check names inside one suite for detailed summaries.
#[derive(Debug, Default)]
pub struct SuiteContext {
    suite: String,
    checks: AtomicUsize,
}

impl SuiteContext {
    pub fn new(suite: impl Into<String>) -> Self {
        Self {
            suite: suite.into(),
            checks: AtomicUsize::new(0),
        }
    }

    pub fn suite_name(&self) -> &str {
        &self.suite
    }

    pub fn check_count(&self) -> usize {
        self.checks.load(Ordering::Relaxed)
    }

    /// Run a named check within the suite, tagging any error with the check name.
    pub async fn check<F, Fut>(&self, name: &str, f: F) -> E2eResult<()>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = E2eResult<()>>,
    {
        match f().await {
            Ok(()) => {
                self.checks.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Err(err) => Err(format!("[{}/{}] {}", self.suite, name, err)),
        }
    }
}

/// Boxed async suite entry point.
pub type SuiteFn =
    for<'a> fn(&'a SuiteContext) -> Pin<Box<dyn Future<Output = E2eResult<()>> + Send + 'a>>;

/// Registered E2E suite descriptor.
pub struct SuiteDef {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub description: &'static str,
    pub run: SuiteFn,
}

/// Outcome of a single suite execution.
#[derive(Debug)]
pub struct SuiteOutcome {
    pub name: String,
    pub description: String,
    pub checks_passed: usize,
    pub elapsed: Duration,
    pub error: Option<String>,
}

/// Assert helper that returns a descriptive `Err(String)`.
#[macro_export]
macro_rules! ensure {
    ($cond:expr, $($arg:tt)+) => {
        if !$cond {
            return Err(format!($($arg)+));
        }
    };
}
