use jc_proto::msg::Orientation;

use super::*;

fn fp(digit: char) -> Fingerprint {
    let nibble = u8::try_from(digit.to_digit(16).expect("a hex digit")).expect("small");
    Fingerprint([nibble << 4 | nibble; 32])
}

fn monitor(x: i32, y: i32, width: u32, height: u32) -> Monitor {
    let orientation = if height > width {
        Orientation::Portrait
    } else {
        Orientation::Landscape
    };
    Monitor {
        name: format!("{width}x{height}"),
        origin: Position { x, y },
        width,
        height,
        orientation,
        primary: x == 0 && y == 0,
        scale_percent: 100,
    }
}

fn monitors(list: &[Monitor]) -> Monitors {
    Monitors(list.to_vec())
}

fn at(x: i32, y: i32) -> Offset {
    Offset { x, y }
}

/// A at the origin with one 1920x1080 monitor; B, one 2560x1440 monitor, placed beside it.
fn two_pcs() -> Layout {
    let mut layout = Layout::new();
    layout.set_monitors(&fp('a'), monitors(&[monitor(0, 0, 1920, 1080)]));
    layout.set_monitors(&fp('b'), monitors(&[monitor(0, 0, 2560, 1440)]));
    layout
}

#[test]
fn monitors_keep_their_real_size_and_portrait_ones_stand_tall() {
    let mut layout = Layout::new();
    let portrait = monitor(1920, 0, 1080, 1920);
    assert_eq!(portrait.resolution(), (1920, 1080));
    layout.set_monitors(&fp('a'), monitors(&[monitor(0, 0, 1920, 1080), portrait]));
    let rects: Vec<Rect> = layout.pcs()[0].rects().collect();
    assert_eq!((rects[0].width(), rects[0].height()), (1920, 1080));
    assert_eq!((rects[1].width(), rects[1].height()), (1080, 1920));
    assert_eq!(
        layout.bounds(),
        Some(Rect {
            left: 0,
            top: 0,
            right: 3000,
            bottom: 1920
        })
    );
}

#[test]
fn the_first_pc_sits_at_the_origin_and_the_next_beside_it() {
    let layout = two_pcs();
    assert_eq!(layout.pc(&fp('a')).expect("a").offset(), at(0, 0));
    assert_eq!(layout.pc(&fp('b')).expect("b").offset(), at(1920, 0));
}

#[test]
fn a_pc_reported_before_its_monitors_has_no_edges_until_they_arrive() {
    let mut layout = Layout::new();
    layout.set_monitors(&fp('a'), monitors(&[monitor(0, 0, 1920, 1080)]));
    layout.set_monitors(&fp('b'), monitors(&[]));
    assert!(layout.edges().is_empty());
    layout.set_monitors(&fp('b'), monitors(&[monitor(0, 0, 1920, 1080)]));
    assert_eq!(layout.edges().len(), 1);
}

#[test]
fn edges_list_how_many_pixels_cross() {
    let edges = two_pcs().edges();
    assert_eq!(
        edges,
        vec![Edge {
            from: MonitorRef {
                pc: fp('a'),
                index: 0
            },
            to: MonitorRef {
                pc: fp('b'),
                index: 0
            },
            side: Side::Right,
            line: 1920,
            start: 0,
            end: 1080,
        }]
    );
    assert_eq!(edges[0].pixels(), 1080);
}

#[test]
fn a_pc_moves_as_one_unit() {
    let mut layout = Layout::new();
    layout.set_monitors(&fp('a'), monitors(&[monitor(0, 0, 1920, 1080)]));
    let b = [monitor(0, 0, 1920, 1080), monitor(1920, -400, 1080, 1920)];
    layout.set_monitors(&fp('b'), monitors(&b));
    let before: Vec<Rect> = layout.pc(&fp('b')).expect("b").rects().collect();
    let offset = layout.move_pc(&fp('b'), at(-3000, 0)).expect("moves");
    let after: Vec<Rect> = layout.pc(&fp('b')).expect("b").rects().collect();
    let (dx, dy) = (after[0].left - before[0].left, after[0].top - before[0].top);
    for (b, a) in before.iter().zip(&after) {
        assert_eq!(*a, b.shifted(dx, dy));
    }
    assert_eq!(layout.pc(&fp('b')).expect("b").monitors(), &b);
    // Dragged to the left of A, B's portrait monitor meets A's left edge.
    assert_eq!(offset, at(-3000, 0));
    let edges = layout.edges();
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].side, Side::Left);
    assert_eq!(edges[0].to.index, 1);
}

#[test]
fn a_dragged_pc_snaps_to_the_nearest_edge() {
    let mut layout = two_pcs();
    // Dropped just below A and a little to the right: snaps up against A's bottom edge.
    let offset = layout.move_pc(&fp('b'), at(300, 1100)).expect("moves");
    assert_eq!(offset, at(300, 1080));
    let edges = layout.edges();
    assert_eq!(edges[0].side, Side::Bottom);
    assert_eq!((edges[0].start, edges[0].end), (300, 1920));
    assert_eq!(edges[0].pixels(), 1620);

    // Dropped far up and right: the nearest place still meeting A is above its top-right
    // corner, along one column.
    let offset = layout.move_pc(&fp('b'), at(2000, -5000)).expect("moves");
    assert_eq!(offset, at(1919, -1440));
    let edges = layout.edges();
    assert_eq!(edges[0].side, Side::Top);
    assert_eq!(edges[0].pixels(), 1);
}

#[test]
fn snapping_never_overlaps_another_pc() {
    let mut layout = two_pcs();
    layout.set_monitors(&fp('c'), monitors(&[monitor(0, 0, 1920, 1080)]));
    // Dropped right on top of A.
    let offset = layout.move_pc(&fp('c'), at(10, 10)).expect("moves");
    let c: Vec<Rect> = layout.pc(&fp('c')).expect("c").rects_at(offset).collect();
    for other in [fp('a'), fp('b')] {
        for r in layout.pc(&other).expect("pc").rects() {
            assert!(!c[0].overlaps(&r), "{offset:?} overlaps {other:?}");
        }
    }
    assert!(layout.edges().iter().any(|e| e.to.pc == fp('c')));
}

#[test]
fn snapping_slides_just_past_a_pc_in_the_way() {
    // A is a tall 1000x3000 column; B sits against A's right edge at the top; C is dropped
    // against A's right edge just under where B starts. The clamped spot is taken by B, and
    // the nearest free spot is just below B, not the far end of A's edge.
    let mut layout = Layout::new();
    layout.set_monitors(&fp('a'), monitors(&[monitor(0, 0, 1000, 3000)]));
    layout.set_monitors(&fp('b'), monitors(&[monitor(0, 0, 1000, 1000)]));
    assert_eq!(layout.pc(&fp('b')).expect("b").offset(), at(1000, 0));
    layout.set_monitors(&fp('c'), monitors(&[monitor(0, 0, 1000, 1000)]));
    let offset = layout.move_pc(&fp('c'), at(1000, 100)).expect("moves");
    assert_eq!(offset, at(1000, 1000));
}

#[test]
fn with_nothing_to_snap_to_a_pc_stays_where_dropped() {
    let mut layout = Layout::new();
    layout.set_monitors(&fp('a'), monitors(&[monitor(0, 0, 1920, 1080)]));
    assert_eq!(layout.snap(&fp('a'), at(50, 60)), Ok(None));
    assert_eq!(layout.move_pc(&fp('a'), at(50, 60)), Ok(at(50, 60)));
}

#[test]
fn an_unknown_pc_is_refused() {
    let mut layout = two_pcs();
    let before = layout.clone();
    assert_eq!(
        layout.move_pc(&fp('c'), at(0, 0)),
        Err(LayoutError::UnknownPc(fp('c')))
    );
    assert_eq!(
        layout.snap(&fp('c'), at(0, 0)),
        Err(LayoutError::UnknownPc(fp('c')))
    );
    assert_eq!(layout, before);
}

#[test]
fn the_pointer_crosses_only_where_monitors_meet() {
    let layout = two_pcs();
    // From A's right edge onto B, at the same row.
    assert_eq!(
        layout.cross(&fp('a'), Position { x: 1919, y: 500 }, Side::Right),
        Some(Hop {
            to: MonitorRef {
                pc: fp('b'),
                index: 0
            },
            at: Position { x: 0, y: 500 },
        })
    );
    // B is taller: below A's bottom row, B's left edge meets nothing and the pointer stops.
    assert_eq!(
        layout.cross(&fp('b'), Position { x: 0, y: 1200 }, Side::Left),
        None
    );
    assert_eq!(
        layout.cross(&fp('b'), Position { x: 0, y: 1079 }, Side::Left),
        Some(Hop {
            to: MonitorRef {
                pc: fp('a'),
                index: 0
            },
            at: Position { x: 1919, y: 1079 },
        })
    );
    // Not at an edge, or off its own monitors: no crossing.
    assert_eq!(
        layout.cross(&fp('a'), Position { x: 100, y: 100 }, Side::Right),
        None
    );
    assert_eq!(
        layout.cross(&fp('a'), Position { x: 5000, y: 100 }, Side::Right),
        None
    );
}

#[test]
fn moving_onto_a_pcs_own_monitor_is_left_to_its_os() {
    let mut layout = Layout::new();
    layout.set_monitors(
        &fp('a'),
        monitors(&[monitor(0, 0, 1920, 1080), monitor(1920, 0, 1920, 1080)]),
    );
    layout.set_monitors(&fp('b'), monitors(&[monitor(0, 0, 1920, 1080)]));
    assert_eq!(layout.pc(&fp('b')).expect("b").offset(), at(3840, 0));
    assert_eq!(
        layout.cross(&fp('a'), Position { x: 1919, y: 10 }, Side::Right),
        None
    );
    assert_eq!(
        layout
            .cross(&fp('a'), Position { x: 3839, y: 10 }, Side::Right)
            .map(|hop| hop.to.pc),
        Some(fp('b'))
    );
}

#[test]
fn hovering_names_the_monitor_under_the_pointer() {
    let layout = two_pcs();
    assert_eq!(
        layout.locate(1920, 1400),
        Some(MonitorRef {
            pc: fp('b'),
            index: 0
        })
    );
    assert_eq!(layout.locate(0, 0).map(|m| m.pc), Some(fp('a')));
    assert_eq!(layout.locate(100, 1200), None);
    assert_eq!(layout.locate(-1, 0), None);
}

#[test]
fn new_monitors_that_overlap_or_detach_snap_again() {
    let mut layout = two_pcs();
    // A gains a monitor where B sits: B is pushed off it, and still meets A.
    layout.set_monitors(
        &fp('a'),
        monitors(&[monitor(0, 0, 1920, 1080), monitor(1920, 0, 1920, 1080)]),
    );
    let a: Vec<Rect> = layout.pc(&fp('a')).expect("a").rects().collect();
    let b: Vec<Rect> = layout.pc(&fp('b')).expect("b").rects().collect();
    assert!(a.iter().all(|ra| b.iter().all(|rb| !ra.overlaps(rb))));
    assert!(!layout.edges().is_empty());

    // B's monitor moves on its own desktop so it no longer meets A: B snaps back.
    let mut layout = two_pcs();
    layout.set_monitors(&fp('b'), monitors(&[monitor(5000, 5000, 2560, 1440)]));
    assert!(!layout.edges().is_empty());
}

#[test]
fn a_kept_place_survives_new_monitors() {
    let mut layout = two_pcs();
    let offset = layout.move_pc(&fp('b'), at(300, 1100)).expect("moves");
    layout.set_monitors(&fp('b'), monitors(&[monitor(0, 0, 2560, 1440)]));
    assert_eq!(layout.pc(&fp('b')).expect("b").offset(), offset);
}

#[test]
fn removing_a_pc_drops_its_edges() {
    let mut layout = two_pcs();
    let removed = layout.remove(&fp('b')).expect("removed");
    assert_eq!(removed.fingerprint(), &fp('b'));
    assert!(layout.edges().is_empty());
    assert!(layout.remove(&fp('b')).is_none());
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Wrapper {
    layout: Layout,
}

#[test]
fn toml_round_trips() {
    let mut layout = Layout::new();
    layout.set_monitors(
        &fp('a'),
        monitors(&[monitor(0, 0, 1920, 1080), monitor(-1080, -400, 1080, 1920)]),
    );
    layout.set_monitors(&fp('b'), monitors(&[monitor(0, 0, 2560, 1440)]));
    let wrapper = Wrapper { layout };
    let text = toml::to_string(&wrapper).expect("encodes");
    assert!(text.contains("[[layout.pc]]"), "{text}");
    assert!(text.contains("orientation = \"portrait\""), "{text}");
    let back: Wrapper = toml::from_str(&text).expect("decodes");
    assert_eq!(back, wrapper);
}

#[test]
fn a_pc_listed_twice_is_refused() {
    let one = format!(
        "[[layout.pc]]\nfingerprint = \"{}\"\nx = 0\ny = 0\n",
        "a".repeat(64)
    );
    let text = format!("{one}{one}");
    let err = toml::from_str::<Wrapper>(&text).expect_err("refused");
    assert!(err.to_string().contains("listed twice"), "{err}");
}

#[test]
fn monitors_default_to_none_and_primary_to_false() {
    let text = format!(
        "[[layout.pc]]\nfingerprint = \"{a}\"\nx = 5\ny = -7\n\n\
         [[layout.pc]]\nfingerprint = \"{b}\"\nx = 0\ny = 0\n\
         [[layout.pc.monitors]]\nname = \"M\"\nx = 0\ny = 0\nwidth = 10\nheight = 20\n\
         orientation = \"portrait-flipped\"\n",
        a = "a".repeat(64),
        b = "b".repeat(64),
    );
    let layout = toml::from_str::<Wrapper>(&text).expect("decodes").layout;
    assert_eq!(layout.pcs()[0].offset(), at(5, -7));
    assert!(layout.pcs()[0].monitors().is_empty());
    let m = &layout.pcs()[1].monitors()[0];
    assert_eq!(m.orientation, Orientation::PortraitFlipped);
    assert!(!m.primary);
}

fn revision(number: u64, editor: char) -> Revision {
    Revision {
        number,
        editor: fp(editor).0,
    }
}

#[test]
fn the_revision_round_trips_and_a_file_without_it_has_none() {
    let mut layout = two_pcs();
    layout.set_revision(Some(revision(4, 'b')));
    let wrapper = Wrapper { layout };
    let text = toml::to_string(&wrapper).expect("encodes");
    assert!(text.contains("revision = 4"), "{text}");
    assert!(
        text.contains(&format!("editor = \"{}\"", "b".repeat(64))),
        "{text}"
    );
    let back: Wrapper = toml::from_str(&text).expect("decodes");
    assert_eq!(back, wrapper);

    let plain = Wrapper { layout: two_pcs() };
    let text = toml::to_string(&plain).expect("encodes");
    assert!(!text.contains("revision"), "{text}");
    assert_eq!(
        toml::from_str::<Wrapper>(&text)
            .expect("decodes")
            .layout
            .revision(),
        None
    );
}

fn lists() -> Vec<(Fingerprint, Monitors)> {
    vec![
        (fp('b'), monitors(&[monitor(0, 0, 2560, 1440)])),
        (fp('a'), monitors(&[monitor(0, 0, 1920, 1080)])),
    ]
}

#[test]
fn with_no_arrangement_pcs_go_left_to_right_by_fingerprint() {
    let layout = Layout::arranged(None, &[(fp('b'), at(-5000, 0))], lists());
    assert_eq!(layout.pc(&fp('a')).expect("a").offset(), at(0, 0));
    assert_eq!(layout.pc(&fp('b')).expect("b").offset(), at(1920, 0));
    assert_eq!(layout.revision(), None);
    assert_eq!(
        layout.arrangement(),
        None,
        "nothing to share before an edit"
    );
}

#[test]
fn an_arrangement_puts_each_pc_where_the_user_left_it() {
    // B above A: B's bottom edge meets A's top edge.
    let places = [(fp('a'), at(0, 0)), (fp('b'), at(-320, -1440))];
    let layout = Layout::arranged(Some(revision(1, 'a')), &places, lists());
    assert_eq!(layout.pc(&fp('b')).expect("b").offset(), at(-320, -1440));
    let edges = layout.edges();
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].side, Side::Top);
    let shared = layout.arrangement().expect("an arrangement");
    assert_eq!(shared.revision, revision(1, 'a'));
    assert_eq!(shared.places.len(), 2);
}

#[test]
fn a_pc_the_arrangement_does_not_place_goes_beside_the_rest() {
    let places = [(fp('a'), at(0, 0)), (fp('b'), at(-2560, 0))];
    let mut all = lists();
    all.push((fp('c'), monitors(&[monitor(0, 0, 1920, 1080)])));
    let layout = Layout::arranged(Some(revision(2, 'b')), &places, all);
    assert_eq!(layout.pc(&fp('b')).expect("b").offset(), at(-2560, 0));
    assert_eq!(layout.pc(&fp('c')).expect("c").offset(), at(1920, 0));
}

#[test]
fn an_arranged_pc_whose_monitors_changed_snaps_from_its_place() {
    // B was arranged right of a 1920-wide A; A's monitor is now 2560 wide, so B would overlap.
    let places = [(fp('a'), at(0, 0)), (fp('b'), at(1920, 0))];
    let lists = vec![
        (fp('a'), monitors(&[monitor(0, 0, 2560, 1440)])),
        (fp('b'), monitors(&[monitor(0, 0, 1920, 1080)])),
    ];
    let layout = Layout::arranged(Some(revision(1, 'a')), &places, lists.clone());
    assert_eq!(layout.pc(&fp('b')).expect("b").offset(), at(2560, 0));
    // Built again from the same inputs, in any order, it comes out the same.
    let reversed: Vec<_> = lists.into_iter().rev().collect();
    assert_eq!(
        Layout::arranged(Some(revision(1, 'a')), &places, reversed),
        layout
    );
}
