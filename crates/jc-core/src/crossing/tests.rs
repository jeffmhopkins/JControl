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

/// A's pointer moves to its right edge and pushes on: it goes to B.
fn cross_a_to_b(a: &mut Crossing) -> Vec<Effect> {
    assert!(captured(a, CapturedEvent::PointerAt(pos(1900, 500))).is_empty());
    captured(a, CapturedEvent::PointerAt(pos(1919, 500)))
}

#[test]
fn pushing_onto_a_connected_peer_hands_it_the_pointer() {
    let mut a = pc('a', &['b']);
    let effects = cross_a_to_b(&mut a);
    assert_eq!(
        effects,
        [
            Effect::ApplyVisibility,
            Effect::Send {
                to: fp('b'),
                input: Input::Enter(pos(0, 500)),
            },
        ]
    );
    assert_eq!(
        a.holder(),
        Holder::Away {
            peer: fp('b'),
            from: pos(1919, 500),
        }
    );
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
fn a_capture_reporting_past_the_edge_crosses_from_the_edge() {
    let mut a = pc('a', &['b']);
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1919, 500))).is_empty());
    let effects = captured(&mut a, CapturedEvent::PointerAt(pos(1925, 500)));
    assert_eq!(
        effects.last(),
        Some(&Effect::Send {
            to: fp('b'),
            input: Input::Enter(pos(0, 500)),
        })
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
fn keys_and_buttons_held_here_are_released_before_the_hand_over() {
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
        effects,
        [
            Effect::Key(key(SHIFT, Press::Up)),
            Effect::Button(ButtonEvent {
                button: Button::Left,
                press: Press::Up,
            }),
            Effect::ApplyVisibility,
            Effect::Send {
                to: fp('b'),
                input: Input::Enter(pos(0, 500)),
            },
        ]
    );
    // The user's own Up, swallowed now, goes nowhere: the peer never had the Down.
    assert!(captured(&mut a, CapturedEvent::Key(key(SHIFT, Press::Up))).is_empty());
}

#[test]
fn while_away_the_local_devices_drive_the_peer() {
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
fn a_controlled_pc_follows_the_controller_and_leaves_at_its_edge() {
    let mut b = pc('b', &['a']);
    assert_eq!(
        received(&mut b, 'a', Input::Enter(pos(0, 500))),
        [Effect::ApplyVisibility, Effect::MoveTo(pos(0, 500))]
    );
    assert_eq!(
        b.holder(),
        Holder::Controlled {
            by: fp('a'),
            at: pos(0, 500),
        }
    );
    assert!(b.visibility().shown);
    assert_eq!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: 10, dy: 5 })),
        [Effect::MoveTo(pos(10, 505))]
    );
    let down = key(SHIFT, Press::Down);
    assert_eq!(received(&mut b, 'a', Input::Key(down)), [Effect::Key(down)]);
    assert_eq!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: -13, dy: 0 })),
        [
            Effect::Send {
                to: fp('a'),
                input: Input::Leave(pos(-3, 505)),
            },
            Effect::ReleaseInjected,
            Effect::ApplyVisibility,
        ]
    );
    assert_eq!(b.holder(), Holder::Here);
    // The pointer left behind is hidden where it stood.
    assert_eq!(
        b.visibility(),
        Visibility {
            hidden: true,
            ..Visibility::default()
        }
    );
    // The controller's input still in flight is dropped.
    assert!(received(&mut b, 'a', Input::Motion(PointerMotion { dx: 1, dy: 0 })).is_empty());
    assert!(received(&mut b, 'a', Input::Key(key(SHIFT, Press::Up))).is_empty());
}

#[test]
fn a_controlled_pointer_stops_at_an_edge_with_nothing_past_it() {
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', Input::Enter(pos(2550, 10)));
    assert_eq!(
        received(
            &mut b,
            'a',
            Input::Motion(PointerMotion { dx: 40, dy: -40 })
        ),
        [Effect::MoveTo(pos(2559, 0))]
    );
    assert!(
        received(&mut b, 'a', Input::Motion(PointerMotion { dx: 5, dy: -5 })).is_empty(),
        "already in the corner"
    );
    // Off the bottom of B, below A's monitor's reach: nothing there either.
    received(
        &mut b,
        'a',
        Input::Motion(PointerMotion {
            dx: -2559,
            dy: 1430,
        }),
    );
    assert!(received(&mut b, 'a', Input::Motion(PointerMotion { dx: -3, dy: 0 })).is_empty());
    assert_eq!(
        b.holder(),
        Holder::Controlled {
            by: fp('a'),
            at: pos(0, 1430),
        }
    );
}

#[test]
fn an_enter_off_the_desktop_lands_on_the_nearest_monitor() {
    let mut b = pc('b', &['a']);
    assert_eq!(
        received(&mut b, 'a', Input::Enter(pos(-4, 2000))),
        [Effect::ApplyVisibility, Effect::MoveTo(pos(0, 1439))]
    );
}

#[test]
fn the_pointer_handed_back_comes_home_where_it_maps() {
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    assert_eq!(
        received(&mut a, 'b', Input::Leave(pos(-3, 700))),
        [Effect::ApplyVisibility, Effect::MoveTo(pos(1917, 700))]
    );
    assert_eq!(a.holder(), Holder::Here);
    assert_eq!(a.visibility(), Visibility::default());
}

#[test]
fn a_leave_that_maps_nowhere_brings_the_pointer_home_where_it_left() {
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    // Below A's monitor: the layouts disagree.
    assert_eq!(
        received(&mut a, 'b', Input::Leave(pos(-3, 1300))),
        [Effect::ApplyVisibility, Effect::MoveTo(pos(1919, 500))]
    );
    // And a Leave that maps back onto the PC that sent it, too. (First the capture reports
    // the move home, which is used up as an echo.)
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1919, 500))).is_empty());
    cross_a_to_b(&mut a);
    assert_eq!(
        received(&mut a, 'b', Input::Leave(pos(100, 100))),
        [Effect::ApplyVisibility, Effect::MoveTo(pos(1919, 500))]
    );
}

#[test]
fn a_leave_onto_a_third_pc_enters_it() {
    let mut a = pc('a', &['b', 'c']);
    cross_a_to_b(&mut a);
    assert_eq!(
        received(&mut a, 'b', Input::Leave(pos(2560, 40))),
        [Effect::Send {
            to: fp('c'),
            input: Input::Enter(pos(0, 40)),
        }]
    );
    assert_eq!(
        a.holder(),
        Holder::Away {
            peer: fp('c'),
            from: pos(1919, 500),
        }
    );
    // A stale Leave from B is ignored now.
    assert!(received(&mut a, 'b', Input::Leave(pos(-3, 40))).is_empty());
    // C hands it back across B: A maps it onto B and enters B again.
    assert_eq!(
        received(&mut a, 'c', Input::Leave(pos(-1, 40))),
        [Effect::Send {
            to: fp('b'),
            input: Input::Enter(pos(2559, 40)),
        }]
    );
}

#[test]
fn input_from_a_pc_not_in_control_is_dropped() {
    let mut b = pc('b', &['a', 'c']);
    assert!(received(&mut b, 'a', Input::Motion(PointerMotion { dx: 1, dy: 1 })).is_empty());
    assert!(received(&mut b, 'a', Input::Key(key(SHIFT, Press::Down))).is_empty());
    assert!(received(&mut b, 'a', Input::Leave(pos(0, 0))).is_empty());
    received(&mut b, 'a', Input::Enter(pos(5, 5)));
    assert!(received(&mut b, 'c', Input::Motion(PointerMotion { dx: 1, dy: 1 })).is_empty());
    assert!(received(&mut b, 'c', Input::Leave(pos(0, 0))).is_empty());
    // And an Enter from a PC without a session.
    let mut b = pc('b', &[]);
    assert!(received(&mut b, 'a', Input::Enter(pos(5, 5))).is_empty());
    assert_eq!(b.holder(), Holder::Here);
}

#[test]
fn a_new_controller_displaces_the_old_one() {
    let mut b = pc('b', &['a', 'c']);
    received(&mut b, 'a', Input::Enter(pos(5, 5)));
    received(&mut b, 'a', Input::Motion(PointerMotion { dx: 5, dy: 0 }));
    assert_eq!(
        received(&mut b, 'c', Input::Enter(pos(2559, 9))),
        [
            Effect::ReleaseInjected,
            Effect::Send {
                to: fp('a'),
                input: Input::Leave(pos(10, 5)),
            },
            Effect::ApplyVisibility,
            Effect::MoveTo(pos(2559, 9)),
        ]
    );
    assert_eq!(
        b.holder(),
        Holder::Controlled {
            by: fp('c'),
            at: pos(2559, 9),
        }
    );
}

#[test]
fn an_enter_while_away_takes_the_pointer_back_from_the_peer_first() {
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    assert_eq!(
        received(&mut a, 'b', Input::Enter(pos(1919, 30))),
        [
            Effect::Send {
                to: fp('b'),
                input: Input::Leave(pos(0, 0)),
            },
            Effect::ApplyVisibility,
            Effect::MoveTo(pos(1919, 30)),
        ]
    );
    assert_eq!(
        a.holder(),
        Holder::Controlled {
            by: fp('b'),
            at: pos(1919, 30),
        }
    );
    // B, having had the same race, takes its pointer back too.
    assert_eq!(
        received(&mut a, 'b', Input::Leave(pos(0, 0))),
        [Effect::ReleaseInjected, Effect::ApplyVisibility]
    );
    assert_eq!(a.holder(), Holder::Here);
}

#[test]
fn the_echo_of_an_injected_move_never_crosses() {
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', Input::Enter(pos(5, 500)));
    received(&mut b, 'a', Input::Motion(PointerMotion { dx: -5, dy: 0 }));
    received(&mut b, 'a', Input::Motion(PointerMotion { dx: -1, dy: 0 }));
    assert_eq!(b.holder(), Holder::Here);
    // The capture reports the injected moves after B is its own again: (5, 500), then
    // (0, 500), which looks like pushing left at the edge where A is.
    assert!(captured(&mut b, CapturedEvent::PointerAt(pos(5, 500))).is_empty());
    assert!(captured(&mut b, CapturedEvent::PointerAt(pos(0, 500))).is_empty());
    assert_eq!(b.holder(), Holder::Here);
    // The user's own push does cross.
    let effects = captured(&mut b, CapturedEvent::PointerAt(pos(-4, 500)));
    assert_eq!(
        effects.last(),
        Some(&Effect::Send {
            to: fp('a'),
            input: Input::Enter(pos(1919, 500)),
        })
    );
}

#[test]
fn a_session_ending_or_starting_over_resets_the_crossing() {
    // Away: the pointer comes home where it left.
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    let mut effects = Vec::new();
    a.disconnected(fp('b'), &mut effects);
    assert_eq!(
        effects,
        [Effect::ApplyVisibility, Effect::MoveTo(pos(1919, 500))]
    );
    assert_eq!(a.holder(), Holder::Here);
    assert!(!a.connected_peers().contains(&fp('b')));
    // Controlled, on a replaced session: everything injected is released.
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', Input::Enter(pos(5, 5)));
    let mut effects = Vec::new();
    b.connected(fp('a'), &mut effects);
    assert_eq!(effects, [Effect::ReleaseInjected, Effect::ApplyVisibility]);
    assert_eq!(b.holder(), Holder::Here);
    // Another peer's session changes nothing.
    let mut a = pc('a', &['b', 'c']);
    cross_a_to_b(&mut a);
    let mut effects = Vec::new();
    a.disconnected(fp('c'), &mut effects);
    assert!(effects.is_empty());
    assert!(matches!(a.holder(), Holder::Away { .. }));
}

#[test]
fn a_layout_without_the_peer_brings_the_pointer_home() {
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    let mut without_b = layout(false);
    without_b.remove(&fp('b'));
    let mut effects = Vec::new();
    a.set_layout(without_b, &mut effects);
    assert_eq!(
        effects,
        [
            Effect::Send {
                to: fp('b'),
                input: Input::Leave(pos(0, 0)),
            },
            Effect::ApplyVisibility,
            Effect::MoveTo(pos(1919, 500)),
        ]
    );
}

#[test]
fn coming_home_now_tells_the_peer_either_way() {
    let mut a = pc('a', &['b']);
    let mut effects = Vec::new();
    a.come_home_now(&mut effects);
    assert!(effects.is_empty());
    cross_a_to_b(&mut a);
    a.come_home_now(&mut effects);
    assert_eq!(
        effects,
        [
            Effect::Send {
                to: fp('b'),
                input: Input::Leave(pos(0, 0)),
            },
            Effect::ApplyVisibility,
            Effect::MoveTo(pos(1919, 500)),
        ]
    );
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', Input::Enter(pos(5, 6)));
    let mut effects = Vec::new();
    b.come_home_now(&mut effects);
    assert_eq!(
        effects,
        [
            Effect::Send {
                to: fp('a'),
                input: Input::Leave(pos(5, 6)),
            },
            Effect::ReleaseInjected,
            Effect::ApplyVisibility,
        ]
    );
}

#[test]
fn a_lost_capture_brings_the_pointer_home_and_tells_the_peer() {
    // Issue #37: the compositor ended the capture while A was away at B.
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    captured(&mut a, CapturedEvent::Key(key(SHIFT, Press::Down)));
    assert_eq!(
        captured(&mut a, CapturedEvent::CaptureLost),
        [
            Effect::Send {
                to: fp('b'),
                input: Input::Leave(pos(0, 0)),
            },
            Effect::ApplyVisibility,
            Effect::MoveTo(pos(1919, 500)),
        ]
    );
    assert_eq!(a.holder(), Holder::Here);
    assert_eq!(a.visibility(), Visibility::default());
    // B, told, stops being controlled and releases what A pressed there.
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', Input::Enter(pos(0, 500)));
    assert_eq!(
        received(&mut b, 'a', Input::Leave(pos(0, 0))),
        [Effect::ReleaseInjected, Effect::ApplyVisibility]
    );
    assert_eq!(b.holder(), Holder::Here);
    // A key held while away was released at B, so its Up goes nowhere.
    assert!(captured(&mut a, CapturedEvent::Key(key(SHIFT, Press::Up))).is_empty());
    // The pointer's echo, then a new push against the edge, cross again as usual.
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1919, 500))).is_empty());
    assert_eq!(
        captured(&mut a, CapturedEvent::PointerAt(pos(1925, 500))).last(),
        Some(&Effect::Send {
            to: fp('b'),
            input: Input::Enter(pos(0, 500)),
        })
    );
}

#[test]
fn a_lost_capture_while_home_or_controlled_changes_nothing() {
    let mut a = pc('a', &['b']);
    assert!(captured(&mut a, CapturedEvent::CaptureLost).is_empty());
    assert_eq!(a.holder(), Holder::Here);
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', Input::Enter(pos(0, 500)));
    assert!(captured(&mut b, CapturedEvent::CaptureLost).is_empty());
    assert_eq!(
        b.holder(),
        Holder::Controlled {
            by: fp('a'),
            at: pos(0, 500),
        }
    );
}

// ---- Pause (M7-9, M7-10) ------------------------------------------------------------------

fn set_paused(crossing: &mut Crossing, paused: bool) -> Vec<Effect> {
    let mut effects = Vec::new();
    crossing.set_paused(paused, &mut effects);
    effects
}

fn sent_to(effects: &[Effect], to: char) -> Vec<Input> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Send { to: t, input } if *t == fp(to) => Some(*input),
            _ => None,
        })
        .collect()
}

#[test]
fn pausing_while_away_comes_home_shown_and_tells_every_peer() {
    let mut a = pc('a', &['b', 'c']);
    cross_a_to_b(&mut a);
    let effects = set_paused(&mut a, true);
    assert_eq!(a.holder(), Holder::Here);
    assert_eq!(
        a.visibility(),
        Holder::Here.visibility(),
        "never hidden at home"
    );
    assert!(matches!(
        sent_to(&effects, 'b')[..],
        [Input::Leave(_), Input::Paused(true)]
    ));
    assert_eq!(sent_to(&effects, 'c'), [Input::Paused(true)]);
    // Paused again: nothing more is said.
    assert!(set_paused(&mut a, true).is_empty());
}

#[test]
fn pausing_while_controlled_sends_the_controllers_pointer_home() {
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', Input::Enter(pos(0, 500)));
    let effects = set_paused(&mut b, true);
    assert_eq!(b.holder(), Holder::Here);
    assert!(effects.contains(&Effect::ReleaseInjected));
    assert!(matches!(
        sent_to(&effects, 'a')[..],
        [Input::Leave(_), Input::Paused(true)]
    ));
}

#[test]
fn a_paused_pc_crosses_nothing_and_resumes_without_a_stray_crossing() {
    let mut a = pc('a', &['b']);
    set_paused(&mut a, true);
    assert!(cross_a_to_b(&mut a).is_empty());
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1930, 500))).is_empty());
    assert_eq!(a.holder(), Holder::Here);
    // While paused the pointer is followed: it went far from the edge, then onto it from
    // below. Before M7-10 the first position after resume was read against the one before
    // the pause, (1919, 500), and slid along the edge read as a push past it (N1).
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(500, 900))).is_empty());
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1919, 900))).is_empty());
    assert_eq!(
        set_paused(&mut a, false),
        [Effect::Send {
            to: fp('b'),
            input: Input::Paused(false),
        }]
    );
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1919, 899))).is_empty());
    assert_eq!(
        a.holder(),
        Holder::Here,
        "moving along the edge doesn't cross"
    );
    // Pushing on crosses again.
    let effects = captured(&mut a, CapturedEvent::PointerAt(pos(1925, 899)));
    assert!(matches!(sent_to(&effects, 'b')[..], [Input::Enter(_)]));
}

#[test]
fn a_position_queued_before_the_pause_crosses_nothing_after_it() {
    let mut a = pc('a', &['b']);
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1900, 500))).is_empty());
    set_paused(&mut a, true);
    // The push past the edge was captured before the pause, but handled after it (N2).
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1919, 500))).is_empty());
    assert_eq!(a.holder(), Holder::Here);
}

#[test]
fn a_peer_that_paused_is_not_entered_until_it_resumes() {
    let mut a = pc('a', &['b']);
    assert!(received(&mut a, 'b', Input::Paused(true)).is_empty());
    assert!(a.paused_peers().contains(&fp('b')));
    assert!(cross_a_to_b(&mut a).is_empty());
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1930, 500))).is_empty());
    assert_eq!(a.holder(), Holder::Here);
    assert_eq!(
        a.visibility(),
        Holder::Here.visibility(),
        "shown at a closed edge"
    );
    received(&mut a, 'b', Input::Paused(false));
    assert!(captured(&mut a, CapturedEvent::PointerAt(pos(1919, 501))).is_empty());
    let effects = captured(&mut a, CapturedEvent::PointerAt(pos(1925, 501)));
    assert!(matches!(sent_to(&effects, 'b')[..], [Input::Enter(_)]));
}

#[test]
fn a_pointer_handed_back_toward_a_paused_third_pc_comes_home() {
    let mut a = pc('a', &['b', 'c']);
    cross_a_to_b(&mut a);
    received(&mut a, 'c', Input::Paused(true));
    // B hands the pointer back past its right edge, onto C.
    let effects = received(&mut a, 'b', Input::Leave(pos(2560, 500)));
    assert!(sent_to(&effects, 'c').is_empty());
    assert_eq!(a.holder(), Holder::Here);
}

#[test]
fn an_enter_that_reaches_a_paused_pc_is_sent_back() {
    let mut b = pc('b', &['a']);
    set_paused(&mut b, true);
    let effects = received(&mut b, 'a', Input::Enter(pos(0, 500)));
    assert_eq!(b.holder(), Holder::Here);
    assert!(matches!(sent_to(&effects, 'a')[..], [Input::Leave(_)]));
    // A maps that point onto B, the PC it was away at, so its pointer comes home.
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    let [Input::Leave(at)] = sent_to(&effects, 'a')[..] else {
        unreachable!("one Leave");
    };
    received(&mut a, 'b', Input::Leave(at));
    assert_eq!(a.holder(), Holder::Here);
}

#[test]
fn a_session_opening_while_paused_hears_of_it_and_starts_unpaused() {
    let mut a = pc('a', &[]);
    set_paused(&mut a, true);
    let mut effects = Vec::new();
    a.connected(fp('b'), &mut effects);
    assert_eq!(
        effects,
        [Effect::Send {
            to: fp('b'),
            input: Input::Paused(true),
        }]
    );
    // B's pause from an earlier session doesn't outlive it.
    let mut c = pc('c', &['b']);
    received(&mut c, 'b', Input::Paused(true));
    c.disconnected(fp('b'), &mut Vec::new());
    c.connected(fp('b'), &mut Vec::new());
    assert!(c.paused_peers().is_empty());
}

const CTRL_KEY: u16 = 0x001D;
const ALT_KEY: u16 = 0x0038;
const RIGHT_ALT_KEY: u16 = 0xE038;
const ESC_KEY: u16 = 0x0001;

#[test]
fn ctrl_alt_esc_while_away_brings_the_pointer_home() {
    for alt in [ALT_KEY, RIGHT_ALT_KEY] {
        let mut a = pc('a', &['b']);
        cross_a_to_b(&mut a);
        captured(&mut a, CapturedEvent::Key(key(CTRL_KEY, Press::Down)));
        captured(&mut a, CapturedEvent::Key(key(alt, Press::Down)));
        // The Esc goes nowhere: the Leave releases the Ctrl and Alt that B got.
        assert_eq!(
            captured(&mut a, CapturedEvent::Key(key(ESC_KEY, Press::Down))),
            [
                Effect::Send {
                    to: fp('b'),
                    input: Input::Leave(pos(0, 0)),
                },
                Effect::ApplyVisibility,
                Effect::MoveTo(pos(1919, 500)),
            ]
        );
        assert_eq!(a.holder(), Holder::Here);
        // The keys coming up afterwards press nothing here and send nothing.
        for code in [ESC_KEY, alt, CTRL_KEY] {
            assert!(captured(&mut a, CapturedEvent::Key(key(code, Press::Up))).is_empty());
        }
    }
}

#[test]
fn esc_without_ctrl_and_alt_still_goes_to_the_peer() {
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    captured(&mut a, CapturedEvent::Key(key(CTRL_KEY, Press::Down)));
    let esc = key(ESC_KEY, Press::Down);
    assert_eq!(
        captured(&mut a, CapturedEvent::Key(esc)),
        [Effect::Send {
            to: fp('b'),
            input: Input::Key(esc),
        }]
    );
    assert!(matches!(a.holder(), Holder::Away { .. }));
}

#[test]
fn the_pointer_left_behind_hides_until_its_own_mouse_moves_it() {
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', Input::Enter(pos(5, 6)));
    let effects = received(&mut b, 'a', Input::Leave(pos(-1, 6)));
    assert!(effects.contains(&Effect::ApplyVisibility));
    assert!(b.visibility().hidden);
    // The capture reporting the pointer where it was left changes nothing.
    assert!(captured(&mut b, CapturedEvent::PointerAt(pos(5, 6))).is_empty());
    assert!(b.visibility().hidden);
    // B's own mouse moves it: it shows.
    assert_eq!(
        captured(&mut b, CapturedEvent::PointerAt(pos(9, 6))),
        [Effect::ApplyVisibility]
    );
    assert_eq!(b.visibility(), Visibility::default());
}

#[test]
fn a_pointer_left_behind_shows_on_any_other_change() {
    // Coming back in from a peer.
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', Input::Enter(pos(5, 6)));
    received(&mut b, 'a', Input::Leave(pos(-1, 6)));
    received(&mut b, 'a', Input::Enter(pos(5, 6)));
    assert!(!b.visibility().hidden);
    // Pausing.
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', Input::Enter(pos(5, 6)));
    received(&mut b, 'a', Input::Leave(pos(-1, 6)));
    assert!(set_paused(&mut b, true).contains(&Effect::ApplyVisibility));
    assert!(!b.visibility().hidden);
    // Taking the pointer home as JControl stops never hides it.
    let mut b = pc('b', &['a']);
    received(&mut b, 'a', Input::Enter(pos(5, 6)));
    let mut effects = Vec::new();
    b.come_home_now(&mut effects);
    assert!(!b.visibility().hidden);
}

#[test]
fn a_key_pressed_as_the_pointer_crosses_comes_up_on_the_peer_too() {
    // The capture reports a press just after the crossing went away, before it swallows:
    // it reached the local apps and goes to the peer too. Its release, which comes up
    // locally, must still reach the peer, or the peer holds it down until the pointer
    // leaves; a stuck Ctrl there turns every key typed into a shortcut.
    let mut a = pc('a', &['b']);
    cross_a_to_b(&mut a);
    let to_b = |input| Effect::Send { to: fp('b'), input };
    let down = key(0x001D, Press::Down);
    assert_eq!(
        captured(&mut a, CapturedEvent::Key(down)),
        [to_b(Input::Key(down))]
    );
    let up = key(0x001D, Press::Up);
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
    let effects = sent(&mut a, ESC_KEY, Press::Down);
    assert!(effects.contains(&Effect::Send {
        to: fp('b'),
        input: Input::Leave(pos(0, 0)),
    }));
    assert_eq!(a.holder(), Holder::Here);
}

#[test]
fn the_keys_a_peer_controlling_this_pc_sends_are_injected_as_sent() {
    let mut b = pc('b', &['a']).on_platform(Platform::Mac);
    b.set_peer_platform(fp('a'), Platform::Windows);
    received(&mut b, 'a', Input::Enter(pos(5, 6)));
    let ctrl = key(CTRL_KEY, Press::Down);
    assert_eq!(received(&mut b, 'a', Input::Key(ctrl)), [Effect::Key(ctrl)]);
}
