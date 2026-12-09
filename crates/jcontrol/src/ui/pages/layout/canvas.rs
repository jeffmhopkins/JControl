//! The drawing: every monitor to scale in its PC's colour, the crossing edges, the drag and
//! the simulated pointer.

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui,
    pos2, vec2,
};
use jc_core::layout::{Layout, MonitorRef, Side};

use crate::ui::theme::Palette;
use crate::ui::theme::fonts::{Weight, figtree};

use super::model::{LayoutPage, Pointer, Scale};
use crate::ui::pages::mcp::{AgentView, paint_agent_icon};

/// The drawing's height, as in the mockup.
pub(super) const HEIGHT: f32 = 250.0;
/// The space kept between the monitors and the drawing's edge.
const PAD: f32 = 24.0;
/// The dot grid's spacing.
const GRID: f32 = 16.0;
/// The room kept under the monitors for the agent badges, while any agent is placed.
const BADGE_ROOM: f32 = 26.0;
/// An agent badge's height.
const BADGE_HEIGHT: f32 = 22.0;
/// A badge's width beyond its name: the padding and the agent icon.
const BADGE_CHROME: f32 = 34.0;
/// The space between two badges under one PC.
const BADGE_GAP: f32 = 6.0;
/// The least width a PC's badges share, for a PC drawn narrower than that.
const BADGE_ROOM_MIN: f32 = 120.0;
/// The narrowest a badge gets: the icon and "…" with a letter or two.
const BADGE_MIN: f32 = 60.0;

/// Draws the layout, with `agents` as badges under the PCs they run on, and handles a drag;
/// returns what the simulated pointer says.
pub(super) fn show(
    ui: &mut Ui,
    pal: &Palette,
    page: &mut LayoutPage,
    agents: &[AgentView],
) -> Pointer {
    let (response, painter) =
        ui.allocate_painter(vec2(ui.available_width(), HEIGHT), Sense::drag());
    let area = response.rect;
    let fit = if agents.is_empty() {
        area
    } else {
        Rect::from_min_max(area.min, pos2(area.max.x, area.max.y - BADGE_ROOM))
    };
    let Some(scale) = page.scale(fit, PAD) else {
        return Pointer::Away;
    };

    if response.drag_started()
        && let Some(at) = ui.input(|i| i.pointer.press_origin())
    {
        page.press(at, scale);
    }
    if page.drag.is_some() {
        if let Some(at) = response.interact_pointer_pos() {
            page.drag_to(at);
        }
        if response.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
            page.drop_pc();
        }
    }

    // The field, with its dot grid.
    painter.rect_filled(area, CornerRadius::same(14), pal.field);
    let painter = painter.with_clip_rect(area.shrink(1.0));
    let mut y = area.top() + GRID / 2.0;
    while y < area.bottom() {
        let mut x = area.left() + GRID / 2.0;
        while x < area.right() {
            painter.circle_filled(pos2(x, y), 1.0, pal.edge2);
            x += GRID;
        }
        y += GRID;
    }
    painter.rect_stroke(
        area,
        CornerRadius::same(14),
        Stroke::new(1.0, pal.edge),
        StrokeKind::Inside,
    );

    let shown = page.shown();
    let dragged = page.drag.as_ref().map(|d| d.pc);
    let scale = page.drag.as_ref().map_or(scale, |d| d.scale);

    // Every PC but the dragged one, where it sits.
    for pc in shown.pcs() {
        if Some(*pc.fingerprint()) == dragged {
            continue;
        }
        for (index, r) in pc.rects().enumerate() {
            monitor(
                &painter,
                pal,
                page,
                &shown,
                &MonitorRef {
                    pc: *pc.fingerprint(),
                    index,
                },
                scale.rect(r),
            );
        }
    }
    edges(&painter, pal, &shown, scale);
    let cut = badges(&painter, pal, page, &shown, scale, agents, dragged);
    // A name cut short shows in full on hover, as a truncated activity log name does.
    if page.drag.is_none()
        && let Some(at) = response.hover_pos()
        && let Some((_, name)) = cut.iter().find(|(chip, _)| chip.contains(at))
    {
        response.clone().on_hover_text_at_pointer(name.as_str());
    }

    // The dragged PC: an outline where it will snap, and its monitors under the pointer.
    if let (Some(fp), Some(drag)) = (dragged, page.drag.as_ref())
        && let Some(stored) = page.layout().pc(&fp)
    {
        let colour = page.colour(&fp);
        if let Some(snapped) = shown.pc(&fp) {
            for r in snapped.rects() {
                painter.rect_stroke(
                    scale.rect(r).shrink(1.0),
                    CornerRadius::same(6),
                    Stroke::new(2.0, colour),
                    StrokeKind::Inside,
                );
            }
        }
        let (dx, dy) = (
            i64::from(drag.proposed.x) - i64::from(stored.offset().x),
            i64::from(drag.proposed.y) - i64::from(stored.offset().y),
        );
        for (index, r) in stored.rects().enumerate() {
            let moved = jc_core::layout::Rect {
                left: r.left + dx,
                top: r.top + dy,
                right: r.right + dx,
                bottom: r.bottom + dy,
            };
            let rect = scale.rect(moved);
            painter.rect_filled(
                rect.translate(vec2(0.0, 4.0)).expand(2.0),
                CornerRadius::same(8),
                Color32::from_black_alpha(40),
            );
            monitor(
                &painter,
                pal,
                page,
                page.layout(),
                &MonitorRef { pc: fp, index },
                rect,
            );
        }
    }

    // The simulated pointer.
    let hover = if page.drag.is_some() {
        None
    } else {
        response.hover_pos()
    };
    let pointer = page.hover(hover, scale);
    if page.drag.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if let Some(at) = hover {
        let (x, y) = scale.pixel(at);
        if shown.locate(x, y).is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        } else {
            ui.ctx().set_cursor_icon(CursorIcon::None);
        }
        arrow(&painter, at, pal.text, pal.bg);
    }
    pointer
}

/// One monitor: a rounded block in its PC's colour, faded with a dashed outline while the PC
/// is offline, named and with its resolution; a portrait one says so.
fn monitor(
    painter: &eframe::egui::Painter,
    pal: &Palette,
    page: &LayoutPage,
    layout: &Layout,
    m: &MonitorRef,
    rect: Rect,
) {
    let Some(info) = layout.pc(&m.pc).and_then(|p| p.monitors().get(m.index)) else {
        return;
    };
    let rect = rect.shrink(1.0);
    let colour = page.colour(&m.pc);
    let offline = page.offline(&m.pc);
    let radius = CornerRadius::same(6);
    if offline {
        painter.rect_filled(rect, radius, colour.lerp_to_gamma(pal.field, 0.55));
        let r = rect.shrink(0.5);
        let path = [
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
            r.left_top(),
        ];
        painter.extend(Shape::dashed_line(
            &path,
            Stroke::new(1.5, colour),
            4.0,
            3.0,
        ));
    } else {
        painter.rect_filled(rect, radius, colour);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, colour.lerp_to_gamma(Color32::BLACK, 0.4)),
            StrokeKind::Inside,
        );
    }
    let text = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let ink = Color32::WHITE;
    let name = page.monitor_name(m);
    let portrait = info.orientation.is_portrait();
    let mut lines = vec![(name, figtree(11.5, Weight::SemiBold))];
    let small = figtree(10.5, Weight::Regular);
    if portrait {
        lines.push((format!("{}×", info.width), small.clone()));
        lines.push((info.height.to_string(), small.clone()));
        lines.push(("portrait".to_owned(), small));
    } else {
        lines.push((format!("{}×{}", info.width, info.height), small));
    }
    let line_height = 13.0;
    let mut y = rect.center().y - line_height * (lines.len() as f32 - 1.0) / 2.0;
    for (s, font) in lines {
        text.text(
            pos2(rect.center().x, y),
            Align2::CENTER_CENTER,
            s,
            font,
            ink,
        );
        y += line_height;
    }
}

/// The crossing edges: a bold line along each run of pixels where the pointer crosses.
fn edges(painter: &eframe::egui::Painter, pal: &Palette, layout: &Layout, scale: Scale) {
    let stroke = Stroke::new(4.0, pal.text);
    for e in layout.edges() {
        let (a, b) = match e.side {
            Side::Left | Side::Right => (
                scale.point(e.line as f32, e.start as f32),
                scale.point(e.line as f32, e.end as f32),
            ),
            Side::Top | Side::Bottom => (
                scale.point(e.start as f32, e.line as f32),
                scale.point(e.end as f32, e.line as f32),
            ),
        };
        painter.line_segment([a, b], stroke);
        // Round caps.
        painter.circle_filled(a, stroke.width / 2.0, stroke.color);
        painter.circle_filled(b, stroke.width / 2.0, stroke.color);
    }
}

/// The simulated pointer: an arrow with its tip at `at`, outlined in the window's colour.
fn arrow(painter: &eframe::egui::Painter, at: Pos2, fill: Color32, halo: Color32) {
    // The mockup's arrow, 12 by 16 points, in convex parts: the head's two triangles and the
    // tail. Outlines first, then the fills over the seams between the parts.
    let p = |x: f32, y: f32| at + vec2(x * 12.0, y * 16.0);
    let (tip, base, notch, wing) = (p(0.0, 0.0), p(0.0, 1.0), p(0.3, 0.72), p(0.9, 0.66));
    let parts = [
        vec![tip, base, notch],
        vec![tip, notch, wing],
        vec![notch, p(0.48, 0.66), p(0.7, 0.92), p(0.55, 1.0)],
    ];
    for part in &parts {
        painter.add(Shape::convex_polygon(
            part.clone(),
            fill,
            Stroke::new(1.5, halo),
        ));
    }
    for part in parts {
        painter.add(Shape::convex_polygon(part, fill, Stroke::NONE));
    }
}

/// Each agent as a badge centred under the monitors of the PC it runs on, outlined in that
/// PC's colour; several on one PC sit side by side. The badges share the width of their PC's
/// monitors (at least [`BADGE_ROOM_MIN`]), kept inside the drawing, and a name that doesn't fit
/// ends in "…". The dragged PC's are left out until it drops. Returns each cut badge and the
/// full name, for its hover.
fn badges(
    painter: &eframe::egui::Painter,
    pal: &Palette,
    page: &LayoutPage,
    shown: &Layout,
    scale: Scale,
    agents: &[AgentView],
    dragged: Option<jc_core::settings::Fingerprint>,
) -> Vec<(Rect, String)> {
    let field = painter.clip_rect().shrink(4.0);
    let mut cut = Vec::new();
    for pc in shown.pcs() {
        if Some(*pc.fingerprint()) == dragged {
            continue;
        }
        let on: Vec<_> = agents
            .iter()
            .filter(|a| a.host_id == *pc.fingerprint())
            .collect();
        let Some(under) = pc.rects().map(|r| scale.rect(r)).reduce(Rect::union) else {
            continue;
        };
        if on.is_empty() {
            continue;
        }
        let colour = page.colour(pc.fingerprint());
        let font = figtree(11.5, Weight::SemiBold);
        let natural: Vec<f32> = on
            .iter()
            .map(|a| {
                painter
                    .layout_no_wrap(a.name.clone(), font.clone(), pal.text)
                    .size()
                    .x
                    + BADGE_CHROME
            })
            .collect();
        let room = under.width().max(BADGE_ROOM_MIN).min(field.width());
        let widths = badge_widths(&natural, room);
        let total = widths.iter().sum::<f32>() + BADGE_GAP * (widths.len() - 1) as f32;
        let left = (under.center().x - total / 2.0)
            .min(field.right() - total)
            .max(field.left());
        let mut x = left;
        let y = under.bottom() + 7.0;
        for (agent, width) in on.iter().zip(widths) {
            let chip = Rect::from_min_size(pos2(x, y), vec2(width, BADGE_HEIGHT));
            let radius = CornerRadius::same(11);
            painter.rect_filled(chip, radius, pal.bg);
            painter.rect_stroke(chip, radius, Stroke::new(1.5, colour), StrokeKind::Inside);
            let icon =
                Rect::from_center_size(pos2(chip.left() + 14.0, chip.center().y), vec2(12.0, 12.0));
            paint_agent_icon(painter, icon, pal.text);
            let mut job = LayoutJob::simple_singleline(agent.name.clone(), font.clone(), pal.text);
            job.wrap = TextWrapping::truncate_at_width(width - BADGE_CHROME);
            let galley = painter.layout_job(job);
            if galley.elided {
                cut.push((chip, agent.name.clone()));
            }
            let at = pos2(chip.left() + 24.0, chip.center().y - galley.size().y / 2.0);
            painter.galley(at, galley, pal.text);
            x += width + BADGE_GAP;
        }
    }
    cut
}

/// The badges' widths: each as wide as its name needs while they all fit in `room`, else each
/// at most an equal share of it, but never under [`BADGE_MIN`].
pub(super) fn badge_widths(natural: &[f32], room: f32) -> Vec<f32> {
    let gaps = BADGE_GAP * natural.len().saturating_sub(1) as f32;
    if natural.iter().sum::<f32>() + gaps <= room {
        return natural.to_vec();
    }
    let share = ((room - gaps) / natural.len() as f32).max(BADGE_MIN);
    natural.iter().map(|w| w.min(share)).collect()
}
