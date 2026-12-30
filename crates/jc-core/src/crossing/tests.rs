use jc_proto::msg::{Monitors, Orientation};

use super::*;

fn fp(digit: char) -> Fingerprint {
    let nibble = u8::try_from(digit.to_digit(16).expect("a hex digit")).expect("small");
    Fingerprint([nibble << 4 | nibble; 32])
}

fn monitor(x: i32, y: i32, width: u32, height: u32) -> Monitor {
    Monitor {
        name: format!("{width}x{height}"),
        origin: Position { x, y },
        width,
        height,
        orientation: if height > width {
            Orientation::Portrait
        } else {
            Orientation::Landscape
        },
        primary: x == 0 && y == 0,
        scale_percent: 100,
    }
}

fn pos(x: i32, y: i32) -> Position {
    Position { x, y }
}

/// A (1920x1080) at the origin, B (2560x1440) right of it, and with `third`, C (1920x1080)
/// right of B.
fn layout(third: bool) -> Layout {
    let mut layout = Layout::new();
    layout.set_monitors(&fp('a'), Monitors(vec![monitor(0, 0, 1920, 1080)]));
    layout.set_monitors(&fp('b'), Monitors(vec![monitor(0, 0, 2560, 1440)]));
    if third {
        layout.set_monitors(&fp('c'), Monitors(vec![monitor(0, 0, 1920, 1080)]));
    }
    layout
}

fn pc(me: char, peers: &[char]) -> Crossing {
    let mut crossing = Crossing::new(fp(me), layout(peers.contains(&'c') || me == 'c'));
    let mut effects = Vec::new();
    for peer in peers {
        crossing.connected(fp(*peer), &mut effects);
    }
    assert!(effects.is_empty());
    crossing
}

fn captured(crossing: &mut Crossing, event: CapturedEvent) -> Vec<Effect> {
    let mut effects = Vec::new();
    crossing.captured(event, &mut effects);
    effects
}

fn received(crossing: &mut Crossing, from: char, input: Input) -> Vec<Effect> {
    let mut effects = Vec::new();
    crossing.received(fp(from), input, &mut effects);
    effects
}

fn key(code: u16, press: Press) -> KeyEvent {
    KeyEvent {
        key: ScanCode(code),
        press,
    }
}

const SHIFT: u16 = 0x002A;
const A_KEY: u16 = 0x001E;

const CTRL_KEY: u16 = 0x001D;
const ALT_KEY: u16 = 0x0038;
const ESC_KEY: u16 = 0x0001;

/// The activation `by` makes, the `seq`th, of `pc` with the pointer landing at `at`.
fn activation(pc: char, at: Option<Position>, seq: u64, by: char) -> Input {
    Input::Active(Activation {
        pc: fp(pc),
        at,
        stamp: Stamp { seq, by: fp(by) },
    })
}

/// What `effects` send to `to`.
fn sent_to(effects: &[Effect], to: char) -> Vec<Input> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Send { to: t, input } if *t == fp(to) => Some(*input),
            _ => None,
        })
        .collect()
}

/// A's pointer moves to its right edge and pushes on: B becomes active.
fn cross_a_to_b(a: &mut Crossing) -> Vec<Effect> {
    assert!(captured(a, CapturedEvent::PointerAt(pos(1900, 500))).is_empty());
    captured(a, CapturedEvent::PointerAt(pos(1919, 500)))
}

#[test]
fn pushing_onto_a_connected_peer_makes_it_active() {
    let mut a = pc('a', &['b']);
    let effects = cross_a_to_b(&mut a);
    assert_eq!(
        effects,
        [
            Effect::Send {
                to: fp('b'),
                input: activation('b', Some(pos(0, 500)), 1, 'a'),
            },
            Effect::ApplyVisibility,
        ]
    );
    assert_eq!(
        a.holder(),
        Holder::Away {
            peer: fp('b'),
            from: pos(1919, 500),
        }
    );
    assert_eq!(a.active(), Some(fp('b')));
    assert_eq!(
        a.visibility(),
        Visibility {
            swallow: true,
            hidden: true,
            shown: false,
        }
    );
}

#[test]
fn every_connected_pc_hears_of_the_activation() {
    let mut a = pc('a', &['b', 'c']);
    let effects = cross_a_to_b(&mut a);
    assert_eq!(
        sent_to(&effects, 'c'),
        [activation('b', Some(pos(0, 500)), 1, 'a')]
    );
}

#[test]
fn a_capture_reporting_past_the_edge_crosses_from_the_edge() {
    let mut a = pc('a', &['b']);
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1919, 500))).is_empty());
    let effects = captured(&mut a, CapturedEvent::PointerAt(pos(1925, 500)));
    assert_eq!(
        sent_to(&effects, 'b'),
        [activation('b', Some(pos(0, 500)), 1, 'a')]
    );
}

#[test]
fn the_pointer_stops_at_an_edge_with_no_connected_peer() {
    let mut a = pc('a', &[]);
    assert!(cross_a_to_b(&mut a).is_empty());
    assert_eq!(a.holder(), Holder::Here);
    // Moving along the edge, or away from it, never crosses.
    let mut a = pc('a', &['b']);
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1919, 500))).is_empty());
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1919, 520))).is_empty());
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1910, 520))).is_empty());
    // Nor does pushing past the left edge, where nothing is.
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(0, 520))).is_empty());
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(-5, 520))).is_empty());
    assert_eq!(a.holder(), Holder::Here);
}

#[test]
fn a_move_software_made_never_crosses() {
    // Another program, or an echo of JControl's own move, puts the pointer at the edge.
    let mut a = pc('a', &['b']);
    assert!(captured(&mut a, CapturedEvent::InjectedAt(pos(1900, 500))).is_empty());
    assert!(captured(&mut a, CapturedEvent::InjectedAt(pos(1919, 500))).is_empty());
    assert!(captured(&mut a, CapturedEvent::InjectedAt(pos(1919, 520))).is_empty());
    assert_eq!(a.holder(), Holder::Here);
    // The local mouse pushing on from there does.
    assert!(!captured(&mut a, CapturedEvent::PointerAt(pos(1925, 520))).is_empty());
    assert!(matches!(a.holder(), Holder::Away { .. }));
}

#[test]
fn keys_and_buttons_held_here_are_released_before_input_is_swallowed() {
    let mut a = pc('a', &['b']);
    captured(&mut a, CapturedEvent::Key(key(SHIFT, Press::Down)));
    captured(&mut a, CapturedEvent::Key(key(A_KEY, Press::Down)));
    captured(&mut a, CapturedEvent::Key(key(A_KEY, Press::Up)));
    captured(
        &mut a,
        CapturedEvent::Button(ButtonEvent {
            button: Button::Left,
            press: Press::Down,
        }),
    );
    let effects = cross_a_to_b(&mut a);
    assert_eq!(
        effects[1..],
        [
            Effect::Key(key(SHIFT, Press::Up)),
            Effect::Button(ButtonEvent {
                button: Button::Left,
                press: Press::Up,
            }),
            Effect::ApplyVisibility,
        ]
    );
    // The user's own Up, swallowed now, goes nowhere: the peer never had the Down.
    assert!(captured(&mut a, CapturedEvent::Key(key(SHIFT, Press::Up))).is_empty());
}

#[test]
fn while_away_the_local_devices_drive_the_active_pc() {
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    let to_b = |input| Effect::Send { to: fp('b'), input };
    let motion = PointerMotion { dx: 3, dy: -2 };
    assert_eq!(
        captured(&mut a, CapturedEvent::Motion(motion)),
        [to_b(Input::Motion(motion))]
    );
    let wheel = Wheel { dx: 0, dy: 120 };
    assert_eq!(
        captured(&mut a, CapturedEvent::Wheel(wheel)),
        [to_b(Input::Wheel(wheel))]
    );
    let down = key(A_KEY, Press::Down);
    assert_eq!(
        captured(&mut a, CapturedEvent::Key(down)),
        [to_b(Input::Key(down))]
    );
    assert_eq!(
        captured(&mut a, CapturedEvent::Key(down)),
        [to_b(Input::Key(down))],
        "auto-repeat goes too"
    );
    let up = key(A_KEY, Press::Up);
    assert_eq!(
        captured(&mut a, CapturedEvent::Key(up)),
        [to_b(Input::Key(up))]
    );
    assert!(captured(&mut a, CapturedEvent::Key(up)).is_empty());
}

#[test]
fn the_active_pc_plays_every_peer_s_input_and_its_own_mouse_still_works() {
    let mut b = pc('b', &['a', 'c']);
    let effects = received(&mut b, 'a', activation('b', Some(pos(0, 500)), 1, 'a'));
    assert!(effects.contains(&Effect::MoveTo(pos(0, 500))));
    assert!(b.is_active());
    assert!(b.visibility().shown);
    // Passed on to C, which A told too; never back to A.
    assert_eq!(
        sent_to(&effects, 'c'),
        [activation('b', Some(pos(0, 500)), 1, 'a')]
    );
    assert!(sent_to(&effects, 'a').is_empty());
    // A's and C's mice both move the one pointer.
    assert_eq!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: 10, dy: 0 })),
        [Effect::MoveTo(pos(10, 500))]
    );
    assert_eq!(
        received(&mut b, 'c', Input::Motion(PointerMotion { dx: 5, dy: 5 })),
        [Effect::MoveTo(pos(15, 505))]
    );
    // B's own mouse moves it too, and the next peer motion starts from there.
    assert!(captured(&mut b, CapturedEvent::PointerAt(pos(400, 400))).is_empty());
    assert_eq!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: 1, dy: 1 })),
        [Effect::MoveTo(pos(401, 401))]
    );
    // The echo of that move moves nothing back.
    assert!(captured(&mut b, CapturedEvent::InjectedAt(pos(401, 401))).is_empty());
    let ctrl = key(CTRL_KEY, Press::Down);
    assert_eq!(received(&mut b, 'c', Input::Key(ctrl)), [Effect::Key(ctrl)]);
}

#[test]
fn a_peer_s_mouse_past_the_active_pc_s_edge_makes_the_next_pc_active() {
    let mut b = pc('b', &['a', 'c']);
    received(&mut b, 'a', activation('b', Some(pos(2550, 500)), 1, 'a'));
    let effects = received(&mut b, 'a', Input::Motion(PointerMotion { dx: 20, dy: 0 }));
    assert_eq!(
        sent_to(&effects, 'c'),
        [activation('c', Some(pos(10, 500)), 2, 'b')]
    );
    assert_eq!(
        sent_to(&effects, 'a'),
        [activation('c', Some(pos(10, 500)), 2, 'b')]
    );
    assert!(effects.contains(&Effect::ApplyVisibility));
    assert!(matches!(b.holder(), Holder::Away { peer, .. } if peer == fp('c')));
}

#[test]
fn a_peer_s_mouse_stops_at_an_edge_with_nothing_past_it() {
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', activation('b', Some(pos(10, 1430)), 1, 'a'));
    assert_eq!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: 0, dy: 50 })),
        [Effect::MoveTo(pos(10, 1439))]
    );
    assert!(b.is_active());
    assert!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: 0, dy: 50 })).is_empty(),
        "already there"
    );
}

#[test]
fn an_older_activation_is_ignored_and_a_tie_goes_to_the_larger_pc() {
    let mut a = pc('a', &['b', 'c']);
    received(&mut a, 'c', activation('c', None, 3, 'c'));
    assert!(matches!(a.holder(), Holder::Away { peer, .. } if peer == fp('c')));
    assert!(received(&mut a, 'b', activation('b', None, 2, 'b')).is_empty());
    assert!(received(&mut a, 'b', activation('b', None, 3, 'b')).is_empty());
    assert_eq!(a.active(), Some(fp('c')));
    // And the next one A makes counts past what it heard.
    received(&mut a, 'c', Input::Leave);
    let effects = cross_a_to_b(&mut a);
    assert_eq!(
        sent_to(&effects, 'b'),
        [activation('b', Some(pos(0, 500)), 4, 'a')]
    );
}

#[test]
fn an_activation_counted_implausibly_far_ahead_is_ignored() {
    let mut a = pc('a', &['b', 'c']);
    assert!(received(&mut a, 'b', activation('b', None, u64::MAX, 'b')).is_empty());
    assert_eq!(a.active(), None);
    assert!(
        received(
            &mut a,
            'b',
            Input::Current(Activation {
                pc: fp('b'),
                at: None,
                stamp: Stamp {
                    seq: u64::MAX,
                    by: fp('b')
                },
            })
        )
        .is_empty()
    );
    assert_eq!(a.stamp(), None);
    // So A's own next activation still counts from where it was.
    let effects = cross_a_to_b(&mut a);
    assert_eq!(
        sent_to(&effects, 'b'),
        [activation('b', Some(pos(0, 500)), 1, 'a')]
    );
}

#[test]
fn an_activation_landing_off_the_desktop_lands_on_the_nearest_monitor() {
    let mut b = pc('b', &['a']);
    let effects = received(&mut b, 'a', activation('b', Some(pos(-40, 9000)), 1, 'a'));
    assert!(effects.contains(&Effect::MoveTo(pos(0, 1439))));
}

#[test]
fn input_from_a_pc_that_is_behind_is_answered_once_with_the_latest() {
    let mut b = pc('b', &['a', 'c']);
    received(&mut b, 'c', activation('c', None, 5, 'c'));
    let motion = Input::Motion(PointerMotion { dx: 1, dy: 0 });
    assert_eq!(
        received(&mut b, 'a', motion),
        [Effect::Send {
            to: fp('a'),
            input: activation('c', None, 5, 'c'),
        }]
    );
    assert!(received(&mut b, 'a', motion).is_empty(), "once");
    // A PC that never heard of any tells the sender to stop.
    let mut c = pc('c', &['a']);
    assert_eq!(
        received(&mut c, 'a', motion),
        [Effect::Send {
            to: fp('a'),
            input: Input::Leave,
        }]
    );
}

#[test]
fn input_from_a_pc_not_connected_is_dropped() {
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', activation('b', Some(pos(0, 0)), 1, 'a'));
    assert!(received(&mut b, 'c', Input::Key(key(A_KEY, Press::Down))).is_empty());
    assert!(received(&mut b, 'c', activation('c', None, 9, 'c')).is_empty());
    assert!(b.is_active());
}

#[test]
fn leaving_the_active_pc_lifts_every_key_this_pc_pressed_there() {
    // A's Shift and left button went to B; then C becomes active. B gets their Ups even
    // if it never hears of C.
    let mut a = pc('a', &['b', 'c']);
    cross_a_to_b(&mut a);
    captured(&mut a, CapturedEvent::Key(key(SHIFT, Press::Down)));
    captured(
        &mut a,
        CapturedEvent::Button(ButtonEvent {
            button: Button::Left,
            press: Press::Down,
        }),
    );
    let effects = received(&mut a, 'c', activation('c', None, 2, 'c'));
    assert_eq!(
        sent_to(&effects, 'b'),
        [
            activation('c', None, 2, 'c'),
            Input::Key(key(SHIFT, Press::Up)),
            Input::Button(ButtonEvent {
                button: Button::Left,
                press: Press::Up,
            }),
        ]
    );
    assert!(matches!(a.holder(), Holder::Away { peer, .. } if peer == fp('c')));
    // The physical Up that follows goes nowhere.
    assert!(captured(&mut a, CapturedEvent::Key(key(SHIFT, Press::Up))).is_empty());
}

#[test]
fn the_active_pc_releases_what_peers_pressed_when_it_stops_being_active() {
    let mut b = pc('b', &['a', 'c']);
    received(&mut b, 'a', activation('b', Some(pos(0, 0)), 1, 'a'));
    received(&mut b, 'a', Input::Key(key(SHIFT, Press::Down)));
    let effects = received(&mut b, 'c', activation('c', None, 2, 'c'));
    assert!(effects.contains(&Effect::ReleaseInjected));
    // An Up for a key B no longer holds isn't played.
    assert!(received(&mut b, 'a', Input::Key(key(SHIFT, Press::Up))).len() <= 1);
}

#[test]
fn a_peer_leaving_releases_only_what_it_pressed() {
    let mut b = pc('b', &['a', 'c']);
    received(&mut b, 'a', activation('b', Some(pos(0, 0)), 1, 'a'));
    received(&mut b, 'a', Input::Key(key(SHIFT, Press::Down)));
    received(&mut b, 'c', Input::Key(key(CTRL_KEY, Press::Down)));
    let mut effects = Vec::new();
    b.disconnected(fp('a'), &mut effects);
    assert_eq!(effects, [Effect::Key(key(SHIFT, Press::Up))]);
    assert!(b.is_active());
    // An Up whose Down never came here is not played.
    assert!(received(&mut b, 'c', Input::Key(key(A_KEY, Press::Up))).is_empty());
    assert_eq!(
        received(&mut b, 'c', Input::Key(key(CTRL_KEY, Press::Up))),
        [Effect::Key(key(CTRL_KEY, Press::Up))]
    );
}

#[test]
fn the_session_with_the_active_pc_ending_brings_the_input_home() {
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    let mut effects = Vec::new();
    a.disconnected(fp('b'), &mut effects);
    assert_eq!(a.holder(), Holder::Here);
    assert!(effects.contains(&Effect::MoveTo(pos(1919, 500))));
    // A session starting over does the same.
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    let mut effects = Vec::new();
    a.connected(fp('b'), &mut effects);
    assert_eq!(a.holder(), Holder::Here);
}

#[test]
fn a_session_opening_shares_the_latest_activation_but_takes_no_input() {
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    let mut effects = Vec::new();
    a.connected(fp('c'), &mut effects);
    assert_eq!(
        sent_to(&effects, 'c'),
        [Input::Current(Activation {
            pc: fp('b'),
            at: None,
            stamp: Stamp {
                seq: 1,
                by: fp('a'),
            },
        })]
    );
    // C, on its own, keeps its input local, but holds the activation.
    let mut c = pc('c', &['a', 'b']);
    let current = sent_to(&effects, 'c')[0];
    assert!(received(&mut c, 'a', current).is_empty());
    assert_eq!(c.holder(), Holder::Here);
    assert_eq!(c.active(), Some(fp('b')));
    // An active PC that missed a later activation stops being active.
    let mut d = pc('b', &['a', 'c']);
    received(&mut d, 'a', activation('b', Some(pos(0, 0)), 1, 'a'));
    let effects = received(
        &mut d,
        'c',
        Input::Current(Activation {
            pc: fp('c'),
            at: None,
            stamp: Stamp {
                seq: 2,
                by: fp('c'),
            },
        }),
    );
    assert!(
        effects.contains(&Effect::ReleaseInjected) || effects.contains(&Effect::ApplyVisibility)
    );
    assert!(matches!(d.holder(), Holder::Away { peer, .. } if peer == fp('c')));
}

#[test]
fn a_layout_without_the_active_pc_brings_the_input_home() {
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    let mut alone = Layout::new();
    alone.set_monitors(&fp('a'), Monitors(vec![monitor(0, 0, 1920, 1080)]));
    let mut effects = Vec::new();
    a.set_layout(alone, &mut effects);
    assert_eq!(a.holder(), Holder::Here);
}

#[test]
fn coming_home_now_from_the_active_pc_tells_every_peer() {
    let mut b = pc('b', &['a', 'c']);
    received(&mut b, 'a', activation('b', Some(pos(0, 0)), 1, 'a'));
    let mut effects = Vec::new();
    b.come_home_now(&mut effects);
    assert_eq!(sent_to(&effects, 'a'), [Input::Leave]);
    assert_eq!(sent_to(&effects, 'c'), [Input::Leave]);
    // And a PC away at it comes home on hearing it.
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    received(&mut a, 'b', Input::Leave);
    assert_eq!(a.holder(), Holder::Here);
}

#[test]
fn a_lost_capture_brings_the_input_home_and_lifts_its_keys_on_the_active_pc() {
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    captured(&mut a, CapturedEvent::Key(key(SHIFT, Press::Down)));
    let effects = captured(&mut a, CapturedEvent::CaptureLost);
    assert_eq!(sent_to(&effects, 'b'), [Input::Key(key(SHIFT, Press::Up))]);
    assert_eq!(a.holder(), Holder::Here);
    assert!(!a.visibility().swallow);
    // While local, a lost capture changes nothing.
    assert!(captured(&mut a, CapturedEvent::CaptureLost).is_empty());
}

/// A away at B, then home by itself, as `how` says.
fn sent_home(how: &str) -> Crossing {
    let mut a = pc('a', &['b', 'c']);
    cross_a_to_b(&mut a);
    let mut effects = Vec::new();
    match how {
        "capture lost" => a.captured(CapturedEvent::CaptureLost, &mut effects),
        "session dropped" => {
            a.disconnected(fp('b'), &mut effects);
            assert_eq!(a.holder(), Holder::Here);
            // Until B is back, a press here is this PC's own business.
            assert!(captured(&mut a, CapturedEvent::Key(key(A_KEY, Press::Down))).is_empty());
            assert!(captured(&mut a, CapturedEvent::Key(key(A_KEY, Press::Up))).is_empty());
            a.connected(fp('b'), &mut effects);
        }
        _ => a.connected(fp('b'), &mut effects), // the session was replaced
    }
    assert_eq!(a.holder(), Holder::Here);
    assert!(!a.is_active());
    a
}

#[test]
fn the_first_press_after_coming_home_by_itself_takes_the_pointer() {
    let button = |press| {
        CapturedEvent::Button(ButtonEvent {
            button: Button::Left,
            press,
        })
    };
    for how in ["capture lost", "session dropped", "session replaced"] {
        for press in [
            CapturedEvent::Key(key(A_KEY, Press::Down)),
            button(Press::Down),
        ] {
            let mut a = sent_home(how);
            // Moving the mouse, and a release from before, take nothing.
            for event in [
                CapturedEvent::PointerAt(pos(500, 500)),
                CapturedEvent::PointerAt(pos(510, 500)),
                CapturedEvent::Key(key(SHIFT, Press::Up)),
                button(Press::Up),
            ] {
                assert!(captured(&mut a, event).is_empty(), "{how}");
            }
            let effects = captured(&mut a, press);
            for peer in ['b', 'c'] {
                assert!(
                    matches!(
                        sent_to(&effects, peer)[..],
                        [Input::Active(Activation { pc, at: None, .. })] if pc == fp('a')
                    ),
                    "{how}"
                );
            }
            assert!(a.is_active(), "{how}");
            // Once: the next press is an ordinary one.
            assert!(captured(&mut a, CapturedEvent::Key(key(SHIFT, Press::Down))).is_empty());
        }
    }
}

#[test]
fn a_pc_on_its_own_by_choice_keeps_its_presses_to_itself() {
    let press = CapturedEvent::Key(key(A_KEY, Press::Down));
    // Paused, and after resuming.
    let mut a = sent_home("capture lost");
    set_paused(&mut a, true);
    assert!(captured(&mut a, press).is_empty());
    set_paused(&mut a, false);
    assert!(captured(&mut a, press).is_empty());
    // The active PC paused, or left.
    for input in [Input::Paused(true), Input::Leave] {
        let mut a = pc('a', &['b']);
        cross_a_to_b(&mut a);
        received(&mut a, 'b', input);
        received(&mut a, 'b', Input::Paused(false));
        assert_eq!(a.holder(), Holder::Here);
        assert!(captured(&mut a, press).is_empty());
    }
    // Sent home by itself, but the active PC has paused since.
    let mut a = sent_home("capture lost");
    received(&mut a, 'b', Input::Paused(true));
    assert!(captured(&mut a, press).is_empty());
    // Never away at all.
    let mut a = pc('a', &['b']);
    assert!(captured(&mut a, press).is_empty());
}

fn set_paused(crossing: &mut Crossing, paused: bool) -> Vec<Effect> {
    let mut effects = Vec::new();
    crossing.set_paused(paused, &mut effects);
    effects
}

#[test]
fn pausing_while_away_comes_home_and_tells_every_peer() {
    let mut a = pc('a', &['b', 'c']);
    cross_a_to_b(&mut a);
    let effects = set_paused(&mut a, true);
    assert_eq!(a.holder(), Holder::Here);
    assert_eq!(sent_to(&effects, 'b'), [Input::Paused(true)]);
    assert_eq!(sent_to(&effects, 'c'), [Input::Paused(true)]);
    assert!(a.is_paused());
    assert!(set_paused(&mut a, true).is_empty());
}

#[test]
fn a_paused_pc_crosses_nothing_and_resumes_without_a_stray_crossing() {
    let mut a = pc('a', &['b']);
    set_paused(&mut a, true);
    assert!(cross_a_to_b(&mut a).is_empty());
    assert_eq!(a.holder(), Holder::Here);
    // Its home key makes it active nowhere either.
    captured(&mut a, CapturedEvent::Key(key(CTRL_KEY, Press::Down)));
    captured(&mut a, CapturedEvent::Key(key(ALT_KEY, Press::Down)));
    assert!(captured(&mut a, CapturedEvent::Key(key(ESC_KEY, Press::Down))).is_empty());
    set_paused(&mut a, false);
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1919, 520))).is_empty());
    assert_eq!(a.holder(), Holder::Here);
}

#[test]
fn a_peer_that_paused_is_not_made_active_and_input_going_to_it_comes_home() {
    let mut a = pc('a', &['b']);
    received(&mut a, 'b', Input::Paused(true));
    assert!(cross_a_to_b(&mut a).is_empty());
    received(&mut a, 'b', Input::Paused(false));
    assert!(!captured(&mut a, CapturedEvent::PointerAt(pos(1925, 500))).is_empty());
    assert!(matches!(a.holder(), Holder::Away { .. }));
    received(&mut a, 'b', Input::Paused(true));
    assert_eq!(a.holder(), Holder::Here);
}

#[test]
fn an_activation_that_reaches_a_paused_pc_is_answered_with_the_pause() {
    let mut b = pc('b', &['a']);
    set_paused(&mut b, true);
    let effects = received(&mut b, 'a', activation('b', Some(pos(0, 0)), 1, 'a'));
    assert_eq!(sent_to(&effects, 'a'), [Input::Paused(true)]);
    assert!(!b.is_active());
    assert!(!b.visibility().shown);
}

#[test]
fn a_session_opening_while_paused_hears_of_it_and_starts_unpaused() {
    let mut a = pc('a', &[]);
    set_paused(&mut a, true);
    let mut effects = Vec::new();
    a.connected(fp('b'), &mut effects);
    assert_eq!(sent_to(&effects, 'b'), [Input::Paused(true)]);
    received(&mut a, 'b', Input::Paused(true));
    assert!(a.paused_peers().contains(&fp('b')));
    a.connected(fp('b'), &mut Vec::new());
    assert!(a.paused_peers().is_empty());
}

#[test]
fn ctrl_alt_esc_on_any_pc_makes_it_active() {
    // While away: the Esc isn't sent, and A is active.
    let mut a = pc('a', &['b', 'c']);
    cross_a_to_b(&mut a);
    captured(&mut a, CapturedEvent::Key(key(CTRL_KEY, Press::Down)));
    captured(&mut a, CapturedEvent::Key(key(ALT_KEY, Press::Down)));
    let effects = captured(&mut a, CapturedEvent::Key(key(ESC_KEY, Press::Down)));
    assert_eq!(
        sent_to(&effects, 'b'),
        [
            activation('a', None, 2, 'a'),
            Input::Key(key(ALT_KEY, Press::Up)),
            Input::Key(key(CTRL_KEY, Press::Up)),
        ]
    );
    assert_eq!(sent_to(&effects, 'c'), [activation('a', None, 2, 'a')]);
    assert!(a.is_active());
    // While local, on a PC that isn't active: it becomes active, and the keys work locally.
    let mut c = pc('c', &['a', 'b']);
    received(&mut c, 'a', activation('b', None, 1, 'a'));
    received(&mut c, 'b', Input::Leave);
    assert_eq!(c.holder(), Holder::Here);
    captured(&mut c, CapturedEvent::Key(key(CTRL_KEY, Press::Down)));
    captured(&mut c, CapturedEvent::Key(key(ALT_KEY, Press::Down)));
    let effects = captured(&mut c, CapturedEvent::Key(key(ESC_KEY, Press::Down)));
    assert_eq!(sent_to(&effects, 'a'), [activation('c', None, 2, 'c')]);
    assert!(c.is_active());
}

#[test]
fn esc_without_ctrl_and_alt_still_goes_to_the_active_pc() {
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    let esc = key(ESC_KEY, Press::Down);
    assert_eq!(
        captured(&mut a, CapturedEvent::Key(esc)),
        [Effect::Send {
            to: fp('b'),
            input: Input::Key(esc),
        }]
    );
}

#[test]
fn a_key_pressed_as_the_pointer_crosses_comes_up_on_the_peer_too() {
    // The capture reports a press just after the crossing went away, before it swallows:
    // it reached the local apps and goes to the peer too. Its release, which comes up
    // locally, must still reach the peer, or the peer holds it down; a stuck Ctrl there
    // turns every key typed into a shortcut.
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    let to_b = |input| Effect::Send { to: fp('b'), input };
    let down = key(CTRL_KEY, Press::Down);
    assert_eq!(
        captured(&mut a, CapturedEvent::Key(down)),
        [to_b(Input::Key(down))]
    );
    let up = key(CTRL_KEY, Press::Up);
    assert_eq!(
        captured(&mut a, CapturedEvent::Key(up)),
        [to_b(Input::Key(up))]
    );
}

const LEFT_WIN_KEY: u16 = 0xE05B;
const RIGHT_CTRL_KEY: u16 = 0xE01D;
const RIGHT_WIN_KEY: u16 = 0xE05C;

/// A on `mine`, away at B on `theirs`.
fn away_on(mine: Platform, theirs: Platform) -> Crossing {
    let mut a = pc('a', &['b']).on_platform(mine);
    a.set_peer_platform(fp('b'), theirs);
    cross_a_to_b(&mut a);
    a
}

/// What A sends B for a key typed on A.
fn sent(a: &mut Crossing, code: u16, press: Press) -> Vec<Effect> {
    captured(a, CapturedEvent::Key(key(code, press)))
}

fn to_b(code: u16, press: Press) -> Vec<Effect> {
    vec![Effect::Send {
        to: fp('b'),
        input: Input::Key(key(code, press)),
    }]
}

#[test]
fn command_and_ctrl_swap_between_a_mac_and_a_pc_of_another_kind() {
    let pairs = [
        (CTRL_KEY, LEFT_WIN_KEY),
        (LEFT_WIN_KEY, CTRL_KEY),
        (RIGHT_CTRL_KEY, RIGHT_WIN_KEY),
        (RIGHT_WIN_KEY, RIGHT_CTRL_KEY),
        (A_KEY, A_KEY),
        (SHIFT, SHIFT),
    ];
    for (mine, theirs) in [
        (Platform::Mac, Platform::Windows),
        (Platform::Mac, Platform::Linux),
        (Platform::Windows, Platform::Mac),
        (Platform::Linux, Platform::Mac),
    ] {
        let mut a = away_on(mine, theirs);
        assert!(a.swaps_command_ctrl(&fp('b')));
        for (typed, arrives) in pairs {
            assert_eq!(sent(&mut a, typed, Press::Down), to_b(arrives, Press::Down));
            assert_eq!(sent(&mut a, typed, Press::Up), to_b(arrives, Press::Up));
        }
    }
}

#[test]
fn keys_go_as_typed_between_pcs_of_the_same_kind() {
    for (mine, theirs) in [
        (Platform::Mac, Platform::Mac),
        (Platform::Windows, Platform::Windows),
        (Platform::Windows, Platform::Linux),
        (Platform::Linux, Platform::Windows),
    ] {
        let mut a = away_on(mine, theirs);
        assert!(!a.swaps_command_ctrl(&fp('b')));
        for code in [CTRL_KEY, LEFT_WIN_KEY, RIGHT_CTRL_KEY, RIGHT_WIN_KEY] {
            assert_eq!(sent(&mut a, code, Press::Down), to_b(code, Press::Down));
        }
    }
}

#[test]
fn a_peer_whose_platform_is_unknown_or_whose_switch_is_off_gets_keys_as_typed() {
    let mut a = pc('a', &['b']).on_platform(Platform::Mac);
    cross_a_to_b(&mut a);
    assert!(!a.swaps_command_ctrl(&fp('b')));
    assert_eq!(
        sent(&mut a, CTRL_KEY, Press::Down),
        to_b(CTRL_KEY, Press::Down)
    );

    let mut a = pc('a', &['b']).on_platform(Platform::Mac);
    a.set_command_ctrl_swap(fp('b'), false);
    a.set_peer_platform(fp('b'), Platform::Windows);
    cross_a_to_b(&mut a);
    assert!(!a.swaps_command_ctrl(&fp('b')));
    assert_eq!(
        sent(&mut a, CTRL_KEY, Press::Down),
        to_b(CTRL_KEY, Press::Down)
    );
    // Back on, the next press swaps.
    a.set_command_ctrl_swap(fp('b'), true);
    assert_eq!(
        sent(&mut a, LEFT_WIN_KEY, Press::Down),
        to_b(CTRL_KEY, Press::Down)
    );
}

#[test]
fn a_key_comes_up_as_the_key_that_went_down_when_the_switch_turns_while_it_is_held() {
    let mut a = away_on(Platform::Mac, Platform::Windows);
    assert_eq!(
        sent(&mut a, LEFT_WIN_KEY, Press::Down),
        to_b(CTRL_KEY, Press::Down)
    );
    a.set_command_ctrl_swap(fp('b'), false);
    // Its auto-repeat and its release are still the key that went down.
    assert_eq!(
        sent(&mut a, LEFT_WIN_KEY, Press::Down),
        to_b(CTRL_KEY, Press::Down)
    );
    assert_eq!(
        sent(&mut a, LEFT_WIN_KEY, Press::Up),
        to_b(CTRL_KEY, Press::Up)
    );
    // The next press follows the switch.
    assert_eq!(
        sent(&mut a, LEFT_WIN_KEY, Press::Down),
        to_b(LEFT_WIN_KEY, Press::Down)
    );

    // Turned on while held: the same.
    let mut a = away_on(Platform::Mac, Platform::Windows);
    a.set_command_ctrl_swap(fp('b'), false);
    sent(&mut a, CTRL_KEY, Press::Down);
    a.set_command_ctrl_swap(fp('b'), true);
    assert_eq!(sent(&mut a, CTRL_KEY, Press::Up), to_b(CTRL_KEY, Press::Up));

    let mut a = away_on(Platform::Mac, Platform::Windows);
    sent(&mut a, CTRL_KEY, Press::Down);
    a.set_command_ctrl_swap(fp('b'), false);
    assert_eq!(
        sent(&mut a, CTRL_KEY, Press::Up),
        to_b(LEFT_WIN_KEY, Press::Up)
    );
}

#[test]
fn the_home_key_reads_the_keys_as_typed_on_a_mac() {
    let mut a = away_on(Platform::Mac, Platform::Windows);
    sent(&mut a, CTRL_KEY, Press::Down);
    sent(&mut a, ALT_KEY, Press::Down);
    sent(&mut a, ESC_KEY, Press::Down);
    assert!(a.is_active());
}

#[test]
fn the_keys_a_peer_sends_the_active_pc_are_injected_as_sent() {
    let mut b = pc('b', &['a']).on_platform(Platform::Mac);
    b.set_peer_platform(fp('a'), Platform::Windows);
    received(&mut b, 'a', activation('b', Some(pos(5, 6)), 1, 'a'));
    let ctrl = key(CTRL_KEY, Press::Down);
    assert_eq!(received(&mut b, 'a', Input::Key(ctrl)), [Effect::Key(ctrl)]);
}

/// B, active, with its one 1920x1080 monitor at `ours` percent, driven by A, whose primary
/// monitor is at `theirs` percent. B's pointer starts at (1000, 500).
fn driven_at_scales(theirs: u16, ours: u16) -> Crossing {
    let at_scale = |scale_percent| Monitor {
        scale_percent,
        ..monitor(0, 0, 1920, 1080)
    };
    let mut layout = Layout::new();
    layout.set_monitors(&fp('a'), Monitors(vec![at_scale(theirs)]));
    layout.set_monitors(&fp('b'), Monitors(vec![at_scale(ours)]));
    let mut b = Crossing::new(fp('b'), layout);
    b.connected(fp('a'), &mut Vec::new());
    received(&mut b, 'a', activation('b', Some(pos(1000, 500)), 1, 'a'));
    assert!(b.is_active());
    b
}

/// Where B's pointer is after A's mouse moved by each of `motions`, from (1000, 500).
fn pointer_after(b: &mut Crossing, motions: &[(i32, i32)]) -> Position {
    let mut at = pos(1000, 500);
    for &(dx, dy) in motions {
        for effect in received(b, 'a', Input::Motion(PointerMotion { dx, dy })) {
            if let Effect::MoveTo(to) = effect {
                at = to;
            }
        }
    }
    at
}

#[test]
fn motion_is_a_pixel_for_a_pixel_between_equal_scales_and_onto_a_higher_one() {
    for (theirs, ours) in [(100, 100), (150, 150), (100, 150), (100, 200), (125, 300)] {
        let mut b = driven_at_scales(theirs, ours);
        assert_eq!(
            pointer_after(&mut b, &[(1, 0), (0, -1), (30, 7), (-3, 2)]),
            pos(1028, 508),
            "{theirs}% onto {ours}%"
        );
    }
}

#[test]
fn motion_onto_a_lower_scale_slows_by_the_ratio_and_skips_no_pixel() {
    // From a 150% screen onto a 100% one: two pixels here for every three there.
    let mut b = driven_at_scales(150, 100);
    assert_eq!(pointer_after(&mut b, &[(300, -150)]), pos(1200, 400));
    // One pixel at a time, the slowest a mouse moves: the pointer steps one pixel at a
    // time too, two steps for every three motions, and ends where the whole motion does.
    let mut b = driven_at_scales(150, 100);
    let mut at = 1000;
    let mut steps = 0;
    for _ in 0..300 {
        for effect in received(&mut b, 'a', Input::Motion(PointerMotion { dx: 1, dy: 0 })) {
            assert_eq!(effect, Effect::MoveTo(pos(at + 1, 500)), "the next pixel");
            at += 1;
            steps += 1;
        }
    }
    assert_eq!((at, steps), (1200, 200));
}

#[test]
fn the_part_of_a_pixel_left_over_is_kept_in_both_directions() {
    // From 200% onto 100%: half speed. Single steps make a pixel every second one.
    let mut b = driven_at_scales(200, 100);
    assert_eq!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: 1, dy: 0 })),
        []
    );
    assert_eq!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: 1, dy: 0 })),
        [Effect::MoveTo(pos(1001, 500))]
    );
    // Back by one: half a pixel back, which is no move yet; one more makes it.
    assert_eq!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: -1, dy: 0 })),
        []
    );
    assert_eq!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: -1, dy: 0 })),
        [Effect::MoveTo(pos(1000, 500))]
    );
    // Each axis keeps its own.
    assert_eq!(
        pointer_after(&mut b, &[(1, 3), (1, 1), (5, -8)]),
        pos(1003, 498)
    );
}

#[test]
fn a_scale_no_display_has_counts_as_none() {
    // A peer's number is not trusted: zero would divide by zero, and a huge one would stop
    // the pointer.
    for theirs in [0, 49, 1001, u16::MAX] {
        let mut b = driven_at_scales(theirs, 100);
        assert_eq!(
            pointer_after(&mut b, &[(10, 10)]),
            pos(1010, 510),
            "{theirs}"
        );
    }
    let mut b = driven_at_scales(200, 0);
    assert_eq!(pointer_after(&mut b, &[(10, 10)]), pos(1005, 505));
}

#[test]
fn each_of_this_pcs_monitors_slows_by_its_own_scale() {
    // B has a 100% monitor and, right of it, a 200% one; A's is at 200%.
    let mut layout = Layout::new();
    let at_scale = |x, scale_percent| Monitor {
        scale_percent,
        ..monitor(x, 0, 1920, 1080)
    };
    layout.set_monitors(&fp('a'), Monitors(vec![at_scale(0, 200)]));
    layout.set_monitors(
        &fp('b'),
        Monitors(vec![at_scale(0, 100), at_scale(1920, 200)]),
    );
    let mut b = Crossing::new(fp('b'), layout);
    b.connected(fp('a'), &mut Vec::new());
    received(&mut b, 'a', activation('b', Some(pos(1900, 500)), 1, 'a'));
    // Half speed on the first monitor, up to its last column.
    assert_eq!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: 38, dy: 0 })),
        [Effect::MoveTo(pos(1919, 500))]
    );
    // Onto the second: still half for the step that crosses, then a pixel for a pixel.
    assert_eq!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: 2, dy: 0 })),
        [Effect::MoveTo(pos(1920, 500))]
    );
    assert_eq!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: 2, dy: 0 })),
        [Effect::MoveTo(pos(1922, 500))]
    );
}
