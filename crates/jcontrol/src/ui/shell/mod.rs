//! The settings window: the icon rail beside the current page, the tray, and the link to the
//! core.
//!
//! The window opens on Paired PCs once a PC is paired, otherwise on This PC; a tray left
//! click and "Settings…" open it the same way. Its close button hides it to the tray
//! (design/gui-decisions.md, decisions 6 and 8). On a Wayland session the first-start page
//! takes the whole window, without the rail, until both portal prompts are allowed or the
//! user puts it off.

pub(crate) mod link;
mod placeholder;
mod rail;
pub(crate) mod state;

use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{
    self, Context, Frame, IconData, Margin, Panel, ScrollArea, Theme, Ui, ViewportBuilder,
    ViewportCommand,
};

use crate::tray::{self, Tray, icon::app_icon, menu::TrayAction};
use crate::ui::pages::{self, onboarding};
use crate::ui::theme::{self, Palette, palette::LIGHT};

use link::{ShellCommand, ShellLink};
use placeholder::PageAction;
use state::{ShellState, WindowEffect};

/// The window's title.
const TITLE: &str = "JControl";
/// The window's inner size, as in the mockup.
const SIZE: [f32; 2] = [780.0, 520.0];
const MIN_SIZE: [f32; 2] = [620.0, 420.0];

/// Runs the window on this thread until the user quits.
pub(crate) fn run(link: ShellLink) -> eframe::Result {
    let accent = LIGHT.accent;
    let icon = app_icon(64, [accent.r(), accent.g(), accent.b()]);
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(TITLE)
            .with_app_id("jcontrol")
            .with_inner_size(SIZE)
            .with_min_inner_size(MIN_SIZE)
            .with_icon(IconData {
                rgba: icon.pixels,
                width: icon.size,
                height: icon.size,
            }),
        ..Default::default()
    };
    eframe::run_native(
        TITLE,
        options,
        Box::new(|cc| Ok(Box::new(Shell::new(&cc.egui_ctx, link)))),
    )
}

struct Shell {
    state: ShellState,
    link: ShellLink,
    tray: Option<Box<dyn Tray>>,
    tray_actions: Receiver<TrayAction>,
    dark: bool,
}

impl Shell {
    fn new(ctx: &Context, link: ShellLink) -> Self {
        theme::install(ctx);
        let state = ShellState::default();
        theme::apply(ctx, state.appearance);
        let _ = link.waker.set(ctx.clone());
        let (tx, rx): (Sender<TrayAction>, Receiver<TrayAction>) = mpsc::channel();
        let dark = ctx.system_theme() == Some(Theme::Dark);
        let tray = tray::start(ctx, tx, &state.tray_menu(), dark);
        Shell {
            state,
            link,
            tray,
            tray_actions: rx,
            dark,
        }
    }

    fn send(&self, command: Option<ShellCommand>) {
        if let Some(c) = command {
            // The core may not be listening yet; the window works without it.
            let _ = self.link.commands.send(c);
        }
    }

    fn act(&mut self, ctx: &Context, effect: WindowEffect) {
        match effect {
            WindowEffect::None => {}
            WindowEffect::Show => {
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            WindowEffect::Hide => {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
            WindowEffect::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
        }
    }
}

impl eframe::App for Shell {
    /// Runs every frame, and while the window is hidden whenever the tray or the core wakes
    /// it.
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        while let Ok(update) = self.link.updates.try_recv() {
            let before = self.state.appearance;
            self.state.apply(update);
            if self.state.appearance != before {
                theme::apply(ctx, self.state.appearance);
            }
        }
        while let Ok(action) = self.tray_actions.try_recv() {
            let (effect, command) = self.state.on_tray(action);
            self.send(command);
            self.act(ctx, effect);
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            let (effect, command) = self.state.on_close(self.tray.is_some());
            self.send(command);
            self.act(ctx, effect);
        }
        self.state.set_tray_missing(self.tray.is_none());
        let dark = ctx.system_theme() == Some(Theme::Dark);
        if let Some(tray) = self.tray.as_mut() {
            if dark != self.dark {
                tray.set_dark(dark);
            }
            tray.show(&self.state.tray_menu());
        }
        self.dark = dark;
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let pal = Palette::of(ui.ctx().theme());
        if self.state.onboarding_open {
            self.onboarding(ui, pal);
            return;
        }
        let rail = Panel::left("rail")
            .exact_size(rail::WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(pal.bg)
                    .inner_margin(Margin::symmetric(8, 0)),
            )
            .show(ui, |ui| rail::show(ui, pal, self.state.page));
        if let Some(page) = rail.inner {
            self.state.page = page;
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(pal.bg))
            .show(ui, |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    Frame::new()
                        .inner_margin(Margin::symmetric(28, 22))
                        .show(ui, |ui| self.page(ui, pal));
                });
            });
    }
}

impl Shell {
    /// The first-start page, alone in the window, laid out as in the mockup.
    fn onboarding(&mut self, ui: &mut Ui, pal: &Palette) {
        let Some(portals) = self.state.portals else {
            return;
        };
        egui::CentralPanel::default()
            .frame(Frame::new().fill(pal.bg))
            .show(ui, |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    Frame::new()
                        .inner_margin(Margin {
                            left: 40,
                            right: 40,
                            top: 6,
                            bottom: 24,
                        })
                        .show(ui, |ui| {
                            if let Some(action) = onboarding::show(ui, pal, &portals) {
                                let command = self.state.on_onboarding(action);
                                self.send(command);
                            }
                        });
                });
            });
    }

    fn page(&mut self, ui: &mut Ui, pal: &Palette) {
        if pages::show(ui, pal, &mut self.state) {
            return;
        }
        match placeholder::show(ui, pal, &self.state) {
            Some(PageAction::Go(page)) => self.state.page = page,
            Some(PageAction::SetUpPortals) => self.state.reopen_onboarding(),
            Some(PageAction::Appearance(a)) => {
                let command = self.state.set_appearance(a);
                theme::apply(ui.ctx(), a);
                self.send(command);
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::shell::link::{PcSummary, ShellUpdate, ShownFingerprint};
    use crate::ui::shell::state::Page;

    /// Lays out the rail and every placeholder page, light and dark, with and without
    /// pairings, headless.
    #[test]
    fn every_page_lays_out_in_both_themes() {
        let ctx = Context::default();
        theme::install(&ctx);
        let mut state = ShellState::default();
        // A Wayland session that put the first-start page off: This PC shows the banner.
        state.apply(ShellUpdate::Portals {
            capture: onboarding::Answer::Allowed,
            remote: onboarding::Answer::NotAsked,
        });
        state.onboarding_open = false;
        assert!(state.portal_banner());
        for paired in [false, true] {
            if paired {
                state.apply(ShellUpdate::Identity {
                    fingerprint: ShownFingerprint {
                        hex: [0x5b, 0x20, 0xe7, 0xd1],
                        squares: [[0, 0, 0]; 4],
                    },
                });
                state.apply(ShellUpdate::Pairings(vec![PcSummary {
                    name: "Office-PC".to_owned(),
                    fingerprint: ShownFingerprint {
                        hex: [0xa4, 0x1e, 0x0c, 0x97],
                        squares: [[0xe6, 0x9f, 0x00]; 4],
                    },
                    connected: true,
                }]));
            }
            for appearance in [theme::Appearance::Light, theme::Appearance::Dark] {
                theme::apply(&ctx, appearance);
                for page in Page::RAIL {
                    state.page = page;
                    let mut out = ctx.run_ui(Default::default(), |ui| {
                        let pal = Palette::of(ui.ctx().theme());
                        assert_eq!(rail::show(ui, pal, state.page), None);
                        assert_eq!(placeholder::show(ui, pal, &state), None);
                    });
                    out.textures_delta.clear();
                    assert!(!out.shapes.is_empty(), "{page:?} drew nothing");
                }
            }
        }
    }
}
