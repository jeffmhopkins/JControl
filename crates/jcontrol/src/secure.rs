//! The Windows secure-desktop helper (ADR-0030), from the app's side: the command lines the
//! service, the helper and the elevated install run as, and This PC's switch, as the
//! maintainer picked it (option A in `design/secure-desktop/`).
//!
//! The switch shows whether the service is installed. Turning it on first shows what it
//! allows, in an amber box with **Turn on** and **Cancel**; **Turn on** runs
//! `jcontrol secure install` through Windows' admin prompt. Turning it off runs
//! `jcontrol secure remove` the same way. A helper of another version, after an update that
//! didn't replace it, offers **Update helper**.

#[cfg(windows)]
use std::sync::{Arc, Mutex};

#[cfg(windows)]
use eframe::egui::{Context, CornerRadius, Frame, Label, Margin, RichText, Ui};
#[cfg(windows)]
use jc_platform_windows::secure::{self, Client, Probe, install};

#[cfg(windows)]
use crate::ui::theme::Palette;
#[cfg(windows)]
use crate::ui::theme::fonts::{Weight, figtree};
#[cfg(windows)]
use crate::ui::theme::widgets::{Pill, pill_button, row, row_separator, switch};

/// Answers the helper's own command lines, which start no tray app:
/// `secure-service` (the service), `secure-helper` (the helper, started by the service) and
/// `secure install` / `secure remove` (run elevated from This PC or the installer). The exit
/// code is 0, the OS error's code when a step failed, or 2 for an argument it doesn't know.
/// `None` for any other command line.
pub(crate) fn answer(args: &[String]) -> Option<i32> {
    #[cfg(windows)]
    {
        let code = |result: std::io::Result<()>| match result {
            Ok(()) => 0,
            Err(e) => e.raw_os_error().filter(|&c| c > 0).unwrap_or(1),
        };
        match args.first().map(String::as_str) {
            Some(secure::SERVICE_ARG) => return Some(code(secure::service::run())),
            Some(secure::HELPER_ARG) => return Some(code(secure::helper::run())),
            Some("secure") => {
                return Some(match args.get(1).map(String::as_str) {
                    Some("install") => {
                        code(std::env::current_exe().and_then(|p| install::install(&p)))
                    }
                    Some("remove") => code(install::remove()),
                    _ => 2,
                });
            }
            _ => {}
        }
    }
    let _ = args;
    None
}

/// What the switch shows.
#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shown {
    Off,
    /// Switched on, waiting for **Turn on** or **Cancel**.
    Confirm,
    /// Waiting for the admin prompt and the install (`true`) or removal (`false`).
    Busy(bool),
    On,
    /// Installed, but answering at another version.
    OtherVersion,
    /// The last change failed; installed or not, and why.
    Failed(bool, String),
}

#[cfg(windows)]
impl Shown {
    fn read() -> Self {
        if !secure::installed() {
            return Self::Off;
        }
        // The probe connects and lets go at once. A helper busy with this JControl's own
        // injection doesn't answer it, which reads as on.
        match Client::new().probe() {
            Probe::OtherVersion(_) => Self::OtherVersion,
            Probe::Ready | Probe::Absent => Self::On,
        }
    }

    fn on(&self) -> bool {
        match self {
            Self::Off | Self::Busy(false) => false,
            Self::Confirm | Self::Busy(true) | Self::On | Self::OtherVersion => true,
            Self::Failed(on, _) => *on,
        }
    }
}

/// The switch's state, shared with the thread that waits for the admin prompt.
#[cfg(windows)]
fn shared(ctx: &Context) -> Arc<Mutex<Shown>> {
    let id = eframe::egui::Id::unique("jcontrol.this_pc.secure");
    ctx.data_mut(|d| {
        d.get_temp::<Arc<Mutex<Shown>>>(id).unwrap_or_else(|| {
            let state = Arc::new(Mutex::new(Shown::read()));
            d.insert_temp(id, Arc::clone(&state));
            state
        })
    })
}

/// Runs `jcontrol secure <verb>` elevated on a thread of its own, then shows what it left.
#[cfg(windows)]
fn change(ctx: &Context, state: &Arc<Mutex<Shown>>, on: bool) {
    if let Ok(mut s) = state.lock() {
        *s = Shown::Busy(on);
    }
    let (ctx, shared) = (ctx.clone(), Arc::clone(state));
    let verb = if on {
        "secure install"
    } else {
        "secure remove"
    };
    let spawned = std::thread::Builder::new()
        .name("jcontrol-secure".into())
        .spawn(move || {
            let result = install::run_elevated(verb);
            let installed = secure::installed();
            let shown = match result {
                // No at the admin prompt: nothing changed.
                Ok(None) => {
                    if installed {
                        Shown::On
                    } else {
                        Shown::Off
                    }
                }
                Ok(Some(0)) => Shown::read(),
                Ok(Some(code)) => Shown::Failed(
                    installed,
                    std::io::Error::from_raw_os_error(code.cast_signed()).to_string(),
                ),
                Err(e) => Shown::Failed(installed, e.to_string()),
            };
            if let Ok(mut s) = shared.lock() {
                *s = shown;
            }
            ctx.request_repaint();
        });
    if let Err(e) = spawned
        && let Ok(mut s) = state.lock()
    {
        *s = Shown::Failed(!on, e.to_string());
    }
}

/// The warning shown before turning the helper on (ADR-0030 › Consequences).
#[cfg(windows)]
const WARNING: &str = "Your other PCs can then unlock this PC and answer its admin (UAC) \
prompts. So can any program running as you, which makes admin prompts much easier to get \
past. Windows asks for admin permission once to install the helper.";

/// This PC's **Control the lock screen and admin prompts** row, with the separator above it.
#[cfg(windows)]
pub(crate) fn row_on_this_pc(ui: &mut Ui, pal: &Palette) {
    let ctx = ui.ctx().clone();
    let state = shared(&ctx);
    let shown = state.lock().map(|s| s.clone()).unwrap_or(Shown::Off);
    row_separator(ui, pal);
    let sub = match &shown {
        Shown::Off | Shown::Confirm => {
            "Lets your other PCs use the lock screen and admin prompts".to_owned()
        }
        Shown::Busy(_) => "Waiting for Windows' admin prompt…".to_owned(),
        Shown::On => "On: your other PCs can use the lock screen and admin prompts".to_owned(),
        Shown::OtherVersion => {
            "The helper is from another version of JControl: update it to use it".to_owned()
        }
        Shown::Failed(_, why) => format!("Couldn't change it: {why}"),
    };
    let mut on = shown.on();
    let mut flipped = false;
    let mut update = false;
    row(
        ui,
        pal,
        "Control the lock screen and admin prompts",
        &sub,
        |ui| {
            if matches!(shown, Shown::Busy(_)) {
                ui.spinner();
                return;
            }
            flipped = switch(ui, pal, &mut on).changed();
            if shown == Shown::OtherVersion {
                ui.add_space(8.0);
                update = pill_button(ui, pal, "Update helper", Pill::Primary).clicked();
            }
        },
    );
    if update {
        change(&ctx, &state, true);
    } else if flipped {
        if on {
            if let Ok(mut s) = state.lock() {
                *s = Shown::Confirm;
            }
        } else if shown == Shown::Confirm {
            if let Ok(mut s) = state.lock() {
                *s = Shown::Off;
            }
        } else {
            change(&ctx, &state, false);
        }
    }
    if shown == Shown::Confirm {
        let (turn_on, cancel) = confirm_box(ui, pal);
        if turn_on {
            change(&ctx, &state, true);
        } else if cancel && let Ok(mut s) = state.lock() {
            *s = Shown::Off;
        }
    }
}

/// The amber box under the row: the warning, **Turn on** and **Cancel**.
#[cfg(windows)]
fn confirm_box(ui: &mut Ui, pal: &Palette) -> (bool, bool) {
    let mut pressed = (false, false);
    ui.add_space(10.0);
    Frame::new()
        .fill(pal.warn)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                Label::new(
                    RichText::new(WARNING)
                        .font(figtree(13.0, Weight::Medium))
                        .color(pal.warn_ink),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                pressed.0 = pill_button(ui, pal, "Turn on", Pill::Primary).clicked();
                pressed.1 = pill_button(ui, pal, "Cancel", Pill::Plain).clicked();
            });
        });
    pressed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_command_lines_are_left_alone() {
        assert_eq!(answer(&[]), None);
        assert_eq!(answer(&["--help".to_owned()]), None);
        assert_eq!(answer(&["mcp".to_owned()]), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_switch_reads_on_while_it_is_being_turned_on() {
        assert!(!Shown::Off.on());
        assert!(Shown::Confirm.on());
        assert!(Shown::Busy(true).on());
        assert!(!Shown::Busy(false).on());
        assert!(Shown::OtherVersion.on());
        assert!(Shown::Failed(true, String::new()).on());
    }

    #[cfg(windows)]
    #[test]
    fn an_unknown_secure_verb_is_refused() {
        assert_eq!(answer(&["secure".to_owned(), "frob".to_owned()]), Some(2));
    }
}
