//! Whether each Meshnet device really answers, and which path it may use.
//!
//! A WireGuard handshake says little: a device can hear this Mac through the
//! relay while it sends its replies to a direct address that no longer exists.
//! Nord's client leaves such an address only after about 30 s without hearing
//! anything, so retrying keeps it stuck. An answered ping proves both ways.
//!
//! Every device starts on the relay. Once it answers, it may try direct. If it
//! stops answering it returns to the relay, and if that does not help this Mac
//! stays silent towards that device long enough for it to give up the address.
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use telio_crypto::PublicKey;

const fn seconds(value: u64) -> Duration {
    Duration::from_secs(value)
}
/// Longer than the 30 s after which Nord's client returns to the relay.
const SILENCE: Duration = seconds(45);
/// Unanswered pings for this long mean that contact is lost.
const LOST_AFTER: Duration = seconds(10);
/// How long the relay gets to restore contact before the silence.
const RELAY_TRIAL: Duration = seconds(15);
const MAX_SILENCES: u32 = 2;
/// A device unreachable for this long starts over when it comes back.
const FORGET_SILENCES: Duration = seconds(180);
/// A stable relay comes before the first direct attempt.
const DIRECT_DELAY: Duration = seconds(60);
const DIRECT_TRIAL: Duration = seconds(180);
const DIRECT_PROVEN: Duration = seconds(600);
/// Contact restored within this time blames the direct path. A device that was
/// asleep for longer does not.
const BLAME_WINDOW: Duration = seconds(300);

/// Facts about one device at the time of a poll.
#[derive(Clone, Copy, Debug)]
pub struct Observation {
    /// The library completed a recent handshake.
    pub connected: bool,
    /// The connection uses a direct path.
    pub direct: bool,
    pub may_silence: bool,
    /// Data arrives from the device, so it is not stuck.
    pub receiving: bool,
    pub allow_direct: bool,
    /// Traffic is flowing: do not start a direct attempt now.
    pub busy: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Waiting { since: Instant },
    Answering,
    Silent { until: Instant },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direct {
    /// `None` waits for the device to answer first.
    Held { until: Option<Instant> },
    Allowed { since: Instant },
}
#[derive(Clone, Copy, Debug)]
struct Lost {
    at: Instant,
    direct_allowed: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Contact {
    Checking,
    Answering,
    /// This Mac is silent on purpose, so that the device drops a dead address.
    Waiting,
    NoAnswer,
    /// It never answered a ping. Its settings may block pings.
    Unverified,
}
pub struct PeerHealth {
    phase: Phase,
    direct: Direct,
    /// It has answered a ping before, so silence is a real failure.
    answers: bool,
    unanswered_since: Option<Instant>,
    next_ping: Instant,
    silences: u32,
    direct_failures: u32,
    direct_since: Option<Instant>,
    disconnected_since: Option<Instant>,
    lost: Option<Lost>,
}
impl PeerHealth {
    pub fn new(now: Instant, answers: bool) -> Self {
        Self {
            phase: Phase::Waiting { since: now },
            direct: Direct::Held { until: None },
            answers,
            unanswered_since: None,
            next_ping: now,
            silences: 0,
            direct_failures: 0,
            direct_since: None,
            disconnected_since: None,
            lost: None,
        }
    }
    /// Advance to `now`. Returns whether to send a ping.
    pub fn poll(&mut self, now: Instant, seen: Observation) -> bool {
        if let Phase::Silent { until } = self.phase {
            if now < until && seen.may_silence {
                return false;
            }
            self.wait(now);
        }
        if !seen.allow_direct {
            self.direct = Direct::Held { until: Some(now) };
        }
        if !seen.connected {
            if self.phase == Phase::Answering {
                self.lose(now);
            }
            self.wait(now);
            self.direct_since = None;
            self.disconnected_since.get_or_insert(now);
            return false;
        }
        if let Some(since) = self.disconnected_since.take() {
            if now - since >= FORGET_SILENCES {
                self.silences = 0;
            }
        }
        if self.phase == Phase::Answering
            && self.unanswered_since.is_some_and(|since| now - since >= LOST_AFTER)
        {
            self.lose(now);
            self.wait(now);
        }
        if let Phase::Waiting { since } = self.phase {
            if now - since >= RELAY_TRIAL && self.answers {
                if seen.receiving {
                    // It works, but no longer answers pings.
                    self.answers = false;
                    self.silences = 0;
                } else if self.silences >= MAX_SILENCES {
                    // Silence does not help. Wait for it to answer again.
                    self.answers = false;
                } else if seen.may_silence {
                    self.phase = Phase::Silent { until: now + SILENCE };
                    self.silences += 1;
                    return false;
                }
            }
        }
        self.update_direct(now, seen);
        if now < self.next_ping {
            return false;
        }
        self.unanswered_since.get_or_insert(now);
        // Repeat soon until an answer sets the calmer pace.
        self.next_ping = now
            + match self.phase {
                Phase::Waiting { since } if now - since >= seconds(30) => seconds(60),
                _ => seconds(2),
            };
        true
    }
    pub fn answered(&mut self, now: Instant) {
        self.answers = true;
        self.unanswered_since = None;
        let trying = matches!(self.direct, Direct::Allowed { since } if now - since < DIRECT_TRIAL);
        let watch_closely = trying || self.direct_since.is_some();
        self.next_ping = now + seconds(if watch_closely { 5 } else { 25 });
        if self.phase == Phase::Answering {
            return;
        }
        self.phase = Phase::Answering;
        self.silences = 0;
        let lost = self.lost.take();
        if lost.is_some_and(|lost| lost.direct_allowed && now - lost.at < BLAME_WINDOW) {
            self.direct_failures += 1;
            let hours = [1, 6, 24][self.direct_failures.min(3) as usize - 1];
            self.direct = Direct::Held { until: Some(now + seconds(hours * 3600)) };
        } else if self.direct == (Direct::Held { until: None }) {
            self.direct = Direct::Held { until: Some(now + DIRECT_DELAY) };
        }
    }
    /// End a silence early.
    pub fn wake(&mut self, now: Instant) {
        if self.silent() {
            self.wait(now);
        }
    }
    /// Whether the device is known to answer pings.
    pub fn answers(&self) -> bool {
        self.answers
    }
    pub fn silent(&self) -> bool {
        matches!(self.phase, Phase::Silent { .. })
    }
    pub fn direct_allowed(&self) -> bool {
        matches!(self.direct, Direct::Allowed { .. })
    }
    /// Seconds until this Mac contacts the device again.
    pub fn retry_in(&self, now: Instant) -> Option<u64> {
        match self.phase {
            Phase::Silent { until } => Some(until.saturating_duration_since(now).as_secs_f64().ceil() as u64),
            _ => None,
        }
    }
    pub fn contact(&self, now: Instant) -> Contact {
        match self.phase {
            Phase::Answering => Contact::Answering,
            Phase::Silent { .. } => Contact::Waiting,
            Phase::Waiting { since } if now - since < RELAY_TRIAL => Contact::Checking,
            Phase::Waiting { .. } if self.answers || self.silences > 0 => Contact::NoAnswer,
            Phase::Waiting { .. } => Contact::Unverified,
        }
    }
    fn wait(&mut self, now: Instant) {
        self.phase = Phase::Waiting { since: now };
        self.unanswered_since = None;
        self.next_ping = now;
    }
    fn lose(&mut self, now: Instant) {
        let direct_allowed = self.direct_allowed();
        self.lost = Some(Lost { at: now, direct_allowed });
        if direct_allowed {
            self.direct = Direct::Held { until: None };
        }
    }
    fn update_direct(&mut self, now: Instant, seen: Observation) {
        if !seen.direct {
            self.direct_since = None;
        } else if now - *self.direct_since.get_or_insert(now) >= DIRECT_PROVEN {
            self.direct_failures = 0;
        }
        if let Direct::Held { until: Some(until) } = self.direct {
            if seen.allow_direct && !seen.busy && self.phase == Phase::Answering && now >= until {
                self.direct = Direct::Allowed { since: now };
                self.next_ping = now;
            }
        }
    }
}

/// Which devices send more than handshakes and keepalives.
#[derive(Default)]
pub struct Receiving {
    next: Option<Instant>,
    bytes: HashMap<PublicKey, u64>,
    last: HashMap<PublicKey, Instant>,
}
impl Receiving {
    const INTERVAL: Duration = seconds(5);
    const QUIET_BYTES: u64 = 512;
    pub fn due(&self, now: Instant) -> bool {
        self.next.is_none_or(|next| now >= next)
    }
    pub fn sample(&mut self, now: Instant, bytes: HashMap<PublicKey, u64>) {
        self.next = Some(now + Self::INTERVAL);
        self.last.retain(|key, _| bytes.contains_key(key));
        for (key, total) in &bytes {
            // The counter starts again when the device returns to the map.
            let before = self.bytes.get(key).copied().unwrap_or(*total);
            if total.saturating_sub(before) > Self::QUIET_BYTES {
                self.last.insert(*key, now);
            }
        }
        self.bytes = bytes;
    }
    pub fn from(&self, now: Instant, key: &PublicKey) -> bool {
        self.last.get(key).is_some_and(|last| now - *last < RELAY_TRIAL)
    }
}

/// Whether a transfer or a stream passes through the interface. A chat or a
/// terminal must not count: it would put off direct connections for hours.
#[derive(Default)]
pub struct MeshActivity {
    counter: crate::statistics::TrafficCounter,
    next: Option<Instant>,
    bytes: u64,
    last: Option<Instant>,
}
impl MeshActivity {
    const INTERVAL: Duration = seconds(5);
    const QUIET_BYTES: u64 = 1024 * 1024;
    const SETTLED: Duration = seconds(60);
    pub fn busy(&mut self, now: Instant, interface: &str) -> bool {
        if self.next.is_none_or(|next| now >= next) {
            self.next = Some(now + Self::INTERVAL);
            let total = self.counter.sample(Some(interface));
            let bytes = total.received_bytes + total.sent_bytes;
            if bytes - self.bytes > Self::QUIET_BYTES {
                self.last = Some(now);
            }
            self.bytes = bytes;
        }
        self.last.is_some_and(|last| now - last < Self::SETTLED)
    }
}

#[cfg(test)]
#[path = "mesh_health_tests.rs"]
mod tests;
