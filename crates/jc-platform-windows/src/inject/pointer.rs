//! Keeping this PC's pointer on screen while a peer controls it.
//!
//! Windows hides the pointer when no mouse is attached, and an injected move doesn't change
//! that: a PC with only a keyboard, or none, would be controlled blind. Turning on Mouse
//! Keys, the accessibility feature that drives the pointer from the numeric keypad, makes
//! Windows count a mouse and draw the pointer. So while a peer is in control and the pointer
//! is found hidden, Mouse Keys goes on, and when control leaves, the user's own Mouse Keys
//! settings come back exactly as they were.
//!
//! The setting is changed for this sign-in only, never written to the user's profile, so if
//! JControl dies while it's on, signing out puts it back. The `ShowCursor` counter can't do
//! this job: it belongs to each thread and only counts over that thread's own windows.
//!
//! Mouse Keys is only turned on when the pointer is hidden, so a PC with a mouse is left as
//! it is. While it is on, the numeric keypad's navigation keys (NumLock off) move the
//! pointer instead, on that PC; typing digits with NumLock on is unaffected.

use jc_core::platform::PlatformError;

use windows_sys::Win32::UI::WindowsAndMessaging::{
    MKF_AVAILABLE as MOUSE_KEYS_AVAILABLE, MKF_INDICATOR as MOUSE_KEYS_INDICATOR,
    MKF_MOUSEKEYSON as MOUSE_KEYS_ON,
};

/// The Mouse Keys settings (`MOUSEKEYS`), less its size and reserved fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct MouseKeys {
    pub flags: u32,
    pub max_speed: u32,
    pub time_to_max_speed: u32,
    pub ctrl_speed: u32,
}

impl MouseKeys {
    const fn is_on(self) -> bool {
        self.flags & MOUSE_KEYS_ON != 0
    }

    /// These settings with Mouse Keys on, and without its tray icon, which would only
    /// puzzle the user.
    const fn turned_on(self) -> Self {
        Self {
            flags: (self.flags | MOUSE_KEYS_ON | MOUSE_KEYS_AVAILABLE) & !MOUSE_KEYS_INDICATOR,
            ..self
        }
    }
}

/// What [`PointerKeeper`] needs from Windows.
pub(crate) trait PointerSystem {
    /// Whether the pointer is hidden now: Windows isn't drawing it (`GetCursorInfo` without
    /// `CURSOR_SHOWING`), or reports no mouse (`SM_MOUSEPRESENT` is zero).
    fn pointer_hidden(&mut self) -> Result<bool, PlatformError>;
    /// The current Mouse Keys settings (`SPI_GETMOUSEKEYS`).
    fn mouse_keys(&mut self) -> Result<MouseKeys, PlatformError>;
    /// Sets them for this sign-in only (`SPI_SETMOUSEKEYS` with `SPIF_SENDCHANGE` alone).
    fn set_mouse_keys(&mut self, keys: MouseKeys) -> Result<(), PlatformError>;
}

/// Keeps the pointer visible while a peer controls this PC, and puts Mouse Keys back
/// afterwards.
#[derive(Debug)]
pub(crate) struct PointerKeeper<S> {
    system: S,
    /// Whether a peer is in control, so the pointer must show.
    wanted: bool,
    /// The user's settings from before Mouse Keys was turned on, while it is on because of
    /// us.
    saved: Option<MouseKeys>,
}

impl<S: PointerSystem> PointerKeeper<S> {
    pub(crate) const fn new(system: S) -> Self {
        Self {
            system,
            wanted: false,
            saved: None,
        }
    }

    /// Whether Mouse Keys is on because of us.
    #[cfg(test)]
    pub(crate) const fn is_forcing(&self) -> bool {
        self.saved.is_some()
    }

    /// Starts or stops keeping the pointer shown. Starting checks at once; stopping puts the
    /// user's Mouse Keys settings back if they were changed.
    pub(crate) fn set_shown(&mut self, shown: bool) -> Result<(), PlatformError> {
        self.wanted = shown;
        if shown {
            self.after_pointer_input()
        } else {
            self.restore()
        }
    }

    /// Called after each injected pointer move while a peer is in control: if the pointer is
    /// hidden, turns Mouse Keys on. Once on, it stays on until control leaves, so it never
    /// flickers and costs nothing per move.
    pub(crate) fn after_pointer_input(&mut self) -> Result<(), PlatformError> {
        if !self.wanted || self.saved.is_some() || !self.system.pointer_hidden()? {
            return Ok(());
        }
        let before = self.system.mouse_keys()?;
        if before.is_on() {
            // The user's own Mouse Keys is already keeping a pointer; nothing to change or
            // restore.
            return Ok(());
        }
        self.system.set_mouse_keys(before.turned_on())?;
        self.saved = Some(before);
        Ok(())
    }

    /// Puts the user's Mouse Keys settings back, if we changed them. The owner calls it on
    /// drop too, since a forgotten Mouse Keys would outlive control.
    pub(crate) fn restore(&mut self) -> Result<(), PlatformError> {
        match self.saved.take() {
            Some(before) => self.system.set_mouse_keys(before).inspect_err(|_| {
                // Keep them, so a later call or the drop tries again.
                self.saved = Some(before);
            }),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake Windows: whether the pointer is hidden, and Mouse Keys, which shows it.
    #[derive(Debug, Default)]
    struct FakeSystem {
        no_mouse: bool,
        keys: MouseKeys,
        sets: Vec<MouseKeys>,
        fail_sets: usize,
    }

    impl PointerSystem for &mut FakeSystem {
        fn pointer_hidden(&mut self) -> Result<bool, PlatformError> {
            Ok(self.no_mouse && !self.keys.is_on())
        }
        fn mouse_keys(&mut self) -> Result<MouseKeys, PlatformError> {
            Ok(self.keys)
        }
        fn set_mouse_keys(&mut self, keys: MouseKeys) -> Result<(), PlatformError> {
            if self.fail_sets > 0 {
                self.fail_sets -= 1;
                return Err(PlatformError::Os {
                    op: "SystemParametersInfoW",
                    message: "fake".into(),
                });
            }
            self.keys = keys;
            self.sets.push(keys);
            Ok(())
        }
    }

    const USER_KEYS: MouseKeys = MouseKeys {
        flags: MOUSE_KEYS_AVAILABLE | MOUSE_KEYS_INDICATOR | 0x0000_0080,
        max_speed: 40,
        time_to_max_speed: 3000,
        ctrl_speed: 80,
    };

    fn no_mouse() -> FakeSystem {
        FakeSystem {
            no_mouse: true,
            keys: USER_KEYS,
            ..FakeSystem::default()
        }
    }

    #[test]
    fn with_no_mouse_the_pointer_is_forced_on_while_controlled_and_put_back_after() {
        let mut system = no_mouse();
        let mut keeper = PointerKeeper::new(&mut system);

        keeper.set_shown(true).expect("shows");
        assert!(keeper.is_forcing());
        assert!(!keeper.system.pointer_hidden().expect("reads"));
        let on = keeper.system.keys;
        assert_eq!(
            on.flags,
            MOUSE_KEYS_ON | MOUSE_KEYS_AVAILABLE | 0x0000_0080,
            "on, without the tray icon, other flags kept"
        );
        assert_eq!(
            (on.max_speed, on.time_to_max_speed, on.ctrl_speed),
            (40, 3000, 80)
        );

        keeper.set_shown(false).expect("stops");
        assert!(!keeper.is_forcing());
        assert_eq!(
            keeper.system.keys, USER_KEYS,
            "the user's settings, exactly"
        );
        assert!(keeper.system.pointer_hidden().expect("reads"));
        assert_eq!(system.sets.len(), 2);
    }

    #[test]
    fn a_pc_whose_pointer_shows_is_left_alone() {
        let mut system = FakeSystem {
            keys: USER_KEYS,
            ..FakeSystem::default()
        };
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.set_shown(true).expect("shows");
        keeper.after_pointer_input().expect("checks");
        keeper.set_shown(false).expect("stops");
        assert!(system.sets.is_empty());
        assert_eq!(system.keys, USER_KEYS);
    }

    #[test]
    fn a_pointer_that_goes_hidden_mid_control_is_brought_back_at_the_next_move() {
        let mut system = FakeSystem {
            keys: USER_KEYS,
            ..FakeSystem::default()
        };
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.set_shown(true).expect("shows");
        assert!(!keeper.is_forcing());

        keeper.system.no_mouse = true; // the mouse was unplugged
        keeper.after_pointer_input().expect("checks");
        assert!(keeper.is_forcing());
        assert!(!keeper.system.pointer_hidden().expect("reads"));

        keeper.after_pointer_input().expect("checks");
        assert_eq!(keeper.system.sets.len(), 1, "turned on once, not per move");
    }

    #[test]
    fn nothing_is_forced_while_no_peer_is_in_control() {
        let mut system = no_mouse();
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.after_pointer_input().expect("checks");
        keeper.set_shown(false).expect("stops");
        assert!(system.sets.is_empty());
    }

    #[test]
    fn mouse_keys_the_user_already_had_on_is_left_on() {
        let mut system = no_mouse();
        system.keys.flags |= MOUSE_KEYS_ON;
        let before = system.keys;
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.set_shown(true).expect("shows");
        assert!(!keeper.is_forcing());
        keeper.set_shown(false).expect("stops");
        assert!(system.sets.is_empty());
        assert_eq!(system.keys, before);
    }

    #[test]
    fn a_failed_restore_is_retried() {
        let mut system = no_mouse();
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.set_shown(true).expect("shows");
        keeper.system.fail_sets = 1;
        assert!(keeper.set_shown(false).is_err());
        assert!(keeper.is_forcing(), "still owes the restore");
        keeper.restore().expect("restores on the retry");
        assert_eq!(keeper.system.keys, USER_KEYS);
    }

    #[test]
    fn a_failed_turn_on_is_reported_and_tried_again_at_the_next_move() {
        let mut system = no_mouse();
        system.fail_sets = 1;
        let mut keeper = PointerKeeper::new(&mut system);
        assert!(keeper.set_shown(true).is_err());
        assert!(!keeper.is_forcing());
        keeper.after_pointer_input().expect("checks again");
        assert!(keeper.is_forcing());
        keeper.set_shown(false).expect("stops");
        assert_eq!(system.keys, USER_KEYS);
    }
}
