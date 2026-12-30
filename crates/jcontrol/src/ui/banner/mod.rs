//! While an agent acts on this PC: an accent border around every monitor and a banner at the
//! top of the first, naming the agent, with the shortcut and Stop (ADR-0017), as in the
//! approved mockup's "Agent in control" screen (docs/design/gui-decisions.md, decision 9). The
//! tray dot is [`crate::tray::agent`].
//!
//! Each is its own borderless, always-on-top window: four thin strips per monitor for the
//! border, which let every click through, and one for the banner, whose ground is
//! transparent round the pill. Only the banner takes clicks, for Stop. Stop, `Ctrl+Alt+Esc` and any move
//! of the user's own mouse or keyboard all end the agent's control: the core does that, and
//! the banner only asks it to.
//!
//! **On Wayland** (GNOME and KDE Plasma, M9-7) an app can't place its own windows or keep
//! them on top, so, as the maintainer chose: there is no border, and the banner opens as a
//! small ordinary window wherever the desktop puts it, with the same pill on the window's
//! ground. The tray's dot and its menu's "Stop agent" are always there
//! ([`crate::linux::dbusmenu`]).

use eframe::egui::{
    self, Align2, Color32, Context, CornerRadius, CursorIcon, Frame, Rect, Sense, Stroke,
    StrokeKind, Ui, ViewportBuilder, ViewportId, WindowLevel, pos2, vec2,
};

use crate::ui::pages::mcp::paint_agent_icon;
use crate::ui::theme::Palette;
use crate::ui::theme::fonts::{Weight, figtree, mono};

/// The border's width, in points, as in the mockup.
pub(crate) const BORDER: f32 = 4.0;

/// The gap between the top of the monitor and the banner.
const TOP_GAP: f32 = 12.0;

/// The shortcut that ends an agent's control, shown on the banner.
pub(crate) const SHORTCUT: &str = "Ctrl+Alt+Esc";

/// The Stop button's ink and fill: dark text on white, on the accent pill, in both themes.
const STOP_FILL: Color32 = Color32::WHITE;
const STOP_INK: Color32 = Color32::from_rgb(0x0e, 0x11, 0x16);

/// An agent in control of this PC, as the banner shows it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InControl {
    /// The agent's name, such as "Claude Desktop".
    pub agent: String,
    /// This PC's monitors, in points on the desktop; the banner sits on the first.
    pub monitors: Vec<Rect>,
}

/// An agent in control of this PC, as the agent wiring reports it (M9-6): its name, and this
/// PC's monitors in physical pixels on the desktop, as the display settings list them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Controlling {
    /// The agent's name, as paired.
    pub agent: String,
    /// This PC's monitors.
    pub monitors: Vec<ControlMonitor>,
}

/// One monitor the border goes round, in physical pixels, with its own display scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ControlMonitor {
    /// Its left, top, width and height, in physical pixels on the desktop.
    pub rect: [i32; 4],
    /// Its DPI, as its display scale sets it: 96 at 100%, 144 at 150%. `None` where the OS
    /// doesn't say, and the window's own scale stands in.
    pub dpi: Option<u32>,
}

/// The DPI of a monitor at 100% scale.
const BASE_DPI: f32 = 96.0;

impl Controlling {
    /// The banner's view of it. Each monitor is turned into points at its own scale, since
    /// each overlay window lives on one monitor and the windowing layer places it in points
    /// at that monitor's scale: a 1920 by 1080 monitor at 100% beside a 150% one stays 1920
    /// by 1080 points. Where a monitor's scale isn't known, `pixels_per_point`, the main
    /// window's own scale, stands in.
    pub(crate) fn in_points(&self, pixels_per_point: f32) -> InControl {
        InControl {
            agent: self.agent.clone(),
            monitors: self
                .monitors
                .iter()
                .map(|m| m.in_points(pixels_per_point))
                .collect(),
        }
    }
}

impl ControlMonitor {
    /// This monitor in points at its own scale, or at `fallback` where that isn't known.
    pub(crate) fn in_points(&self, fallback: f32) -> Rect {
        let scale = self
            .dpi
            .and_then(|dpi| u16::try_from(dpi).ok())
            .map_or(fallback, |dpi| f32::from(dpi) / BASE_DPI);
        let k = if scale > 0.0 { 1.0 / scale } else { 1.0 };
        let [x, y, w, h] = self.rect;
        Rect::from_min_size(
            pos2(x as f32 * k, y as f32 * k),
            vec2(w as f32 * k, h as f32 * k),
        )
    }
}

/// The banner's text: "<agent> is using this PC".
pub(crate) fn headline(agent: &str) -> String {
    format!("{agent} is using this PC")
}

/// Where the banner of `size` sits on `monitor`: centred, `TOP_GAP` below its top.
pub(crate) fn banner_rect(monitor: Rect, size: egui::Vec2) -> Rect {
    let x = monitor.center().x - size.x / 2.0;
    Rect::from_min_size(pos2(x.round(), monitor.top() + TOP_GAP), size)
}

/// The four strips of the border inside `monitor`, `BORDER` wide.
pub(crate) fn border_strips(monitor: Rect) -> [Rect; 4] {
    let b = BORDER
        .min(monitor.width() / 2.0)
        .min(monitor.height() / 2.0);
    [
        Rect::from_min_max(monitor.min, pos2(monitor.max.x, monitor.min.y + b)),
        Rect::from_min_max(pos2(monitor.min.x, monitor.max.y - b), monitor.max),
        Rect::from_min_max(monitor.min, pos2(monitor.min.x + b, monitor.max.y)),
        Rect::from_min_max(pos2(monitor.max.x - b, monitor.min.y), monitor.max),
    ]
}

/// The banner's parts: the icon, the headline, the shortcut, Stop, and the padding between.
struct Measure {
    size: egui::Vec2,
    headline: std::sync::Arc<egui::Galley>,
    shortcut: std::sync::Arc<egui::Galley>,
    stop: std::sync::Arc<egui::Galley>,
}

const ICON: f32 = 18.0;
const GAP: f32 = 10.0;
const PAD_LEFT: f32 = 16.0;
const PAD_RIGHT: f32 = 8.0;
const HEIGHT: f32 = 44.0;

fn measure(ctx: &Context, pal: &Palette, agent: &str) -> Measure {
    let (headline, shortcut, stop) = ctx.fonts_mut(|f| {
        (
            f.layout_no_wrap(
                headline(agent),
                figtree(13.5, Weight::SemiBold),
                pal.on_accent,
            ),
            f.layout_no_wrap(
                SHORTCUT.to_owned(),
                mono(11.5),
                pal.on_accent.gamma_multiply(0.85),
            ),
            f.layout_no_wrap(
                String::from("Stop"),
                figtree(13.5, Weight::SemiBold),
                STOP_INK,
            ),
        )
    });
    let width = PAD_LEFT
        + ICON
        + GAP
        + headline.size().x
        + GAP
        + shortcut.size().x
        + GAP
        + stop.size().x
        + 24.0
        + PAD_RIGHT;
    Measure {
        size: vec2(width.ceil(), HEIGHT),
        headline,
        shortcut,
        stop,
    }
}

/// The margin round the pill in the banner's ordinary window on Wayland.
const WINDOW_MARGIN: f32 = 12.0;

/// The banner window's title.
const BANNER_TITLE: &str = "JControl: agent in control";

/// Whether this desktop lets JControl place its own windows and keep them on top: every
/// desktop but a Wayland one.
pub(crate) fn overlays_placed() -> bool {
    #[cfg(target_os = "linux")]
    {
        static PLACED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *PLACED.get_or_init(|| {
            crate::wire::linux::Session::current() != crate::wire::linux::Session::Wayland
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// Draws the border and the banner while an agent is in control, or nothing with `None`.
/// Returns `true` when the user pressed Stop.
pub(crate) fn show(ctx: &Context, pal: &Palette, control: Option<&InControl>) -> bool {
    let Some(control) = control else {
        return false;
    };
    let placed = overlays_placed();
    if placed {
        for (i, monitor) in control.monitors.iter().enumerate() {
            border(ctx, pal, i, *monitor);
        }
    }
    let m = measure(ctx, pal, &control.agent);
    let (builder, frame) = if placed {
        let Some(first) = control.monitors.first() else {
            return false;
        };
        let rect = banner_rect(*first, m.size);
        (
            overlay(rect, BANNER_TITLE).with_mouse_passthrough(false),
            Frame::NONE,
        )
    } else {
        (
            window(m.size),
            Frame::NONE.fill(pal.bg).inner_margin(WINDOW_MARGIN),
        )
    };
    ctx.show_viewport_immediate(
        ViewportId::from_hash_of("jcontrol.agent-banner"),
        builder,
        |ui, _| {
            let mut stop = false;
            egui::CentralPanel::default()
                .frame(frame)
                .show(ui, |ui| stop = pill(ui, pal, &m));
            stop
        },
    )
}

/// The banner's window on Wayland while the settings window is closed: its size fits `agent`.
#[cfg(target_os = "linux")]
pub(crate) fn alone_window(ctx: &Context, pal: &Palette, agent: &str) -> ViewportBuilder {
    window(measure(ctx, pal, agent).size)
}

/// Draws the banner in the window [`alone_window`] describes. Returns `true` when the user
/// pressed Stop.
#[cfg(target_os = "linux")]
pub(crate) fn show_alone(ui: &mut Ui, pal: &Palette, agent: &str) -> bool {
    let m = measure(ui.ctx(), pal, agent);
    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(pal.bg).inner_margin(WINDOW_MARGIN))
        .show(ui, |ui| pill(ui, pal, &m))
        .inner
}

/// The banner as an ordinary window round a pill of `size`, for a desktop that places it
/// itself: decorated, so the user can move it, and never taking the focus.
fn window(size: egui::Vec2) -> ViewportBuilder {
    ViewportBuilder::default()
        .with_title(BANNER_TITLE)
        .with_inner_size(size + egui::Vec2::splat(2.0 * WINDOW_MARGIN))
        .with_resizable(false)
        .with_active(false)
}

/// A borderless, always-on-top window with a transparent ground, covering `rect`.
fn overlay(rect: Rect, title: &str) -> ViewportBuilder {
    ViewportBuilder::default()
        .with_title(title)
        .with_position(rect.min)
        .with_inner_size(rect.size())
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_taskbar(false)
        .with_active(false)
        .with_window_level(WindowLevel::AlwaysOnTop)
}

/// The border around one monitor: four thin windows along its edges, each solid accent and
/// letting every click through. Strips rather than one window over the whole monitor, so the
/// border never hides the screen where windows can't be see-through (X11 with no compositor).
fn border(ctx: &Context, pal: &Palette, index: usize, monitor: Rect) {
    for (side, strip) in border_strips(monitor).into_iter().enumerate() {
        let builder = overlay(strip, "JControl: agent border").with_mouse_passthrough(true);
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of(("jcontrol.agent-border", index, side)),
            builder,
            |ui, _| {
                egui::CentralPanel::default()
                    .frame(Frame::NONE.fill(pal.accent))
                    .show(ui, |_| {});
            },
        );
    }
}

/// The pill: icon, headline, shortcut and Stop on the accent. `true` when Stop was pressed.
fn pill(ui: &mut Ui, pal: &Palette, m: &Measure) -> bool {
    let rect = Rect::from_min_size(ui.max_rect().min, m.size);
    let painter = ui.painter().clone();
    painter.rect_filled(rect, CornerRadius::same(22), pal.accent);
    let cy = rect.center().y;
    let mut x = rect.left() + PAD_LEFT;
    paint_agent_icon(
        &painter,
        Rect::from_min_size(pos2(x, cy - ICON / 2.0), vec2(ICON, ICON)),
        pal.on_accent,
    );
    x += ICON + GAP;
    let size = m.headline.size();
    painter.galley(
        pos2(x, cy - size.y / 2.0),
        m.headline.clone(),
        pal.on_accent,
    );
    x += size.x + GAP;
    let size = m.shortcut.size();
    painter.galley(
        pos2(x, cy - size.y / 2.0),
        m.shortcut.clone(),
        pal.on_accent,
    );
    x += size.x + GAP;
    let stop_size = m.stop.size() + vec2(24.0, 10.0);
    let stop = Rect::from_min_size(pos2(x, cy - stop_size.y / 2.0), stop_size);
    let response = ui
        .interact(stop, ui.scope_id().with("stop"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let fill = if response.hovered() {
        Color32::from_rgb(0xf3, 0xf5, 0xf8)
    } else {
        STOP_FILL
    };
    painter.rect_filled(stop, CornerRadius::same(255), fill);
    painter.text(
        stop.center(),
        Align2::CENTER_CENTER,
        "Stop",
        figtree(13.5, Weight::SemiBold),
        STOP_INK,
    );
    if response.has_focus() {
        painter.rect_stroke(
            stop.expand(2.0),
            CornerRadius::same(255),
            Stroke::new(2.0, pal.on_accent),
            StrokeKind::Outside,
        );
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor() -> Rect {
        Rect::from_min_size(pos2(1920.0, 0.0), vec2(2560.0, 1440.0))
    }

    fn at(rect: [i32; 4], dpi: Option<u32>) -> ControlMonitor {
        ControlMonitor { rect, dpi }
    }

    #[test]
    fn the_core_s_pixels_become_points() {
        let control = Controlling {
            agent: "Claude".to_owned(),
            monitors: vec![
                at([-1920, 0, 1920, 1080], None),
                at([0, 0, 3840, 2160], None),
            ],
        };
        let shown = control.in_points(2.0);
        assert_eq!(shown.agent, "Claude");
        assert_eq!(
            shown.monitors,
            [
                Rect::from_min_size(pos2(-960.0, 0.0), vec2(960.0, 540.0)),
                Rect::from_min_size(pos2(0.0, 0.0), vec2(1920.0, 1080.0)),
            ]
        );
        assert_eq!(control.in_points(0.0).monitors[1].width(), 3840.0);
    }

    /// DESKTOP-EH3BKSF: a 2160 by 3840 portrait monitor at 150%, then a 1920 by 1080 one at
    /// 100% to its right. The main window sits on the first, so its scale is 1.5; the second
    /// monitor's border must still come out at its own 100%, not 1/1.5 of its size straddling
    /// the edge between them.
    #[test]
    fn mixed_scales_turn_each_monitor_at_its_own_scale() {
        let control = Controlling {
            agent: "Claude".to_owned(),
            monitors: vec![
                at([0, 0, 2160, 3840], Some(144)),
                at([2160, 0, 1920, 1080], Some(96)),
            ],
        };
        let shown = control.in_points(1.5);
        assert_eq!(
            shown.monitors,
            [
                Rect::from_min_size(pos2(0.0, 0.0), vec2(1440.0, 2560.0)),
                Rect::from_min_size(pos2(2160.0, 0.0), vec2(1920.0, 1080.0)),
            ]
        );
        // Placed at each monitor's own scale, the points land back on its pixels.
        let pixels = [[0.0, 0.0, 2160.0, 3840.0], [2160.0, 0.0, 1920.0, 1080.0]];
        for ((r, s), px) in shown.monitors.iter().zip([1.5, 1.0]).zip(pixels) {
            assert_eq!(
                [r.min.x * s, r.min.y * s, r.width() * s, r.height() * s],
                px
            );
        }
    }

    #[test]
    fn a_monitor_with_no_known_scale_uses_the_window_s() {
        let m = at([2160, 0, 1920, 1080], None);
        assert_eq!(
            m.in_points(1.5),
            Rect::from_min_size(pos2(1440.0, 0.0), vec2(1280.0, 720.0))
        );
        assert_eq!(at([0, 0, 960, 540], Some(0)).in_points(1.0).width(), 960.0);
    }

    #[test]
    fn the_banner_names_the_agent() {
        assert_eq!(
            headline("Claude Desktop"),
            "Claude Desktop is using this PC"
        );
    }

    #[test]
    fn the_banner_sits_centred_at_the_top() {
        let r = banner_rect(monitor(), vec2(400.0, 44.0));
        assert_eq!(r.top(), TOP_GAP);
        assert_eq!(r.center().x, monitor().center().x);
        assert_eq!(r.size(), vec2(400.0, 44.0));
    }

    #[test]
    fn the_border_runs_round_the_inside_edge() {
        let m = monitor();
        let [top, bottom, left, right] = border_strips(m);
        assert_eq!(top.height(), BORDER);
        assert_eq!(top.width(), m.width());
        assert_eq!(bottom.max, m.max);
        assert_eq!(left.width(), BORDER);
        assert_eq!(right.max.x, m.max.x);
        for s in [top, bottom, left, right] {
            assert!(m.contains_rect(s));
        }
    }

    #[test]
    fn nothing_shows_without_an_agent() {
        let ctx = Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            assert!(!show(ui.ctx(), &crate::ui::theme::palette::LIGHT, None));
        });
        out.textures_delta.clear();
    }

    #[test]
    fn the_banner_and_border_draw() {
        let ctx = Context::default();
        ctx.set_fonts(crate::ui::theme::fonts::definitions());
        let control = InControl {
            agent: String::from("Claude Desktop"),
            monitors: vec![
                monitor(),
                Rect::from_min_size(egui::Pos2::ZERO, vec2(1920.0, 1080.0)),
            ],
        };
        for pal in [
            &crate::ui::theme::palette::LIGHT,
            &crate::ui::theme::palette::DARK,
        ] {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                assert!(!show(ui.ctx(), pal, Some(&control)));
            });
            out.textures_delta.clear();
        }
    }
}
