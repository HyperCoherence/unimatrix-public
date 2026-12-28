//! Sealed messages on their way, kept in memory.
//!
//! A message waits here for a few minutes at most, and both sides are waiting
//! on each other while they talk. So none of it is written to disk: if the Task
//! Hub restarts, a device that got no answer asks again.

use super::*;
use std::collections::VecDeque;
use std::hash::Hash;
use std::sync::atomic::{AtomicI64, Ordering};

pub(crate) const MAX_SENDER_BYTES: usize = 24 * 1024 * 1024;
pub(crate) const MAX_SENDER_MESSAGES: usize = 1_000;
pub(crate) const MAX_ADDRESS_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_ADDRESS_MESSAGES: usize = 2_000;
pub(crate) const MAX_V6_48_BYTES: usize = 4 * MAX_ADDRESS_BYTES;
pub(crate) const MAX_V6_48_MESSAGES: usize = 4 * MAX_ADDRESS_MESSAGES;

pub(crate) struct Mail {
    boxes: Mutex<Boxes>,
    next_id: AtomicI64,
    /// How many bytes all waiting messages together may take up.
    room: usize,
}

#[derive(Default)]
struct Boxes {
    of: HashMap<String, Mailbox>,
    bytes: usize,
    by_sender: HashMap<Uuid, (usize, usize)>,
    by_address: HashMap<IpKey, (usize, usize)>,
    by_v6_48: HashMap<u64, (usize, usize)>,
}

/// What is waiting for one device.
#[derive(Default)]
struct Mailbox {
    /// Set off when a message arrives. A call held open for the device listens to it.
    arrived: Arc<Notify>,
    waiting: VecDeque<Held>,
    bytes: usize,
}

struct Held {
    id: i64,
    from: Uuid,
    from_ip: IpKey,
    message: Arc<Sealed>,
    bytes: usize,
    at: i64,
}

/// Why a message was not taken.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Full {
    Device,
    Sender,
    Address,
    Hub,
}

pub(crate) fn size_of(message: &Sealed) -> usize {
    message.key.len() + message.content.len()
}

fn add_usage<K: Eq + Hash>(map: &mut HashMap<K, (usize, usize)>, key: K, bytes: usize) {
    let entry = map.entry(key).or_default();
    entry.0 += bytes;
    entry.1 += 1;
}

fn sub_usage<K: Eq + Hash>(map: &mut HashMap<K, (usize, usize)>, key: &K, bytes: usize) {
    if let Some(entry) = map.get_mut(key) {
        entry.0 = entry.0.saturating_sub(bytes);
        entry.1 = entry.1.saturating_sub(1);
        if entry.1 == 0 {
            map.remove(key);
        }
    }
}

fn account_remove(
    total_bytes: &mut usize,
    by_sender: &mut HashMap<Uuid, (usize, usize)>,
    by_address: &mut HashMap<IpKey, (usize, usize)>,
    by_v6_48: &mut HashMap<u64, (usize, usize)>,
    held: &Held,
) {
    *total_bytes = total_bytes.saturating_sub(held.bytes);
    sub_usage(by_sender, &held.from, held.bytes);
    sub_usage(by_address, &held.from_ip, held.bytes);
    if let Some(prefix48) = held.from_ip.ipv6_prefix48() {
        sub_usage(by_v6_48, &prefix48, held.bytes);
    }
}

impl Mailbox {
    /// Drops what has waited too long, reporting each removed item.
    fn expire(&mut self, at: i64, mut on_drop: impl FnMut(&Held)) {
        while self.waiting.front().is_some_and(|held| held.at < at - RELAY_SECONDS) {
            if let Some(held) = self.waiting.pop_front() {
                self.bytes = self.bytes.saturating_sub(held.bytes);
                on_drop(&held);
            }
        }
    }

    fn drop_where(&mut self, gone: impl Fn(&Held) -> bool, mut on_drop: impl FnMut(&Held)) {
        let mut kept = VecDeque::with_capacity(self.waiting.len());
        while let Some(held) = self.waiting.pop_front() {
            if gone(&held) {
                self.bytes = self.bytes.saturating_sub(held.bytes);
                on_drop(&held);
            } else {
                kept.push_back(held);
            }
        }
        self.waiting = kept;
    }
}

impl Mail {
    pub(crate) fn new(room: usize) -> Self {
        // Numbers start at the time, so a device confirming a message from
        // before a restart never names one from after it.
        let started = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |elapsed| elapsed.as_micros() as i64);
        Self { boxes: Mutex::default(), next_id: AtomicI64::new(started), room }
    }

    fn boxes(&self) -> std::sync::MutexGuard<'_, Boxes> {
        self.boxes.lock().expect("mail lock")
    }

    /// Keeps a message for its receiver. A call the receiver is holding open returns now.
    pub(crate) fn post(&self, message: Sealed, from_ip: IpKey) -> Result<(), Full> {
        let (from, to, bytes, at) = (message.from, message.to.to_string(), size_of(&message), now());
        let arrived = {
            let mut boxes = self.boxes();
            let Boxes { of, bytes: total, by_sender, by_address, by_v6_48 } = &mut *boxes;
            let mailbox = of.entry(to).or_default();
            mailbox.expire(at, |held| account_remove(total, by_sender, by_address, by_v6_48, held));
            if mailbox.waiting.len() >= MAX_WAITING_MESSAGES || mailbox.bytes + bytes > MAX_WAITING_BYTES {
                return Err(Full::Device);
            }
            let (sender_bytes, sender_count) = by_sender.get(&from).copied().unwrap_or_default();
            if sender_count >= MAX_SENDER_MESSAGES || sender_bytes + bytes > MAX_SENDER_BYTES {
                return Err(Full::Sender);
            }
            let (addr_bytes, addr_count) = by_address.get(&from_ip).copied().unwrap_or_default();
            if addr_count >= MAX_ADDRESS_MESSAGES || addr_bytes + bytes > MAX_ADDRESS_BYTES {
                return Err(Full::Address);
            }
            if let Some(prefix48) = from_ip.ipv6_prefix48() {
                let (p48_bytes, p48_count) = by_v6_48.get(&prefix48).copied().unwrap_or_default();
                if p48_count >= MAX_V6_48_MESSAGES || p48_bytes + bytes > MAX_V6_48_BYTES {
                    return Err(Full::Address);
                }
            }
            if *total + bytes > self.room {
                return Err(Full::Hub);
            }
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            mailbox.waiting.push_back(Held { id, from, from_ip, message: Arc::new(message), bytes, at });
            mailbox.bytes += bytes;
            *total += bytes;
            add_usage(by_sender, from, bytes);
            add_usage(by_address, from_ip, bytes);
            if let Some(prefix48) = from_ip.ipv6_prefix48() {
                add_usage(by_v6_48, prefix48, bytes);
            }
            mailbox.arrived.clone()
        };
        arrived.notify_waiters();
        Ok(())
    }

    /// Forgets the messages a device says have arrived, and returns what its calls listen to.
    pub(crate) fn confirm(&self, device: &str, received: &[i64]) -> Arc<Notify> {
        let received: HashSet<i64> = if received.is_empty() {
            HashSet::new()
        } else {
            received.iter().copied().collect()
        };
        let mut boxes = self.boxes();
        let Boxes { of, bytes: total, by_sender, by_address, by_v6_48 } = &mut *boxes;
        if !of.contains_key(device) {
            of.insert(device.to_string(), Mailbox::default());
        }
        let mailbox = of.get_mut(device).expect("placed just now");
        if !received.is_empty() {
            mailbox.drop_where(
                |held| received.contains(&held.id),
                |held| account_remove(total, by_sender, by_address, by_v6_48, held),
            );
        }
        mailbox.arrived.clone()
    }

    /// What is waiting for a device right now.
    pub(crate) fn look(&self, device: &str) -> Vec<RelayItem> {
        let found: Vec<(i64, Arc<Sealed>)> = {
            let mut boxes = self.boxes();
            let Boxes { of, bytes: total, by_sender, by_address, by_v6_48 } = &mut *boxes;
            let Some(mailbox) = of.get_mut(device) else { return Vec::new() };
            mailbox.expire(now(), |held| account_remove(total, by_sender, by_address, by_v6_48, held));
            mailbox.waiting.iter().take(MAX_BATCH).map(|held| (held.id, held.message.clone())).collect()
        };
        // Copied outside the lock, so a large message holds nobody else up.
        found.into_iter().map(|(id, message)| RelayItem { id, message: (*message).clone() }).collect()
    }

    /// Hands a device what is waiting for it. A message stays until the device
    /// says, in its next call, that it arrived. With `wait`, the call is held
    /// until there is something to hand over.
    pub(crate) async fn collect(&self, device: &str, received: &[i64], wait: bool) -> Vec<RelayItem> {
        let arrived = self.confirm(device, received);
        let notified = arrived.notified();
        tokio::pin!(notified);
        // Listening starts before looking, so a message that arrives in between is not missed.
        notified.as_mut().enable();
        let found = self.look(device);
        if !found.is_empty() || !wait {
            return found;
        }
        let _ = tokio::time::timeout(Duration::from_secs(WAIT_SECONDS), notified).await;
        self.look(device)
    }

    /// Drops what has waited too long, and the place of every device that has
    /// nothing waiting and no call open.
    pub(crate) fn tidy(&self) {
        let at = now();
        let mut boxes = self.boxes();
        let Boxes { of, bytes: total, by_sender, by_address, by_v6_48 } = &mut *boxes;
        of.retain(|_, mailbox| {
            mailbox.expire(at, |held| account_remove(total, by_sender, by_address, by_v6_48, held));
            !mailbox.waiting.is_empty() || Arc::strong_count(&mailbox.arrived) > 1
        });
    }

    /// How many messages are waiting, how many bytes they take up, and for how many devices a place is kept.
    #[cfg(test)]
    pub(crate) fn holding(&self) -> (usize, usize, usize) {
        let boxes = self.boxes();
        (boxes.of.values().map(|mailbox| mailbox.waiting.len()).sum(), boxes.bytes, boxes.of.len())
    }

    /// Makes every waiting message this many seconds older.
    #[cfg(test)]
    pub(crate) fn age(&self, seconds: i64) {
        for mailbox in self.boxes().of.values_mut() {
            mailbox.waiting.iter_mut().for_each(|held| held.at -= seconds);
        }
    }
}
