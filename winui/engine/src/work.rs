use anyhow::{Result, ensure};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Default)]
pub struct Monitor {
    cancelled: AtomicBool,
    bytes: AtomicU64,
    pub status: Mutex<(String, usize, usize)>,
}

impl Monitor {
    pub fn stop(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
    pub fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
    pub fn check(&self) -> Result<()> {
        ensure!(!self.stopped(), "Cancelled. No collection published.");
        Ok(())
    }
    pub fn at(&self, name: &str, done: usize, total: usize) -> Result<()> {
        self.check()?;
        *self.status.lock().unwrap() = (name.to_owned(), done, total);
        Ok(())
    }
    pub fn add(&self, bytes: u64) {
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
    }
    pub fn processed(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }
}
