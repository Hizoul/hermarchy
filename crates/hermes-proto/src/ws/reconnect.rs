//! Reconnect backoff — line-level port of mobile `ReconnectPolicy`:
//!
//! * `next_delay()` picks a uniformly random delay in
//!   `[base_ms, current_backoff_ceiling]` (mobile: `random() * ceiling`
//!   clamped to `[BACKOFF_BASE_MS, ceiling]`).
//! * `advance()` doubles the ceiling, capped at `max_ms` (mobile x2.0 → 30s).
//! * `reset()` restores the initial ceiling (armed on explicit connect and on
//!   every successful open — mobile `connect()` / `onOpen`).

use std::time::Duration;

use crate::ws::config::ReconnectConfig;

type RandomSource = Box<dyn FnMut() -> f64 + Send>;

/// Short ceiling while the server is up but not ready (ticket endpoint 5xx),
/// mobile `ReconnectPolicy.SERVER_NOT_READY_CEILING_MS`.
pub const SERVER_NOT_READY_CEILING_MS: u64 = 3_000;

/// Random source contract: returns values in `0.0..=1.0`.
pub type RandomSourceBox = RandomSource;

pub struct ReconnectPolicy {
    cfg: ReconnectConfig,
    current_ceiling: Duration,
    random: RandomSource,
}

impl std::fmt::Debug for ReconnectPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReconnectPolicy")
            .field("cfg", &self.cfg)
            .field("current_ceiling", &self.current_ceiling)
            .finish_non_exhaustive()
    }
}

impl ReconnectPolicy {
    pub fn new(cfg: ReconnectConfig) -> Self {
        Self {
            current_ceiling: Duration::from_millis(cfg.initial_ms),
            cfg,
            random: default_random(),
        }
    }

    /// Build with a deterministic random source (tests).
    pub fn with_random(cfg: ReconnectConfig, random: RandomSource) -> Self {
        let current_ceiling = Duration::from_millis(cfg.initial_ms);
        Self {
            cfg,
            current_ceiling,
            random,
        }
    }

    /// The current backoff ceiling, in milliseconds (mobile `currentBackoff`).
    pub fn current_ceiling_ms(&self) -> u64 {
        self.current_ceiling.as_millis() as u64
    }

    /// Randomly jittered delay for the next retry attempt.
    pub fn next_delay(&mut self) -> Duration {
        let ceiling_ms = self.current_ceiling.as_millis() as f64;
        if ceiling_ms <= 0.0 {
            return Duration::ZERO;
        }
        let random_value = (self.random)().clamp(0.0, 1.0);
        let delay = (random_value * ceiling_ms)
            .max(self.cfg.base_ms as f64)
            .min(ceiling_ms);
        Duration::from_millis(delay as u64)
    }

    /// Double the ceiling after a failed attempt (mobile `advance`).
    pub fn advance(&mut self) {
        self.current_ceiling = self
            .current_ceiling
            .mul_f64(self.cfg.multiplier)
            .min(Duration::from_millis(self.cfg.max_ms));
    }

    /// Booting-gateway retry (mobile 6ef0b15b): the ticket endpoint answered
    /// 5xx, so the server is reachable but not ready. Pin the ceiling to
    /// [`SERVER_NOT_READY_CEILING_MS`] instead of doubling, so retries stay a
    /// few seconds apart until the server answers (a successful open resets).
    pub fn advance_server_not_ready(&mut self) {
        self.current_ceiling = Duration::from_millis(SERVER_NOT_READY_CEILING_MS);
    }

    /// Restore the initial ceiling (mobile `reset`).
    pub fn reset(&mut self) {
        self.current_ceiling = Duration::from_millis(self.cfg.initial_ms);
    }
}

fn default_random() -> RandomSource {
    // Tiny xorshift64* — no rand dependency; seeded from the clock + address
    // space entropy. Only used for jitter, not security-relevant.
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let mut state = time | 1;
    Box::new(move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(initial_ms: u64) -> ReconnectConfig {
        ReconnectConfig {
            initial_ms,
            base_ms: 300,
            max_ms: 30_000,
            multiplier: 2.0,
        }
    }

    fn policy_with(values: Vec<f64>, initial_ms: u64) -> ReconnectPolicy {
        // Mutex<Vec<f64>> is Send; deterministic sequence, 1.0 once exhausted.
        let queue = std::sync::Mutex::new(values);
        ReconnectPolicy::with_random(
            cfg(initial_ms),
            Box::new(move || {
                let mut queue = queue.lock().unwrap();
                if queue.is_empty() {
                    1.0
                } else {
                    queue.remove(0)
                }
            }),
        )
    }

    #[test]
    fn delay_is_jittered_between_base_and_current_ceiling() {
        let mut p = policy_with(vec![0.0, 1.0], 1_000);
        assert_eq!(p.next_delay(), Duration::from_millis(300));
        assert_eq!(p.next_delay(), Duration::from_millis(1_000));
        assert_eq!(p.current_ceiling_ms(), 1_000);
    }

    #[test]
    fn advance_doubles_ceiling_and_caps() {
        let mut p = policy_with(vec![], 1_000);
        p.advance();
        assert_eq!(p.current_ceiling_ms(), 2_000);
        p.advance();
        assert_eq!(p.current_ceiling_ms(), 4_000);
        for _ in 0..10 {
            p.advance();
        }
        assert_eq!(p.current_ceiling_ms(), 30_000);
    }

    #[test]
    fn reset_restores_initial_ceiling() {
        let mut p = policy_with(vec![], 1_000);
        p.advance();
        p.advance();
        p.reset();
        assert_eq!(p.current_ceiling_ms(), 1_000);
    }

    #[test]
    fn server_not_ready_pins_short_ceiling_instead_of_doubling() {
        let mut p = policy_with(vec![], 1_000);
        for _ in 0..5 {
            p.advance_server_not_ready();
            assert_eq!(p.current_ceiling_ms(), SERVER_NOT_READY_CEILING_MS);
        }
        // A later transport failure resumes the doubling from the pinned value.
        p.advance();
        assert_eq!(p.current_ceiling_ms(), 6_000);
        p.reset();
        assert_eq!(p.current_ceiling_ms(), 1_000);
    }

    #[test]
    fn zero_ceiling_yields_zero_delay() {
        let mut p = policy_with(vec![0.5], 0);
        assert_eq!(p.next_delay(), Duration::ZERO);
        assert_eq!(p.current_ceiling_ms(), 0);
    }

    #[test]
    fn tiny_ceiling_caps_delay_at_ceiling() {
        // mobile clamp order: coerceAtLeast(BASE) THEN coerceAtMost(ceiling),
        // so a sub-base ceiling always wins; the base floor only matters for
        // ceilings above it.
        let mut p = policy_with(vec![1.0], 1);
        assert_eq!(p.next_delay(), Duration::from_millis(1));
        assert_eq!(p.current_ceiling_ms(), 1);
    }
}
