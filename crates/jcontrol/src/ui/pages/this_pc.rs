//! This PC: how other PCs see this one (its name and fingerprint) and the Appearance setting,
//! as in the approved mockup's "Pair: discover and connect" screen (docs/design/gui-decisions.md).
//! M7-1 adds the Start at sign-in switch. The Discoverable switch and the discoverable PCs
//! nearby are on Pairing, as the maintainer asked for 0.1.2. The Version row checks for and
//! installs updates (ADR-0021), as the maintainer picked (docs/design/gui-decisions.md, decision 15).
//! On Windows, the secure-desktop helper's switch follows Start at sign-in (ADR-0030,
//! `crate::secure`).

use eframe::egui::{
    Align, CornerRadius, Frame, Id, Label, Layout, Margin, Rect, RichText, Sense, Stroke, TextEdit,
    Ui, vec2,
};

use crate::autostart::{self, AutostartError};

use crate::ui::pages::onboarding;
use crate::ui::shell::state::ShellState;
use crate::ui::theme::fonts::{Weight, figtree};
use crate::ui::theme::widgets::{
    Pill, card, fingerprint, key_value, page_header, pill_button, row, row_separator, switch,
};
use crate::ui::theme::{Appearance, Palette};
use crate::update::{CURRENT, UpdateStatus};

/// The longest name the field takes, in characters; the core also refuses one longer than an
/// advertisement carries.
const NAME_CHARS: usize = 64;

/// Draws the page. Always draws it: returns `true` for `ui::pages::show`.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, state: &mut ShellState) -> bool {
    page_header(ui, pal, "This PC", "How other PCs see this one.");
    if state.portal_banner() {
        if onboarding::banner(ui, pal) {
            state.reopen_onboarding();
        }
        ui.add_space(12.0);
    }
    card(ui, pal, |ui| {
        name_row(ui, pal, state);
        row_separator(ui, pal);
        if let Some(own) = state.own_fingerprint {
            row(
                ui,
                pal,
                "Fingerprint",
                "Other PCs show this when you pair",
                |ui| fingerprint(ui, pal, own, 14.0),
            );
            row_separator(ui, pal);
        }
        appearance_row(ui, pal, state);
        sign_in_row(ui, pal);
        #[cfg(windows)]
        crate::secure::row_on_this_pc(ui, pal);
        row_separator(ui, pal);
        version_row(ui, pal, state);
    });
    true
}

/// What the Version row shows for where an update stands.
#[derive(Debug, Clone, PartialEq)]
struct VersionRow {
    /// The row's key.
    key: String,
    /// The line under it.
    sub: String,
    /// Whether the line under it is an error.
    bad: bool,
    /// The button, and whether it is the accent; `None` while one runs.
    button: Option<(String, Pill)>,
    /// The download's progress, while it runs.
    fraction: Option<f32>,
    /// The newer release's page, for What's new.
    page: Option<String>,
}

impl VersionRow {
    fn of(status: &UpdateStatus) -> Self {
        let check = Some(("Check for updates".to_owned(), Pill::Plain));
        let mut r = VersionRow {
            key: format!("Version {CURRENT}"),
            sub: String::new(),
            bad: false,
            button: None,
            fraction: None,
            page: None,
        };
        match status {
            UpdateStatus::Idle => {
                r.sub = "Checks this app's releases on GitHub".to_owned();
                r.button = check;
            }
            UpdateStatus::Checking => r.sub = "Checking GitHub…".to_owned(),
            UpdateStatus::UpToDate => {
                r.sub = "This is the newest version".to_owned();
                r.button = check;
            }
            UpdateStatus::Available(offer) => {
                r.key = format!("Version {CURRENT} · {} is out", offer.version);
                r.sub = "Update your other PCs too, or they won't connect".to_owned();
                r.button = Some((format!("Update to {}", offer.version), Pill::Primary));
                r.page = Some(offer.page.clone()).filter(|p| !p.is_empty());
            }
            UpdateStatus::Downloading {
                version,
                done,
                total,
            } => {
                r.key = format!(
                    "Downloading {version} · {} of {} MB",
                    megabytes(*done),
                    megabytes(*total)
                );
                r.sub = "Checked against GitHub's SHA-256 before it installs".to_owned();
                // In thousandths, so the bar needs no lossy cast.
                let permille = done.saturating_mul(1000).checked_div(*total).unwrap_or(0);
                let f = f32::from(u16::try_from(permille.min(1000)).unwrap_or(1000)) / 1000.0;
                r.fraction = Some(f);
            }
            UpdateStatus::Installing(version) => {
                r.key = format!("Installing {version}");
                r.sub = if cfg!(target_os = "linux") {
                    "Enter your password in the system prompt. JControl restarts by itself."
                } else {
                    "JControl restarts by itself."
                }
                .to_owned();
            }
            UpdateStatus::Restarting => r.sub = "Restarting…".to_owned(),
            UpdateStatus::Failed { why, .. } => {
                r.sub.clone_from(why);
                r.bad = true;
                r.button = Some(("Try again".to_owned(), Pill::Plain));
            }
        }
        r
    }
}

/// Bytes as megabytes with one decimal.
fn megabytes(bytes: u64) -> String {
    let tenths = bytes.saturating_mul(10) / 1_000_000;
    format!("{}.{}", tenths / 10, tenths % 10)
}

/// The Version row: the running version, and Check for updates, then Update to <version>,
/// then the download's progress (ADR-0021). About shows the same row.
pub(crate) fn version_row(ui: &mut Ui, pal: &Palette, state: &mut ShellState) {
    let shown = VersionRow::of(&state.update);
    let mut pressed = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.add(Label::new(
                RichText::new(&shown.key)
                    .font(figtree(14.0, Weight::Medium))
                    .color(pal.text),
            ));
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.add(Label::new(
                    RichText::new(&shown.sub)
                        .font(figtree(12.5, Weight::Regular))
                        .color(if shown.bad { pal.bad } else { pal.text2 }),
                ));
                if let Some(page) = &shown.page {
                    let link = ui.add(
                        Label::new(
                            RichText::new("What's new")
                                .font(figtree(12.5, Weight::Medium))
                                .color(pal.accent),
                        )
                        .sense(Sense::click()),
                    );
                    if link.clicked() {
                        crate::update::open_page(page);
                    }
                }
            });
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some((label, kind)) = &shown.button {
                pressed = pill_button(ui, pal, label, *kind).clicked();
            } else if let Some(f) = shown.fraction {
                progress_bar(ui, pal, f);
            }
        });
    });
    if pressed {
        state.press_update();
    }
}

/// The download's bar: 150 wide, fully rounded, the accent over the hairline colour.
fn progress_bar(ui: &mut Ui, pal: &Palette, fraction: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(150.0, 6.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(3), pal.edge);
        let f = fraction.clamp(0.0, 1.0);
        if f > 0.0 {
            let done = Rect::from_min_size(rect.min, vec2(rect.width() * f, rect.height()));
            ui.painter()
                .rect_filled(done, CornerRadius::same(3), pal.accent);
        }
    }
}

fn name_row(ui: &mut Ui, pal: &Palette, state: &mut ShellState) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| key_value(ui, pal, "Name", "Shown on your other PCs"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // The mockup's field: the field colour, a hairline edge, fully rounded.
            let frame = Frame::new()
                .fill(pal.field)
                .stroke(Stroke::new(1.0, pal.edge2))
                .corner_radius(CornerRadius::same(255))
                .inner_margin(Margin::symmetric(12, 6));
            let edit = TextEdit::singleline(&mut state.name_edit)
                .font(figtree(14.0, Weight::Regular))
                .text_color(pal.text)
                .char_limit(NAME_CHARS)
                .frame(frame)
                .desired_width(176.0);
            // Saved when the field loses focus, which Enter also does.
            if ui.add(edit).lost_focus() {
                state.commit_name();
            }
        });
    });
}

fn appearance_row(ui: &mut Ui, pal: &Palette, state: &mut ShellState) {
    let current = state.appearance;
    row(
        ui,
        pal,
        "Appearance",
        "System follows the OS light or dark setting",
        |ui| {
            // The row's right side lays out right to left: add the pills last first.
            ui.spacing_mut().item_spacing.x = 6.0;
            for a in Appearance::ALL.into_iter().rev() {
                let kind = if a == current {
                    Pill::Primary
                } else {
                    Pill::Plain
                };
                if pill_button(ui, pal, a.label(), kind).clicked()
                    && let Some(command) = state.set_appearance(a)
                {
                    state.outbox.push(command);
                }
            }
        },
    );
}

/// The Start at sign-in switch, as the OS entry has it. The entry is the setting, so the row
/// reads it once into the window's memory and writes it when flipped, with the separator
/// above it. Draws nothing on an OS without an entry.
fn sign_in_row(ui: &mut Ui, pal: &Palette) {
    let id = Id::unique("jcontrol.this_pc.sign_in");
    let mut shown: SignIn = ui
        .ctx()
        .data_mut(|d| d.get_temp(id))
        .unwrap_or_else(|| SignIn::read(autostart::is_on()));
    if shown == SignIn::Unsupported {
        ui.ctx().data_mut(|d| d.insert_temp(id, shown));
        return;
    }
    row_separator(ui, pal);
    let mut on = matches!(shown, SignIn::Known(true) | SignIn::Failed(true, _));
    let sub = match &shown {
        SignIn::Failed(_, why) => format!("Couldn't change it: {why}"),
        _ => "Start JControl when you sign in to this PC".to_owned(),
    };
    let mut flipped = false;
    row(ui, pal, "Start at sign-in", &sub, |ui| {
        flipped = switch(ui, pal, &mut on).changed();
    });
    if flipped {
        shown = match autostart::set(on) {
            Ok(()) => SignIn::Known(on),
            // Show what the entry holds now, with why it didn't change.
            Err(e) => SignIn::Failed(autostart::is_on().unwrap_or(!on), e.to_string()),
        };
    }
    ui.ctx().data_mut(|d| d.insert_temp(id, shown));
}

/// What the Start at sign-in row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SignIn {
    /// The entry is on or off.
    Known(bool),
    /// The entry is on or off, and the last read or change failed for this reason.
    Failed(bool, String),
    /// This OS has no entry: the row isn't drawn.
    Unsupported,
}

impl SignIn {
    fn read(result: Result<bool, AutostartError>) -> Self {
        match result {
            Ok(on) => SignIn::Known(on),
            Err(AutostartError::Unsupported) => SignIn::Unsupported,
            Err(e) => SignIn::Failed(false, e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_row_follows_the_update() {
        use crate::update::Offer;
        let offer = Offer {
            version: "9.9.9".into(),
            page: "https://github.com/jeffmhopkins/JControl/releases/tag/v9.9.9".into(),
            file: String::new(),
            url: String::new(),
            size: 8_000_000,
            sha256: [0; 32],
        };
        let idle = VersionRow::of(&UpdateStatus::Idle);
        assert_eq!(idle.key, format!("Version {CURRENT}"));
        assert_eq!(idle.button, Some(("Check for updates".into(), Pill::Plain)));
        let found = VersionRow::of(&UpdateStatus::Available(offer.clone()));
        assert_eq!(
            found.button,
            Some(("Update to 9.9.9".into(), Pill::Primary))
        );
        assert_eq!(found.page.as_deref(), Some(offer.page.as_str()));
        let going = VersionRow::of(&UpdateStatus::Downloading {
            version: "9.9.9".into(),
            done: 5_000_000,
            total: 8_000_000,
        });
        assert_eq!(going.key, "Downloading 9.9.9 · 5.0 of 8.0 MB");
        assert_eq!(going.button, None);
        assert_eq!(going.fraction, Some(0.625));
        let failed = VersionRow::of(&UpdateStatus::Failed {
            why: "Couldn't reach GitHub.".into(),
            offer: Some(offer),
        });
        assert!(failed.bad);
        assert_eq!(failed.button, Some(("Try again".into(), Pill::Plain)));
        assert_eq!(VersionRow::of(&UpdateStatus::Checking).button, None);
    }

    #[test]
    fn the_sign_in_row_hides_only_where_there_is_no_entry() {
        assert_eq!(SignIn::read(Ok(true)), SignIn::Known(true));
        assert_eq!(
            SignIn::read(Err(AutostartError::Unsupported)),
            SignIn::Unsupported
        );
        assert!(matches!(
            SignIn::read(Err(AutostartError::NoConfigDir)),
            SignIn::Failed(false, _)
        ));
    }
}
