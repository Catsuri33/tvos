//! A boot control that only records what it is asked, for tests.

use super::*;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct Fake {
    pub current: Option<Slot>,
    pub calls: Arc<Mutex<Vec<String>>>,
    pub fail_install: bool,
}

impl Fake {
    pub fn new(current: Slot) -> Fake {
        Fake {
            current: Some(current),
            ..Default::default()
        }
    }

    fn record(&self, s: String) {
        self.calls.lock().unwrap().push(s);
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl BootControl for Fake {
    fn name(&self) -> &'static str {
        "fake"
    }

    fn current(&self) -> Slot {
        self.current.unwrap_or(Slot::A)
    }

    fn kernel_media_type(&self) -> &'static str {
        KERNEL
    }

    fn install_kernel(&mut self, slot: Slot, layer: &[u8]) -> Result<(), String> {
        if self.fail_install {
            return Err("fake: no".into());
        }
        self.record(format!("install {} {}", slot.letter(), layer.len()));
        Ok(())
    }

    fn try_next_boot(&mut self, slot: Slot) -> Result<(), String> {
        self.record(format!("try {}", slot.letter()));
        Ok(())
    }

    fn mark_good(&mut self, slot: Slot) -> Result<(), String> {
        self.record(format!("good {}", slot.letter()));
        Ok(())
    }
}
