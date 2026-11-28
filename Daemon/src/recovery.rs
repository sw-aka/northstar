use std::time::{Duration, Instant};

extern "C" {
    fn northstar_connectivity_start();
    fn northstar_connectivity_generation() -> u64;
    fn northstar_connectivity_available() -> i32;
    fn northstar_connectivity_sleeping() -> i32;
}

#[derive(Clone, Copy)]
pub struct PathState {
    pub generation: u64,
    pub available: bool,
    pub sleeping: bool,
}
impl PathState {
    pub fn start() {
        unsafe { northstar_connectivity_start() }
    }
    pub fn read() -> Self {
        unsafe {
            Self {
                generation: northstar_connectivity_generation(),
                // Until the initial callback, let the bounded HTTPS probe decide.
                available: northstar_connectivity_available() != 0,
                sleeping: northstar_connectivity_sleeping() != 0,
            }
        }
    }
}

pub struct Retry {
    next: Instant,
    failures: u32,
}
impl Retry {
    pub fn new(now: Instant) -> Self {
        Self {
            next: now,
            failures: 0,
        }
    }
    pub fn due(&self, now: Instant) -> bool {
        now >= self.next
    }
    pub fn reset(&mut self, now: Instant) {
        self.next = now;
        self.failures = 0;
    }
    pub fn failed(&mut self, now: Instant) {
        let delay = (2u64 << self.failures.min(3)).min(15);
        self.failures = self.failures.saturating_add(1);
        self.next = now + Duration::from_secs(delay);
    }
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
