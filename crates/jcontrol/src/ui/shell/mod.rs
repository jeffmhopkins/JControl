//! The settings window: the icon rail beside the current page, the tray, and the link to the
//! core.
//!
//! The window opens on Pairing once a PC is paired, otherwise on This PC; a tray left
//! click and "Settings…" open it the same way. Its close button hides it to the tray
//! (docs/design/gui-decisions.md, decisions 6 and 8); on Wayland, where a window can't be
//! hidden, it closes the window and the tray opens a new one ([`wayland`]). On a Wayland session the first-start page
//! takes the whole window, without the rail, until both portal prompts are allowed or the
//! user puts it off. While sharing is paused, every page opens with the "Sharing is paused"
//! card and its Resume ([`paused`]).

mod conflict;
pub(crate) mod link;
mod paused;
mod placeholder;
mod rail;
pub(crate) mod state;
#[cfg(target_os = "linux")]
mod wayland;

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{
    self, Context, Frame, IconData, Margin, Panel, ScrollArea, Theme, Ui, ViewportBuilder,
    ViewportCommand,
};

use crate::tray::{self, Tray, icon::app_icon, menu::TrayAction};
use crate::ui::pages::transfers::TransferAction;
use crate::ui::pages::{self, onboarding};
use crate::ui::prompt;
use crate::ui::theme::{self, Palette, palette::LIGHT};
use crate::update::{UpdateStatus, Updater};
use crate::wire::transfer::FolderPick;

use link::{ShellCommand, ShellLink, ShellUpdate};
use state::{ShellState, WindowEffect};

/// The window's title.
const TITLE: &str = "JControl";
/// The window's inner size, as in the mockup.
const SIZE: [f32; 2] = [780.0, 520.0];
/// Tall enough for the rail's six items.
const MIN_SIZE: [f32; 2] = [620.0, 440.0];
/// How often the agent banner is redrawn while an agent is in control (M9-6).
const AGENT_REDRAW: std::time::Duration = std::time::Duration::from_millis(250);

/// Runs the window on this thread until the user quits.
pub(crate) fn run(link: ShellLink) -> eframe::Result {
    // Started at sign-in: stay in the tray; `Shell::new` shows the window if no tray came up.
    let hidden = crate::autostart::started_at_sign_in();
    #[cfg(target_os = "linux")]
    if crate::platform::Session::current() == crate::platform::Session::Wayland {
        return wayland::run(link, hidden);
    }
    eframe::run_native(
        TITLE,
        window_options(!hidden),
        Box::new(move |cc| Ok(Box::new(Shell::new(&cc.egui_ctx, link, hidden)))),
    )
}

/// The settings window, `visible` once it has drawn.
fn window_options(visible: bool) -> eframe::NativeOptions {
    let accent = LIGHT.accent;
    let icon = app_icon(64, [accent.r(), accent.g(), accent.b()]);
    eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(TITLE)
            .with_app_id("jcontrol")
            .with_inner_size(SIZE)
            .with_min_inner_size(MIN_SIZE)
            .with_visible(visible)
            .with_icon(IconData {
                rgba: icon.pixels,
                width: icon.size,
                height: icon.size,
            }),
        event_loop_builder: crate::platform::event_loop_builder(),
        ..Default::default()
    }
}

struct Shell {
    state: ShellState,
    link: ShellLink,
    tray: Option<Box<dyn Tray>>,
    tray_actions: Receiver<TrayAction>,
    dark: bool,
    /// Whether the window is shown, as the shell last asked: hidden to the tray is not
    /// (#242).
    shown: bool,
    /// Whether to bring the window up by closing it and opening a new one: Wayland can't
    /// raise or unminimize a window that is behind others ([`wayland`]).
    #[cfg(target_os = "linux")]
    reopen: bool,
    /// Checks for and installs updates, off the window's thread (ADR-0021).
    updater: Updater,
}

impl Shell {
    fn new(ctx: &Context, link: ShellLink, hidden: bool) -> Self {
        theme::install(ctx);
        let state = ShellState::default();
        theme::apply(ctx, state.appearance);
        let _ = link.waker.set(ctx.clone());
        let (tx, rx): (Sender<TrayAction>, Receiver<TrayAction>) = mpsc::channel();
        let dark = ctx.system_theme() == Some(Theme::Dark);
        let tray = tray::start(ctx, tx, &state.tray_menu(), dark);
        if hidden && tray.is_none() {
            // No tray to open it from: a hidden window would leave JControl unreachable.
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        }
        let shown = !hidden || tray.is_none();
        Shell {
            state,
            link,
            tray,
            tray_actions: rx,
            dark,
            shown,
            #[cfg(target_os = "linux")]
            reopen: false,
            updater: Updater::default(),
        }
    }

    fn send(&self, command: Option<ShellCommand>) {
        if let Some(c) = command {
            // The core may not be listening yet; the window works without it.
            let _ = self.link.commands.send(c);
        }
    }

    /// Starts the check or update the user asked for, and quits once an installer has taken
    /// over, so the new version can start.
    fn update(&mut self, ctx: &Context) {
        if let Some(request) = self.state.update_request.take() {
            self.updater.start(ctx, request);
        }
        self.state.update = self.updater.status();
        if self.state.update == UpdateStatus::Restarting && !self.state.quitting {
            let (effect, command) = self.state.on_tray(TrayAction::Quit);
            self.send(command);
            self.act(ctx, effect);
        }
    }

    fn act(&mut self, ctx: &Context, effect: WindowEffect) {
        match effect {
            WindowEffect::None => {}
            WindowEffect::Show => {
                #[cfg(target_os = "linux")]
                {
                    self.reopen |= self.shown && ctx.input(|i| i.viewport().focused) != Some(true);
                }
                self.shown = true;
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            WindowEffect::Hide => {
                self.shown = false;
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
            WindowEffect::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
        }
    }
}

impl Shell {
    /// Acts on what the core, the pages and the tray sent. `frame` is the window's, or
    /// `None` while there is none (on Wayland, closed to the tray).
    fn tick(&mut self, ctx: &Context, frame: Option<&eframe::Frame>) {
        while let Ok(update) = self.link.updates.try_recv() {
            // The Transfers page keeps its list in the window's memory, with the tray ring.
            if let ShellUpdate::Transfers { folder, transfers } = update {
                pages::transfers::set(ctx, folder, transfers);
                continue;
            }
            // So does the Layout page, with a drag that may be under way.
            if let ShellUpdate::Layout { layout, pcs } = update {
                pages::layout::set(ctx, layout, pcs);
                continue;
            }
            // M9-6: so does the MCP page, once each agent has its PC's colour; an agent asking
            // to pair brings the window up, as a PC asking does.
            if let ShellUpdate::Mcp(mut update) = update {
                self.state.colour_mcp(&mut update);
                if pages::mcp::apply(ctx, *update) {
                    self.act(ctx, WindowEffect::Show);
                }
                continue;
            }
            let before = self.state.appearance;
            let effect = self.state.apply(update);
            if self.state.appearance != before {
                theme::apply(ctx, self.state.appearance);
            }
            self.act(ctx, effect);
        }
        for action in pages::transfers::take_actions(ctx) {
            // The folder picker is made here, where the window is, so it opens in front of it
            // (M7-11); the core opens it.
            let action = match action {
                TransferAction::ChangeFolder(None) => {
                    let from = pages::transfers::folder(ctx).map(PathBuf::from);
                    // Only the page asks for it, so without a window nobody did.
                    let Some(frame) = frame else { continue };
                    TransferAction::ChangeFolder(Some(FolderPick::over(frame, from)))
                }
                other => other,
            };
            self.send(Some(ShellCommand::Transfer(action)));
        }
        if let Some(layout) = pages::layout::take_edited(ctx) {
            self.send(Some(ShellCommand::Layout(layout)));
        }
        for action in pages::mcp::take_actions(ctx) {
            self.send(Some(ShellCommand::Mcp(action)));
        }
        // M10-13: a Mac reads its permissions, at most once a second, and opens the panes
        // the Permissions page asked for; it ticks the window only while that page shows.
        #[cfg(target_os = "macos")]
        {
            let watching = watching_permissions(
                self.state.page,
                self.shown,
                ctx.input(|i| i.viewport().minimized),
            );
            pages::permissions::poll(ctx, watching);
            self.state
                .set_permissions_needed(pages::permissions::needs_attention(ctx));
        }
        // M9-6: the banner and border are drawn by `ui`, which a hidden window skips unless
        // asked, every frame while an agent is in control.
        if self.state.agent.is_some() {
            ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint_after(AGENT_REDRAW);
        }
        while let Ok(action) = self.tray_actions.try_recv() {
            let (effect, command) = self.state.on_tray(action);
            self.send(command);
            self.act(ctx, effect);
        }
        self.update(ctx);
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

    /// The window's close button, or the desktop asking it to close.
    fn close(&mut self, ctx: &Context) {
        let (effect, command) = self.state.on_close(self.tray.is_some());
        self.send(command);
        self.act(ctx, effect);
    }
}

impl eframe::App for Shell {
    /// Runs every frame, and while the window is hidden whenever the tray or the core wakes
    /// it.
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.tick(ctx, Some(frame));
        if ctx.input(|i| i.viewport().close_requested()) {
            self.close(ctx);
        }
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
            .show(ui, |ui| {
                rail::show(ui, pal, self.state.page, !self.state.paired.is_empty())
            });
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
        prompt::show(ui.ctx(), pal, &mut self.state);
        // M9-6: the agent pairing prompt, and the banner while an agent is in control.
        if pages::mcp::show_prompt(ui.ctx(), pal) == pages::mcp::PromptOutcome::OpenPage {
            self.state.page = state::Page::Mcp;
        }
        if let Some(control) = &self.state.agent {
            let shown = control.in_points(ui.ctx().pixels_per_point());
            if crate::ui::banner::show(ui.ctx(), pal, Some(&shown)) {
                self.state.outbox.push(ShellCommand::StopAgent);
            }
        }
        self.flush(ui.ctx());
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
        if let Some(app) = self.state.other_sharing_app {
            conflict::show(ui, pal, app);
        }
        if self.state.paused && paused::show(ui, pal) {
            self.state.resume();
        }
        let before = self.state.appearance;
        if !pages::show(ui, pal, &mut self.state) {
            placeholder::show(ui, pal, &self.state);
        }
        if self.state.appearance != before {
            theme::apply(ui.ctx(), self.state.appearance);
        }
    }

    /// Sends what the pages and the prompt asked of the core this frame.
    fn flush(&mut self, ctx: &Context) {
        let commands = std::mem::take(&mut self.state.outbox);
        if !commands.is_empty() {
            ctx.request_repaint();
        }
        for command in commands {
            self.send(Some(command));
        }
    }
}

/// Whether the Permissions page is on screen, so its states are worth reading once a
/// second: the page is current and the window is neither hidden to the tray nor minimized
/// (#242).
#[cfg_attr(
    not(any(test, target_os = "macos")),
    expect(dead_code, reason = "only a Mac reads its permissions")
)]
fn watching_permissions(page: state::Page, shown: bool, minimized: Option<bool>) -> bool {
    page == state::Page::Permissions && shown && minimized != Some(true)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use jc_core::settings::Fingerprint;

    use super::*;
    use crate::ui::shell::link::{
        AskOutcome, NearbyPc, PairPrompt, PcSummary, ShellUpdate, ShownFingerprint,
    };
    use crate::ui::shell::state::Page;

    fn id(byte: u8) -> Fingerprint {
        Fingerprint([byte; 32])
    }

    fn shown(hex: [u8; 4]) -> ShownFingerprint {
        ShownFingerprint {
            hex,
            squares: [
                [0xe6, 0x9f, 0x00],
                [0, 0, 0],
                [0x56, 0xb4, 0xe9],
                [0xcc, 0x79, 0xa7],
            ],
        }
    }

    /// Draws every page and the prompt once, as the window would, and checks something was
    /// drawn.
    fn draw_all(ctx: &Context, state: &mut ShellState) {
        for appearance in [theme::Appearance::Light, theme::Appearance::Dark] {
            theme::apply(ctx, appearance);
            for page in Page::RAIL {
                state.page = page;
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    let pal = Palette::of(ui.ctx().theme());
                    assert_eq!(
                        rail::show(ui, pal, state.page, !state.paired.is_empty()),
                        None
                    );
                    if let Some(app) = state.other_sharing_app {
                        conflict::show(ui, pal, app);
                    }
                    if state.paused {
                        assert!(!paused::show(ui, pal));
                    }
                    if !pages::show(ui, pal, state) {
                        placeholder::show(ui, pal, state);
                    }
                    prompt::show(ui.ctx(), pal, state);
                });
                out.textures_delta.clear();
                assert!(!out.shapes.is_empty(), "{page:?} drew nothing");
                assert!(
                    state.outbox.is_empty(),
                    "drawing alone sent {:?}",
                    state.outbox
                );
            }
        }
    }

    /// Lays out the rail, every page and the prompt in each of their states, light and dark,
    /// headless.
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
        state.apply(ShellUpdate::Name("Main-PC".to_owned()));
        draw_all(&ctx, &mut state);

        state.apply(ShellUpdate::Identity {
            fingerprint: shown([0x5b, 0x20, 0xe7, 0xd1]),
        });
        let den = NearbyPc {
            id: id(9),
            name: "Den-Laptop".to_owned(),
            fingerprint: shown([0x9d, 0x04, 0x71, 0xbe]),
        };
        state.apply(ShellUpdate::Nearby(vec![den.clone()]));
        draw_all(&ctx, &mut state);
        state.connect(&den);
        state.outbox.clear();
        draw_all(&ctx, &mut state);
        state.apply(ShellUpdate::Asked {
            id: den.id,
            outcome: AskOutcome::Failed("Den-Laptop couldn't be reached".to_owned()),
        });
        draw_all(&ctx, &mut state);
        state.cancel_connect();
        state.set_discoverable(true, Instant::now());
        state.outbox.clear();
        draw_all(&ctx, &mut state);

        state.apply(ShellUpdate::Pairings(vec![
            PcSummary {
                id: id(1),
                name: "Office-PC".to_owned(),
                fingerprint: shown([0xa4, 0x1e, 0x0c, 0x97]),
                connected: true,
                address: Some("192.168.1.24".to_owned()),
            },
            PcSummary {
                id: id(2),
                name: "Ubuntu-Box".to_owned(),
                fingerprint: shown([0x3c, 0x88, 0xf0, 0x6a]),
                connected: false,
                address: None,
            },
        ]));
        draw_all(&ctx, &mut state);
        state.ask_remove(id(2));
        draw_all(&ctx, &mut state);

        state.apply(ShellUpdate::Prompt(PairPrompt {
            prompt: 3,
            id: id(3),
            name: "Ubuntu-Box".to_owned(),
            address: "192.168.1.42".to_owned(),
            fingerprint: shown([0x3c, 0x88, 0xf0, 0x6a]),
        }));
        draw_all(&ctx, &mut state);
        state.answer(3, true);
        state.outbox.clear();
        draw_all(&ctx, &mut state);
        state.prompt_result = Some(state::PromptResult::Declined {
            name: "Ubuntu-Box".to_owned(),
        });
        draw_all(&ctx, &mut state);
        // Paused: every page opens with the card.
        state.apply(ShellUpdate::Paused(true));
        draw_all(&ctx, &mut state);
    }

    /// #242: a window hidden to the tray, or minimized, on Permissions doesn't tick.
    #[test]
    fn permissions_are_watched_only_while_on_screen() {
        use state::Page;
        assert!(watching_permissions(Page::Permissions, true, None));
        assert!(watching_permissions(Page::Permissions, true, Some(false)));
        assert!(!watching_permissions(Page::Permissions, false, None));
        assert!(!watching_permissions(Page::Permissions, true, Some(true)));
        assert!(!watching_permissions(Page::About, true, None));
    }
}
