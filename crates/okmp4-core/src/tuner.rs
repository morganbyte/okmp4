//! Decides how many connections to use.
//!
//! Starts low and doubles while that clearly helps. When it stops helping it
//! goes back one step and stays there: extra connections with no gain only
//! bother the server. Any sign of throttling halves the number for good.

const INITIAL: usize = 8;
/// Doubling must raise the speed by this factor to be worth keeping.
const WORTH_IT: f64 = 1.15;

#[derive(Debug)]
pub(crate) struct Tuner {
    limit: usize,
    max: usize,
    previous: Option<(usize, f64)>,
    settled: bool,
}

impl Tuner {
    pub fn new(max: usize) -> Self {
        let max = max.max(1);
        Self {
            limit: INITIAL.min(max),
            max,
            previous: None,
            settled: false,
        }
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Feeds the speed measured with the current limit fully in use.
    pub fn sample(&mut self, speed: f64) {
        if self.settled {
            return;
        }
        if let Some((limit, before)) = self.previous
            && speed < before * WORTH_IT
        {
            self.limit = limit;
            self.settled = true;
            return;
        }
        if self.limit == self.max {
            self.settled = true;
            return;
        }
        self.previous = Some((self.limit, speed));
        self.limit = (self.limit * 2).min(self.max);
    }

    /// The server pushed back while `active` connections were open.
    pub fn throttled(&mut self, active: usize) {
        self.limit = (active.min(self.limit) / 2).max(1);
        self.settled = true;
    }

    /// The server refused one more connection than `working`.
    pub fn refused(&mut self, working: usize) {
        self.limit = self.limit.min(working).max(1);
        self.settled = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_while_it_helps_then_steps_back() {
        let mut t = Tuner::new(64);
        t.sample(10.0);
        assert_eq!(t.limit(), 16);
        t.sample(19.0);
        assert_eq!(t.limit(), 32);
        t.sample(20.0);
        assert_eq!(t.limit(), 16);
        t.sample(500.0);
        assert_eq!(t.limit(), 16);
    }

    #[test]
    fn respects_the_maximum() {
        let mut t = Tuner::new(12);
        t.sample(1.0);
        assert_eq!(t.limit(), 12);
        assert_eq!(Tuner::new(1).limit(), 1);
    }

    #[test]
    fn throttling_is_permanent() {
        let mut t = Tuner::new(16);
        t.throttled(4);
        t.sample(100.0);
        assert_eq!(t.limit(), 2);
        t.refused(0);
        assert_eq!(t.limit(), 1);
    }
}
