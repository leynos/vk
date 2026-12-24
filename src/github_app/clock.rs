//! Time and jitter as an injected dependency.
//!
//! Pacing, deadlines, token lifetimes, and timestamps all read this trait, so
//! tests advance time deterministically instead of sleeping.

use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

/// Source of wall-clock time, monotonic time, sleeping, and jitter.
pub(crate) trait Clock {
    /// Current wall-clock time, for timestamps and token expiry.
    fn now(&self) -> DateTime<Utc>;
    /// Monotonic time since the clock was created, for deadlines.
    fn elapsed(&self) -> Duration;
    /// Suspend for `duration`.
    async fn sleep(&self, duration: Duration);
    /// Choose a duration in `low..=high`.
    fn jitter(&self, low: Duration, high: Duration) -> Duration;
}

/// The process clock.
pub(crate) struct SystemClock {
    /// When the clock was created.
    started: Instant,
}

impl SystemClock {
    /// Start the clock now.
    pub(crate) fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }

    fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }

    fn jitter(&self, low: Duration, high: Duration) -> Duration {
        if high <= low {
            return low;
        }
        let spread = high.saturating_sub(low).as_nanos();
        // Pacing jitter only needs to stop concurrent watchers aligning, so
        // the sub-second part of the wall clock is random enough and needs
        // no generator dependency.
        let noise = u128::from(Utc::now().timestamp_subsec_nanos()).wrapping_mul(0x9E37_79B9);
        let bounded = noise.checked_rem(spread.saturating_add(1)).unwrap_or(0);
        let offset = u64::try_from(bounded).unwrap_or(u64::MAX);
        low + Duration::from_nanos(offset)
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! A clock that advances only when something sleeps on it.

    use std::cell::Cell;
    use std::time::Duration;

    use chrono::{DateTime, Utc};

    use super::Clock;

    /// Deterministic clock for tests.
    pub(crate) struct FakeClock {
        /// Monotonic time elapsed so far.
        elapsed: Cell<Duration>,
        /// Whether jitter takes the top of its range instead of the bottom.
        is_jitter_high: bool,
    }

    impl FakeClock {
        /// Create a clock at its epoch.
        pub(crate) const fn new() -> Self {
            Self {
                elapsed: Cell::new(Duration::ZERO),
                is_jitter_high: false,
            }
        }

        /// Create a clock whose jitter is always the most it may be.
        pub(crate) const fn with_most_jitter() -> Self {
            Self {
                elapsed: Cell::new(Duration::ZERO),
                is_jitter_high: true,
            }
        }

        /// Advance time without sleeping.
        pub(crate) fn advance(&self, duration: Duration) {
            self.elapsed.set(self.elapsed.get() + duration);
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> DateTime<Utc> {
            DateTime::<Utc>::UNIX_EPOCH + self.elapsed.get()
        }

        fn elapsed(&self) -> Duration {
            self.elapsed.get()
        }

        async fn sleep(&self, duration: Duration) {
            self.advance(duration);
            // Yield so a competing branch of a `select!` can observe the
            // advanced time, as it would after a real sleep.
            tokio::task::yield_now().await;
        }

        fn jitter(&self, low: Duration, high: Duration) -> Duration {
            if self.is_jitter_high { high } else { low }
        }
    }
}
