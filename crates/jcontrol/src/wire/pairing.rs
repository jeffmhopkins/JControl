//! The pairing wiring (M1-9): the core thread that runs `jc-core`'s [`Peers`] and
//! `jc-discovery` for the window.
//!
//! At start it loads the settings (creating them, named after the PC, on first run), this
//! PC's identity and the credential store, binds the QUIC endpoint, advertises, browses and
//! reconnects to every paired PC. Then it turns the window's commands into calls on
//! [`Peers`] and [`Peers`]' events into [`ShellUpdate`]s:
//!
//! - **This PC:** the name, saved through the pairing store.
//! - **Pairing:** the Discoverable switch and its countdown, and the discoverable PCs nearby.
//!   Connect asks one to pair ([`Peers::ask_to_pair`]) at a local address it was heard on
//!   (R-NET-001).
//! - **The prompt:** a PC asking to pair becomes a [`PairPrompt`]; the user's answer goes back
//!   through [`Peers::answer`]. Only an Approve pins it (R-NET-003).
//! - **Pairing** also lists the paired PCs, each with its connection, and Remove
//!   ([`Peers::unpair`]).
//! - **Pause sharing** (M7-9): the tray's switch pauses input and clipboard sharing, or
//!   resumes them ([`InputWire::set_paused`], [`ClipboardWire::set_paused`]), and the window
//!   is told what holds now. Pairing, discovery and file transfers carry on.
//!
//! The advertisement is renewed whenever what it carries changes: the discoverable window
//! opens or shuts, the name changes, a pairing is added or deleted, or the hour turns.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant, SystemTime};

use jc_core::msg::Platform;
use jc_core::pairing::{PairingStore, PromptId};
use jc_core::session::{AskError, Event, Peers};
use jc_core::settings::{Fingerprint, SecretStore, Settings, SettingsError, settings_path};
use jc_discovery::advert::{Found, MAX_NAME_LEN, Sighting};
use jc_discovery::service::{self, Browser, Discovery};
use jc_discovery::tag::Hour;
use jc_net::identity::{FingerprintExt as _, Identity, IdentityError, Origin, OsKeyStore, Swatch};
use jc_net::transport::{Endpoint, TransportError, is_local};
use jc_transfer::Landing;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;

use crate::ui::shell::link::PcKeys;
use crate::ui::shell::link::{
    AskOutcome, CoreLink, NearbyPc, PairPrompt, PcSummary, ShellCommand, ShellUpdate,
    ShownFingerprint, Updates,
};
use crate::wire::clipboard::ClipboardWire;
use crate::wire::input::InputWire;
use crate::wire::transfer::TransferWire;

/// How often the core checks the discoverable window, the hour and the reconnects.
const TICK: Duration = Duration::from_secs(1);

/// How often, in ticks, paired PCs without a session are tried again.
const RECONNECT_EVERY: u32 = 10;

/// The name a PC gets on first run when the OS doesn't give one.
const FALLBACK_NAME: &str = "JControl PC";

/// Why the core couldn't start. The window still runs, without pairing.
#[derive(Debug, thiserror::Error)]
pub(crate) enum StartError {
    /// The async runtime couldn't start.
    #[error("the runtime couldn't start")]
    Runtime(#[source] std::io::Error),
    /// This PC's identity couldn't be loaded or created.
    #[error(transparent)]
    Identity(#[from] IdentityError),
    /// The QUIC endpoint couldn't be opened.
    #[error(transparent)]
    Bind(#[from] TransportError),
}

/// Starts the core thread on `link`. It runs until the window sends
/// [`ShellCommand::Quit`] or closes its end.
///
/// # Errors
///
/// When the thread can't be spawned.
pub(crate) fn start(link: CoreLink) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("jcontrol-core".to_owned())
        .spawn(move || {
            if let Err(e) = run(link) {
                eprintln!("jcontrol: pairing is off: {e}");
            }
        })
}

fn run(link: CoreLink) -> Result<(), StartError> {
    // The identity is read before any runtime exists on this thread: on Linux its store
    // speaks zbus, which would otherwise pick that runtime and wait on it ([`OffRuntime`]).
    let (settings, path) = load_settings();
    let (identity, origin) = Identity::open(&OsKeyStore)?;
    // Two workers, so the sessions and the pairing flow keep running while the core's loop
    // waits on the credential store, such as on a keyring's unlock dialog.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("jcontrol-net")
        .enable_all()
        .build()
        .map_err(StartError::Runtime)?;
    let CoreLink { updates, commands } = link;
    runtime.block_on(async move {
        let commands = bridge(commands);
        let store = Arc::new(PairingStore::new(settings, secret_store(), path));
        if origin == Origin::Replaced {
            forget_stale_pairings(&store);
        }
        let endpoint = Endpoint::bind(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
            &identity,
            store.clone(),
        )?;
        let (peers, events) = Peers::start(endpoint, store);
        // M3-3: the clipboard follows the pointer, so it watches what input sends; it runs
        // beside pairing, or is off.
        let clipboard = crate::wire::clipboard::start_os(&peers);
        // M2-7: input sharing reads the same sessions; it runs beside pairing, or is off.
        // M4-4: files dragged off an edge go from the forwarding to the transfer wiring,
        // which also lands the files peers send and feeds the Transfers page.
        let (drops, dropped) = mpsc::unbounded_channel();
        let drag = crate::wire::transfer::drag_os().map(|reader| (reader, drops));
        // M2-9: the Layout page shows the layout the input wiring keeps, and its drops go
        // back to it.
        let shown = updates.clone();
        let input = crate::wire::input::start_os(
            &peers,
            crate::wire::clipboard::watched(&peers, clipboard.as_ref()),
            drag,
            Box::new(move |layout, pcs| {
                // A window that closed doesn't need telling.
                let _ = shown.send(ShellUpdate::Layout { layout, pcs });
            }),
        );
        // M5-6: on GNOME Wayland the portals behind input and the clipboard start as the
        // first-start page asks, and the page hears where their prompts stand.
        #[cfg(target_os = "linux")]
        if crate::wire::linux::Session::current() == crate::wire::linux::Session::Wayland {
            let shown = updates.clone();
            crate::wire::linux::start(Box::new(move |capture, remote| {
                // A window that closed doesn't need telling.
                let _ = shown.send(ShellUpdate::Portals { capture, remote });
            }));
        }
        let discovery = match Discovery::new() {
            Ok(d) => Some(d),
            Err(e) => {
                eprintln!("jcontrol: no discovery: {e}");
                None
            }
        };
        let shown = updates.clone();
        let transfers = crate::wire::transfer::start(
            peers.clone(),
            Landing::in_downloads(),
            move |folder, transfers| {
                // A window that closed doesn't need telling.
                let _ = shown.send(ShellUpdate::Transfers { folder, transfers });
            },
            Some(dropped),
        );
        // M9-6: agent control, on the same sessions, with its own page, prompt and banner.
        let agents = crate::wire::agents::start_os(&peers, updates.clone());
        // ADR-0019: agents paste through the clipboard wiring and send files through the
        // transfer wiring.
        if let Some(agents) = &agents {
            if let Some(clipboard) = &clipboard {
                agents.set_clipboard(Box::new(clipboard.for_agents()));
            }
            agents.set_files(transfers.for_agents());
        }
        // ADR-0020: copied files go through the transfer wiring, and the files a peer's copy
        // lands go on the clipboard.
        if let Some(clipboard) = &clipboard {
            clipboard.connect_files(&transfers);
            // #148: a copy of files too large to share shows on the tray until the next copy.
            let shown = updates.clone();
            clipboard.on_files_too_large(move |too_large| {
                // A window that closed doesn't need telling.
                let _ = shown.send(ShellUpdate::FilesTooLarge(too_large));
            });
        }
        // Another mouse-sharing app hooking the mouse beside JControl fights it over the
        // pointer: the window warns while one runs.
        #[cfg(windows)]
        watch_other_sharing_apps(updates.clone());
        let mut core = Core::new(peers, updates, discovery, input);
        core.clipboard = clipboard;
        core.transfers = Some(transfers);
        core.agents = agents;
        core.run(events, commands).await;
        Ok(())
    })
}

/// How often the process list is read for another mouse-sharing app.
#[cfg(windows)]
const OTHER_APPS_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// Tells the window, on a thread of its own, whenever another mouse-sharing app starts or
/// stops running on this PC, and once at the start if one runs. Ends with the window's link.
#[cfg(windows)]
fn watch_other_sharing_apps(updates: Updates) {
    let spawned = std::thread::Builder::new()
        .name(String::from("jc-other-apps"))
        .spawn(move || {
            let mut last = None;
            loop {
                let now = jc_platform_windows::conflicts::other_sharing_app();
                if now != last {
                    last = now;
                    if updates.send(ShellUpdate::OtherSharingApp(now)).is_err() {
                        return;
                    }
                }
                std::thread::sleep(OTHER_APPS_EVERY);
            }
        });
    if let Err(e) = spawned {
        eprintln!("jcontrol: not watching for other mouse-sharing apps: {e}");
    }
}

/// This PC's identity was just replaced, so its id changed: every PC paired with it pinned
/// the old one and refuses it now, so those pairings can never connect again. They are
/// deleted, with their secrets, so the lists don't show PCs that never connect; the user
/// pairs them again (#95).
fn forget_stale_pairings(store: &PairingStore) {
    let stale = store.paired();
    if stale.is_empty() {
        return;
    }
    eprintln!(
        "jcontrol: this PC's id changed with its new key, so its {} pairings no longer work \
         and are removed; pair those PCs again",
        stale.len()
    );
    for pc in stale {
        if let Err(e) = store.unpair(&pc.fingerprint) {
            eprintln!("jcontrol: a stale pairing couldn't be removed: {e}");
        }
    }
}

/// Moves the window's commands from its blocking channel onto the runtime.
fn bridge(commands: Receiver<ShellCommand>) -> UnboundedReceiver<ShellCommand> {
    let (tx, rx) = mpsc::unbounded_channel();
    // The thread ends when the window drops its end or the core stops listening.
    let _ = std::thread::Builder::new()
        .name("jcontrol-commands".to_owned())
        .spawn(move || {
            while let Ok(command) = commands.recv() {
                if tx.send(command).is_err() {
                    break;
                }
            }
        });
    rx
}

/// The settings file, created on first run. A file that can't be read is left alone: the
/// program then runs on fresh settings it doesn't save, rather than overwrite it.
fn load_settings() -> (Settings, Option<PathBuf>) {
    let fresh = || Settings::new(default_name());
    let path = match settings_path() {
        Ok(path) => path,
        Err(e) => {
            eprintln!("jcontrol: settings won't be saved: {e}");
            return (fresh(), None);
        }
    };
    match Settings::load(&path) {
        Ok(Some(loaded)) => {
            if loaded.migrated_from.is_some() {
                report_save(loaded.settings.save(&path));
            }
            (loaded.settings, Some(path))
        }
        Ok(None) => {
            let settings = fresh();
            report_save(settings.save(&path));
            (settings, Some(path))
        }
        Err(e) => {
            eprintln!("jcontrol: settings left as they are, and not saved: {e}");
            (fresh(), None)
        }
    }
}

fn report_save(result: Result<(), SettingsError>) {
    if let Err(e) = result {
        eprintln!("jcontrol: settings not saved: {e}");
    }
}

/// The PC's name from the OS, for a first run.
fn default_name() -> String {
    let from_env = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME"));
    let from_file = || std::fs::read_to_string("/etc/hostname");
    let raw = from_env
        .ok()
        .or_else(|| from_file().ok())
        .unwrap_or_default();
    pc_name(&raw)
}

/// A usable PC name from what the OS said: trimmed, cut to what an advertisement carries,
/// or [`FALLBACK_NAME`] when nothing is left.
fn pc_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let mut end = trimmed.len().min(MAX_NAME_LEN);
    while !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    let name = &trimmed[..end];
    if name.is_empty() {
        FALLBACK_NAME.to_owned()
    } else {
        name.to_owned()
    }
}

/// The OS credential store for the pairings' tag secrets (R-SEC-001).
fn secret_store() -> Arc<dyn SecretStore + Send + Sync> {
    #[cfg(target_os = "linux")]
    {
        Arc::new(OffRuntime(crate::linux::secrets::SecretServiceStore))
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        Arc::new(OffRuntime(os_keyring::KeyringStore))
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        // No other OS ships; odd builds keep the secrets in memory.
        Arc::new(jc_core::settings::MemorySecretStore::new())
    }
}

/// A credential store whose every call runs on a thread of its own, with no tokio runtime
/// current, and waits for it.
///
/// The pairing store calls its secret store synchronously, from tasks on the core's runtime.
/// On Linux the store is the Secret Service: `secret-service`'s blocking API runs zbus under
/// `zruntime::block_on`, and zbus 6 builds its connection on the tokio runtime current on the
/// calling thread when there is one (the workspace enables zbus's `tokio` feature). That
/// runtime's thread is the one blocked in the call, so the connection would never be driven
/// and the call would never return. On a fresh thread no runtime is current, so zbus drives
/// the connection itself (review of #56, B1).
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) struct OffRuntime<S>(pub(crate) S);

#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
impl<S: SecretStore + Sync> SecretStore for OffRuntime<S> {
    fn get(&self, account: &str) -> Result<Option<Vec<u8>>, jc_core::settings::SecretStoreError> {
        off_runtime(|| self.0.get(account))
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), jc_core::settings::SecretStoreError> {
        off_runtime(|| self.0.set(account, secret))
    }

    fn delete(&self, account: &str) -> Result<(), jc_core::settings::SecretStoreError> {
        off_runtime(|| self.0.delete(account))
    }
}

/// Runs `call` on a new thread, which has no tokio runtime, and returns what it returned.
/// A panic in it carries on in the caller.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
fn off_runtime<T: Send>(call: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        scope
            .spawn(call)
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// A fingerprint as the window shows it: `jc-net`'s short form, its hex bytes and squares.
pub(crate) fn shown(fingerprint: &Fingerprint) -> ShownFingerprint {
    let [a, b, c, d, ..] = fingerprint.0;
    ShownFingerprint {
        hex: [a, b, c, d],
        squares: fingerprint.short().swatches().map(Swatch::rgb),
    }
}

/// Where to reach a PC that was heard on `addresses`: a local one (R-NET-001), IPv4 first
/// since the endpoint listens on IPv4, lowest first so the choice is stable.
fn pick_address(addresses: &HashSet<IpAddr>, port: u16) -> Option<SocketAddr> {
    let mut local: Vec<IpAddr> = addresses
        .iter()
        .copied()
        .filter(|ip| ip.is_ipv4() && is_local(*ip, &[]))
        .collect();
    local.sort();
    local.first().map(|ip| SocketAddr::new(*ip, port))
}

/// The discoverable PCs among `found`, one per fingerprint, by name: not this PC, not one
/// already paired, and only those heard on a local address.
fn nearby(
    found: &HashMap<String, Found>,
    own: &Fingerprint,
    paired: &[Fingerprint],
) -> Vec<(NearbyPc, SocketAddr)> {
    let mut seen = HashSet::new();
    let mut list: Vec<(NearbyPc, SocketAddr)> = found
        .values()
        .filter_map(|f| {
            let Sighting::Discoverable { name, fingerprint } = &f.sighting else {
                return None;
            };
            if fingerprint == own || paired.contains(fingerprint) {
                return None;
            }
            let address = pick_address(&f.addresses, f.port)?;
            Some((
                NearbyPc {
                    id: *fingerprint,
                    name: name.clone(),
                    fingerprint: shown(fingerprint),
                },
                address,
            ))
        })
        .collect();
    list.sort_by(|a, b| a.0.name.cmp(&b.0.name).then(a.1.cmp(&b.1)));
    list.retain(|(pc, _)| seen.insert(pc.id));
    list
}

/// What the window shows when asking a PC to pair didn't pair.
fn outcome(result: Result<(), AskError>, name: &str) -> AskOutcome {
    match result {
        Ok(()) => AskOutcome::Paired,
        Err(AskError::Declined) => AskOutcome::Declined,
        // Nothing came back: on Windows that is most often its firewall dropping JControl's
        // packets, while the advertisement it sends out still arrives here.
        Err(AskError::Transport(e)) if e.is_unanswered() => AskOutcome::Failed(format!(
            "{name} didn't answer. Its firewall may be blocking JControl."
        )),
        Err(AskError::Transport(_)) => AskOutcome::Failed(format!(
            "{name} couldn't be reached, or stopped being discoverable."
        )),
        Err(AskError::Store(_)) => {
            AskOutcome::Failed("the pairing couldn't be saved on this PC.".to_owned())
        }
        Err(_) => AskOutcome::Failed(format!("{name} broke off the pairing.")),
    }
}

/// Results of the core's own tasks.
enum Done {
    /// Asking `id` to pair ended.
    Asked {
        id: Fingerprint,
        outcome: AskOutcome,
    },
    /// A round of reconnects ended.
    Reconnected,
}

/// The core: [`Peers`], discovery, and what the window was last told.
struct Core {
    peers: Peers,
    updates: Updates,
    discovery: Option<Discovery>,
    /// Input sharing (M2-7), which every session event is passed to; `None` while it is off.
    input: Option<InputWire>,
    /// Clipboard sharing (M3-3), which every session event is passed to; `None` while it is
    /// off.
    clipboard: Option<ClipboardWire>,
    /// File transfers (M4-4), which every session event is passed to as well.
    transfers: Option<TransferWire>,
    /// Agent control (M9-6), which every session event is passed to as well; `None` while
    /// it is off.
    agents: Option<crate::wire::agents::AgentWire>,
    /// Every JControl service heard, by its DNS-SD full name.
    found: HashMap<String, Found>,
    /// The platform each paired PC said it runs, as it last connected (M10-13).
    platforms: HashMap<Fingerprint, Platform>,
    /// The window's prompt numbers for [`Peers`]' prompt ids.
    prompts: HashMap<u64, PromptId>,
    next_prompt: u64,
    /// The ask under way, so Cancel can stop it.
    asking: Option<JoinHandle<()>>,
    reconnecting: bool,
    hour: Option<Hour>,
    ticks: u32,
    done_tx: UnboundedSender<Done>,
    done_rx: UnboundedReceiver<Done>,
}

impl Core {
    fn new(
        peers: Peers,
        updates: Updates,
        discovery: Option<Discovery>,
        input: Option<InputWire>,
    ) -> Self {
        let (done_tx, done_rx) = mpsc::unbounded_channel();
        Self {
            peers,
            updates,
            discovery,
            input,
            clipboard: None,
            transfers: None,
            agents: None,
            found: HashMap::new(),
            platforms: HashMap::new(),
            prompts: HashMap::new(),
            next_prompt: 0,
            asking: None,
            reconnecting: false,
            hour: Hour::at(SystemTime::now()).ok(),
            ticks: 0,
            done_tx,
            done_rx,
        }
    }

    fn send(&self, update: ShellUpdate) {
        // A window that closed doesn't need telling.
        let _ = self.updates.send(update);
    }

    async fn run(
        mut self,
        mut events: UnboundedReceiver<Event>,
        mut commands: UnboundedReceiver<ShellCommand>,
    ) {
        let mut browser = self.discovery.as_ref().and_then(|d| match d.browse() {
            Ok(b) => Some(b),
            Err(e) => {
                eprintln!("jcontrol: not browsing: {e}");
                None
            }
        });
        self.hello();
        let mut tick = tokio::time::interval(TICK);
        loop {
            tokio::select! {
                command = commands.recv() => match command {
                    None | Some(ShellCommand::Quit) => break,
                    Some(command) => self.command(command),
                },
                Some(event) = events.recv() => self.event(event),
                heard = next_heard(browser.as_ref()) => match heard {
                    Some(heard) => self.heard(heard),
                    // The daemon stopped: nothing more will be heard.
                    None => browser = None,
                },
                Some(done) = self.done_rx.recv() => self.done(done),
                _ = tick.tick() => self.tick(),
            }
        }
        // The peers learn the pointer came home before their sessions close.
        if let Some(input) = self.input.take() {
            input.stop().await;
        }
        // The peers delete the files they were still receiving.
        if let Some(transfers) = self.transfers.take() {
            transfers.stop().await;
        }
        drop(self.clipboard.take());
        self.peers.close();
    }

    /// Everything the window needs at start, then the first advertisement and reconnects.
    fn hello(&mut self) {
        self.send(ShellUpdate::Identity {
            fingerprint: shown(&self.peers.fingerprint()),
        });
        self.send(ShellUpdate::Name(self.peers.store().name()));
        self.send(ShellUpdate::Discoverable(None));
        self.pairings();
        self.send_nearby();
        self.advertise();
        self.reconnect();
    }

    fn command(&mut self, command: ShellCommand) {
        match command {
            ShellCommand::MakeDiscoverable => self.peers.set_discoverable(true, Instant::now()),
            ShellCommand::SetDiscoverable(on) => self.peers.set_discoverable(on, Instant::now()),
            ShellCommand::SetName(name) => {
                if let Err(e) = self.peers.store().set_name(&name) {
                    eprintln!("jcontrol: name not changed: {e}");
                }
                self.send(ShellUpdate::Name(self.peers.store().name()));
                if self.peers.is_discoverable() {
                    self.advertise();
                }
            }
            ShellCommand::Connect(id) => self.connect(id),
            ShellCommand::CancelConnect => {
                if let Some(task) = self.asking.take() {
                    // Dropping the ask closes its connection, which takes the other PC's
                    // prompt down.
                    task.abort();
                }
            }
            ShellCommand::Answer { prompt, approve } => {
                if let Some(id) = self.prompts.remove(&prompt) {
                    // Already withdrawn: the PC went away, and the window learns that too.
                    let _ = self.peers.answer(id, approve);
                }
            }
            ShellCommand::Unpair(id) => {
                let peers = self.peers.clone();
                tokio::spawn(async move {
                    if let Err(e) = peers.unpair(&id).await {
                        eprintln!("jcontrol: couldn't remove the pairing: {e}");
                    }
                });
            }
            ShellCommand::Transfer(action) => {
                if let Some(transfers) = &self.transfers {
                    transfers.action(action);
                }
            }
            ShellCommand::Layout(layout) => {
                if let Some(input) = &self.input {
                    input.edit_layout(layout);
                }
            }
            // M5-6: only a Wayland session's first-start page asks.
            #[cfg(target_os = "linux")]
            ShellCommand::AskPortal(prompt) => crate::wire::linux::ask(prompt),
            // The other wiring rows answer these.
            #[cfg(not(target_os = "linux"))]
            ShellCommand::AskPortal(_) => {}
            ShellCommand::SetPaused(paused) => self.set_paused(paused),
            ShellCommand::Mcp(action) => {
                if let Some(agents) = &self.agents {
                    agents.action(action);
                }
            }
            ShellCommand::StopAgent => {
                if let Some(agents) = &self.agents {
                    agents.stop_agent();
                }
            }
            ShellCommand::SetCommandCtrlSwap { pc, on } => self.set_command_ctrl_swap(pc, on),
            ShellCommand::SetAppearance(_) | ShellCommand::Quit => {}
        }
    }

    /// Pauses input and clipboard sharing, or resumes them, and tells the window.
    fn set_paused(&self, paused: bool) {
        if let Some(input) = &self.input {
            input.set_paused(paused);
        }
        if let Some(clipboard) = &self.clipboard {
            clipboard.set_paused(paused);
        }
        self.send(ShellUpdate::Paused(paused));
    }

    fn connect(&mut self, id: Fingerprint) {
        let paired = self.paired_ids();
        let target = nearby(&self.found, &self.peers.fingerprint(), &paired)
            .into_iter()
            .find(|(pc, _)| pc.id == id);
        let Some((pc, address)) = target else {
            self.send(ShellUpdate::Asked {
                id,
                outcome: AskOutcome::Failed("it isn't discoverable any more.".to_owned()),
            });
            return;
        };
        if let Some(old) = self.asking.take() {
            old.abort();
        }
        let peers = self.peers.clone();
        let done = self.done_tx.clone();
        self.asking = Some(tokio::spawn(async move {
            let result = peers.ask_to_pair(address, id, pc.name.clone()).await;
            let outcome = outcome(result.map(drop), &pc.name);
            let _ = done.send(Done::Asked { id, outcome });
        }));
    }

    fn event(&mut self, event: Event) {
        if let Some(input) = &self.input {
            input.event(&event);
        }
        if let Some(clipboard) = &self.clipboard {
            clipboard.event(&event);
        }
        if let Some(transfers) = &self.transfers {
            transfers.event(&event);
        }
        if let Some(agents) = &self.agents {
            agents.event(&event);
        }
        match event {
            Event::PairRequest(prompt) => {
                let n = self.next_prompt;
                self.next_prompt += 1;
                self.prompts.insert(n, prompt.id);
                self.send(ShellUpdate::Prompt(PairPrompt {
                    prompt: n,
                    id: prompt.fingerprint,
                    name: prompt.name,
                    address: prompt.address.ip().to_string(),
                    fingerprint: shown(&prompt.fingerprint),
                }));
            }
            Event::PromptWithdrawn(id) => {
                let gone: Vec<u64> = self
                    .prompts
                    .iter()
                    .filter(|(_, p)| **p == id)
                    .map(|(n, _)| *n)
                    .collect();
                for n in gone {
                    self.prompts.remove(&n);
                    self.send(ShellUpdate::PromptWithdrawn(n));
                }
            }
            Event::Paired(_) | Event::Unpaired(_) => {
                self.pairings();
                self.send_nearby();
                self.advertise();
            }
            Event::Connected { peer, platform, .. } => {
                self.platforms.insert(peer, platform);
                self.pairings();
            }
            Event::Disconnected(_) => self.pairings(),
            // An agent machine's tag secret is kept when it pairs, which turns this off.
            Event::AgentPairing(_) => self.advertise(),
            Event::Discoverable(_) => {
                self.send(ShellUpdate::Discoverable(
                    self.peers.discoverable_for(Instant::now()),
                ));
                self.advertise();
            }
            // The other wiring rows read the messages.
            _ => {}
        }
    }

    fn heard(&mut self, heard: service::Event) {
        match heard {
            service::Event::Found(found) => {
                let private = matches!(found.sighting, Sighting::Private { .. });
                self.found.insert(found.fullname.clone(), found);
                if private {
                    self.reconnect();
                }
            }
            service::Event::Lost { fullname } => {
                self.found.remove(&fullname);
            }
        }
        self.send_nearby();
    }

    fn done(&mut self, done: Done) {
        match done {
            Done::Asked { id, outcome } => {
                self.asking = None;
                self.send(ShellUpdate::Asked { id, outcome });
            }
            Done::Reconnected => self.reconnecting = false,
        }
    }

    fn tick(&mut self) {
        // The window's own Discoverable(false) update comes with the event this sends.
        self.peers.tick(Instant::now());
        let hour = Hour::at(SystemTime::now()).ok();
        if hour != self.hour {
            self.hour = hour;
            self.advertise();
        }
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks.is_multiple_of(RECONNECT_EVERY) {
            self.reconnect();
        }
    }

    fn paired_ids(&self) -> Vec<Fingerprint> {
        self.peers
            .store()
            .paired()
            .into_iter()
            .map(|pc| pc.fingerprint)
            .collect()
    }

    fn pairings(&self) {
        let connected = self.peers.connected();
        let list = self
            .peers
            .store()
            .paired()
            .into_iter()
            .map(|pc| PcSummary {
                id: pc.fingerprint,
                fingerprint: shown(&pc.fingerprint),
                connected: connected.contains(&pc.fingerprint),
                address: pc.last_address.map(|a| a.ip().to_string()),
                name: pc.name,
            })
            .collect();
        self.send(ShellUpdate::Pairings(list));
        self.send_keys();
    }

    /// Each paired PC's platform, once it has connected, and its Command and Ctrl switch
    /// (M10-13).
    fn send_keys(&self) {
        let keys = self
            .peers
            .store()
            .paired()
            .into_iter()
            .filter_map(|pc| {
                let platform = *self.platforms.get(&pc.fingerprint)?;
                Some(PcKeys {
                    id: pc.fingerprint,
                    platform,
                    swap: pc.swap_command_ctrl,
                })
            })
            .collect();
        self.send(ShellUpdate::Keys(keys));
    }

    /// Saves a paired PC's Command and Ctrl switch and hands it to the forwarding, then tells
    /// the window what was saved (M10-13).
    fn set_command_ctrl_swap(&self, pc: Fingerprint, on: bool) {
        match self.peers.store().set_command_ctrl_swap(&pc, on) {
            Ok(()) => {
                if let Some(input) = &self.input {
                    input.set_command_ctrl_swap(pc, on);
                }
            }
            Err(e) => eprintln!("jcontrol: the Command and Ctrl switch wasn't saved: {e}"),
        }
        self.send_keys();
    }

    fn send_nearby(&self) {
        let list = nearby(&self.found, &self.peers.fingerprint(), &self.paired_ids())
            .into_iter()
            .map(|(pc, _)| pc)
            .collect();
        self.send(ShellUpdate::Nearby(list));
    }

    /// Renews the advertisement with what it should carry now.
    fn advertise(&mut self) {
        let (Some(discovery), Some(hour)) = (self.discovery.as_mut(), self.hour) else {
            return;
        };
        let Ok(address) = self.peers.local_addr() else {
            return;
        };
        let advert = self.peers.advert(address.port(), hour);
        if let Err(e) = discovery.advertise(&advert) {
            eprintln!("jcontrol: not advertised: {e}");
        }
    }

    /// Tries every paired PC without a session again, unless a round is under way.
    fn reconnect(&mut self) {
        let connected = self.peers.connected();
        let missing = self.paired_ids().iter().any(|id| !connected.contains(id));
        let Some(hour) = self.hour else {
            return;
        };
        if !missing || self.reconnecting {
            return;
        }
        self.reconnecting = true;
        let peers = self.peers.clone();
        let found: Vec<Found> = self.found.values().cloned().collect();
        let done = self.done_tx.clone();
        tokio::spawn(async move {
            peers.reconnect_all(&found, hour).await;
            let _ = done.send(Done::Reconnected);
        });
    }
}

/// The next thing the browser heard; never, without a browser.
async fn next_heard(browser: Option<&Browser>) -> Option<service::Event> {
    match browser {
        Some(browser) => browser.next().await,
        None => std::future::pending().await,
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) mod os_keyring {
    //! JControl's secrets in Windows Credential Manager or the macOS login Keychain, through
    //! `keyring-core`, as jc-net keeps the identity (R-SEC-001, ADR-0023): the pairings' tag
    //! secrets, and the local agent's key for `jcontrol mcp`.

    use std::sync::Arc;

    use jc_core::settings::{CREDENTIAL_SERVICE, SecretStore, SecretStoreError};
    use keyring_core::{CredentialStore, Entry, Error};

    /// The OS store: one generic credential (Windows) or generic password item (macOS) per
    /// account, under [`CREDENTIAL_SERVICE`].
    #[derive(Debug, Default, Clone, Copy)]
    pub(crate) struct KeyringStore;

    /// A keyring error as text. `BadEncoding` and `BadDataFormat` carry the stored bytes:
    /// never copy them out.
    #[derive(Debug, thiserror::Error)]
    #[error("{0}")]
    struct Failed(String);

    fn failed(err: &Error) -> Box<dyn std::error::Error + Send + Sync> {
        let text = match err {
            Error::BadEncoding(_) | Error::BadDataFormat(..) => {
                "the stored secret is malformed".to_owned()
            }
            Error::Ambiguous(_) => "more than one entry matches".to_owned(),
            other => other.to_string(),
        };
        Box::new(Failed(text))
    }

    /// Credential Manager, the user's own store.
    #[cfg(windows)]
    fn os_store() -> keyring_core::Result<Arc<CredentialStore>> {
        Ok(windows_native_keyring_store::Store::new()?)
    }

    /// The login Keychain (the Apple store's `User` domain), where jc-net keeps the identity.
    #[cfg(target_os = "macos")]
    fn os_store() -> keyring_core::Result<Arc<CredentialStore>> {
        Ok(apple_native_keyring_store::keychain::Store::new()?)
    }

    fn entry(account: &str) -> Result<Entry, SecretStoreError> {
        let store = os_store().map_err(|e| SecretStoreError::Unavailable(failed(&e)))?;
        Entry::new_in_store(&store, CREDENTIAL_SERVICE, account).map_err(|e| backend(account, &e))
    }

    fn backend(account: &str, err: &Error) -> SecretStoreError {
        SecretStoreError::Backend {
            account: account.to_owned(),
            source: failed(err),
        }
    }

    impl SecretStore for KeyringStore {
        fn get(&self, account: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
            match entry(account)?.get_secret() {
                Ok(secret) => Ok(Some(secret)),
                Err(Error::NoEntry) => Ok(None),
                Err(e) => Err(backend(account, &e)),
            }
        }

        fn set(&self, account: &str, secret: &[u8]) -> Result<(), SecretStoreError> {
            entry(account)?
                .set_secret(secret)
                .map_err(|e| backend(account, &e))
        }

        fn delete(&self, account: &str) -> Result<(), SecretStoreError> {
            match entry(account)?.delete_credential() {
                Ok(()) | Err(Error::NoEntry) => Ok(()),
                Err(e) => Err(backend(account, &e)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver as StdReceiver;

    use jc_discovery::tag::PairingTag;

    use jc_core::settings::{MemorySecretStore, SecretStoreError};

    use super::*;
    use crate::ui::shell::link::{self, ShellLink};

    /// Turns a hang into a failure; nothing waits this long when the code is right.
    const GUARD: Duration = Duration::from_secs(20);

    fn fp(byte: u8) -> Fingerprint {
        Fingerprint([byte; 32])
    }

    fn found(name: &str, sighting: Sighting, ips: &[&str], port: u16) -> Found {
        Found {
            fullname: format!("{name}._jcontrol._udp.local."),
            addresses: ips.iter().map(|ip| ip.parse().expect("ip")).collect(),
            port,
            sighting,
        }
    }

    fn discoverable(name: &str, id: Fingerprint, ips: &[&str], port: u16) -> Found {
        found(
            name,
            Sighting::Discoverable {
                name: name.to_owned(),
                fingerprint: id,
            },
            ips,
            port,
        )
    }

    #[test]
    fn a_replaced_identity_removes_every_pairing_and_its_secret() {
        let secrets = Arc::new(jc_core::settings::MemorySecretStore::new());
        let store = PairingStore::new(Settings::new("Here".to_owned()), secrets.clone(), None);
        for byte in [1, 2] {
            store
                .pair(
                    jc_core::settings::PairedPc {
                        fingerprint: fp(byte),
                        name: format!("PC {byte}"),
                        last_address: None,
                        swap_command_ctrl: true,
                    },
                    &jc_proto::TagSecret::from_bytes([byte; 32]),
                )
                .expect("pairs");
        }
        forget_stale_pairings(&store);
        assert_eq!(store.paired(), []);
        assert!(store.tag_secret(&fp(1)).is_err(), "its secret went too");
        // Nothing paired: nothing to do.
        forget_stale_pairings(&store);
    }

    #[test]
    fn the_window_shows_jc_nets_short_fingerprint() {
        let id = Fingerprint([
            0x5b, 0x20, 0xe7, 0xd1, 0, 1, 2, 3, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9,
            9, 9, 9, 9, 9, 9, 9,
        ]);
        let shown = shown(&id);
        assert_eq!(shown.hex, [0x5b, 0x20, 0xe7, 0xd1]);
        assert_eq!(shown.squares, id.short().swatches().map(Swatch::rgb));
        assert_eq!(
            crate::ui::theme::colour::format_fingerprint(shown.hex),
            id.short().to_string()
        );
    }

    /// A store that records whether a tokio runtime was current when it was called.
    #[derive(Default)]
    struct Probe {
        in_runtime: std::sync::Mutex<Vec<bool>>,
    }

    impl Probe {
        fn note(&self) {
            let current = tokio::runtime::Handle::try_current().is_ok();
            self.in_runtime
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(current);
        }
    }

    impl SecretStore for Probe {
        fn get(&self, _: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
            self.note();
            Ok(Some(vec![7; 32]))
        }

        fn set(&self, _: &str, _: &[u8]) -> Result<(), SecretStoreError> {
            self.note();
            Ok(())
        }

        fn delete(&self, _: &str) -> Result<(), SecretStoreError> {
            self.note();
            Ok(())
        }
    }

    /// Review of #56, B1: called from a task on the core's runtime, the credential store
    /// still runs where no runtime is current, so zbus doesn't build its connection on a
    /// runtime whose thread is blocked in the call.
    #[tokio::test]
    async fn the_credential_store_never_runs_on_the_runtime() {
        assert!(tokio::runtime::Handle::try_current().is_ok());
        let store = OffRuntime(Probe::default());
        assert_eq!(store.get("a").expect("get"), Some(vec![7; 32]));
        store.set("a", b"s").expect("set");
        store.delete("a").expect("delete");
        let calls = store
            .0
            .in_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(calls, [false, false, false]);
    }

    #[test]
    fn a_panic_in_the_store_reaches_the_caller() {
        let caught = std::panic::catch_unwind(|| off_runtime(|| panic!("store broke")));
        assert!(caught.is_err());
    }

    #[test]
    fn only_local_ipv4_addresses_are_picked() {
        let ips = |list: &[&str]| -> HashSet<IpAddr> {
            list.iter().map(|ip| ip.parse().expect("ip")).collect()
        };
        assert_eq!(
            pick_address(&ips(&["fe80::1", "192.168.1.42", "10.0.0.7"]), 4000),
            Some("10.0.0.7:4000".parse().expect("address"))
        );
        assert_eq!(pick_address(&ips(&["8.8.8.8", "fe80::1"]), 4000), None);
        assert_eq!(pick_address(&ips(&[]), 4000), None);
    }

    #[test]
    fn nearby_lists_discoverable_strangers_once_by_name() {
        let own = fp(1);
        let paired = [fp(2)];
        let mut heard = HashMap::new();
        for f in [
            discoverable("Self", own, &["192.168.1.2"], 1),
            discoverable("Paired", fp(2), &["192.168.1.3"], 1),
            discoverable("Zed", fp(3), &["192.168.1.4"], 1),
            discoverable("Den", fp(4), &["192.168.1.5"], 1),
            discoverable("Remote", fp(5), &["8.8.8.8"], 1),
            found(
                "Private",
                Sighting::Private {
                    tags: vec![PairingTag::from_hex("0011223344556677").expect("tag")],
                },
                &["192.168.1.6"],
                1,
            ),
        ] {
            heard.insert(f.fullname.clone(), f);
        }
        // The same PC heard under a second name (a re-advertisement) is listed once.
        let again = Found {
            fullname: "Den-again._jcontrol._udp.local.".to_owned(),
            ..discoverable("Den", fp(4), &["192.168.1.9"], 1)
        };
        heard.insert(again.fullname.clone(), again);
        let names: Vec<String> = nearby(&heard, &own, &paired)
            .into_iter()
            .map(|(pc, _)| pc.name)
            .collect();
        assert_eq!(names, ["Den", "Zed"]);
    }

    #[test]
    fn first_run_names_come_from_the_os() {
        assert_eq!(pc_name("  DESKTOP-42\n"), "DESKTOP-42");
        assert_eq!(pc_name(""), FALLBACK_NAME);
        let long = "é".repeat(MAX_NAME_LEN);
        let cut = pc_name(&long);
        assert!(cut.len() <= MAX_NAME_LEN && cut.chars().all(|c| c == 'é'));
        assert!(!default_name().is_empty());
    }

    #[test]
    fn ask_errors_read_as_outcomes() {
        assert_eq!(outcome(Ok(()), "Den"), AskOutcome::Paired);
        assert_eq!(
            outcome(Err(AskError::Declined), "Den"),
            AskOutcome::Declined
        );
        assert!(matches!(
            outcome(Err(AskError::Protocol), "Den"),
            AskOutcome::Failed(why) if why.contains("Den")
        ));
    }

    /// A PC that never answers reads as a firewall, not as one that stopped being
    /// discoverable: the two need different fixes on the other PC.
    #[test]
    fn a_pc_that_never_answers_points_at_its_firewall() {
        let timed_out = AskError::Transport(TransportError::Connection(
            jc_net::transport::ConnectionError::TimedOut,
        ));
        assert!(matches!(
            outcome(Err(timed_out), "Den"),
            AskOutcome::Failed(why) if why.contains("Den") && why.contains("firewall")
        ));
        let refused = AskError::Transport(TransportError::Connection(
            jc_net::transport::ConnectionError::LocallyClosed,
        ));
        assert!(matches!(
            outcome(Err(refused), "Den"),
            AskOutcome::Failed(why) if why.contains("discoverable") && !why.contains("firewall")
        ));
    }

    /// One PC's core on loopback, with no discovery, and the window's end of its link.
    struct Pc {
        shell: ShellLink,
        id: Fingerprint,
        port: u16,
        task: JoinHandle<()>,
    }

    impl Pc {
        /// Starts a core named `name` that has heard `heard`.
        fn start(name: &str, heard: Vec<Found>) -> Self {
            let identity = Identity::generate().expect("identity");
            let store = Arc::new(PairingStore::new(
                Settings::new(name),
                Arc::new(MemorySecretStore::new()),
                None,
            ));
            let endpoint = Endpoint::bind(
                "127.0.0.1:0".parse().expect("address"),
                &identity,
                store.clone(),
            )
            .expect("bind");
            let (peers, events) = Peers::start(endpoint, store);
            let id = peers.fingerprint();
            let port = peers.local_addr().expect("address").port();
            let (shell, core_link) = link::pair();
            let CoreLink { updates, commands } = core_link;
            let mut core = Core::new(peers, updates, None, None);
            for f in heard {
                core.found.insert(f.fullname.clone(), f);
            }
            let commands = bridge(commands);
            let task = tokio::spawn(core.run(events, commands));
            Self {
                shell,
                id,
                port,
                task,
            }
        }

        fn tell(&self, command: ShellCommand) {
            self.shell.commands.send(command).expect("core listening");
        }

        /// The next update `wanted` picks, skipping the others.
        async fn wait_for<T>(&self, wanted: impl Fn(ShellUpdate) -> Option<T>) -> T {
            wait(&self.shell.updates, wanted).await
        }
    }

    async fn wait<T>(
        updates: &StdReceiver<ShellUpdate>,
        wanted: impl Fn(ShellUpdate) -> Option<T>,
    ) -> T {
        tokio::time::timeout(GUARD, async {
            loop {
                while let Ok(update) = updates.try_recv() {
                    if let Some(t) = wanted(update) {
                        return t;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the update arrives")
    }

    /// Two PCs pair through the window's commands alone, as a user would: one turns on
    /// Discoverable, the other sees it nearby and presses Connect, the first approves the
    /// prompt; both list the other as paired and connected. Then Remove on one unpairs both.
    #[tokio::test]
    async fn two_pcs_pair_through_the_window_and_unpair() {
        let desk = Pc::start("Desk", Vec::new());
        assert_eq!(
            desk.wait_for(|u| match u {
                ShellUpdate::Name(n) => Some(n),
                _ => None,
            })
            .await,
            "Desk"
        );
        desk.tell(ShellCommand::SetDiscoverable(true));
        desk.wait_for(|u| matches!(u, ShellUpdate::Discoverable(Some(_))).then_some(()))
            .await;

        let heard = discoverable("Desk", desk.id, &["127.0.0.1"], desk.port);
        let laptop = Pc::start("Laptop", vec![heard]);
        let nearby = laptop
            .wait_for(|u| match u {
                ShellUpdate::Nearby(list) if !list.is_empty() => Some(list),
                _ => None,
            })
            .await;
        assert_eq!(nearby[0].name, "Desk");
        assert_eq!(nearby[0].id, desk.id);
        laptop.tell(ShellCommand::Connect(desk.id));

        let prompt = desk
            .wait_for(|u| match u {
                ShellUpdate::Prompt(p) => Some(p),
                _ => None,
            })
            .await;
        assert_eq!(prompt.name, "Laptop");
        assert_eq!(prompt.id, laptop.id);
        assert_eq!(prompt.address, "127.0.0.1");
        desk.tell(ShellCommand::Answer {
            prompt: prompt.prompt,
            approve: true,
        });

        // Each lists the other as paired and connected; the asking PC also hears Connect's
        // answer, in either order.
        let mut asked = None;
        let mut listed = None;
        while asked.is_none() || listed.is_none() {
            match laptop.wait_for(Some).await {
                ShellUpdate::Asked { id, outcome } => asked = Some((id, outcome)),
                ShellUpdate::Pairings(list) if list.iter().any(|p| p.connected) => {
                    listed = Some(list);
                }
                _ => {}
            }
        }
        assert_eq!(asked, Some((desk.id, AskOutcome::Paired)));
        // The desk lists the laptop, and its discoverable window shuts once one pairs.
        let mut shut = false;
        let mut desk_list = None;
        while !shut || desk_list.is_none() {
            match desk.wait_for(Some).await {
                ShellUpdate::Discoverable(None) => shut = true,
                ShellUpdate::Pairings(list) if list.iter().any(|p| p.connected) => {
                    desk_list = Some(list);
                }
                _ => {}
            }
        }
        for (list, other, name) in [
            (desk_list.unwrap_or_default(), laptop.id, "Laptop"),
            (listed.unwrap_or_default(), desk.id, "Desk"),
        ] {
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].id, other);
            assert_eq!(list[0].name, name);
            assert_eq!(list[0].address.as_deref(), Some("127.0.0.1"));
        }

        // M10-13: the switch is saved and sent back, with the desk's platform from its
        // connection.
        laptop.tell(ShellCommand::SetCommandCtrlSwap {
            pc: desk.id,
            on: false,
        });
        let keys = laptop
            .wait_for(|u| match u {
                ShellUpdate::Keys(k) if k.iter().any(|k| !k.swap) => Some(k),
                _ => None,
            })
            .await;
        assert_eq!(
            keys,
            [PcKeys {
                id: desk.id,
                platform: Platform::ours(),
                swap: false,
            }]
        );

        laptop.tell(ShellCommand::Unpair(desk.id));
        for pc in [&desk, &laptop] {
            pc.wait_for(|u| matches!(u, ShellUpdate::Pairings(l) if l.is_empty()).then_some(()))
                .await;
        }
        desk.tell(ShellCommand::Quit);
        laptop.tell(ShellCommand::Quit);
        for pc in [desk, laptop] {
            tokio::time::timeout(GUARD, pc.task)
                .await
                .expect("the core stops on Quit")
                .expect("no panic");
        }
    }

    /// Decline tells the asking PC, and pairs nothing.
    #[tokio::test]
    async fn a_declined_ask_pairs_nothing() {
        let desk = Pc::start("Desk", Vec::new());
        desk.tell(ShellCommand::SetDiscoverable(true));
        desk.wait_for(|u| matches!(u, ShellUpdate::Discoverable(Some(_))).then_some(()))
            .await;
        let laptop = Pc::start(
            "Laptop",
            vec![discoverable("Desk", desk.id, &["127.0.0.1"], desk.port)],
        );
        laptop.tell(ShellCommand::Connect(desk.id));
        let prompt = desk
            .wait_for(|u| match u {
                ShellUpdate::Prompt(p) => Some(p),
                _ => None,
            })
            .await;
        desk.tell(ShellCommand::Answer {
            prompt: prompt.prompt,
            approve: false,
        });
        let outcome = laptop
            .wait_for(|u| match u {
                ShellUpdate::Asked { outcome, .. } => Some(outcome),
                _ => None,
            })
            .await;
        assert_eq!(outcome, AskOutcome::Declined);
    }

    /// Cancel on the asking PC takes the prompt down on the other.
    #[tokio::test]
    async fn cancel_withdraws_the_prompt() {
        let desk = Pc::start("Desk", Vec::new());
        desk.tell(ShellCommand::SetDiscoverable(true));
        desk.wait_for(|u| matches!(u, ShellUpdate::Discoverable(Some(_))).then_some(()))
            .await;
        let laptop = Pc::start(
            "Laptop",
            vec![discoverable("Desk", desk.id, &["127.0.0.1"], desk.port)],
        );
        laptop.tell(ShellCommand::Connect(desk.id));
        let prompt = desk
            .wait_for(|u| match u {
                ShellUpdate::Prompt(p) => Some(p),
                _ => None,
            })
            .await;
        laptop.tell(ShellCommand::CancelConnect);
        let gone = desk
            .wait_for(|u| match u {
                ShellUpdate::PromptWithdrawn(n) => Some(n),
                _ => None,
            })
            .await;
        assert_eq!(gone, prompt.prompt);
    }

    /// M7-9: Pause sharing in the tray reaches the core, which tells the window what holds.
    #[tokio::test]
    async fn pause_and_resume_are_answered() {
        let laptop = Pc::start("Laptop", Vec::new());
        laptop.tell(ShellCommand::SetPaused(true));
        laptop
            .wait_for(|u| matches!(u, ShellUpdate::Paused(true)).then_some(()))
            .await;
        laptop.tell(ShellCommand::SetPaused(false));
        laptop
            .wait_for(|u| matches!(u, ShellUpdate::Paused(false)).then_some(()))
            .await;
    }

    /// Connect on a PC that is no longer heard fails at once, and a rename is saved and
    /// sent back.
    #[tokio::test]
    async fn connect_to_a_gone_pc_fails_and_rename_answers() {
        let laptop = Pc::start("Laptop", Vec::new());
        laptop.tell(ShellCommand::Connect(fp(7)));
        let outcome = laptop
            .wait_for(|u| match u {
                ShellUpdate::Asked { outcome, .. } => Some(outcome),
                _ => None,
            })
            .await;
        assert!(matches!(outcome, AskOutcome::Failed(_)));
        laptop.tell(ShellCommand::SetName("Den-Laptop".to_owned()));
        laptop
            .wait_for(|u| matches!(u, ShellUpdate::Name(n) if n == "Den-Laptop").then_some(()))
            .await;
        laptop.tell(ShellCommand::SetName(String::new()));
        laptop
            .wait_for(|u| matches!(u, ShellUpdate::Name(n) if n == "Den-Laptop").then_some(()))
            .await;
    }
}
