//! Everything cecd sends goes through one queue and one thread.
//!
//! A frame takes 30-40 ms on the bus (up to a second when the TV doesn't
//! acknowledge), and a key is two frames (Pressed, Released). Sent from
//! each request's own thread, a held volume key (a request every 125 ms)
//! interleaved its Pressed and Released frames with the next request's,
//! and the TV saw keys held or repeated at random. Here each request's
//! frames go out together, in the order asked, and a volume step asked
//! again while the same step still waits its turn is merged into it: the
//! volume stops when the key is let go, instead of catching up afterwards.

use crate::msg::*;
use std::collections::VecDeque;
use std::sync::mpsc::Sender;
use std::sync::{Condvar, Mutex};
use matte_ipc::CecResponse;

/// What to send.
#[derive(Debug, Clone, PartialEq)]
pub enum What {
    ActiveSource,
    Standby,
    Volume {
        up: bool,
    },
    Mute,
    /// An answer to a message received (no one waits for it).
    Reply(Vec<u8>),
}

struct Job {
    what: What,
    /// Each request's connection waiting for how it went.
    waiters: Vec<Sender<CecResponse>>,
}

#[derive(Default)]
pub struct Queue {
    jobs: Mutex<VecDeque<Job>>,
    ready: Condvar,
}

impl Queue {
    /// Queue `what`; `waiter` gets the outcome.
    pub fn push(&self, what: What, waiter: Option<Sender<CecResponse>>) {
        let Ok(mut jobs) = self.jobs.lock() else {
            return;
        };
        if matches!(what, What::Volume { .. }) {
            if let Some(job) = jobs.iter_mut().find(|j| j.what == what) {
                job.waiters.extend(waiter);
                return;
            }
        }
        jobs.push_back(Job {
            what,
            waiters: waiter.into_iter().collect(),
        });
        self.ready.notify_one();
    }

    /// The next job; blocks until there is one.
    fn pop(&self) -> Job {
        let mut jobs = self.jobs.lock().unwrap();
        loop {
            if let Some(j) = jobs.pop_front() {
                return j;
            }
            jobs = self.ready.wait(jobs).unwrap();
        }
    }

    #[cfg(test)]
    fn queued(&self) -> Vec<(What, usize)> {
        self.jobs
            .lock()
            .unwrap()
            .iter()
            .map(|j| (j.what.clone(), j.waiters.len()))
            .collect()
    }
}

/// The frames for `what`, from logical address `me`, with our physical
/// address `pa` (if the TV gave us one).
pub fn frames(what: &What, me: u8, pa: Option<u16>) -> Result<Vec<Vec<u8>>, String> {
    Ok(match what {
        What::ActiveSource => match pa {
            Some(pa) => vec![image_view_on(me), active_source(me, pa)],
            None => return Err("No physical address (is the TV connected?)".into()),
        },
        What::Standby => vec![standby(me, 0)],
        // Volume goes to the audio system if there is one, else the TV.
        What::Volume { up } => {
            let key = if *up { 0x41 } else { 0x42 };
            vec![
                user_control_pressed(me, 5, key),
                user_control_released(me, 5),
            ]
        }
        What::Mute => vec![
            user_control_pressed(me, 5, 0x43),
            user_control_released(me, 5),
        ],
        What::Reply(f) => vec![f.clone()],
    })
}

/// The transmit thread's loop: `send` sends one job's frames (all of
/// them, or up to the first that fails).
pub fn run(queue: &Queue, mut send: impl FnMut(&What) -> CecResponse) -> ! {
    loop {
        let job = queue.pop();
        let resp = send(&job.what);
        if let (What::Reply(_), CecResponse::Error { message }) = (&job.what, &resp) {
            log::debug!("reply not sent: {message}");
        }
        for w in job.waiters {
            let _ = w.send(resp.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_held_volume_key_does_not_pile_up() {
        let q = Queue::default();
        let (tx, rx) = channel();
        q.push(What::Volume { up: true }, Some(tx.clone()));
        q.push(What::Reply(vec![0x40, 0x90, 0]), None);
        q.push(What::Volume { up: true }, Some(tx.clone()));
        q.push(What::Volume { up: false }, Some(tx.clone()));
        q.push(What::Volume { up: true }, Some(tx));
        assert_eq!(
            q.queued(),
            vec![
                (What::Volume { up: true }, 3),
                (What::Reply(vec![0x40, 0x90, 0]), 0),
                (What::Volume { up: false }, 1)
            ]
        );
        // Mute is a toggle: never merged.
        q.push(What::Mute, None);
        q.push(What::Mute, None);
        assert_eq!(q.queued().len(), 5);
        drop(rx);
    }

    #[test]
    fn each_request_s_frames_go_out_together_in_order() {
        let q = Arc::new(Queue::default());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let (q2, s2) = (q.clone(), sent.clone());
        std::thread::spawn(move || {
            run(&q2, |what| {
                for f in frames(what, 4, Some(0x1000)).unwrap() {
                    s2.lock().unwrap().push(f);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                CecResponse::Ok
            })
        });
        let mut waits = Vec::new();
        for up in [true, false, true, false] {
            let (tx, rx) = channel();
            q.push(What::Volume { up }, Some(tx));
            waits.push(rx);
        }
        for rx in waits {
            assert!(matches!(rx.recv().unwrap(), CecResponse::Ok));
        }
        let sent = sent.lock().unwrap();
        // Pressed then Released, never another request's frame between.
        for pair in sent.chunks(2) {
            assert_eq!(pair[0][1], 0x44);
            assert_eq!(pair[1][1], 0x45);
        }
    }

    #[test]
    fn active_source_needs_a_physical_address() {
        assert!(frames(&What::ActiveSource, 4, None).is_err());
        assert_eq!(
            frames(&What::ActiveSource, 4, Some(0x1000)).unwrap().len(),
            2
        );
    }
}
