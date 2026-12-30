//! Keeping this PC's pointer on screen while a peer controls it.
//!
//! Windows hides the pointer when no mouse is attached, and an injected move doesn't change
//! that: a PC with only a keyboard, or none, would be controlled blind. Turning on Mouse
//! Keys, the accessibility feature that drives the pointer from the numeric keypad, makes
//! Windows count a mouse and draw the pointer. So while a peer is in control and Windows is
//! hiding the pointer, Mouse Keys goes on, and when control leaves, the user's own Mouse
//! Keys settings come back exactly as they were.
//!
//! **When.** The pointer is never left hidden on the PC in control, including one with no
//! mouse. But an app may hide the cursor on purpose (a video player, a game), and Mouse Keys
//! must not override that on a PC that has a mouse (#38). So Mouse Keys goes on only when
//! the pointer isn't showing because Windows itself hides it ([`PointerState::hidden_by_windows`]):
//! Windows reports no mouse, it counts no real mouse (the Remote Desktop virtual mouse
//! doesn't count), it can't count them at all, or it suppressed the pointer for touch or pen
//! input. A pointer an app hid on a PC with a mouse is left as it is.
//!
//! **Crash.** The setting is changed for this sign-in only, never written to the user's
//! profile, so signing out always puts it back. Before turning it on, the user's settings
//! are also written to a small file in the settings folder ([`super::record`]), removed once
//! they are back. If JControl died while Mouse Keys was on, the next start finds the file
//! and puts the settings back, if Mouse Keys is still as JControl left it. The `ShowCursor`
//! counter can't do this job: it belongs to each thread and only counts over that thread's
//! own windows.
//!
//! **Already on.** Mouse Keys the user's profile turns on at sign-in doesn't always count:
//! on Windows 11 build 26300, with no mouse attached, it can be on while Windows still
//! reports no mouse, and the pointer stays hidden however the peer moves it. Turning it off
//! and back on, to the user's own settings, makes Windows count it; the next injected move
//! then draws the pointer. Nothing is left to put back afterwards, since the settings end
//! as they began.
//!
//! **A mouse plugged in.** Mouse Keys that went on because no mouse was attached goes off
//! again at the first move after one is, since Windows then draws the pointer by itself.
//!
//! While Mouse Keys is on, the numeric keypad's navigation keys (NumLock off) move the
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

/// What Windows says about the pointer and the mice, for deciding whether to turn on Mouse
/// Keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct PointerState {
    /// Windows is drawing the pointer (`GetCursorInfo`'s `CURSOR_SHOWING`).
    pub showing: bool,
    /// Windows suppressed it for touch or pen input (`CURSOR_SUPPRESSED`).
    pub suppressed: bool,
    /// Windows reports a mouse (`SM_MOUSEPRESENT`), which it documents as rarely zero.
    pub mouse_reported: bool,
    /// How many real mice are attached, not counting the Remote Desktop virtual mouse;
    /// `None` when they couldn't be counted.
    pub real_mice: Option<usize>,
}

impl PointerState {
    /// Whether Windows, not an app, is hiding the pointer, so Mouse Keys should bring it
    /// back. A PC with no mouse always counts, whatever the cursor reports, so the pointer
    /// is never hidden on the PC in control; a hidden cursor on a PC with a mouse counts only
    /// when Windows suppressed it, never when an app hid it on purpose.
    pub(crate) const fn hidden_by_windows(self) -> bool {
        let no_mouse = !self.mouse_reported || matches!(self.real_mice, Some(0));
        let unknown = self.real_mice.is_none();
        no_mouse || (!self.showing && (self.suppressed || unknown))
    }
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
    /// The pointer's state now.
    fn pointer_state(&mut self) -> Result<PointerState, PlatformError>;
    /// The current Mouse Keys settings (`SPI_GETMOUSEKEYS`).
    fn mouse_keys(&mut self) -> Result<MouseKeys, PlatformError>;
    /// Sets them for this sign-in only (`SPI_SETMOUSEKEYS` with `SPIF_SENDCHANGE` alone).
    fn set_mouse_keys(&mut self, keys: MouseKeys) -> Result<(), PlatformError>;
    /// The user's settings recorded before Mouse Keys was turned on, if a record is left.
    fn recorded(&mut self) -> Option<MouseKeys>;
    /// Records the user's settings before Mouse Keys is turned on, or removes the record
    /// (`None`) once they are back.
    fn record(&mut self, saved: Option<MouseKeys>) -> Result<(), PlatformError>;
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
    /// Mouse Keys is on because no mouse was attached, so it goes once one is.
    until_mouse: bool,
    /// The user's own Mouse Keys was turned off and on again while this peer is in control,
    /// so Windows counts it; done at most once each time control comes.
    recounted: bool,
}

impl<S: PointerSystem> PointerKeeper<S> {
    pub(crate) const fn new(system: S) -> Self {
        Self {
            system,
            wanted: false,
            saved: None,
            until_mouse: false,
            recounted: false,
        }
    }

    /// Puts back the user's Mouse Keys settings that an earlier run left changed, as its
    /// record shows: JControl died while Mouse Keys was on. Only when Mouse Keys is still
    /// exactly as that run set it; anything else means the user, or a sign-out, has changed
    /// it since, and their settings stand. The record goes either way.
    pub(crate) fn recover(&mut self) -> Result<(), PlatformError> {
        let Some(saved) = self.system.recorded() else {
            return Ok(());
        };
        if self.system.mouse_keys()? == saved.turned_on() {
            self.system.set_mouse_keys(saved)?;
        }
        self.system.record(None)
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
        if !shown {
            self.recounted = false;
        }
        if shown {
            self.after_pointer_input()
        } else {
            self.restore()
        }
    }

    /// Called after each injected pointer move while a peer is in control: if the pointer is
    /// hidden, turns Mouse Keys on. Once on, it stays on until control leaves, so it never
    /// flickers, or, on a PC that had no mouse, until one is plugged in: it draws the
    /// pointer itself, and the numeric keypad works again.
    pub(crate) fn after_pointer_input(&mut self) -> Result<(), PlatformError> {
        if !self.wanted || (self.saved.is_some() && !self.until_mouse) {
            return Ok(());
        }
        let state = self.system.pointer_state()?;
        if self.saved.is_some() {
            return if state.real_mice.is_some_and(|mice| mice > 0) {
                self.restore()
            } else {
                Ok(())
            };
        }
        if !state.hidden_by_windows() {
            return Ok(());
        }
        let before = self.system.mouse_keys()?;
        if before.is_on() {
            // The user's own Mouse Keys keeps a pointer once Windows counts it as a mouse.
            // Once it doesn't, turning it off and on again makes it count; the settings end
            // as they began, so there is nothing to restore.
            if state.mouse_reported || self.recounted {
                return Ok(());
            }
            // Off failed: nothing changed, and the next move tries again.
            self.system.set_mouse_keys(MouseKeys {
                flags: before.flags & !MOUSE_KEYS_ON,
                ..before
            })?;
            self.recounted = true;
            if let Err(error) = self.system.set_mouse_keys(before) {
                // Left off: owed back like any change of ours, by `restore` or the drop.
                self.saved = Some(before);
                self.until_mouse = false;
                return Err(error);
            }
            return Ok(());
        }
        // Recorded first, so a crash right after turning it on still finds the record. A
        // record that can't be written doesn't stop the pointer showing: sign-out still puts
        // the settings back.
        let _ = self.system.record(Some(before));
        if let Err(error) = self.system.set_mouse_keys(before.turned_on()) {
            let _ = self.system.record(None);
            return Err(error);
        }
        self.saved = Some(before);
        self.until_mouse = state.real_mice == Some(0);
        Ok(())
    }

    /// Puts the user's Mouse Keys settings back, if we changed them. The owner calls it on
    /// drop too, since a forgotten Mouse Keys would outlive control.
    pub(crate) fn restore(&mut self) -> Result<(), PlatformError> {
        match self.saved.take() {
            Some(before) => {
                self.system.set_mouse_keys(before).inspect_err(|_| {
                    // Keep them, so a later call or the drop tries again.
                    self.saved = Some(before);
                })?;
                // Back as they were; a record that can't be removed is harmless, since the
                // next start finds Mouse Keys no longer as it set it.
                let _ = self.system.record(None);
                Ok(())
            }
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake Windows: the mice, an app hiding the cursor, Mouse Keys, which shows it and
    /// counts as a mouse, and the record file.
    #[derive(Debug, Default)]
    struct FakeSystem {
        no_mouse: bool,
        app_hid_cursor: bool,
        suppressed: bool,
        uncountable: bool,
        keys: MouseKeys,
        /// Mouse Keys was on from sign-in, and Windows doesn't count it until it is turned
        /// on while running.
        keys_uncounted: bool,
        sets: Vec<MouseKeys>,
        fail_sets: usize,
        /// Setting Mouse Keys on fails.
        fail_turning_on: bool,
        record: Option<MouseKeys>,
        records: usize,
    }

    impl FakeSystem {
        fn pointer_hidden(&self) -> bool {
            (self.no_mouse && !self.keys_counted()) || self.app_hid_cursor || self.suppressed
        }

        fn keys_counted(&self) -> bool {
            self.keys.is_on() && !self.keys_uncounted
        }
    }

    impl PointerSystem for &mut FakeSystem {
        fn pointer_state(&mut self) -> Result<PointerState, PlatformError> {
            let mice = usize::from(!self.no_mouse || self.keys_counted());
            Ok(PointerState {
                showing: !self.pointer_hidden(),
                suppressed: self.suppressed,
                mouse_reported: mice > 0,
                real_mice: (!self.uncountable).then_some(usize::from(!self.no_mouse)),
            })
        }
        fn mouse_keys(&mut self) -> Result<MouseKeys, PlatformError> {
            Ok(self.keys)
        }
        fn set_mouse_keys(&mut self, keys: MouseKeys) -> Result<(), PlatformError> {
            if self.fail_sets > 0 || (self.fail_turning_on && keys.is_on()) {
                self.fail_sets = self.fail_sets.saturating_sub(1);
                return Err(PlatformError::Os {
                    op: "SystemParametersInfoW",
                    message: "fake".into(),
                });
            }
            if self.keys.is_on() != keys.is_on() {
                self.keys_uncounted = false;
            }
            self.keys = keys;
            self.sets.push(keys);
            Ok(())
        }
        fn recorded(&mut self) -> Option<MouseKeys> {
            self.record
        }
        fn record(&mut self, saved: Option<MouseKeys>) -> Result<(), PlatformError> {
            self.record = saved;
            self.records += 1;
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
        assert!(!keeper.system.pointer_hidden());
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
        assert!(keeper.system.pointer_hidden());
        assert_eq!(system.sets.len(), 2);
    }

    #[test]
    fn the_user_s_settings_are_recorded_while_forced_and_the_record_removed_after() {
        let mut system = no_mouse();
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.set_shown(true).expect("shows");
        assert_eq!(keeper.system.record, Some(USER_KEYS));
        keeper.set_shown(false).expect("stops");
        assert_eq!(keeper.system.record, None);
    }

    #[test]
    fn a_crash_while_forced_is_put_right_at_the_next_start() {
        let mut system = no_mouse();
        {
            let mut keeper = PointerKeeper::new(&mut system);
            keeper.set_shown(true).expect("shows");
            // The process dies here: no restore. (The keeper itself has no drop; the owner's
            // drop is what a crash skips.)
        }
        assert!(system.keys.is_on());

        let mut next = PointerKeeper::new(&mut system);
        next.recover().expect("recovers");
        assert_eq!(next.system.keys, USER_KEYS, "the user's settings, exactly");
        assert_eq!(next.system.record, None);
        // Nothing left to do on the start after that.
        next.recover().expect("nothing to do");
        assert_eq!(system.sets.len(), 2);
    }

    #[test]
    fn a_record_whose_mouse_keys_changed_since_is_dropped_without_touching_them() {
        // Signed out since (Mouse Keys back off), or the user changed it themselves.
        let mut system = no_mouse();
        system.record = Some(USER_KEYS);
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.recover().expect("recovers");
        assert!(system.sets.is_empty());
        assert_eq!(system.keys, USER_KEYS);
        assert_eq!(system.record, None);
    }

    #[test]
    fn an_app_that_hid_the_cursor_on_a_pc_with_a_mouse_is_left_alone() {
        // #38: a full-screen video or game hid it on purpose.
        let mut system = FakeSystem {
            app_hid_cursor: true,
            keys: USER_KEYS,
            ..FakeSystem::default()
        };
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.set_shown(true).expect("shows");
        keeper.after_pointer_input().expect("checks");
        assert!(!keeper.is_forcing());
        keeper.set_shown(false).expect("stops");
        assert!(system.sets.is_empty());
    }

    #[test]
    fn with_no_mouse_mouse_keys_goes_on_even_over_an_app_that_hid_the_cursor() {
        // The maintainer's rule: never hidden on the PC in control, with no mouse too.
        let mut system = no_mouse();
        system.app_hid_cursor = true;
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.set_shown(true).expect("shows");
        assert!(keeper.is_forcing());
    }

    #[test]
    fn a_pointer_suppressed_for_touch_or_mice_that_cant_be_counted_is_brought_back() {
        for (suppressed, uncountable) in [(true, false), (false, true)] {
            let mut system = FakeSystem {
                suppressed,
                uncountable,
                app_hid_cursor: uncountable,
                keys: USER_KEYS,
                ..FakeSystem::default()
            };
            let mut keeper = PointerKeeper::new(&mut system);
            keeper.set_shown(true).expect("shows");
            assert!(
                keeper.is_forcing(),
                "suppressed {suppressed}, uncountable {uncountable}"
            );
        }
    }

    #[test]
    fn windows_hides_the_pointer_only_in_these_states() {
        let mouse = PointerState {
            showing: true,
            suppressed: false,
            mouse_reported: true,
            real_mice: Some(1),
        };
        assert!(!mouse.hidden_by_windows());
        let app_hid = PointerState {
            showing: false,
            ..mouse
        };
        assert!(!app_hid.hidden_by_windows());
        assert!(
            PointerState {
                suppressed: true,
                ..app_hid
            }
            .hidden_by_windows()
        );
        assert!(
            PointerState {
                real_mice: None,
                ..app_hid
            }
            .hidden_by_windows()
        );
        assert!(
            !PointerState {
                real_mice: None,
                ..mouse
            }
            .hidden_by_windows(),
            "uncounted mice, but the pointer shows"
        );
        assert!(
            PointerState {
                real_mice: Some(0),
                ..mouse
            }
            .hidden_by_windows(),
            "no real mouse, whatever the cursor reports"
        );
        assert!(
            PointerState {
                mouse_reported: false,
                ..mouse
            }
            .hidden_by_windows()
        );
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
        assert!(!keeper.system.pointer_hidden());

        keeper.after_pointer_input().expect("checks");
        assert_eq!(keeper.system.sets.len(), 1, "turned on once, not per move");
    }

    #[test]
    fn a_mouse_plugged_in_mid_control_puts_the_user_s_settings_back() {
        let mut system = no_mouse();
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.set_shown(true).expect("shows");
        keeper.after_pointer_input().expect("checks");
        assert!(keeper.is_forcing(), "still no mouse");

        keeper.system.no_mouse = false;
        keeper.after_pointer_input().expect("checks");
        assert!(!keeper.is_forcing());
        assert_eq!(keeper.system.keys, USER_KEYS);
        assert!(!keeper.system.pointer_hidden());

        // Unplugged again: the pointer comes back again.
        keeper.system.no_mouse = true;
        keeper.after_pointer_input().expect("checks");
        assert!(!keeper.system.pointer_hidden());
    }

    #[test]
    fn mouse_keys_on_for_another_reason_stays_until_control_leaves() {
        // A PC with a mouse whose pointer touch input suppressed: the mouse was there all
        // along, so it is no reason to turn Mouse Keys off.
        let mut system = FakeSystem {
            suppressed: true,
            keys: USER_KEYS,
            ..FakeSystem::default()
        };
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.set_shown(true).expect("shows");
        assert!(keeper.is_forcing());
        keeper.after_pointer_input().expect("checks");
        assert!(keeper.is_forcing());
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
    fn mouse_keys_on_from_sign_in_that_windows_doesnt_count_is_turned_off_and_on_again() {
        // Seen on Windows 11 build 26300: Mouse Keys on in the profile, no mouse, and
        // SM_MOUSEPRESENT 0, so the pointer stayed hidden while a peer moved it.
        let mut system = no_mouse();
        system.keys.flags |= MOUSE_KEYS_ON;
        system.keys_uncounted = true;
        let before = system.keys;
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.set_shown(true).expect("shows");
        assert!(!keeper.system.pointer_hidden(), "Windows counts it now");
        assert!(!keeper.is_forcing(), "nothing of ours to put back");
        assert_eq!(keeper.system.keys, before, "the user's settings, exactly");
        assert_eq!(keeper.system.record, None, "no record: nothing to recover");

        keeper.after_pointer_input().expect("checks");
        assert_eq!(keeper.system.sets.len(), 2, "off and on once, not per move");
        keeper.set_shown(false).expect("stops");
        assert_eq!(system.keys, before);
        assert_eq!(system.sets.len(), 2);
    }

    #[test]
    fn uncounted_mouse_keys_is_recounted_at_most_once_each_time_control_comes() {
        let mut system = no_mouse();
        system.keys.flags |= MOUSE_KEYS_ON;
        system.keys_uncounted = true;
        let mut keeper = PointerKeeper::new(&mut system);
        keeper.set_shown(true).expect("shows");
        // Windows stops counting it again (a sign-in elsewhere, a driver reset): a moves
        // later don't toggle it while the same peer is in control.
        keeper.system.keys_uncounted = true;
        keeper.after_pointer_input().expect("checks");
        assert_eq!(keeper.system.sets.len(), 2);
        // The next time control comes, it does.
        keeper.set_shown(false).expect("stops");
        keeper.set_shown(true).expect("shows");
        assert_eq!(keeper.system.sets.len(), 4);
        assert!(!keeper.system.pointer_hidden());
    }

    #[test]
    fn a_recount_that_fails_to_turn_mouse_keys_back_on_owes_the_user_s_settings() {
        let mut system = no_mouse();
        system.keys.flags |= MOUSE_KEYS_ON;
        system.keys_uncounted = true;
        let before = system.keys;
        // Off works, back on fails.
        system.fail_turning_on = true;
        let mut keeper = PointerKeeper::new(&mut system);
        assert!(keeper.set_shown(true).is_err());
        keeper.system.fail_turning_on = false;
        assert!(!keeper.system.keys.is_on(), "left off");
        assert!(keeper.is_forcing(), "owes the user's settings back");
        keeper.set_shown(false).expect("stops");
        assert_eq!(keeper.system.keys, before, "the user's settings, exactly");
    }

    #[test]
    fn a_recount_that_fails_to_turn_mouse_keys_off_changes_nothing_and_is_tried_again() {
        let mut system = no_mouse();
        system.keys.flags |= MOUSE_KEYS_ON;
        system.keys_uncounted = true;
        system.fail_sets = 1;
        let before = system.keys;
        let mut keeper = PointerKeeper::new(&mut system);
        assert!(keeper.set_shown(true).is_err());
        assert_eq!(keeper.system.keys, before);
        assert!(!keeper.is_forcing());
        keeper.after_pointer_input().expect("tries again");
        assert!(!keeper.system.pointer_hidden());
        assert_eq!(keeper.system.keys, before);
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
