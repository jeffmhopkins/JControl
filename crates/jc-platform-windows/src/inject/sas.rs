//! Spotting Ctrl+Alt+Del in a peer's keys, which Windows never takes as injected input: the
//! secure-desktop helper's service sends the real one instead (ADR-0030).

use jc_core::msg::ScanCode;

/// Left and right Ctrl, left and right Alt, Delete and the keypad's Delete (`E0 53`, `53`),
/// which Windows also takes for Ctrl+Alt+Del.
const CTRL: [u16; 2] = [0x1D, 0xE01D];
const ALT: [u16; 2] = [0x38, 0xE038];
const DELETE: [u16; 2] = [0xE053, 0x53];

/// What a key did to the chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// Delete went down while Ctrl and Alt were held.
    Fire,
    /// Anything else.
    Pass,
}

/// Which Ctrl and Alt keys are held, by the peer's keys as injected here.
#[derive(Debug, Default)]
pub(super) struct Chord {
    ctrl: [bool; 2],
    alt: [bool; 2],
}

impl Chord {
    pub(super) fn key(&mut self, key: ScanCode, down: bool) -> Step {
        let code = key.0;
        if let Some(i) = CTRL.iter().position(|&c| c == code) {
            self.ctrl[i] = down;
        } else if let Some(i) = ALT.iter().position(|&c| c == code) {
            self.alt[i] = down;
        } else if down
            && DELETE.contains(&code)
            && self.ctrl.contains(&true)
            && self.alt.contains(&true)
        {
            return Step::Fire;
        }
        Step::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_fires_only_with_ctrl_and_alt_held() {
        let mut chord = Chord::default();
        assert_eq!(chord.key(ScanCode(0xE053), true), Step::Pass);
        chord.key(ScanCode(0x1D), true);
        assert_eq!(chord.key(ScanCode(0xE053), true), Step::Pass);
        chord.key(ScanCode(0xE038), true);
        assert_eq!(chord.key(ScanCode(0xE053), true), Step::Fire);
        assert_eq!(chord.key(ScanCode(0xE053), false), Step::Pass);
        assert_eq!(chord.key(ScanCode(0x53), true), Step::Fire);
        chord.key(ScanCode(0x1D), false);
        assert_eq!(chord.key(ScanCode(0xE053), true), Step::Pass);
    }
}
