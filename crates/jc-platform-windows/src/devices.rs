//! When a mouse or keyboard was last plugged in or unplugged, so the list of mice is read
//! again only after a change, not at every injected move. The capture's hook thread is told by
//! Windows and records it here, without a lock (R-INPUT-002); injection reads it.

use std::sync::atomic::{AtomicU64, Ordering};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

/// The tick count of the last change, or 0 while no one watches for changes.
static CHANGED: AtomicU64 = AtomicU64::new(0);

/// How long after a change the list may still be catching up with it, in milliseconds.
const SETTLES_IN: u64 = 2_000;

fn now() -> u64 {
    // SAFETY: GetTickCount64 has no preconditions.
    unsafe { GetTickCount64() }.max(1)
}

/// While alive, changes are being recorded with [`changed`].
#[derive(Debug)]
pub(crate) struct Watching(());

impl Watching {
    /// Starts counting on the caller to record each change.
    pub(crate) fn new() -> Self {
        CHANGED.store(now(), Ordering::Release);
        Self(())
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        CHANGED.store(0, Ordering::Release);
    }
}

/// A mouse or keyboard came or went.
pub(crate) fn changed() {
    CHANGED.store(now(), Ordering::Release);
}

/// What a device list read now is good for: until this answers something else. `None` when
/// it must be read again each time, because no one watches or a change is still settling.
pub(crate) fn settled() -> Option<u64> {
    settled_at(CHANGED.load(Ordering::Acquire), now())
}

fn settled_at(changed: u64, now: u64) -> Option<u64> {
    (changed != 0 && now.saturating_sub(changed) >= SETTLES_IN).then_some(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_kept_only_while_watched_and_settled() {
        assert_eq!(settled_at(0, 90_000), None, "no one watches");
        assert_eq!(settled_at(5_000, 5_000 + SETTLES_IN - 1), None);
        assert_eq!(settled_at(5_000, 5_000 + SETTLES_IN), Some(5_000));
        assert_eq!(settled_at(7_000, 5_000 + SETTLES_IN), None, "changed since");
    }
}
