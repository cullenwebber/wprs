//! Thread-safe brute-force rate limiter, IP lockout table, and recent security event log.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum number of recent security events retained in memory / `wp_options`.
const MAX_EVENTS: usize = 50;
/// Maximum number of tracked IP buckets in memory to bound RAM under distributed floods.
const MAX_TRACKED_IPS: usize = 4096;
/// Maximum number of active lockout entries retained in memory.
const MAX_LOCKOUTS: usize = MAX_TRACKED_IPS;

/// Active lockout record for an IP address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockoutEntry {
    pub ip: String,
    pub username: String,
    pub source: String,
    pub failed_attempts: u32,
    pub locked_at: u64,
    pub expires_at: u64,
}

impl LockoutEntry {
    /// Whole minutes remaining (rounded up, minimum 1 while active).
    pub fn remaining_mins(&self, now: u64) -> u64 {
        if self.expires_at <= now {
            0
        } else {
            (self.expires_at - now).div_ceil(60)
        }
    }
}

/// Recent security event displayed in the Security admin dashboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityEvent {
    pub timestamp: u64,
    pub ip: String,
    pub username: String,
    pub source: String,
    pub action: String,
}

/// Outcome of recording a failed authentication attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailureOutcome {
    /// Still under the lockout threshold (`attempts_used`, `max_attempts`).
    Recorded { attempts: u32, max_attempts: u32 },
    /// Threshold reached or exceeded; IP is now locked out.
    LockedOut { remaining_mins: u64 },
}

#[derive(Debug, Default)]
struct LimiterState {
    /// Per-IP timestamps (unix seconds) of recent failed attempts.
    attempts: HashMap<String, Vec<u64>>,
    /// Currently active IP lockouts keyed by IP string.
    lockouts: HashMap<String, LockoutEntry>,
    /// Bounded ring buffer of recent security events (newest first).
    events: VecDeque<SecurityEvent>,
}

/// Shared brute-force rate limiter held in server state.
#[derive(Debug, Default)]
pub struct SecurityLimiter {
    active_lockouts: AtomicUsize,
    inner: Mutex<LimiterState>,
}

impl SecurityLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Current Unix timestamp in seconds.
    pub fn now_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    /// Check whether `ip` is currently locked out at `now`.
    /// Returns remaining minutes if locked out, or `None` if allowed.
    pub fn check_lockout_at(&self, ip: &str, now: u64) -> Option<u64> {
        if self.active_lockouts.load(Ordering::Acquire) == 0 {
            return None;
        }
        let ip = normalize_ip(ip)?;
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let expired = guard
            .lockouts
            .get(&ip)
            .is_some_and(|entry| entry.expires_at <= now);
        if expired {
            guard.lockouts.remove(&ip);
            self.active_lockouts
                .store(guard.lockouts.len(), Ordering::Release);
            return None;
        }
        guard
            .lockouts
            .get(&ip)
            .map(|entry| entry.remaining_mins(now))
    }

    /// Check whether `ip` is currently locked out right now.
    pub fn check_lockout(&self, ip: &str) -> Option<u64> {
        if self.active_lockouts.load(Ordering::Acquire) == 0 {
            return None;
        }
        self.check_lockout_at(ip, Self::now_secs())
    }

    /// Record a failed authentication attempt for `ip` at `now`.
    #[allow(clippy::too_many_arguments)]
    pub fn record_failure_at(
        &self,
        ip: &str,
        username: &str,
        source: &str,
        max_attempts: u32,
        window_mins: u32,
        lockout_mins: u32,
        now: u64,
    ) -> FailureOutcome {
        let max_attempts = max_attempts.clamp(1, 100);
        let window_secs = u64::from(window_mins.clamp(1, 1440)) * 60;
        let lockout_secs = u64::from(lockout_mins.clamp(1, 10080)) * 60;
        let ip = normalize_ip(ip).unwrap_or_else(|| "unknown".into());
        let clean_user = sanitize_short(username, 64);

        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        prune_expired(&mut guard, now, window_secs);
        self.active_lockouts
            .store(guard.lockouts.len(), Ordering::Release);

        if let Some(existing) = guard.lockouts.get(&ip) {
            let remaining = existing.remaining_mins(now);
            push_event(
                &mut guard.events,
                SecurityEvent {
                    timestamp: now,
                    ip: ip.clone(),
                    username: clean_user,
                    source: source.to_owned(),
                    action: format!("blocked (locked out, {remaining}m left)"),
                },
            );
            return FailureOutcome::LockedOut {
                remaining_mins: remaining,
            };
        }

        if guard.attempts.len() >= MAX_TRACKED_IPS && !guard.attempts.contains_key(&ip) {
            // Evict oldest empty/stale buckets if under a distributed flood.
            guard.attempts.retain(|_, ts| {
                ts.last()
                    .is_some_and(|&last| now.saturating_sub(last) <= window_secs)
            });
            if guard.attempts.len() >= MAX_TRACKED_IPS
                && let Some(first_key) = guard.attempts.keys().next().cloned()
            {
                guard.attempts.remove(&first_key);
            }
        }

        let bucket = guard.attempts.entry(ip.clone()).or_default();
        bucket.retain(|&ts| now.saturating_sub(ts) <= window_secs);
        bucket.push(now);
        let count = bucket.len() as u32;

        if count >= max_attempts {
            guard.attempts.remove(&ip);
            let entry = LockoutEntry {
                ip: ip.clone(),
                username: clean_user.clone(),
                source: source.to_owned(),
                failed_attempts: count,
                locked_at: now,
                expires_at: now.saturating_add(lockout_secs),
            };
            let remaining = entry.remaining_mins(now);
            if guard.lockouts.len() >= MAX_LOCKOUTS && !guard.lockouts.contains_key(&ip) {
                guard
                    .lockouts
                    .retain(|_, existing| existing.expires_at > now);
                while guard.lockouts.len() >= MAX_LOCKOUTS {
                    let Some(evict_key) = guard
                        .lockouts
                        .iter()
                        .min_by_key(|(_, existing)| (existing.expires_at, existing.locked_at))
                        .map(|(k, _)| k.clone())
                    else {
                        break;
                    };
                    guard.lockouts.remove(&evict_key);
                }
            }
            guard.lockouts.insert(ip.clone(), entry);
            self.active_lockouts
                .store(guard.lockouts.len(), Ordering::Release);
            push_event(
                &mut guard.events,
                SecurityEvent {
                    timestamp: now,
                    ip,
                    username: clean_user,
                    source: source.to_owned(),
                    action: format!("locked out for {lockout_mins}m after {count} failed attempts"),
                },
            );
            FailureOutcome::LockedOut {
                remaining_mins: remaining,
            }
        } else {
            push_event(
                &mut guard.events,
                SecurityEvent {
                    timestamp: now,
                    ip,
                    username: clean_user,
                    source: source.to_owned(),
                    action: format!("failed attempt ({count}/{max_attempts})"),
                },
            );
            FailureOutcome::Recorded {
                attempts: count,
                max_attempts,
            }
        }
    }

    /// Record a failed attempt using the current wall clock.
    pub fn record_failure(
        &self,
        ip: &str,
        username: &str,
        source: &str,
        max_attempts: u32,
        window_mins: u32,
        lockout_mins: u32,
    ) -> FailureOutcome {
        self.record_failure_at(
            ip,
            username,
            source,
            max_attempts,
            window_mins,
            lockout_mins,
            Self::now_secs(),
        )
    }

    /// Record a non-login security block event (e.g. XML-RPC or login lockout reject).
    pub fn record_block(&self, ip: &str, username: &str, source: &str, action: &str) {
        let now = Self::now_secs();
        let ip = normalize_ip(ip).unwrap_or_else(|| "unknown".into());
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        push_event(
            &mut guard.events,
            SecurityEvent {
                timestamp: now,
                ip,
                username: sanitize_short(username, 64),
                source: source.to_owned(),
                action: action.to_owned(),
            },
        );
    }

    /// Clear accumulated failed attempts for `ip` after a successful login.
    pub fn clear_failures(&self, ip: &str) {
        let Some(ip) = normalize_ip(ip) else {
            return;
        };
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.attempts.remove(&ip);
    }

    /// Immediately unlock a single IP address. Returns `true` if a lockout was removed.
    pub fn unlock_ip(&self, ip: &str) -> bool {
        let Some(ip) = normalize_ip(ip) else {
            return false;
        };
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.attempts.remove(&ip);
        let removed = guard.lockouts.remove(&ip).is_some();
        if removed {
            self.active_lockouts
                .store(guard.lockouts.len(), Ordering::Release);
        }
        removed
    }

    /// Clear all active lockouts and attempt counters.
    pub fn clear_all_lockouts(&self) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let count = guard.lockouts.len();
        guard.lockouts.clear();
        guard.attempts.clear();
        self.active_lockouts.store(0, Ordering::Release);
        count
    }

    /// Clear the recent event log.
    pub fn clear_events(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.events.clear();
    }

    /// Snapshot all currently active (unexpired) lockouts, newest first.
    pub fn active_lockouts(&self) -> Vec<LockoutEntry> {
        let now = Self::now_secs();
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.lockouts.retain(|_, entry| entry.expires_at > now);
        self.active_lockouts
            .store(guard.lockouts.len(), Ordering::Release);
        let mut list: Vec<LockoutEntry> = guard.lockouts.values().cloned().collect();
        list.sort_by_key(|a| std::cmp::Reverse(a.locked_at));
        list
    }

    /// Snapshot recent security events (newest first).
    pub fn recent_events(&self) -> Vec<SecurityEvent> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.events.iter().cloned().collect()
    }
}

fn prune_expired(state: &mut LimiterState, now: u64, window_secs: u64) {
    state.lockouts.retain(|_, entry| entry.expires_at > now);
    state.attempts.retain(|_, ts| {
        ts.retain(|&t| now.saturating_sub(t) <= window_secs);
        !ts.is_empty()
    });
}

fn push_event(events: &mut VecDeque<SecurityEvent>, event: SecurityEvent) {
    events.push_front(event);
    while events.len() > MAX_EVENTS {
        events.pop_back();
    }
}

fn canonicalize_ip(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                v4.to_string()
            } else {
                let segs = v6.segments();
                let prefix = Ipv6Addr::new(segs[0], segs[1], segs[2], segs[3], 0, 0, 0, 0);
                format!("{prefix}/64")
            }
        }
    }
}

fn normalize_ip(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(prefix_str) = trimmed.strip_suffix("/64")
        && let Ok(v6) = prefix_str.parse::<Ipv6Addr>()
    {
        return Some(canonicalize_ip(IpAddr::V6(v6)));
    }
    let parsed = trimmed
        .parse::<IpAddr>()
        .ok()
        .or_else(|| trimmed.parse::<SocketAddr>().ok().map(|sa| sa.ip()))
        .or_else(|| {
            let unbracketed = trimmed
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .unwrap_or(trimmed);
            let without_zone = unbracketed.split('%').next().unwrap_or(unbracketed);
            without_zone.parse::<IpAddr>().ok()
        });
    if let Some(ip) = parsed {
        return Some(canonicalize_ip(ip));
    }
    let sanitized: String = trimmed
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect::<String>()
        .to_ascii_lowercase();
    if sanitized.is_empty() {
        None
    } else {
        Some(sanitized)
    }
}

fn sanitize_short(raw: &str, max: usize) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ip_canonicalization_normalizes_ipv4_mapped_and_ipv6_prefix() {
        assert_eq!(
            normalize_ip("::ffff:203.0.113.5").as_deref(),
            Some("203.0.113.5")
        );
        assert_eq!(
            normalize_ip("203.0.113.5:54321").as_deref(),
            Some("203.0.113.5")
        );
        assert_eq!(
            normalize_ip("2001:0db8:0000:0000::1").as_deref(),
            Some("2001:db8::/64")
        );
        assert_eq!(
            normalize_ip("2001:DB8::abcd:1234").as_deref(),
            Some("2001:db8::/64")
        );
        assert_eq!(
            normalize_ip("[2001:db8::5]:443").as_deref(),
            Some("2001:db8::/64")
        );
        assert_eq!(
            normalize_ip("2001:db8::/64").as_deref(),
            Some("2001:db8::/64")
        );
    }

    #[test]
    fn ipv6_variants_and_ipv4_mapped_share_attempts_and_lockout() {
        let lim = SecurityLimiter::new();
        // IPv4-mapped IPv6 and plain IPv4 share one bucket.
        assert_eq!(
            lim.record_failure_at("::ffff:198.51.100.7", "admin", "login", 2, 15, 30, 1000),
            FailureOutcome::Recorded {
                attempts: 1,
                max_attempts: 2
            }
        );
        assert_eq!(
            lim.record_failure_at("198.51.100.7", "admin", "login", 2, 15, 30, 1005),
            FailureOutcome::LockedOut { remaining_mins: 30 }
        );
        assert_eq!(lim.check_lockout_at("::ffff:198.51.100.7", 1010), Some(30));
        assert!(lim.unlock_ip("198.51.100.7"));
        assert_eq!(lim.check_lockout_at("::ffff:198.51.100.7", 1010), None);

        // Distinct addresses within the same IPv6 /64 and non-canonical hex encodings share one bucket.
        assert_eq!(
            lim.record_failure_at("2001:0db8::1", "admin", "login", 3, 15, 30, 2000),
            FailureOutcome::Recorded {
                attempts: 1,
                max_attempts: 3
            }
        );
        assert_eq!(
            lim.record_failure_at("2001:DB8:0000:0000::2", "admin", "login", 3, 15, 30, 2005),
            FailureOutcome::Recorded {
                attempts: 2,
                max_attempts: 3
            }
        );
        assert_eq!(
            lim.record_failure_at("2001:db8::ffff:9999", "admin", "login", 3, 15, 30, 2010),
            FailureOutcome::LockedOut { remaining_mins: 30 }
        );
        assert_eq!(lim.check_lockout_at("2001:db8::dead:beef", 2015), Some(30));
        // Unlocking by the stored /64 label (as submitted by the admin UI) works.
        assert!(lim.unlock_ip("2001:db8::/64"));
        assert_eq!(lim.check_lockout_at("2001:db8::1", 2015), None);
    }

    #[test]
    fn lockouts_map_is_capped_with_oldest_expiry_eviction_and_atomic_sync() {
        let lim = SecurityLimiter::new();
        let base_now = 10_000u64;

        // First insert an entry with a shorter lockout (5 mins) so it expires earliest
        // while still active at the end of the loop (which advances time by ~4121s).
        // Use 80m for the first entry and 120m for the rest so all entries remain unexpired
        // and the capacity eviction specifically evicts the earliest-expiring entry.
        assert_eq!(
            lim.record_failure_at("10.0.0.0", "u", "login", 1, 15, 80, base_now),
            FailureOutcome::LockedOut { remaining_mins: 80 }
        );

        // Fill up to MAX_LOCKOUTS + 25 with longer (120m = 7200s) lockouts.
        for i in 1..=(MAX_LOCKOUTS + 25) {
            let a = ((i >> 16) & 0xff) as u8;
            let b = ((i >> 8) & 0xff) as u8;
            let c = (i & 0xff) as u8;
            let ip = format!("10.{a}.{b}.{c}");
            let outcome =
                lim.record_failure_at(&ip, "u", "login", 1, 15, 120, base_now + (i as u64));
            assert!(matches!(outcome, FailureOutcome::LockedOut { .. }));
        }

        let guard = lim.inner.lock().unwrap();
        assert_eq!(guard.lockouts.len(), MAX_LOCKOUTS);
        assert_eq!(lim.active_lockouts.load(Ordering::Acquire), MAX_LOCKOUTS);
        // The earliest-expiring entry ("10.0.0.0") must have been evicted.
        assert!(!guard.lockouts.contains_key("10.0.0.0"));
        drop(guard);
    }
}
