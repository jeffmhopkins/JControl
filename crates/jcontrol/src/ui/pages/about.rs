//! About: what JControl is, its version and whether a newer one is out, and links to its
//! source and release notes on GitHub.
//!
//! The Version row is the same one This PC has, on the same state: it checks only when the
//! user presses Check for updates, and otherwise shows the last check's result (ADR-0021).
//! The links open the user's browser through `update::open_page`; JControl itself connects
//! to nothing for them.

use eframe::egui::{Align, CornerRadius, Label, Layout, Rect, RichText, Sense, Ui, pos2, vec2};

use crate::ui::pages::this_pc;
use crate::ui::shell::state::ShellState;
use crate::ui::theme::Palette;
use crate::ui::theme::fonts::{Weight, figtree};
use crate::ui::theme::icons::{self, Icon};
use crate::ui::theme::widgets::{Pill, card, page_header, pill_button, row, row_separator};
use crate::update::{self, REPO};

/// The repo's page on GitHub.
fn repo_url() -> String {
    format!("https://github.com/{REPO}")
}

/// The repo's releases, newest first, with each one's notes.
fn releases_url() -> String {
    format!("https://github.com/{REPO}/releases")
}

/// The size of the JControl mark's tile.
const MARK: f32 = 52.0;

/// Draws the page. Always draws it: returns `true` for `ui::pages::show`.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, state: &mut ShellState) -> bool {
    page_header(
        ui,
        pal,
        "About",
        "This copy of JControl, and where it comes from.",
    );
    card(ui, pal, |ui| {
        hero(ui, pal);
        row_separator(ui, pal);
        this_pc::version_row(ui, pal, state);
    });
    let mut open = None;
    card(ui, pal, |ui| {
        row(
            ui,
            pal,
            "Source code",
            &format!("github.com/{REPO}"),
            |ui| {
                if pill_button(ui, pal, "Open on GitHub", Pill::Plain).clicked() {
                    open = Some(repo_url());
                }
            },
        );
        row_separator(ui, pal);
        row(
            ui,
            pal,
            "Release notes",
            "What changed in each version",
            |ui| {
                if pill_button(ui, pal, "Open", Pill::Plain).clicked() {
                    open = Some(releases_url());
                }
            },
        );
        row_separator(ui, pal);
        row(ui, pal, "Licence", "MIT or Apache-2.0, your choice", |_| {});
    });
    if let Some(url) = open {
        update::open_page(&url);
    }
    true
}

/// The mark on its tile, the name, and one line on what JControl does.
fn hero(ui: &mut Ui, pal: &Palette) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(MARK, MARK), Sense::hover());
        if ui.is_rect_visible(rect) {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(14), pal.tint);
            let icon =
                Rect::from_center_size(pos2(rect.center().x, rect.center().y), vec2(30.0, 30.0));
            icons::paint(ui.painter(), icon, Icon::Mark, pal.accent);
        }
        ui.add_space(6.0);
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ui.add_space(5.0);
            ui.add(Label::new(
                RichText::new("JControl")
                    .font(figtree(20.0, Weight::ExtraBold))
                    .color(pal.text),
            ));
            ui.add_space(2.0);
            ui.add(Label::new(
                RichText::new("One mouse and keyboard for all your PCs, over your own network.")
                    .font(figtree(13.0, Weight::Regular))
                    .color(pal.text2),
            ));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_links_point_at_this_repo_only() {
        assert_eq!(repo_url(), "https://github.com/jeffmhopkins/JControl");
        assert_eq!(
            releases_url(),
            "https://github.com/jeffmhopkins/JControl/releases"
        );
    }
}
