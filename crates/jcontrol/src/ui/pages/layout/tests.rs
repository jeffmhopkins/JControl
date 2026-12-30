use eframe::egui::{Context, Rect, pos2};
use jc_core::layout::{Layout, MonitorRef};
use jc_core::msg::{Monitor, Monitors, Orientation};
use jc_proto::Fingerprint;
use jc_proto::msg::Position;

use super::model::{LayoutPage, LayoutPc, Pointer, Scale};
use super::*;
use crate::ui::shell::state::Page;
use crate::ui::theme::{self, Appearance, palette::LIGHT};

const MAIN: Fingerprint = Fingerprint([0x5b; 32]);
const OFFICE: Fingerprint = Fingerprint([0xa4; 32]);
const UBUNTU: Fingerprint = Fingerprint([0x3c; 32]);

fn monitor(x: i32, y: i32, width: u32, height: u32) -> Monitor {
    Monitor {
        name: "Panel".to_owned(),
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

/// Main-PC with two 2560 by 1440 monitors, then Office-PC with a 1920 by 1080 one and a
/// portrait 1080 by 1920 one, placed right of Main-PC with their tops level.
fn layout() -> Layout {
    let mut l = Layout::new();
    l.set_monitors(
        &MAIN,
        Monitors(vec![
            monitor(0, 0, 2560, 1440),
            monitor(2560, 0, 2560, 1440),
        ]),
    );
    l.set_monitors(
        &OFFICE,
        Monitors(vec![
            monitor(0, 0, 1920, 1080),
            monitor(1920, 0, 1080, 1920),
        ]),
    );
    l
}

fn pcs() -> Vec<LayoutPc> {
    vec![
        LayoutPc {
            fingerprint: MAIN,
            name: "Main-PC".to_owned(),
            connected: true,
            this_pc: true,
        },
        LayoutPc {
            fingerprint: OFFICE,
            name: "Office-PC".to_owned(),
            connected: true,
            this_pc: false,
        },
        LayoutPc {
            fingerprint: UBUNTU,
            name: "Ubuntu-Box".to_owned(),
            connected: false,
            this_pc: false,
        },
    ]
}

fn page() -> LayoutPage {
    let mut p = LayoutPage::default();
    p.set(layout(), pcs());
    p
}

/// The drawing's area in these tests.
fn area() -> Rect {
    Rect::from_min_size(pos2(0.0, 0.0), eframe::egui::vec2(700.0, 250.0))
}

fn scale(p: &LayoutPage) -> Scale {
    p.scale(area(), 24.0).expect("monitors are known")
}

/// The screen point at the middle of monitor `index` of `pc`.
fn centre_of(p: &LayoutPage, pc: &Fingerprint, index: usize) -> eframe::egui::Pos2 {
    let r = p
        .layout()
        .pc(pc)
        .and_then(|pc| pc.rects().nth(index))
        .expect("monitor");
    scale(p).rect(r).center()
}

#[test]
fn monitors_are_drawn_to_scale_and_portrait_stands_tall() {
    let p = page();
    let s = scale(&p);
    let office = p.layout().pc(&OFFICE).expect("office");
    let rects: Vec<_> = office.rects().map(|r| s.rect(r)).collect();
    let (landscape, portrait) = (rects[0], rects[1]);
    assert!(portrait.height() > portrait.width());
    assert!(landscape.width() > landscape.height());
    // One scale for every monitor: 1920 wide is 1920 / 1080 times 1080 wide.
    let ratio = landscape.width() / portrait.width();
    assert!((ratio - 1920.0 / 1080.0).abs() < 0.01, "{ratio}");
    // The whole layout fits inside the drawing.
    let bounds = s.rect(p.layout().bounds().expect("bounds"));
    assert!(area().shrink(23.0).contains_rect(bounds), "{bounds:?}");
}

#[test]
fn screen_points_map_back_to_layout_pixels() {
    let p = page();
    let s = scale(&p);
    let (x, y) = s.pixel(s.point(3000.5, 700.5));
    assert!((x - 3000).abs() <= 1 && (y - 700).abs() <= 1, "{x}, {y}");
}

#[test]
fn monitors_are_numbered_only_on_pcs_with_several() {
    let mut p = page();
    let mut l = layout();
    l.set_monitors(&UBUNTU, Monitors(vec![monitor(0, 0, 1920, 1200)]));
    p.set(l, pcs());
    let m = |pc, index| p.monitor_name(&MonitorRef { pc, index });
    assert_eq!(m(MAIN, 1), "Main-PC 2");
    assert_eq!(m(OFFICE, 0), "Office-PC 1");
    assert_eq!(m(UBUNTU, 0), "Ubuntu-Box");
}

#[test]
fn a_pc_the_core_did_not_name_shows_its_short_fingerprint() {
    let mut p = LayoutPage::default();
    p.set(layout(), Vec::new());
    assert_eq!(p.name(&OFFICE), "A4A4 A4A4");
    assert!(p.offline(&OFFICE));
}

#[test]
fn each_pc_keeps_its_own_colour() {
    let p = page();
    assert_ne!(p.colour(&MAIN), p.colour(&OFFICE));
    let fps = [[0x5b; 4], [0xa4; 4]];
    let shell = crate::ui::theme::colour::pc_colours(&fps);
    assert_eq!(p.colour(&MAIN), shell[0]);
    assert_eq!(p.colour(&OFFICE), shell[1]);
}

#[test]
fn crossing_edges_are_listed_with_their_pixels() {
    let p = page();
    let list = p.crossings();
    assert_eq!(list.len(), 1, "{list:?}");
    let c = &list[0];
    assert_eq!(c.ends[0].1, "Main-PC 2 right edge");
    assert_eq!(c.ends[1].1, "Office-PC 1 left edge");
    assert_eq!(c.ends[0].0, p.colour(&MAIN));
    assert_eq!(
        c.detail,
        "1080 px cross. On the other 360 px of the longer edge the pointer stops."
    );
}

#[test]
fn a_whole_edge_says_so() {
    let mut l = Layout::new();
    l.set_monitors(&MAIN, Monitors(vec![monitor(0, 0, 1920, 1080)]));
    l.set_monitors(&OFFICE, Monitors(vec![monitor(0, 0, 1920, 1080)]));
    let mut p = LayoutPage::default();
    p.set(l, pcs());
    let list = p.crossings();
    assert_eq!(list[0].detail, "1080 px cross: the whole edge.");
}

#[test]
fn no_crossing_names_this_pc() {
    let mut l = Layout::new();
    l.set_monitors(&MAIN, Monitors(vec![monitor(0, 0, 1920, 1080)]));
    let mut p = LayoutPage::default();
    p.set(l, pcs());
    assert!(p.crossings().is_empty());
    assert_eq!(p.this_pc_name(), "Main-PC");
}

#[test]
fn dragging_a_monitor_moves_its_whole_pc_and_snaps_on_drop() {
    let mut p = page();
    let s = scale(&p);
    let before = p.layout().pc(&OFFICE).expect("office").offset();
    // Grab Office-PC's portrait monitor and pull it down under Main-PC.
    let grab = centre_of(&p, &OFFICE, 1);
    assert!(p.press(grab, s));
    assert_eq!(p.drag.as_ref().map(|d| d.pc), Some(OFFICE));
    p.drag_to(grab + eframe::egui::vec2(-200.0, 120.0));
    let proposed = p.drag.as_ref().expect("drag").proposed;
    assert!(
        proposed.x < before.x && proposed.y > before.y,
        "{proposed:?}"
    );
    // The page draws where it would snap, and lists that layout's edges.
    let shown = p.shown();
    assert_ne!(shown.pc(&OFFICE).expect("office").offset(), proposed);
    assert!(!p.crossings().is_empty());
    // The drop snaps it, moves both its monitors together, and hands the layout over once.
    assert!(p.drop_pc());
    let after = p.layout().pc(&OFFICE).expect("office");
    assert_eq!(after.offset(), shown.pc(&OFFICE).expect("office").offset());
    let rects: Vec<_> = after.rects().collect();
    assert_eq!(rects[1].left - rects[0].left, 1920);
    assert!(p.drag.is_none());
    assert_eq!(p.take_edited().as_ref(), Some(p.layout()));
    assert_eq!(p.take_edited(), None);
}

#[test]
fn a_drop_where_it_started_changes_nothing() {
    let mut p = page();
    let s = scale(&p);
    assert!(p.press(centre_of(&p, &OFFICE, 0), s));
    assert!(!p.drop_pc());
    assert_eq!(p.take_edited(), None);
}

#[test]
fn pressing_between_monitors_starts_no_drag() {
    let mut p = page();
    let s = scale(&p);
    assert!(!p.press(pos2(1.0, 1.0), s));
    assert!(p.drag.is_none());
}

#[test]
fn a_new_layout_without_the_dragged_pc_ends_the_drag() {
    let mut p = page();
    let s = scale(&p);
    assert!(p.press(centre_of(&p, &OFFICE, 0), s));
    let mut l = layout();
    l.remove(&OFFICE);
    p.set(l, pcs());
    assert!(p.drag.is_none());
}

#[test]
fn the_pointer_names_its_monitor_and_says_when_it_crossed() {
    let mut l = layout();
    l.set_monitors(&UBUNTU, Monitors(vec![monitor(0, 0, 1920, 1200)]));
    let mut p = LayoutPage::default();
    p.set(l, pcs());
    let s = scale(&p);
    assert_eq!(p.hover(None, s), Pointer::Away);
    assert_eq!(p.hover(Some(pos2(0.0, 0.0)), s), Pointer::Outside);

    let on_main = p.hover(Some(centre_of(&p, &MAIN, 0)), s);
    let Pointer::On {
        monitor, crossed, ..
    } = &on_main
    else {
        panic!("{on_main:?}");
    };
    assert_eq!(monitor, "Main-PC 1");
    assert_eq!(crossed, &None);
    let (before, name, after) = on_main.line();
    assert_eq!(before, "Pointer on ");
    assert_eq!(name.map(|n| n.0).as_deref(), Some("Main-PC 1"));
    assert!(after.starts_with(" at 12"), "{after}");

    let on_office = p.hover(Some(centre_of(&p, &OFFICE, 0)), s);
    assert!(
        matches!(&on_office, Pointer::On { crossed: Some((from, false)), .. } if from == "Main-PC"),
        "{on_office:?}"
    );
    let on_ubuntu = p.hover(Some(centre_of(&p, &UBUNTU, 0)), s);
    let (_, _, after) = on_ubuntu.line();
    assert!(
        after.ends_with("(just crossed from Office-PC; offline, so it would stop at the edge)"),
        "{after}"
    );
}

#[test]
fn the_page_falls_back_to_the_placeholder_until_a_monitor_is_known() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut state = ShellState {
        page: Page::Layout,
        ..ShellState::default()
    };
    let mut shown = true;
    let mut out = ctx.run_ui(Default::default(), |ui| {
        shown = crate::ui::pages::show(ui, &LIGHT, &mut state);
    });
    out.textures_delta.clear();
    assert!(!shown);
}

#[test]
fn the_page_lays_out_in_both_themes_and_while_dragging() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut l = layout();
    l.set_monitors(&UBUNTU, Monitors(vec![monitor(0, 0, 1920, 1200)]));
    set(&ctx, l, pcs());
    let mut state = ShellState {
        page: Page::Layout,
        ..ShellState::default()
    };
    for dragging in [false, true] {
        if dragging {
            let mut page = load(&ctx);
            let s = scale(&page);
            let grab = centre_of(&page, &OFFICE, 0);
            assert!(page.press(grab, s));
            page.drag_to(grab + eframe::egui::vec2(30.0, 40.0));
            store(&ctx, page);
        }
        for appearance in [Appearance::Light, Appearance::Dark] {
            theme::apply(&ctx, appearance);
            let mut shown = false;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let pal = Palette::of(ui.ctx().theme());
                shown = crate::ui::pages::show(ui, pal, &mut state);
            });
            out.textures_delta.clear();
            assert!(shown);
            assert!(!out.shapes.is_empty());
        }
    }
    // No pointer button is down in these frames, so the drag ended with a drop.
    assert!(load(&ctx).drag.is_none());
    assert!(take_edited(&ctx).is_some());
    assert_eq!(take_edited(&ctx), None);
}

#[test]
fn the_page_fonts_have_its_symbols() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut out = ctx.run_ui(Default::default(), |_| {});
    out.textures_delta.clear();
    for weight in [Weight::Regular, Weight::Medium, Weight::SemiBold] {
        for c in ['×', '↔'] {
            assert!(
                ctx.fonts_mut(|f| f.has_glyph(&figtree(14.0, weight), c)),
                "{c} in {weight:?}"
            );
        }
    }
}

fn agent(byte: u8, name: &str, host: Fingerprint, address: Option<&str>) -> AgentView {
    AgentView {
        id: Fingerprint([byte; 32]),
        name: name.to_owned(),
        host: "Host".to_owned(),
        host_id: host,
        host_colour: eframe::egui::Color32::TRANSPARENT,
        fingerprint: crate::ui::shell::link::ShownFingerprint {
            hex: [byte; 4],
            squares: [[0, 0, 0]; 4],
        },
        last_used: None,
        address: address.map(str::to_owned),
    }
}

#[test]
fn agents_on_a_pc_in_the_layout_sit_under_it_and_the_rest_go_below() {
    let (placed, elsewhere) = split_agents(
        &layout(),
        vec![
            agent(1, "Claude Desktop", MAIN, None),
            agent(2, "JBrain", Fingerprint([0x77; 32]), Some("192.168.1.40")),
            // Ubuntu-Box is paired but has sent no monitors, so it isn't drawn.
            agent(3, "Claude Code", UBUNTU, None),
            agent(4, "Office agent", OFFICE, None),
        ],
    );
    let names = |v: &[AgentView]| v.iter().map(|a| a.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&placed), ["Claude Desktop", "Office agent"]);
    assert_eq!(names(&elsewhere), ["JBrain", "Claude Code"]);
}

#[test]
fn the_page_lays_out_with_agents() {
    let ctx = Context::default();
    theme::install(&ctx);
    set(&ctx, layout(), pcs());
    crate::ui::pages::mcp::apply(
        &ctx,
        crate::ui::pages::mcp::McpUpdate::Agents(vec![
            agent(1, "Claude Desktop", MAIN, None),
            agent(5, "Claude Code", MAIN, None),
            agent(2, "JBrain", Fingerprint([0x77; 32]), Some("192.168.1.40")),
        ]),
    );
    let mut state = ShellState {
        page: Page::Layout,
        ..ShellState::default()
    };
    for appearance in [Appearance::Light, Appearance::Dark] {
        theme::apply(&ctx, appearance);
        let mut shown = false;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let pal = Palette::of(ui.ctx().theme());
            shown = crate::ui::pages::show(ui, pal, &mut state);
        });
        out.textures_delta.clear();
        assert!(shown);
    }
}

#[test]
fn badges_keep_their_width_while_they_fit_and_share_the_room_when_not() {
    use super::canvas::badge_widths;
    assert_eq!(badge_widths(&[100.0, 80.0], 200.0), vec![100.0, 80.0]);
    // 300 wide, two badges and a 6 px gap: 147 each at most.
    assert_eq!(badge_widths(&[400.0, 80.0], 300.0), vec![147.0, 80.0]);
    // Never under 60, even with no room.
    assert_eq!(badge_widths(&[400.0, 400.0, 400.0], 90.0), vec![60.0; 3]);
}

#[test]
fn a_long_agent_name_lays_out_cut_short() {
    let ctx = Context::default();
    theme::install(&ctx);
    set(&ctx, layout(), pcs());
    crate::ui::pages::mcp::apply(
        &ctx,
        crate::ui::pages::mcp::McpUpdate::Agents(vec![
            agent(
                1,
                &"A very long agent name that goes on ".repeat(6),
                OFFICE,
                None,
            ),
            agent(5, "Claude Code", OFFICE, None),
        ]),
    );
    let mut state = ShellState {
        page: Page::Layout,
        ..ShellState::default()
    };
    let mut out = ctx.run_ui(Default::default(), |ui| {
        let pal = Palette::of(ui.ctx().theme());
        assert!(crate::ui::pages::show(ui, pal, &mut state));
    });
    out.textures_delta.clear();
    // Every shape stays inside the window, badges included.
    let screen = ctx.content_rect();
    for clipped in &out.shapes {
        let r = clipped.shape.visual_bounding_rect();
        if r.is_positive() && r.top() < screen.bottom() {
            assert!(r.right() <= screen.right() + 1.0, "{r:?} past {screen:?}");
        }
    }
}
