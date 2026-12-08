//! The Layout page: the screen layout editor (design/gui-decisions.md, decision 7).
//!
//! Every monitor of every PC is drawn to scale from its real resolution and orientation, so a
//! portrait monitor stands tall, in its PC's colour. Dragging a monitor moves its whole PC as
//! one unit, since each PC's operating system owns its own monitors' arrangement, and the drop
//! snaps it to the nearest edge of another PC's monitor (`jc_core::layout`). The edges where
//! the pointer crosses between PCs are drawn bold and listed with how many pixels cross; on
//! the rest of a longer edge the pointer stops. Moving the mouse over the drawing simulates
//! the pointer and names the monitor it is on.
//!
//! Each paired agent shows as a badge right under the monitors of the PC it runs on, in that
//! PC's colour; an agent on a machine that isn't in the layout, such as a network agent
//! (ADR-0024), is named on one line under the drawing (design/agents-on-pairing-layout/,
//! option B, the maintainer's pick).
//!
//! The page keeps its state in the window's memory. The core hands it the layout with
//! [`set`] and takes a layout the user changed with [`take_edited`]; until the core has sent
//! a monitor, the page falls back to the shell's placeholder.

mod canvas;
mod model;

#[cfg(test)]
mod tests;

use eframe::egui::{Color32, Context, Id, Label, Sense, Ui, text::LayoutJob, vec2};
use jc_core::layout::Layout;

use crate::ui::pages::mcp::{self, AgentView};
use crate::ui::shell::state::ShellState;
use crate::ui::theme::Palette;
use crate::ui::theme::fonts::{Weight, figtree};
use crate::ui::theme::widgets::{card, empty_note, page_header, row_separator};

pub(crate) use model::LayoutPc;
use model::{LayoutPage, Pointer};

/// Where the page keeps its state in the window's memory.
fn key() -> Id {
    Id::unique("jcontrol.layout_page")
}

fn load(ctx: &Context) -> LayoutPage {
    ctx.data_mut(|d| d.get_temp::<LayoutPage>(key()))
        .unwrap_or_default()
}

fn store(ctx: &Context, page: LayoutPage) {
    ctx.data_mut(|d| d.insert_temp(key(), page));
}

/// Gives the page the layout and the names of the PCs in it, as the core now has them, and
/// redraws.
pub(crate) fn set(ctx: &Context, layout: Layout, pcs: Vec<LayoutPc>) {
    let mut page = load(ctx);
    page.set(layout, pcs);
    store(ctx, page);
    ctx.request_repaint();
}

/// The layout once the user moved a PC, for the core to save and send to the other PCs;
/// `None` when nothing changed since the last call.
pub(crate) fn take_edited(ctx: &Context) -> Option<Layout> {
    let mut page = load(ctx);
    let edited = page.take_edited();
    store(ctx, page);
    edited
}

/// Draws the page; `false` while no monitor is known, leaving it to the placeholder.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, _state: &mut ShellState) -> bool {
    let ctx = ui.ctx().clone();
    let mut page = load(&ctx);
    if !page.has_monitors() {
        return false;
    }
    page_header(
        ui,
        pal,
        "Screen layout",
        "Every monitor at its real resolution and orientation, read from each PC. \
         Drag a PC's monitors into place; move your mouse over them to try the hand-off.",
    );
    let (placed, elsewhere) = split_agents(page.layout(), mcp::paired_agents(&ctx));
    let pointer = canvas::show(ui, pal, &mut page, &placed);
    ui.add_space(8.0);
    pointer_line(ui, pal, &pointer);
    other_agents(ui, pal, &elsewhere);
    ui.add_space(10.0);
    crossings(ui, pal, &page);
    store(&ctx, page);
    true
}

/// Splits the paired agents into those that run on a PC in `layout`, which the drawing shows
/// under that PC, and the rest.
fn split_agents(layout: &Layout, agents: Vec<AgentView>) -> (Vec<AgentView>, Vec<AgentView>) {
    agents
        .into_iter()
        .partition(|a| a.address.is_none() && layout.pc(&a.host_id).is_some())
}

/// The line under the drawing naming the agents on machines that aren't in the layout.
fn other_agents(ui: &mut Ui, pal: &Palette, agents: &[AgentView]) {
    if agents.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add(Label::new(
            eframe::egui::RichText::new("Also paired, from other machines:")
                .font(figtree(13.0, Weight::Regular))
                .color(pal.text2),
        ));
        for (i, a) in agents.iter().enumerate() {
            mcp::agent_avatar(ui, pal, 18.0);
            let on = match &a.address {
                Some(address) => format!("{} on {} · {address}", a.name, a.host),
                None => format!("{} on {}", a.name, a.host),
            };
            let comma = if i + 1 < agents.len() { "," } else { "" };
            ui.add(Label::new(
                eframe::egui::RichText::new(format!("{on}{comma}"))
                    .font(figtree(13.0, Weight::SemiBold))
                    .color(pal.text),
            ));
        }
    });
}

/// The line under the drawing that says where the simulated pointer is.
fn pointer_line(ui: &mut Ui, pal: &Palette, pointer: &Pointer) {
    let (before, name, after) = pointer.line();
    let font = figtree(13.0, Weight::Regular);
    let mut job = LayoutJob::default();
    job.append(&before, 0.0, plain(font.clone(), pal.text2));
    if let Some((name, colour)) = name {
        job.append(&name, 0.0, plain(figtree(13.0, Weight::SemiBold), colour));
    }
    job.append(&after, 0.0, plain(font, pal.text2));
    ui.add(Label::new(job));
}

fn plain(font_id: eframe::egui::FontId, color: Color32) -> eframe::egui::TextFormat {
    eframe::egui::TextFormat {
        font_id,
        color,
        ..Default::default()
    }
}

/// The card listing every crossing edge, each end with its PC's colour square.
fn crossings(ui: &mut Ui, pal: &Palette, page: &LayoutPage) {
    let list = page.crossings();
    card(ui, pal, |ui| {
        if list.is_empty() {
            empty_note(
                ui,
                pal,
                &format!(
                    "No PCs touch yet, so the pointer never leaves {}.",
                    page.this_pc_name()
                ),
            );
            return;
        }
        for (i, c) in list.iter().enumerate() {
            if i > 0 {
                row_separator(ui, pal);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let [(ca, a), (cb, b)] = &c.ends;
                square(ui, *ca);
                ui.add(Label::new(
                    eframe::egui::RichText::new(format!("{a} ↔ "))
                        .font(figtree(14.0, Weight::Medium))
                        .color(pal.text),
                ));
                square(ui, *cb);
                ui.add(Label::new(
                    eframe::egui::RichText::new(b)
                        .font(figtree(14.0, Weight::Medium))
                        .color(pal.text),
                ));
            });
            ui.add_space(2.0);
            ui.add(Label::new(
                eframe::egui::RichText::new(&c.detail)
                    .font(figtree(12.5, Weight::Regular))
                    .color(pal.text2),
            ));
        }
    });
}

/// A PC's colour square, as in the mockup's edge list.
fn square(ui: &mut Ui, colour: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 14.0), Sense::hover());
    let sq = eframe::egui::Rect::from_center_size(rect.center() - vec2(2.0, 0.0), vec2(10.0, 10.0));
    ui.painter().rect_filled(sq, 3.0, colour);
}
