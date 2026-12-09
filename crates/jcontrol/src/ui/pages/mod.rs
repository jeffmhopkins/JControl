//! The window's pages. Each page row adds its module and its arm in [`show`]; a page without
//! an arm shows the shell's placeholder.
//!
//! Shared-append: rows add lines here, never change or remove another row's.

pub(crate) mod about;
pub(crate) mod layout;
pub(crate) mod mcp;
pub(crate) mod onboarding;
pub(crate) mod paired;
pub(crate) mod permissions;
pub(crate) mod this_pc;
pub(crate) mod transfers;

use eframe::egui::Ui;

use crate::ui::shell::state::{Page, ShellState};
use crate::ui::theme::Palette;

/// Draws `state.page` if a page row has filled it in; `false` leaves it to the placeholder.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, state: &mut ShellState) -> bool {
    if state.page == Page::ThisPc {
        return this_pc::show(ui, pal, state);
    }
    if state.page == Page::Paired {
        return paired::show(ui, pal, state);
    }
    if state.page == crate::ui::shell::state::Page::Layout {
        return layout::show(ui, pal, state);
    }
    if state.page == crate::ui::shell::state::Page::Transfers {
        return transfers::show(ui, pal, state);
    }
    if state.page == crate::ui::shell::state::Page::Mcp {
        return mcp::show(ui, pal);
    }
    if state.page == crate::ui::shell::state::Page::About {
        return about::show(ui, pal, state);
    }
    if state.page == crate::ui::shell::state::Page::Permissions {
        return permissions::show(ui, pal);
    }
    // Page rows add their pages above this line, each as
    // `if state.page == Page::ThisPc { return this_pc::show(ui, pal, state); }`.
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfilled_pages_fall_back_to_the_placeholder() {
        let ctx = eframe::egui::Context::default();
        let mut state = ShellState::default();
        for page in Page::RAIL {
            state.page = page;
            let mut shown = true;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                shown = show(ui, &crate::ui::theme::palette::LIGHT, &mut state);
            });
            out.textures_delta.clear();
            let filled = matches!(page, Page::ThisPc | Page::Paired | Page::About);
            assert_eq!(shown, filled, "{page:?}");
        }
    }
}
