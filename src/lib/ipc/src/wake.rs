//! Wake a service's loop when something it shows changed.
//!
//! A service's loop sleeps in `wait` until another thread calls `wake`
//! (a D-Bus signal arrived, a request changed its state, the settings file
//! changed) or until its next deadline. Wakes that come while the loop is
//! busy are merged into one: the loop looks at everything again anyway.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

#[derive(Clone, Default)]
pub struct Wake(Arc<(Mutex<bool>, Condvar)>);

impl Wake {
    pub fn new() -> Self {
        Self::default()
    }

    /// Make the next (or current) `wait` return.
    pub fn wake(&self) {
        let (woken, cv) = &*self.0;
        *woken.lock().unwrap() = true;
        cv.notify_all();
    }

    /// Sleep until woken or until `deadline` (`None`: no deadline).
    /// Returns whether it was woken.
    pub fn wait(&self, deadline: Option<Instant>) -> bool {
        let (woken, cv) = &*self.0;
        let mut w = woken.lock().unwrap();
        while !*w {
            match deadline {
                None => w = cv.wait(w).unwrap(),
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return false;
                    }
                    w = cv.wait_timeout(w, left).unwrap().0;
                }
            }
        }
        *w = false;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn wakes_merge_and_deadlines_end_the_wait() {
        let w = Wake::new();
        w.wake();
        w.wake();
        assert!(w.wait(None), "a wake before the wait isn't lost");
        let t = Instant::now();
        assert!(
            !w.wait(Some(Instant::now() + Duration::from_millis(30))),
            "two wakes, one wait"
        );
        assert!(t.elapsed() >= Duration::from_millis(30));
        let w2 = w.clone();
        let h = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            w2.wake();
        });
        assert!(w.wait(Some(Instant::now() + Duration::from_secs(5))));
        h.join().unwrap();
    }
}
