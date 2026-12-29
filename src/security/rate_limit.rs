//! Per-IP sliding-window login brute-force protection (SPEC-09.R4).
//!
//! Maximum 5 failed attempts per 60 seconds, then HTTP 429 with exponential
//! cooldown: 60s, 120s, 300s (subsequent escalations stay at 300s).

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Window for counting failed attempts.
pub const FAILURE_WINDOW_SECS: u64 = 60;
/// Failures within the window before a cooldown is triggered.
pub const MAX_FAILURES: usize = 5;

#[derive(Debug, Default, Clone)]
struct Entry {
    failures: VecDeque<Instant>,
    cooldown_until: Option<Instant>,
    strikes: u32,
}

/// Thread-safe login rate limiter.
#[derive(Debug, Default)]
pub struct LoginRateLimiter {
    entries: Mutex<HashMap<IpAddr, Entry>>,
}

impl LoginRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    fn cooldown_secs(strikes: u32) -> u64 {
        match strikes {
            0 | 1 => 60,
            2 => 120,
            _ => 300,
        }
    }

    /// Return `Some(retry_after_secs)` when the IP is currently blocked.
    pub fn check(&self, ip: IpAddr) -> Option<u64> {
        self.check_at(ip, Instant::now())
    }

    fn check_at(&self, ip: IpAddr, now: Instant) -> Option<u64> {
        let mut entries = self.entries.lock().ok()?;
        let entry = entries.get_mut(&ip)?;
        if let Some(until) = entry.cooldown_until {
            if now < until {
                let remaining = until.duration_since(now);
                let secs = remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0);
                return Some(secs.max(1));
            }
            entry.cooldown_until = None;
        }
        None
    }

    /// Record a failed login. Returns `Some(cooldown_secs)` when this failure
    /// triggered a cooldown for subsequent attempts.
    pub fn record_failure(&self, ip: IpAddr) -> Option<u64> {
        self.record_failure_at(ip, Instant::now())
    }

    fn record_failure_at(&self, ip: IpAddr, now: Instant) -> Option<u64> {
        let mut entries = self.entries.lock().ok()?;
        if entries.len() > 4096 {
            entries.retain(|_, e| {
                e.cooldown_until.map(|u| u > now).unwrap_or(false)
                    || e.failures
                        .back()
                        .map(|t| now.duration_since(*t).as_secs() < FAILURE_WINDOW_SECS)
                        .unwrap_or(false)
            });
        }
        let entry = entries.entry(ip).or_default();
        let window = Duration::from_secs(FAILURE_WINDOW_SECS);
        while let Some(front) = entry.failures.front() {
            if now.duration_since(*front) >= window {
                entry.failures.pop_front();
            } else {
                break;
            }
        }
        // Cooldown is anchored to the start of the failure burst so a burst
        // spread over a few milliseconds still expires cleanly after exactly
        // `cooldown` seconds from its first failed attempt.
        entry.failures.push_back(now);
        if entry.failures.len() >= MAX_FAILURES {
            let anchor = entry.failures.front().copied().unwrap_or(now);
            entry.strikes = entry.strikes.saturating_add(1);
            let cooldown = Self::cooldown_secs(entry.strikes);
            entry.cooldown_until = Some(anchor + Duration::from_secs(cooldown));
            entry.failures.clear();
            return Some(cooldown);
        }
        None
    }

    /// Clear failed attempts / cooldown after a successful login.
    pub fn record_success(&self, ip: IpAddr) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(&ip);
        }
    }

    /// Reset everything (tests).
    pub fn clear(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn ip() -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10))
    }

    #[test]
    fn blocks_after_five_failures_with_exponential_cooldowns() {
        let limiter = LoginRateLimiter::new();
        let now = Instant::now();
        for i in 0..4 {
            assert_eq!(limiter.record_failure_at(ip(), now + Duration::from_millis(i)), None);
            assert_eq!(limiter.check_at(ip(), now), None);
        }
        // 5th failure triggers 60s cooldown for following attempts.
        assert_eq!(
            limiter.record_failure_at(ip(), now + Duration::from_millis(5)),
            Some(60)
        );
        assert_eq!(limiter.check_at(ip(), now + Duration::from_secs(1)), Some(59));
        assert_eq!(limiter.check_at(ip(), now + Duration::from_secs(60)), None);

        // Next burst escalates to 120s.
        let t2 = now + Duration::from_secs(61);
        for _ in 0..5 {
            limiter.record_failure_at(ip(), t2);
        }
        assert_eq!(limiter.check_at(ip(), t2 + Duration::from_secs(1)), Some(119));

        // Third burst escalates to 300s.
        let t3 = t2 + Duration::from_secs(121);
        for _ in 0..5 {
            limiter.record_failure_at(ip(), t3);
        }
        assert_eq!(limiter.check_at(ip(), t3 + Duration::from_secs(1)), Some(299));
    }

    #[test]
    fn success_and_ip_isolation() {
        let limiter = LoginRateLimiter::new();
        let now = Instant::now();
        for _ in 0..5 {
            limiter.record_failure_at(ip(), now);
        }
        assert!(limiter.check_at(ip(), now).is_some());
        let other = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 2));
        assert_eq!(limiter.check_at(other, now), None);
        limiter.record_success(ip());
        assert_eq!(limiter.check_at(ip(), now), None);
    }
}
