//! Graceful-shutdown coordination.
//!
//! A single [`Shutdown`] is created by the app and shared: the OS control
//! handler (see [`crate::windows`]), the UI and internal failures can all
//! request shutdown through a [`ShutdownHandle`]. The main loop waits on the
//! flag with a timeout so both condvar-style triggers and signal-handler
//! stores (async-signal-safe, no locks) are observed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug)]
struct Inner {
    requested: AtomicBool,
    // Locked only by non-signal paths; the signal path touches the atomic.
    wake: Mutex<()>,
    cond: Condvar,
}

/// Shutdown flag + wait primitive for the app loop.
#[derive(Debug)]
pub struct Shutdown {
    inner: Arc<Inner>,
}

/// Cheap cloneable trigger for shutdown requests.
#[derive(Debug, Clone)]
pub struct ShutdownHandle {
    inner: Arc<Inner>,
}

impl Shutdown {
    /// Create a fresh (not requested) shutdown coordinator.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                requested: AtomicBool::new(false),
                wake: Mutex::new(()),
                cond: Condvar::new(),
            }),
        }
    }

    /// Handle for requesting shutdown.
    pub fn handle(&self) -> ShutdownHandle {
        ShutdownHandle {
            inner: Arc::clone(&self.inner),
        }
    }

    /// Whether shutdown was requested.
    pub fn requested(&self) -> bool {
        self.inner.requested.load(Ordering::SeqCst)
    }

    /// Wait until shutdown is requested or `timeout` elapses. Returns true
    /// when shutdown was requested. Called in a loop by the app's main loop.
    pub fn wait_timeout(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut guard = match self.inner.wake.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        while !self.inner.requested.load(Ordering::SeqCst) {
            let now = Instant::now();
            if now >= deadline {
                return self.inner.requested.load(Ordering::SeqCst);
            }
            let (next, result) = self
                .inner
                .cond
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            guard = next;
            if result.timed_out() {
                break;
            }
        }
        self.inner.requested.load(Ordering::SeqCst)
    }
}

impl Default for Shutdown {
    fn default() -> Self {
        Self::new()
    }
}

impl ShutdownHandle {
    /// Request shutdown and wake any waiters.
    pub fn trigger(&self) {
        self.trigger_flag_only();
        let guard = self.inner.wake.lock().unwrap_or_else(|e| e.into_inner());
        drop(guard);
        self.inner.cond.notify_all();
    }

    /// Async-signal-safe variant: store the flag only. Waiters use
    /// `wait_timeout` and observe it on their next poll.
    pub fn trigger_flag_only(&self) {
        self.inner.requested.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_wakes_waiter() {
        let shutdown = Shutdown::new();
        let handle = shutdown.handle();
        let waiter = std::thread::spawn(move || shutdown.wait_timeout(Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(20));
        handle.trigger();
        assert!(waiter.join().unwrap(), "waiter should observe shutdown");
    }

    #[test]
    fn flag_only_is_observed_by_polling_wait() {
        let shutdown = Shutdown::new();
        let handle = shutdown.handle();
        handle.trigger_flag_only();
        assert!(shutdown.wait_timeout(Duration::from_millis(10)));
    }

    #[test]
    fn wait_times_out_without_trigger() {
        let shutdown = Shutdown::new();
        let started = Instant::now();
        assert!(!shutdown.wait_timeout(Duration::from_millis(30)));
        assert!(started.elapsed() >= Duration::from_millis(25));
    }
}
