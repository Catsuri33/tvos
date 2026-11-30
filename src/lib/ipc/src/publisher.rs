//! Fan-out of a service's messages to its subscribers.
//!
//! `publish` only serializes the message and queues it for every
//! subscriber, so it is cheap and safe to call while holding a service's
//! own lock. One thread per publisher writes the queues out, each with a
//! write timeout: a client that stops reading is dropped instead of
//! stalling the service. Every subscriber gets every message, in order
//! (device events aren't coalesced), starting with the snapshot it was
//! subscribed with.

use crate::Connection;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// How long one write to a subscriber may block before it is dropped.
const WRITE_TIMEOUT: Duration = Duration::from_secs(1);

struct Subscriber {
    id: u64,
    /// Only the writer thread uses the connection.
    conn: Arc<Mutex<Connection>>,
    backlog: VecDeque<Arc<Vec<u8>>>,
}

#[derive(Default)]
struct Inner {
    subs: Vec<Subscriber>,
    next_id: u64,
}

#[derive(Clone)]
pub struct Publisher {
    shared: Arc<(Mutex<Inner>, Condvar)>,
}

impl Default for Publisher {
    fn default() -> Self {
        Self::new()
    }
}

fn encode<T: Serialize>(msg: &T) -> Option<Arc<Vec<u8>>> {
    match serde_json::to_vec(msg) {
        Ok(mut b) => {
            b.push(b'\n');
            Some(Arc::new(b))
        }
        Err(e) => {
            log::warn!("publish: can't encode message: {e}");
            None
        }
    }
}

impl Publisher {
    pub fn new() -> Self {
        let shared: Arc<(Mutex<Inner>, Condvar)> = Arc::default();
        let s = shared.clone();
        std::thread::Builder::new().name("publisher".into()).spawn(move || writer(s)).expect("spawn publisher");
        Self { shared }
    }

    /// Queue `msg` for every subscriber.
    pub fn publish<T: Serialize>(&self, msg: &T) {
        let Some(bytes) = encode(msg) else { return };
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap();
        if inner.subs.is_empty() {
            return;
        }
        for s in &mut inner.subs {
            s.backlog.push_back(bytes.clone());
        }
        cv.notify_one();
    }

    /// Add a subscriber (a clone of `conn` is kept): it gets `first` (the
    /// current state), then everything published from now on.
    pub fn subscribe<T: Serialize>(&self, conn: &Connection, first: &T) {
        let Some(bytes) = encode(first) else { return };
        let Ok(c) = conn.try_clone() else { return };
        let _ = c.set_write_timeout(Some(WRITE_TIMEOUT));
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap();
        inner.next_id += 1;
        let id = inner.next_id;
        inner.subs.push(Subscriber { id, conn: Arc::new(Mutex::new(c)), backlog: VecDeque::from([bytes]) });
        cv.notify_one();
    }

    #[cfg(test)]
    fn subscribers(&self) -> usize {
        self.shared.0.lock().unwrap().subs.len()
    }
}

/// One subscriber's queued messages, taken out to be written.
type Batch = (u64, Arc<Mutex<Connection>>, Vec<Arc<Vec<u8>>>);

fn writer(shared: Arc<(Mutex<Inner>, Condvar)>) {
    let (lock, cv) = &*shared;
    loop {
        // Take every queued message, then write without holding the lock.
        let work: Vec<Batch> = {
            let mut inner = lock.lock().unwrap();
            while inner.subs.iter().all(|s| s.backlog.is_empty()) {
                inner = cv.wait(inner).unwrap();
            }
            inner
                .subs
                .iter_mut()
                .filter(|s| !s.backlog.is_empty())
                .map(|s| (s.id, s.conn.clone(), s.backlog.drain(..).collect()))
                .collect()
        };
        let mut dead = Vec::new();
        for (id, conn, msgs) in work {
            let mut c = conn.lock().unwrap();
            if msgs.iter().any(|m| c.send_raw(m).is_err()) {
                dead.push(id);
            }
        }
        if !dead.is_empty() {
            lock.lock().unwrap().subs.retain(|s| !dead.contains(&s.id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn subscribers_get_snapshot_then_updates_in_order() {
        let p = Publisher::new();
        let (a, b) = UnixStream::pair().unwrap();
        let server = Connection::new(a).unwrap();
        let mut client = Connection::new(b).unwrap();
        p.subscribe(&server, &1u32);
        p.publish(&2u32);
        p.publish(&3u32);
        for want in 1..=3u32 {
            assert_eq!(client.recv::<u32>().unwrap(), Some(want));
        }
    }

    #[test]
    fn closed_subscriber_is_dropped() {
        let p = Publisher::new();
        let (a, b) = UnixStream::pair().unwrap();
        let server = Connection::new(a).unwrap();
        drop(b);
        p.subscribe(&server, &1u32);
        drop(server);
        for _ in 0..50 {
            p.publish(&2u32);
            if p.subscribers() == 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("a closed subscriber stayed");
    }
}
