//! Decides when to open connections and what to do when one fails.

use std::time::Duration;

use tokio::time::Instant;

use crate::Options;
use crate::failure::{Backoff, Failure};
use crate::tuner::Tuner;

/// Time for new connections to reach full speed before measuring them.
const WARM_UP: Duration = Duration::from_millis(250);
const MEASURE: Duration = Duration::from_millis(500);

pub(crate) enum Verdict {
    /// Try again. No new connections open until the delay passes.
    Retry(Duration),
    /// Already waiting because of another connection.
    Wait,
    GiveUp,
}

pub(crate) struct Pacer {
    tuner: Tuner,
    backoff: Backoff,
    hold_until: Instant,
    meter: Meter,
    received_at_failure: u64,
}

impl Pacer {
    pub fn new(options: &Options) -> Self {
        Self {
            tuner: Tuner::new(options.connections),
            backoff: Backoff::new(options),
            hold_until: Instant::now(),
            meter: Meter::new(),
            received_at_failure: 0,
        }
    }

    pub fn limit(&self) -> usize {
        self.tuner.limit()
    }

    pub fn is_holding(&self) -> bool {
        Instant::now() < self.hold_until
    }

    /// Useful data was stored, so earlier failures no longer count.
    pub fn progressed(&mut self) {
        self.backoff.failures = 0;
    }

    /// Reacts to a failed connection. `got_data` tells whether it had received
    /// anything, `others` how many are still open, and `received` the bytes
    /// that all of them have received so far.
    pub fn failed(
        &mut self,
        failure: &Failure,
        got_data: bool,
        others: usize,
        received: u64,
    ) -> Verdict {
        let holding = self.is_holding();
        // Tells a connection limit from a general outage.
        let flowing = received > self.received_at_failure;
        self.received_at_failure = received;
        match failure {
            Failure::Throttled { .. } if !holding => self.tuner.throttled(others + 1),
            Failure::Throttled { .. } => self.tuner.refused(others),
            f if f.is_transient() => {
                if !got_data && flowing && others > 0 {
                    self.tuner.refused(others);
                }
            }
            // Rejected while others are accepted, such as a 403 for opening
            // too many connections.
            Failure::Status(_) if others > 0 => self.tuner.refused(others),
            _ => return Verdict::GiveUp,
        }
        self.meter.reset();
        // Connections that die together count as one failure.
        if holding {
            return Verdict::Wait;
        }
        match self.backoff.next(failure) {
            Some(delay) => {
                self.hold_until = Instant::now() + delay;
                Verdict::Retry(delay)
            }
            None => Verdict::GiveUp,
        }
    }

    /// Adjusts the number of connections. Call it several times per second.
    pub fn tick(&mut self, received: u64, active: usize) {
        let full = active == self.tuner.limit();
        if let Some(speed) = self.meter.measure(received, full) {
            let before = self.tuner.limit();
            self.tuner.sample(speed);
            if self.tuner.limit() != before {
                self.meter.reset();
            }
        }
    }
}

/// Measures speed over a window during which conditions did not change.
struct Meter {
    since: Instant,
    start: Option<(Instant, u64)>,
}

impl Meter {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            start: None,
        }
    }

    fn reset(&mut self) {
        *self = Self::new();
    }

    /// `full` tells whether every allowed connection is in use.
    fn measure(&mut self, received: u64, full: bool) -> Option<f64> {
        if !full {
            self.reset();
            return None;
        }
        match self.start {
            None => {
                if self.since.elapsed() >= WARM_UP {
                    self.start = Some((Instant::now(), received));
                }
                None
            }
            Some((at, _)) if at.elapsed() < MEASURE => None,
            Some((at, before)) => {
                let speed = (received - before) as f64 / at.elapsed().as_secs_f64();
                self.start = Some((Instant::now(), received));
                Some(speed)
            }
        }
    }
}
