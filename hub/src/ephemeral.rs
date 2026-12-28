//! Replaceable live updates have their own budget and wake only opted-in calls.
use super::*;
use std::hash::Hash;
use std::time::Instant;

const EPHEMERAL_ROOM_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_EPHEMERAL_SENDER_BYTES: usize = 256 * 1024;
pub(crate) const MAX_EPHEMERAL_ADDRESS_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_EPHEMERAL_V6_48_BYTES: usize = 4 * MAX_EPHEMERAL_ADDRESS_BYTES;
const TTL: u64 = 3000;

#[derive(Default)]
struct Listener {
    open: usize,
    ended: u64,
    arrived: Arc<Notify>,
}

struct Pending {
    at: u64,
    from_ip: IpKey,
    message: Sealed,
}

#[derive(Default)]
struct StateMap {
    listeners: HashMap<String, Listener>,
    // One credit costs 100 milliseconds. Keep at most twenty.
    pace: HashMap<(Uuid, Uuid), (u64, u64)>,
    pending: HashMap<(Uuid, Uuid), Pending>,
    bytes: usize,
    by_sender: HashMap<Uuid, usize>,
    by_address: HashMap<IpKey, usize>,
    by_v6_48: HashMap<u64, usize>,
    offset: u64,
}

fn add_bytes<K: Eq + Hash>(map: &mut HashMap<K, usize>, key: K, bytes: usize) {
    *map.entry(key).or_default() += bytes;
}

fn sub_bytes<K: Eq + Hash>(map: &mut HashMap<K, usize>, key: &K, bytes: usize) {
    if let Some(total) = map.get_mut(key) {
        *total = total.saturating_sub(bytes);
        if *total == 0 {
            map.remove(key);
        }
    }
}

pub(crate) struct Slots {
    start: Instant,
    state: Mutex<StateMap>,
    room: usize,
}

impl Default for Slots {
    fn default() -> Self {
        Self { start: Instant::now(), state: Mutex::default(), room: EPHEMERAL_ROOM_BYTES }
    }
}

pub(crate) struct Listening<'a>(&'a Slots, &'a str, pub Arc<Notify>);

impl Drop for Listening<'_> {
    fn drop(&mut self) {
        let (mut state, at) = self.0.lock();
        let listener = state.listeners.get_mut(self.1).unwrap();
        listener.open -= 1;
        listener.ended = at;
    }
}

impl Slots {
    fn lock(&self) -> (std::sync::MutexGuard<'_, StateMap>, u64) {
        let state = self.state.lock().unwrap();
        let at = self.start.elapsed().as_millis() as u64 + state.offset;
        (state, at)
    }

    pub(crate) fn listen<'a>(&'a self, device: &'a str) -> Listening<'a> {
        let (mut state, _) = self.lock();
        let listener = state.listeners.entry(device.into()).or_default();
        listener.open += 1;
        Listening(self, device, listener.arrived.clone())
    }

    pub(crate) fn post(&self, message: Sealed, from_ip: IpKey) -> Result<bool, Full> {
        let (mut state, at) = self.lock();
        state.expire(at);
        let key = (message.from, message.to);
        let (last, credit) = state.pace.entry(key).or_insert((at, 2000));
        *credit = (*credit + (at - *last)).min(2000);
        *last = at;
        if *credit < 100 { return Err(Full::Device); }
        *credit -= 100;
        let Some(listener) = state.listeners.get(&message.to.to_string())
            .filter(|l| l.open > 0 || at - l.ended < TTL) else { return Ok(false) };
        let arrived = listener.arrived.clone();
        let new_bytes = size_of(&message);
        let old = state.pending.get(&key).map(|item| (item.from_ip, size_of(&item.message)));
        let old_bytes = old.map_or(0, |(_, len)| len);
        let total_bytes = state.bytes.saturating_sub(old_bytes) + new_bytes;
        let sender_bytes = state.by_sender.get(&message.from).copied().unwrap_or(0).saturating_sub(old_bytes) + new_bytes;
        let old_for_ip = old.filter(|(ip, _)| *ip == from_ip).map_or(0, |(_, len)| len);
        let addr_bytes = state.by_address.get(&from_ip).copied().unwrap_or(0).saturating_sub(old_for_ip) + new_bytes;
        let v6_exceeded = from_ip.ipv6_prefix48().is_some_and(|p48| {
            let old_for_p48 = old.filter(|(ip, _)| ip.ipv6_prefix48() == Some(p48)).map_or(0, |(_, len)| len);
            let p48_bytes = state.by_v6_48.get(&p48).copied().unwrap_or(0).saturating_sub(old_for_p48) + new_bytes;
            p48_bytes > MAX_EPHEMERAL_V6_48_BYTES
        });
        if sender_bytes > MAX_EPHEMERAL_SENDER_BYTES {
            return Err(Full::Sender);
        }
        if addr_bytes > MAX_EPHEMERAL_ADDRESS_BYTES || v6_exceeded {
            return Err(Full::Address);
        }
        if total_bytes > self.room {
            return Err(Full::Hub);
        }
        if let Some(prev) = state.pending.remove(&key) {
            state.account_remove(prev.message.from, prev.from_ip, size_of(&prev.message));
        }
        state.account_add(message.from, from_ip, new_bytes);
        state.pending.insert(key, Pending { at, from_ip, message });
        drop(state);
        arrived.notify_waiters();
        Ok(true)
    }

    pub(crate) fn take(&self, device: &str) -> Vec<Sealed> {
        let (mut state, at) = self.lock();
        state.expire(at);
        let mut batch = Vec::new();
        let Ok(id) = Uuid::parse_str(device) else { return batch };
        let keys: Vec<_> = state.pending.keys().filter(|k| k.1 == id).take(MAX_BATCH).copied().collect();
        for key in keys {
            let item = state.pending.remove(&key).unwrap();
            state.account_remove(item.message.from, item.from_ip, size_of(&item.message));
            batch.push(item.message);
        }
        batch
    }

    pub(crate) fn tidy(&self) {
        let (mut state, at) = self.lock();
        state.expire(at);
        state.listeners.retain(|_, l| l.open > 0 || at - l.ended < 10_000);
        let StateMap { listeners, pace, .. } = &mut *state;
        pace.retain(|(_, to), (last, _)| at - *last < 10_000 || listeners.contains_key(&to.to_string()));
    }

    #[cfg(test)]
    pub(crate) fn age(&self, ms: u64) { self.lock().0.offset += ms; }
    #[cfg(test)]
    pub(crate) fn small(room: usize) -> Self { Self { room, ..Self::default() } }
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize { self.lock().0.bytes }
}

impl StateMap {
    fn account_add(&mut self, from: Uuid, from_ip: IpKey, bytes: usize) {
        self.bytes += bytes;
        add_bytes(&mut self.by_sender, from, bytes);
        add_bytes(&mut self.by_address, from_ip, bytes);
        if let Some(p48) = from_ip.ipv6_prefix48() {
            add_bytes(&mut self.by_v6_48, p48, bytes);
        }
    }

    fn account_remove(&mut self, from: Uuid, from_ip: IpKey, bytes: usize) {
        self.bytes = self.bytes.saturating_sub(bytes);
        sub_bytes(&mut self.by_sender, &from, bytes);
        sub_bytes(&mut self.by_address, &from_ip, bytes);
        if let Some(p48) = from_ip.ipv6_prefix48() {
            sub_bytes(&mut self.by_v6_48, &p48, bytes);
        }
    }

    fn expire(&mut self, at: u64) {
        let StateMap { pending, bytes, by_sender, by_address, by_v6_48, .. } = self;
        pending.retain(|_, item| {
            if at.saturating_sub(item.at) < TTL {
                return true;
            }
            let len = size_of(&item.message);
            *bytes = bytes.saturating_sub(len);
            sub_bytes(by_sender, &item.message.from, len);
            sub_bytes(by_address, &item.from_ip, len);
            if let Some(p48) = item.from_ip.ipv6_prefix48() {
                sub_bytes(by_v6_48, &p48, len);
            }
            false
        });
    }
}
