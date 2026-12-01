//! [`InputInject`]: playing a peer's input into this PC, and [`HeldInput`], which releases
//! what is still held when control leaves.

use jc_proto::msg::{
    Button, ButtonEvent, KeyEvent, PointerMotion, Position, Press, ScanCode, Wheel,
};

use super::PlatformError;

/// Plays input into this PC as if from its own mouse and keyboard.
///
/// Each call returns once the OS has the event; none waits on the network.
pub trait InputInject: Send {
    /// Moves the pointer to `at` on this PC's desktop.
    ///
    /// # Errors
    /// [`PlatformError::Denied`] when the user or the system refused remote input, or
    /// [`PlatformError::Os`]. The same holds for every method here.
    fn move_to(&mut self, at: Position) -> Result<(), PlatformError>;

    /// Moves the pointer by `by`.
    ///
    /// # Errors
    /// As [`InputInject::move_to`].
    fn motion(&mut self, by: PointerMotion) -> Result<(), PlatformError>;

    /// Presses or releases a button.
    ///
    /// # Errors
    /// As [`InputInject::move_to`].
    fn button(&mut self, event: ButtonEvent) -> Result<(), PlatformError>;

    /// Turns the wheel.
    ///
    /// # Errors
    /// As [`InputInject::move_to`].
    fn wheel(&mut self, wheel: Wheel) -> Result<(), PlatformError>;

    /// Presses or releases a key.
    ///
    /// # Errors
    /// As [`InputInject::move_to`].
    fn key(&mut self, event: KeyEvent) -> Result<(), PlatformError>;

    /// While `shown` is true, keeps this PC's pointer visible even with no mouse of its own,
    /// since a peer is controlling it and its user must see where the pointer is. When false,
    /// the pointer goes back to the OS's own rule.
    ///
    /// # Errors
    /// As [`InputInject::move_to`].
    fn set_pointer_shown(&mut self, shown: bool) -> Result<(), PlatformError>;
}

/// An [`InputInject`] that remembers which keys and buttons it holds down, so that
/// [`HeldInput::release_all`] can let go of every one when control leaves this PC or the
/// connection drops (R-INPUT-001).
#[derive(Debug)]
pub struct HeldInput<I> {
    inner: I,
    keys: Vec<ScanCode>,
    buttons: Vec<Button>,
}

impl<I: InputInject> HeldInput<I> {
    /// Wraps `inner`, holding nothing.
    pub const fn new(inner: I) -> Self {
        Self {
            inner,
            keys: Vec::new(),
            buttons: Vec::new(),
        }
    }

    /// The keys held down, in the order they were pressed.
    #[must_use]
    pub fn held_keys(&self) -> &[ScanCode] {
        &self.keys
    }

    /// The buttons held down, in the order they were pressed.
    #[must_use]
    pub fn held_buttons(&self) -> &[Button] {
        &self.buttons
    }

    /// Releases every held key, then every held button, each in the reverse of the order
    /// they were pressed, so modifiers come up last. It tries every release even when one
    /// fails, and afterwards holds nothing.
    ///
    /// # Errors
    /// The first release that failed.
    pub fn release_all(&mut self) -> Result<(), PlatformError> {
        let mut first_error = None;
        for key in self.keys.drain(..).rev() {
            if let Err(error) = self.inner.key(KeyEvent {
                key,
                press: Press::Up,
            }) {
                first_error.get_or_insert(error);
            }
        }
        for button in self.buttons.drain(..).rev() {
            if let Err(error) = self.inner.button(ButtonEvent {
                button,
                press: Press::Up,
            }) {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// The wrapped injector, holding nothing more.
    pub fn into_inner(self) -> I {
        self.inner
    }
}

/// Records `item` as held on a successful `Down`, and as released on any `Up`, so a key the
/// OS may have taken is never held twice and a failed release is not retried forever.
fn track<T: PartialEq>(held: &mut Vec<T>, item: T, press: Press, injected: bool) {
    match press {
        Press::Down if injected && !held.contains(&item) => held.push(item),
        Press::Down => {}
        Press::Up => held.retain(|h| *h != item),
    }
}

impl<I: InputInject> InputInject for HeldInput<I> {
    fn move_to(&mut self, at: Position) -> Result<(), PlatformError> {
        self.inner.move_to(at)
    }

    fn motion(&mut self, by: PointerMotion) -> Result<(), PlatformError> {
        self.inner.motion(by)
    }

    fn button(&mut self, event: ButtonEvent) -> Result<(), PlatformError> {
        let result = self.inner.button(event);
        track(&mut self.buttons, event.button, event.press, result.is_ok());
        result
    }

    fn wheel(&mut self, wheel: Wheel) -> Result<(), PlatformError> {
        self.inner.wheel(wheel)
    }

    fn key(&mut self, event: KeyEvent) -> Result<(), PlatformError> {
        let result = self.inner.key(event);
        track(&mut self.keys, event.key, event.press, result.is_ok());
        result
    }
    fn set_pointer_shown(&mut self, shown: bool) -> Result<(), PlatformError> {
        self.inner.set_pointer_shown(shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::fake::{FakeInject, Injected};

    const SHIFT: ScanCode = ScanCode(0x002A);
    const A: ScanCode = ScanCode(0x001E);
    const RIGHT_CTRL: ScanCode = ScanCode(0xE01D);

    fn key(key: ScanCode, press: Press) -> KeyEvent {
        KeyEvent { key, press }
    }

    fn button(button: Button, press: Press) -> ButtonEvent {
        ButtonEvent { button, press }
    }

    #[test]
    fn release_all_lets_go_of_everything_still_held_in_reverse_order() {
        let fake = FakeInject::default();
        let mut held = HeldInput::new(fake.clone());
        held.key(key(SHIFT, Press::Down)).expect("injects");
        held.key(key(A, Press::Down)).expect("injects");
        held.key(key(A, Press::Down)).expect("auto-repeat injects");
        held.key(key(RIGHT_CTRL, Press::Down)).expect("injects");
        held.key(key(A, Press::Up)).expect("injects");
        held.button(button(Button::Left, Press::Down))
            .expect("injects");
        held.button(button(Button::Back, Press::Down))
            .expect("injects");
        assert_eq!(held.held_keys(), [SHIFT, RIGHT_CTRL]);
        assert_eq!(held.held_buttons(), [Button::Left, Button::Back]);
        fake.take();

        held.release_all().expect("releases");

        assert_eq!(
            fake.take(),
            [
                Injected::Key(key(RIGHT_CTRL, Press::Up)),
                Injected::Key(key(SHIFT, Press::Up)),
                Injected::Button(button(Button::Back, Press::Up)),
                Injected::Button(button(Button::Left, Press::Up)),
            ]
        );
        assert!(held.held_keys().is_empty());
        assert!(held.held_buttons().is_empty());
        held.release_all().expect("nothing to release");
        assert!(fake.take().is_empty());
    }

    #[test]
    fn a_failed_release_is_reported_after_trying_the_rest() {
        let fake = FakeInject::default();
        let mut held = HeldInput::new(fake.clone());
        held.key(key(SHIFT, Press::Down)).expect("injects");
        held.button(button(Button::Right, Press::Down))
            .expect("injects");
        fake.take();
        fake.fail_next(1);

        assert!(held.release_all().is_err());

        assert_eq!(
            fake.take(),
            [Injected::Button(button(Button::Right, Press::Up))]
        );
        assert!(held.held_keys().is_empty());
        assert!(held.held_buttons().is_empty());
    }

    #[test]
    fn a_press_the_os_refused_is_not_held() {
        let fake = FakeInject::default();
        let mut held = HeldInput::new(fake.clone());
        fake.fail_next(1);
        assert!(held.key(key(A, Press::Down)).is_err());
        assert!(held.held_keys().is_empty());
    }

    #[test]
    fn motion_wheel_and_pointer_visibility_pass_through() {
        let fake = FakeInject::default();
        let mut held = HeldInput::new(fake.clone());
        held.move_to(Position { x: 5, y: 6 }).expect("injects");
        held.motion(PointerMotion { dx: 1, dy: -1 })
            .expect("injects");
        held.wheel(Wheel { dx: 0, dy: 120 }).expect("injects");
        held.set_pointer_shown(true).expect("injects");
        assert_eq!(
            fake.take(),
            [
                Injected::MoveTo(Position { x: 5, y: 6 }),
                Injected::Motion(PointerMotion { dx: 1, dy: -1 }),
                Injected::Wheel(Wheel { dx: 0, dy: 120 }),
                Injected::PointerShown(true),
            ]
        );
        assert!(held.into_inner().take().is_empty());
    }
}
