//! libei's captured events to [`CapturedEvent`]s.
//!
//! Motion comes in fractions of a stage pixel; it is scaled to desktop pixels and the
//! fractions are carried over, so slow motion still adds up. libei groups events into frames;
//! a wheel notch may arrive both as a discrete step and as the same scroll in pixels within
//! one frame, so each frame's scroll is sent once, from the discrete steps when there are
//! any.

use jc_core::msg::{ButtonEvent, KeyEvent, PointerMotion, Press, WHEEL_NOTCH, Wheel};
use jc_core::platform::CapturedEvent;

use super::keys;

/// Stage pixels of smooth scrolling that make one wheel notch, as libinput's 15 degrees per
/// notch reports them.
const PIXELS_PER_NOTCH: f64 = 15.0;

/// One libei event, as the translator needs it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EiInput {
    /// Relative pointer motion, in stage pixels.
    Motion {
        /// Right.
        dx: f32,
        /// Down.
        dy: f32,
    },
    /// A `BTN_*` button.
    Button {
        /// Its code.
        code: u32,
        /// Down or up.
        down: bool,
    },
    /// Smooth scrolling, in stage pixels; positive `dy` scrolls down.
    Scroll {
        /// Right.
        dx: f32,
        /// Down.
        dy: f32,
    },
    /// Wheel steps, in 120ths of a notch; positive `dy` scrolls down.
    ScrollDiscrete {
        /// Right.
        dx: i32,
        /// Down.
        dy: i32,
    },
    /// An evdev key.
    Key {
        /// Its code.
        code: u32,
        /// Down or up.
        down: bool,
    },
    /// The end of a frame of events.
    Frame,
}

/// The keys and buttons each libei device `D` holds down, oldest first. A device the
/// compositor removes or pauses, as when a keyboard with another layout is plugged in, lets
/// go of them without a release of its own.
#[derive(Debug)]
pub struct Held<D>(Vec<(D, EiInput)>);

impl<D> Default for Held<D> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<D: PartialEq> Held<D> {
    /// `device` sent `input`.
    pub fn saw(&mut self, device: D, input: EiInput) {
        let (press, down) = match input {
            EiInput::Key { code, down } => (EiInput::Key { code, down: true }, down),
            EiInput::Button { code, down } => (EiInput::Button { code, down: true }, down),
            _ => return,
        };
        self.0.retain(|held| held.0 != device || held.1 != press);
        if down {
            self.0.push((device, press));
        }
    }

    /// `device` is gone or paused: the releases of what it held, newest first.
    pub fn release(&mut self, device: &D) -> Vec<EiInput> {
        let (mine, rest): (Vec<_>, Vec<_>) = self.0.drain(..).partition(|held| held.0 == *device);
        self.0 = rest;
        mine.into_iter()
            .rev()
            .map(|(_, press)| match press {
                EiInput::Key { code, .. } => EiInput::Key { code, down: false },
                EiInput::Button { code, .. } => EiInput::Button { code, down: false },
                other => other,
            })
            .collect()
    }

    /// Forgets everything, as when a capture starts.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// Turns [`EiInput`]s into [`CapturedEvent`]s.
#[derive(Debug, Clone, Default)]
pub struct Translator {
    /// Desktop pixels per stage pixel.
    factor: f64,
    /// Motion not yet sent, in desktop pixels.
    motion_rest: (f64, f64),
    /// This frame's smooth scroll, in stage pixels.
    scroll: (f64, f64),
    /// This frame's wheel steps.
    discrete: (i32, i32),
    /// Smooth scroll not yet sent, in 120ths of a notch.
    scroll_rest: (f64, f64),
}

impl Translator {
    /// A translator scaling motion by `factor` desktop pixels per stage pixel.
    #[must_use]
    pub fn new(factor: f64) -> Self {
        Self {
            factor,
            ..Self::default()
        }
    }

    /// Changes the scaling, as when the monitors change.
    pub fn set_factor(&mut self, factor: f64) {
        self.factor = factor;
    }

    /// Forgets the fractions carried over and the frame in progress, as when a capture ends.
    pub fn reset(&mut self) {
        *self = Self::new(self.factor);
    }

    /// The events `input` makes, if any.
    pub fn translate(&mut self, input: EiInput) -> Option<CapturedEvent> {
        match input {
            EiInput::Motion { dx, dy } => {
                let x = self.motion_rest.0 + f64::from(dx) * self.factor;
                let y = self.motion_rest.1 + f64::from(dy) * self.factor;
                let (sent_x, sent_y) = (whole(x), whole(y));
                self.motion_rest = (x - f64::from(sent_x), y - f64::from(sent_y));
                (sent_x != 0 || sent_y != 0).then_some(CapturedEvent::Motion(PointerMotion {
                    dx: sent_x,
                    dy: sent_y,
                }))
            }
            EiInput::Button { code, down } => keys::button(code).map(|button| {
                CapturedEvent::Button(ButtonEvent {
                    button,
                    press: press(down),
                })
            }),
            EiInput::Key { code, down } => keys::scan_code(code).map(|key| {
                CapturedEvent::Key(KeyEvent {
                    key,
                    press: press(down),
                })
            }),
            EiInput::Scroll { dx, dy } => {
                self.scroll.0 += f64::from(dx);
                self.scroll.1 += f64::from(dy);
                None
            }
            EiInput::ScrollDiscrete { dx, dy } => {
                self.discrete.0 = self.discrete.0.saturating_add(dx);
                self.discrete.1 = self.discrete.1.saturating_add(dy);
                None
            }
            EiInput::Frame => self.end_frame(),
        }
    }

    fn end_frame(&mut self) -> Option<CapturedEvent> {
        let scroll = std::mem::take(&mut self.scroll);
        let discrete = std::mem::take(&mut self.discrete);
        // libei's positive y scrolls down; jc-proto's positive y scrolls up.
        let (dx, dy) = if discrete == (0, 0) {
            let per_pixel = f64::from(WHEEL_NOTCH) / PIXELS_PER_NOTCH;
            let x = self.scroll_rest.0 + scroll.0 * per_pixel;
            let y = self.scroll_rest.1 + scroll.1 * per_pixel;
            let (sent_x, sent_y) = (whole(x), whole(y));
            self.scroll_rest = (x - f64::from(sent_x), y - f64::from(sent_y));
            (sent_x, sent_y)
        } else {
            self.scroll_rest = (0.0, 0.0);
            discrete
        };
        (dx != 0 || dy != 0).then_some(CapturedEvent::Wheel(Wheel {
            dx,
            dy: dy.saturating_neg(),
        }))
    }
}

const fn press(down: bool) -> Press {
    if down { Press::Down } else { Press::Up }
}

/// The whole part of `value`, toward zero, saturated into `i32`.
fn whole(value: f64) -> i32 {
    if value.is_nan() {
        0
    } else {
        // Clamped into range first, so the cast only drops the fraction.
        value
            .trunc()
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    }
}

#[cfg(test)]
mod tests {
    use jc_core::msg::{Button, ScanCode};

    use super::*;

    #[test]
    fn slow_motion_adds_up_and_is_scaled() {
        let mut t = Translator::new(1.5);
        assert_eq!(t.translate(EiInput::Motion { dx: 0.4, dy: -0.4 }), None);
        // 0.6 + 0.6 = 1.2 right, -0.6 - 0.6 = -1.2 up.
        assert_eq!(
            t.translate(EiInput::Motion { dx: 0.4, dy: -0.4 }),
            Some(CapturedEvent::Motion(PointerMotion { dx: 1, dy: -1 }))
        );
        assert_eq!(
            t.translate(EiInput::Motion { dx: 10.0, dy: 0.0 }),
            Some(CapturedEvent::Motion(PointerMotion { dx: 15, dy: 0 }))
        );
    }

    #[test]
    fn a_device_that_goes_releases_what_it_held() {
        let key = |code, down| EiInput::Key { code, down };
        let button = |code, down| EiInput::Button { code, down };
        let mut held = Held::default();
        held.saw("keyboard", key(29, true));
        held.saw("keyboard", key(30, true));
        held.saw("keyboard", key(31, true));
        held.saw("keyboard", key(31, false));
        held.saw("mouse", button(0x110, true));
        held.saw("mouse", EiInput::Frame);
        assert_eq!(held.release(&"keyboard"), [key(30, false), key(29, false)]);
        assert_eq!(held.release(&"keyboard"), []);
        assert_eq!(held.release(&"mouse"), [button(0x110, false)]);
        held.saw("mouse", button(0x110, true));
        held.clear();
        assert_eq!(held.release(&"mouse"), []);
    }

    #[test]
    fn keys_and_buttons_become_scan_codes_and_buttons() {
        let mut t = Translator::new(1.0);
        assert_eq!(
            t.translate(EiInput::Key {
                code: 97,
                down: true
            }),
            Some(CapturedEvent::Key(KeyEvent {
                key: ScanCode(0xE01D),
                press: Press::Down
            }))
        );
        assert_eq!(
            t.translate(EiInput::Button {
                code: 0x111,
                down: false
            }),
            Some(CapturedEvent::Button(ButtonEvent {
                button: Button::Right,
                press: Press::Up
            }))
        );
        assert_eq!(
            t.translate(EiInput::Key {
                code: 0,
                down: true
            }),
            None
        );
    }

    #[test]
    fn a_wheel_notch_sent_both_ways_counts_once() {
        let mut t = Translator::new(2.0);
        assert_eq!(
            t.translate(EiInput::ScrollDiscrete { dx: 0, dy: 120 }),
            None
        );
        assert_eq!(t.translate(EiInput::Scroll { dx: 0.0, dy: 15.0 }), None);
        // Down on libei is negative here.
        assert_eq!(
            t.translate(EiInput::Frame),
            Some(CapturedEvent::Wheel(Wheel {
                dx: 0,
                dy: -WHEEL_NOTCH
            }))
        );
        assert_eq!(t.translate(EiInput::Frame), None);
    }

    #[test]
    fn touchpad_scrolling_adds_up_in_notch_fractions() {
        let mut t = Translator::new(1.0);
        // 1 stage pixel is 8 units; 0.1 pixel is 0.8, not yet a unit.
        assert_eq!(t.translate(EiInput::Scroll { dx: 0.1, dy: 0.0 }), None);
        assert_eq!(t.translate(EiInput::Frame), None);
        assert_eq!(t.translate(EiInput::Scroll { dx: 0.1, dy: -1.0 }), None);
        assert_eq!(
            t.translate(EiInput::Frame),
            Some(CapturedEvent::Wheel(Wheel { dx: 1, dy: 8 }))
        );
    }

    #[test]
    fn a_reset_forgets_fractions() {
        let mut t = Translator::new(1.0);
        assert_eq!(t.translate(EiInput::Motion { dx: 0.9, dy: 0.0 }), None);
        t.reset();
        assert_eq!(t.translate(EiInput::Motion { dx: 0.2, dy: 0.0 }), None);
    }
}
