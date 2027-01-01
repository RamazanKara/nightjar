//! Internal to the sibling Nightjar crates.
//! Controller speaker ownership across disconnects and device changes.
//!
//! The owner of a binding follows Nonary's controller speaker rules (Nonary/moonlight-common-c and
//! Nonary/vibeshine, GPL-3.0-or-later), in Rubylight's own implementation; see `NOTICE`.

use std::sync::atomic::{AtomicU64, Ordering};

/// The next binding owner: nonzero and never repeated within the process, so a block for a
/// controller of an earlier binding or stream never plays on a later one. `None` once spent.
pub fn next_owner() -> Option<u64> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let seed = || {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |since| since.as_nanos() as u64);
        // Start low in the range so it never runs out, but differently per process.
        (((u64::from(std::process::id()) << 32) ^ nanos) >> 2) | 1
    };
    let _ = NEXT.compare_exchange(0, seed(), Ordering::AcqRel, Ordering::Acquire);
    // A compare-exchange loop: fetch_update is deprecated on new toolchains, and its
    // replacement try_update is newer than the MSRV.
    let mut owner = NEXT.load(Ordering::Acquire);
    loop {
        let next = owner.checked_add(1)?;
        match NEXT.compare_exchange_weak(owner, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(owner).filter(|owner| *owner != 0),
            Err(current) => owner = current,
        }
    }
}

/// Each slot's bound owner, 0 for none: the input queue writes it when it sends a binding and
/// the control stream reads it.
#[derive(Debug, Default)]
pub struct Owners([AtomicU64; 16]);

impl Owners {
    pub fn set(&self, slot: u8, owner: u64) {
        if let Some(cell) = self.0.get(usize::from(slot)) {
            cell.store(owner, Ordering::Release);
        }
    }

    pub fn get(&self, slot: u16) -> u64 {
        self.0
            .get(usize::from(slot))
            .map_or(0, |cell| cell.load(Ordering::Acquire))
    }
}
