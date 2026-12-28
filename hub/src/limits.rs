//! Network address keys, trusted proxy parsing, and in-memory fixed-window rate limits.
//!
//! Privacy invariant: client IP addresses live in memory only, are evicted by `tidy()`,
//! and are never written to SQLite or logged.

use super::*;
use axum::{
    extract::{ConnectInfo, FromRequestParts},
    http::request::Parts,
};
use std::{
    convert::Infallible,
    hash::Hash,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    str::FromStr,
    sync::atomic::{AtomicBool, Ordering},
};

/// Upper bound on keys held in any single rate-limit map so memory stays bounded under distributed floods.
const MAX_TRACKED_KEYS: usize = 50_000;

/// Logged at most once per process start if forwarding headers arrive from an untrusted peer.
static WARNED_UNTRUSTED_PROXY: AtomicBool = AtomicBool::new(false);

/// A canonical client address bucket: IPv4 `/32` (including IPv4-mapped IPv6) or IPv6 `/64`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum IpKey {
    V4(Ipv4Addr),
    /// Top 64 bits of an IPv6 address (`/64` network prefix).
    V6(u64),
}

impl IpKey {
    /// The top 48 bits of an IPv6 address (its `/48` allocation), or `None` for IPv4.
    pub(crate) fn ipv6_prefix48(&self) -> Option<u64> {
        match *self {
            IpKey::V4(_) => None,
            IpKey::V6(top64) => Some(top64 >> 16),
        }
    }
}

impl From<IpAddr> for IpKey {
    fn from(addr: IpAddr) -> Self {
        match addr {
            IpAddr::V4(v4) => IpKey::V4(v4),
            IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => IpKey::V4(v4),
                None => IpKey::V6((u128::from(v6) >> 64) as u64),
            },
        }
    }
}

fn mask_v4(prefix: u8) -> u32 {
    if prefix == 0 { 0 } else { !0u32 << (32 - prefix) }
}

fn mask_v6(prefix: u8) -> u128 {
    if prefix == 0 { 0 } else { !0u128 << (128 - prefix) }
}

/// A single IP address or CIDR range (`addr/prefix`) for IPv4 or IPv6.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cidr {
    V4 { network: u32, prefix: u8 },
    V6 { network: u128, prefix: u8 },
}

impl Cidr {
    pub(crate) fn contains(&self, ip: IpAddr) -> bool {
        match (*self, ip) {
            (Cidr::V4 { network, prefix }, IpAddr::V4(v4)) => (u32::from(v4) & mask_v4(prefix)) == network,
            (Cidr::V4 { network, prefix }, IpAddr::V6(v6)) => v6
                .to_ipv4_mapped()
                .is_some_and(|v4| (u32::from(v4) & mask_v4(prefix)) == network),
            (Cidr::V6 { network, prefix }, IpAddr::V6(v6)) => (u128::from(v6) & mask_v6(prefix)) == network,
            (Cidr::V6 { .. }, IpAddr::V4(_)) => false,
        }
    }
}

impl FromStr for Cidr {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        if let Some((addr_str, prefix_str)) = text.split_once('/') {
            let addr: IpAddr = addr_str.trim().parse().map_err(|_| format!("invalid address in CIDR: {text}"))?;
            let prefix: u8 = prefix_str.trim().parse().map_err(|_| format!("invalid prefix length in CIDR: {text}"))?;
            match addr {
                IpAddr::V4(v4) => {
                    if prefix > 32 {
                        return Err(format!("IPv4 prefix out of range (0..=32): {text}"));
                    }
                    Ok(Cidr::V4 { network: u32::from(v4) & mask_v4(prefix), prefix })
                }
                IpAddr::V6(v6) => {
                    if prefix > 128 {
                        return Err(format!("IPv6 prefix out of range (0..=128): {text}"));
                    }
                    Ok(Cidr::V6 { network: u128::from(v6) & mask_v6(prefix), prefix })
                }
            }
        } else {
            let addr: IpAddr = text.parse().map_err(|_| format!("invalid IP address: {text}"))?;
            match addr {
                IpAddr::V4(v4) => Ok(Cidr::V4 { network: u32::from(v4), prefix: 32 }),
                IpAddr::V6(v6) => Ok(Cidr::V6 { network: u128::from(v6), prefix: 128 }),
            }
        }
    }
}

/// Configured reverse proxies whose `X-Forwarded-For` header is trusted.
/// Defaults to empty (trust no proxy).
#[derive(Clone, Debug, Default)]
pub struct TrustedProxies(Vec<Cidr>);

impl TrustedProxies {
    pub fn empty() -> Self {
        Self(Vec::new())
    }

    pub fn parse(spec: &str) -> anyhow::Result<Self> {
        let mut cidrs = Vec::new();
        for entry in spec.split(',') {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                continue;
            }
            cidrs.push(trimmed.parse::<Cidr>().map_err(|error| anyhow::anyhow!("{error}"))?);
        }
        Ok(Self(cidrs))
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        self.0.iter().any(|cidr| cidr.contains(ip))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The TCP peer address of a request, extracted from `ConnectInfo<SocketAddr>`.
/// Falls back to `127.0.0.1` only when `ConnectInfo` is absent (direct unit-test calls).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Peer(pub(crate) IpAddr);

impl<S> FromRequestParts<S> for Peer
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|info| info.0.ip())
            .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
        Ok(Peer(ip))
    }
}

impl Hub {
    /// Resolves the rate-limit key for a request from `peer` and its `headers`.
    /// Ignores forwarding headers unless `peer` is in `trusted_proxies`.
    pub(crate) fn client_key(&self, peer: IpAddr, headers: &HeaderMap) -> IpKey {
        if !self.trusted_proxies.contains(peer) {
            if (headers.contains_key("x-forwarded-for") || headers.contains_key("forwarded"))
                && !WARNED_UNTRUSTED_PROXY.swap(true, Ordering::Relaxed)
            {
                tracing::warn!(
                    "forwarding headers arrived from an untrusted peer and were ignored; set HUB_TRUSTED_PROXIES if the Task Hub runs behind a reverse proxy, or clients will share one rate limit"
                );
            }
            return IpKey::from(peer);
        }
        let mut entries = Vec::new();
        for value in headers.get_all("x-forwarded-for") {
            if let Ok(text) = value.to_str() {
                entries.extend(text.split(','));
            }
        }
        for entry in entries.into_iter().rev() {
            if let Ok(ip) = entry.trim().parse::<IpAddr>() {
                if !self.trusted_proxies.contains(ip) {
                    return IpKey::from(ip);
                }
            }
        }
        IpKey::from(peer)
    }
}

fn remaining_seconds(since: i64, window: i64, at: i64) -> u64 {
    (since + window - at).max(1) as u64
}

fn prune_if_full<K: Eq + Hash + Copy>(map: &mut HashMap<K, (u32, i64)>, window: i64, at: i64) {
    if map.len() < MAX_TRACKED_KEYS {
        return;
    }
    map.retain(|_, (_, since)| at.saturating_sub(*since) < window);
    if map.len() >= MAX_TRACKED_KEYS {
        let drop_count = MAX_TRACKED_KEYS / 10;
        let victims: Vec<K> = map.keys().take(drop_count).copied().collect();
        for key in victims {
            map.remove(&key);
        }
    }
}

fn increment_entry<K: Eq + Hash + Copy>(map: &mut HashMap<K, (u32, i64)>, key: K, window: i64, at: i64) {
    if let Some(entry) = map.get_mut(&key) {
        if at.saturating_sub(entry.1) >= window {
            *entry = (1, at);
        } else {
            entry.0 = entry.0.saturating_add(1);
        }
    } else {
        prune_if_full(map, window, at);
        map.insert(key, (1, at));
    }
}

#[derive(Default)]
struct RateLimitState {
    by_address: HashMap<IpKey, (u32, i64)>,
    by_v6_48: HashMap<u64, (u32, i64)>,
}

/// Fixed-window in-memory rate limit per `IpKey`, plus a 4x cap per IPv6 `/48`.
/// Always checks both caps before incrementing either, and never increments on rejection.
pub(crate) struct RateLimit {
    limit: u32,
    window: i64,
    state: Mutex<RateLimitState>,
}

impl RateLimit {
    pub(crate) fn new(limit: u32, window: i64) -> Self {
        Self { limit, window, state: Mutex::default() }
    }

    fn check_locked(&self, state: &RateLimitState, key: IpKey, at: i64) -> Result<(), u64> {
        let mut wait: Option<u64> = None;
        if let Some(&(count, since)) = state.by_address.get(&key) {
            if at.saturating_sub(since) < self.window && count >= self.limit {
                wait = Some(remaining_seconds(since, self.window, at));
            }
        }
        if let Some(prefix48) = key.ipv6_prefix48() {
            let limit48 = self.limit.saturating_mul(4);
            if let Some(&(count, since)) = state.by_v6_48.get(&prefix48) {
                if at.saturating_sub(since) < self.window && count >= limit48 {
                    let rem = remaining_seconds(since, self.window, at);
                    wait = Some(wait.map_or(rem, |prev| prev.max(rem)));
                }
            }
        }
        match wait {
            Some(secs) => Err(secs),
            None => Ok(()),
        }
    }

    fn increment_locked(&self, state: &mut RateLimitState, key: IpKey, at: i64) {
        increment_entry(&mut state.by_address, key, self.window, at);
        if let Some(prefix48) = key.ipv6_prefix48() {
            increment_entry(&mut state.by_v6_48, prefix48, self.window, at);
        }
    }

    /// Checks whether `key` (and its IPv6 `/48`) is currently under the cap without incrementing.
    pub(crate) fn check(&self, key: IpKey, at: i64) -> Result<(), u64> {
        let state = self.state.lock().expect("rate limit lock");
        self.check_locked(&state, key, at)
    }

    /// Checks both caps and, only if both allow it, increments both.
    pub(crate) fn take(&self, key: IpKey, at: i64) -> Result<(), u64> {
        let mut state = self.state.lock().expect("rate limit lock");
        self.check_locked(&state, key, at)?;
        self.increment_locked(&mut state, key, at);
        Ok(())
    }

    /// Records one occurrence against `key` (and its IPv6 `/48`).
    pub(crate) fn record(&self, key: IpKey, at: i64) {
        let mut state = self.state.lock().expect("rate limit lock");
        self.increment_locked(&mut state, key, at);
    }

    /// Evicts expired address buckets from memory.
    pub(crate) fn tidy(&self, at: i64) {
        let mut state = self.state.lock().expect("rate limit lock");
        state.by_address.retain(|_, (_, since)| at.saturating_sub(*since) < self.window);
        state.by_v6_48.retain(|_, (_, since)| at.saturating_sub(*since) < self.window);
    }
}

/// Fixed-window hub-wide counter returning remaining seconds on rejection.
pub(crate) struct GlobalLimit {
    limit: u32,
    window: i64,
    state: Mutex<(u32, i64)>,
}

impl GlobalLimit {
    pub(crate) fn new(limit: u32, window: i64) -> Self {
        Self { limit, window, state: Mutex::new((0, 0)) }
    }

    pub(crate) fn check(&self, at: i64) -> Result<(), u64> {
        let (count, since) = *self.state.lock().expect("global limit lock");
        if count >= self.limit && at.saturating_sub(since) < self.window {
            Err(remaining_seconds(since, self.window, at))
        } else {
            Ok(())
        }
    }

    pub(crate) fn take(&self, at: i64) -> Result<(), u64> {
        let mut state = self.state.lock().expect("global limit lock");
        if state.0 == 0 || at.saturating_sub(state.1) >= self.window {
            *state = (0, at);
        }
        if state.0 >= self.limit {
            return Err(remaining_seconds(state.1, self.window, at));
        }
        state.0 += 1;
        Ok(())
    }

    pub(crate) fn record(&self, at: i64) {
        let mut state = self.state.lock().expect("global limit lock");
        if state.0 == 0 || at.saturating_sub(state.1) >= self.window {
            *state = (1, at);
        } else {
            state.0 = state.0.saturating_add(1);
        }
    }

    #[cfg(test)]
    pub(crate) fn set_for_test(&self, count: u32, at: i64) {
        *self.state.lock().expect("global limit lock") = (count, at);
    }
}
