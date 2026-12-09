//! Command and Ctrl between a Mac and a PC of another kind (ADR-0023).
//!
//! A Mac's Command key does what Ctrl does on Windows and Linux. Keys travel as PC/AT scan
//! codes, where the Mac's Command is the `Win` key's code, so while this PC's keyboard drives
//! a peer of the other kind, [`KeySwap`] swaps the two: left `Ctrl` with left Command (`Win`),
//! and right with right. The swap happens on the PC whose keyboard is typing, from its own
//! [`Platform`] and the one the peer sent behind its hello; the PC that injects the keys does
//! nothing. Each paired PC has a switch that turns it off
//! ([`PairedPc::swap_command_ctrl`](crate::settings::PairedPc::swap_command_ctrl)).
//!
//! A key comes up as the key that went down: the swap is decided at the first `Down` and
//! kept for its auto-repeat and its `Up`, so turning the switch while a key is held leaves
//! nothing stuck.

use std::collections::{HashMap, HashSet};

use jc_proto::msg::{KeyEvent, Platform, Press, ScanCode};

use crate::settings::Fingerprint;

/// `Ctrl` and Command (`Win`), each with the key it swaps with: left, then right.
const PAIRS: [(ScanCode, ScanCode); 2] = [
    (ScanCode(0x001D), ScanCode(0xE05B)),
    (ScanCode(0xE01D), ScanCode(0xE05C)),
];

/// The key `key` becomes when Command and Ctrl swap; any other key is left as it is.
#[must_use]
pub fn swap_command_ctrl(key: ScanCode) -> ScanCode {
    PAIRS
        .iter()
        .find_map(|&(ctrl, command)| {
            if key == ctrl {
                Some(command)
            } else if key == command {
                Some(ctrl)
            } else {
                None
            }
        })
        .unwrap_or(key)
}

/// Whether Command and Ctrl swap between a PC on `mine` and one on `theirs`: when exactly one
/// of them is a Mac.
#[must_use]
pub const fn swaps_between(mine: Platform, theirs: Platform) -> bool {
    mine.is_mac() != theirs.is_mac()
}

/// The swap for this PC's keys going to its peers. See the [module docs](self).
#[derive(Debug, Clone)]
pub(super) struct KeySwap {
    /// This PC's platform.
    mine: Platform,
    /// Each peer's platform, as its last session said. A peer not in it gets no swap.
    platforms: HashMap<Fingerprint, Platform>,
    /// The peers whose switch is off.
    off: HashSet<Fingerprint>,
    /// The keys held down that went to the peer: each as typed, then as sent.
    held: Vec<(ScanCode, ScanCode)>,
}

impl KeySwap {
    pub(super) fn new(mine: Platform) -> Self {
        Self {
            mine,
            platforms: HashMap::new(),
            off: HashSet::new(),
            held: Vec::new(),
        }
    }

    pub(super) const fn mine(&self) -> Platform {
        self.mine
    }

    pub(super) fn set_platform(&mut self, peer: Fingerprint, platform: Platform) {
        self.platforms.insert(peer, platform);
    }

    pub(super) fn set_on(&mut self, peer: Fingerprint, on: bool) {
        if on {
            self.off.remove(&peer);
        } else {
            self.off.insert(peer);
        }
    }

    /// Whether keys going to `peer` swap now.
    pub(super) fn swaps(&self, peer: &Fingerprint) -> bool {
        !self.off.contains(peer)
            && self
                .platforms
                .get(peer)
                .is_some_and(|&theirs| swaps_between(self.mine, theirs))
    }

    /// The key to send `peer` for `key`, typed here.
    pub(super) fn going_to(&mut self, peer: &Fingerprint, key: KeyEvent) -> KeyEvent {
        let typed = key.key;
        let sent = match key.press {
            Press::Down => {
                if let Some(&(_, sent)) = self.held.iter().find(|&&(held, _)| held == typed) {
                    // Auto-repeat of a held key: the key that went down.
                    sent
                } else {
                    let sent = if self.swaps(peer) {
                        swap_command_ctrl(typed)
                    } else {
                        typed
                    };
                    self.held.push((typed, sent));
                    sent
                }
            }
            Press::Up => match self.held.iter().position(|&(held, _)| held == typed) {
                Some(i) => self.held.remove(i).1,
                None => typed,
            },
        };
        KeyEvent {
            key: sent,
            press: key.press,
        }
    }

    /// Forgets the keys held: they were released, here or on the peer.
    pub(super) fn clear(&mut self) {
        self.held.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_and_command_swap_side_for_side_and_nothing_else_changes() {
        let swaps = [
            (0x001D, 0xE05B),
            (0xE05B, 0x001D),
            (0xE01D, 0xE05C),
            (0xE05C, 0xE01D),
            (0x001E, 0x001E),
            (0x0038, 0x0038),
            (0xE038, 0xE038),
        ];
        for (from, to) in swaps {
            assert_eq!(swap_command_ctrl(ScanCode(from)), ScanCode(to), "{from:#x}");
        }
    }

    #[test]
    fn only_a_mac_and_a_pc_of_another_kind_swap() {
        use Platform::{Linux, Mac, Windows};
        for (mine, theirs, swaps) in [
            (Mac, Windows, true),
            (Mac, Linux, true),
            (Windows, Mac, true),
            (Linux, Mac, true),
            (Mac, Mac, false),
            (Windows, Linux, false),
            (Windows, Windows, false),
        ] {
            assert_eq!(swaps_between(mine, theirs), swaps, "{mine:?} {theirs:?}");
        }
    }
}
