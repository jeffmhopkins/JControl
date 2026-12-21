//! What Layout, Transfers and MCP show until the core has sent what they draw: each page's
//! header and nothing more. `ui::pages::show` draws the real page once it can.

use eframe::egui::Ui;

use crate::ui::theme::Palette;
use crate::ui::theme::widgets::page_header;

use super::state::{Page, ShellState};

/// Draws the placeholder for `state.page`. This PC and Pairing have their pages, so
/// draw nothing here.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, state: &ShellState) {
    match state.page {
        Page::Paired | Page::ThisPc | Page::About => {}
        // M10-13: Permissions has its page.
        Page::Permissions => {}
        Page::Layout => {
            page_header(
                ui,
                pal,
                "Screen layout",
                "Every monitor at its real resolution and orientation, read from each PC. \
                 Drag a PC's monitors into place; move your mouse over them to try the hand-off.",
            );
        }
        Page::Transfers => {
            page_header(
                ui,
                pal,
                "File transfer",
                "Drops just land here, with no prompt or pop-up. The tray icon shows a ring \
                 while a transfer runs.",
            );
        }
        Page::Mcp => {
            page_header(
                ui,
                pal,
                "MCP",
                "Let AI agents on your PCs take screenshots and use the mouse and keyboard, \
                 through the Model Context Protocol. Off unless you turn it on.",
            );
        }
    }
}
