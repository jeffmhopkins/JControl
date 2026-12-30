//! The agent wiring (M9-6): `jc-core`'s agent service on this PC, the local channel
//! `jcontrol mcp` reaches it on, and the MCP page, the agent pairing prompt, the banner and the
//! tray dot (ADR-0018).
//!
//! - **The channel.** [`start_os`] listens on `jc-mcp`'s local channel: a Unix socket only
//!   this user can open, or a named pipe only this user can open. Each `jcontrol mcp` that
//!   connects is served by [`serve`], which checks its key and asks this PC's user to pair it
//!   while **Agent pairing** is on. The OS user account is the trust boundary: any program
//!   this user runs can open the channel, and an agent acts only once this PC's user paired
//!   its key here, and only as far as the target PC's own switches allow.
//! - **The launcher.** Before serving a connection, [`start_os`] finds the program that
//!   started its `jcontrol mcp` (`jc_mcp::channel::launcher`). The pairing prompt shows it,
//!   approving binds the agent to it, and from then on a connection from that agent whose
//!   launcher differs, or can't be found, is refused and logged (ADR-0018). An agent paired
//!   before launchers were recorded counts as not paired here, so it asks to pair again.
//! - **The service thread.** One thread owns the [`AgentService`] with this OS's injector,
//!   screen capture and monitor list. It takes notes from the channel (tool calls and asks to
//!   pair), from the window (the MCP page's switches, Agent pairing, Remove, the prompt's
//!   answer, the banner's Stop), from the sessions (agent messages, peers coming and going)
//!   and from the user's own input, and hands the service's outputs on: messages to peers, in
//!   order, through one sending task; replies to `jcontrol mcp`; the banner and the tray dot
//!   while an agent is in control; and the page's lists.
//! - **The user wins.** The capture's relay passes every local event to [`user_input`],
//!   which never waits (R-INPUT-002). A key, a button, the wheel or a swallowed motion ends an
//!   agent's control at once, and so does every pointer position but the ones the agent's own
//!   moves put the pointer at: Windows reports where an injected move left the pointer, so
//!   the agent's injector records each position it moves to ([`Recorded`]) and the service
//!   thread drops a reported position only when it matches one of those. A paired PC's user
//!   sending input here counts too.
//! - **Where the capture can't see the user** (Wayland, M9-7 and M9-8): the portal capture
//!   reports input only while the pointer is away, so the desktop's idle time
//!   ([`IdleClock`]) stands in for it. Input the desktop saw more than the clock's
//!   [`echo`](IdleClock::echo) after the agent's own last injected input ([`Recorded`] stamps
//!   each) is the user's. Idle time only knows the latest input, so the agent's input must
//!   leave gaps the clock can see: on such a desktop [`Recorded`] waits out the echo before
//!   each press or move it plays, reads the clock, and refuses to go on if the user's input
//!   came in between, so the user is hidden for at most one echo, however fast the agent
//!   acts. Releases never wait (R-INPUT-001). Between the agent's calls a watcher thread reads
//!   the clock every [`IDLE_EVERY`] while an agent is in control. Either way the user's
//!   input ends the control as the capture's report would, and so does a read that fails.
//! - **Clipboard and files** (ADR-0019). The clipboard wiring hands the service a writer for
//!   `set_clipboard` ([`AgentWire::set_clipboard`]); an image for a paired PC goes to it in
//!   chunks. For `send_file` this thread reads the file's length, asks the target through the
//!   service, and once it accepts hands the path to the transfer wiring
//!   ([`AgentWire::set_files`]), which sends it as a dragged file goes, or copies it into
//!   this PC's landing folder; the agent's reply waits until the file has arrived.
//! - **Network agents** (ADR-0024). An agent on another machine on the LAN connects over this
//!   PC's QUIC endpoint ([`Peers::take_agent_links`]) instead of the local channel, and is
//!   served by [`serve_network`] the same way. It has no launcher: approving it pins its key
//!   to the machine identity its link authenticated with, and a connection with that key from
//!   any other machine is refused and logged. It is served only while this PC's "Agents
//!   from other machines on my network" switch is on; turning it off closes every network
//!   agent's link at once. While Agent pairing is on with that switch on, a machine this PC
//!   doesn't know may connect to ask, and the advertisement names this PC so the agent can
//!   find it ([`Peers::set_agent_pairing`]). Approving keeps the tag secret the link
//!   exported, so this PC's advertisement carries a tag that agent recognises.
//! - **Platforms.** [`crate::platform::agents`] picks the injector, screenshots and monitor
//!   list: `jc-platform-windows`' on Windows, the RemoteDesktop session and the Screenshot
//!   portal on Wayland, XTest and `GetImage` on X11, posted Core Graphics events and
//!   ScreenCaptureKit on macOS. Without a desktop session this PC can
//!   still host an agent and relay its calls to paired PCs, but refuses to act on itself.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self as std_mpsc, RecvTimeoutError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::Color32;
use jc_core::agents::{
    AgentClipboard, AgentPc, AgentResult, AgentService, AgentStore, Output, Ticket,
};
use jc_core::audit::{AuditAction, AuditEntry, AuditLog, AuditMachine, AuditOutcome};
use jc_core::msg::{Agent as AgentMessage, Input, Message, Monitors, Position, Press};
use jc_core::pairing::{PairingStore, StoreError};
use jc_core::platform::{CapturedEvent, Displays, InputInject, PlatformError, ScreenCapture};
use jc_core::session::{AgentIncoming, Event, Peers};
use jc_core::settings::{AgentMachine as PairedMachine, AgentSwitches, Fingerprint};
use jc_mcp::channel::host::{Agent, AgentHost, AgentMachine, serve, serve_network};
use jc_mcp::channel::launcher;
use jc_mcp::relay::{AgentStatus, Call, FileSent, PcInfo, Reply, Screenshot};
use jc_net::identity::FingerprintExt as _;
use jc_net::transport::{AgentLinkHandle, AgentStream};
use jc_proto::TagSecret;
use jc_proto::msg::AgentLinkHello;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::platform::IdleClock;
use crate::ui::banner::{ControlMonitor, Controlling};
use crate::ui::pages::mcp::{
    AGENT_PAIRING_FOR, AgentPrompt, AgentView, LOG_SHOWN, LogLine, McpAction, McpUpdate, Switches,
};
use crate::ui::shell::link::{ShellUpdate, Updates};
use crate::wire::pairing::shown;
use crate::wire::transfer::AgentFiles;

/// How often the service thread ticks: control's idle end, peers' late replies, Agent
/// pairing's end.
const TICK: Duration = Duration::from_millis(250);

/// How long a position the agent moved the pointer to waits for the capture to report it.
const ECHO_KEEP: Duration = Duration::from_secs(1);

/// How far, in pixels each way, a reported position may be from the injected one and still be
/// its echo: Windows rounds an absolute move through its 0 to 65535 scale.
const ECHO_SLOP: i32 = 2;

/// How far past the clock's echo the agent's next press or move waits, so the clock's read
/// falls after it.
const GAP_MARGIN: Duration = Duration::from_millis(10);

/// How long after the agent's last injected input its next one still checks the gap: past
/// this, control has ended by itself (`CONTROL_IDLE`) and the watcher has long been
/// watching.
const GAP_WINDOW: Duration = Duration::from_secs(10);

/// How often the watcher reads the desktop's idle time while an agent is in control.
const IDLE_EVERY: Duration = Duration::from_millis(100);

/// The most often the page's activity log is re-read.
const LOG_EVERY: Duration = Duration::from_secs(1);

/// How often entries past the audit log's retention are deleted.
const PRUNE_EVERY: Duration = Duration::from_secs(60 * 60);

/// What the wiring needs of the settings beyond the service's own [`AgentStore`].
pub(crate) trait WireStore: AgentStore {
    /// Saves this PC's agent switches.
    ///
    /// # Errors
    /// When the settings couldn't be saved.
    fn set_switches(&self, switches: AgentSwitches) -> Result<(), StoreError>;
    /// Keeps the tag secret agreed with a network agent's machine (ADR-0024).
    ///
    /// # Errors
    /// When the credential store fails.
    fn set_agent_machine_secret(
        &self,
        machine: &Fingerprint,
        secret: &TagSecret,
    ) -> Result<(), StoreError>;
    /// Every paired PC: its fingerprint and name.
    fn paired_pcs(&self) -> Vec<(Fingerprint, String)>;
}

impl WireStore for PairingStore {
    fn set_agent_machine_secret(
        &self,
        machine: &Fingerprint,
        secret: &TagSecret,
    ) -> Result<(), StoreError> {
        Self::set_agent_machine_secret(self, machine, secret)
    }

    fn set_switches(&self, switches: AgentSwitches) -> Result<(), StoreError> {
        self.set_agent_switches(switches)
    }

    fn paired_pcs(&self) -> Vec<(Fingerprint, String)> {
        self.paired()
            .into_iter()
            .map(|pc| (pc.fingerprint, pc.name))
            .collect()
    }
}

/// What the service thread is told.
enum Note {
    /// A tool call from an agent `jcontrol mcp` proved.
    Call {
        agent: Agent,
        call: Call,
        reply: oneshot::Sender<Reply>,
    },
    /// A paired agent's connection was refused for its launcher (ADR-0018): log it.
    WrongLauncher(Agent),
    /// A network agent's key arrived from another machine than the one it was approved
    /// with, or a local agent's key over the network (ADR-0024): log it.
    WrongMachine(Agent),
    /// A network agent approved here connected again, maybe from a new address.
    Seen(Agent),
    /// A network agent's machine speaks another protocol version: log it.
    LinkRefused {
        machine: Fingerprint,
        name: String,
        address: String,
    },
    /// An agent asks to pair while Agent pairing is on.
    Ask {
        agent: Agent,
        answer: oneshot::Sender<bool>,
    },
    /// The user pressed something on the MCP page or the prompt.
    Action(McpAction),
    /// The banner's Stop.
    Stop,
    Connected(Fingerprint),
    Disconnected(Fingerprint),
    Received(Fingerprint, AgentMessage),
    /// A PC was paired or unpaired: the agents' PC names may have changed.
    PairingsChanged,
    /// The user's own keys, buttons, wheel or motion, or a paired PC's user's input, arrived
    /// since [`Tap`] was last read.
    User,
    /// The capture reported the pointer here: the user's move, or the echo of the agent's.
    Pointer(Position),
    /// The clipboard agents' `set_clipboard` writes here.
    Clipboard(Box<dyn AgentClipboard>),
    /// Where agents' `send_file` hands its files once the target accepted them.
    Files(AgentFiles),
    Quit,
}

/// The user's keys, buttons, wheel and motion, reported from the capture's relay thread
/// without waiting: one note stands for every one since the service thread last read it.
#[derive(Debug, Default)]
struct Tap {
    /// A note is on its way.
    pending: AtomicBool,
}

impl Tap {
    fn report(&self, notes: &std_mpsc::Sender<Note>) {
        if !self.pending.swap(true, Ordering::SeqCst) {
            // An unbounded std channel never waits; a closed one means agents are off.
            let _ = notes.send(Note::User);
        }
    }

    /// Takes the report, so the next event sends a note again.
    fn take(&self) {
        self.pending.store(false, Ordering::SeqCst);
    }
}

/// The positions the agent's own moves put the pointer at, oldest first, each with when.
type Echoes = Arc<std::sync::Mutex<std::collections::VecDeque<(Position, Instant)>>>;

/// When the agent's injector last played input, shared with the idle watcher.
type LastAct = Arc<std::sync::Mutex<Option<Instant>>>;

/// When the agent took control of this PC, while it has it, shared with the idle watcher.
type ControlSince = Arc<std::sync::Mutex<Option<Instant>>>;

fn stamp(at: &std::sync::Mutex<Option<Instant>>, value: Option<Instant>) {
    *at.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = value;
}

fn read_stamp(at: &std::sync::Mutex<Option<Instant>>) -> Option<Instant> {
    *at.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The desktop's idle clock, shared by the watcher and the agent's injector.
type SharedClock = Arc<std::sync::Mutex<Box<dyn IdleClock>>>;

/// Where the agent's injector checks for the user's input between its own presses and
/// moves, on a desktop whose capture can't report it ([module docs](self)).
struct Gaps {
    clock: SharedClock,
    tap: Arc<Tap>,
    notes: std_mpsc::Sender<Note>,
}

/// The agent's injector, recording each position it moves the pointer to, so the service
/// thread can tell that move's echo from the user's, and when it last played anything, so
/// the idle clock's readers can. Only the service thread touches the list: the injector runs
/// there.
struct Recorded<I> {
    inner: I,
    echoes: Echoes,
    acted: LastAct,
    /// On a desktop seen through its idle clock, the gaps between the agent's inputs.
    gaps: Option<Gaps>,
}

impl<I> Recorded<I> {
    /// Runs one injection, stamping when it ended: the desktop counts the input once the
    /// call has handed it on. A press or move (`gated`) first leaves the idle clock a gap to
    /// see the user in.
    fn act(
        &mut self,
        gated: bool,
        call: impl FnOnce(&mut I) -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        if gated {
            self.gap()?;
        }
        let result = call(&mut self.inner);
        stamp(&self.acted, Some(Instant::now()));
        result
    }

    /// Waits until the clock's echo of the agent's last input has passed, then reads the
    /// clock: input since then is the user's, which is reported, and the agent's input is
    /// refused.
    fn gap(&self) -> Result<(), PlatformError> {
        let Some(gaps) = &self.gaps else {
            return Ok(());
        };
        let Some(last) = read_stamp(&self.acted) else {
            return Ok(());
        };
        if Instant::now().saturating_duration_since(last) > GAP_WINDOW {
            return Ok(());
        }
        let mut clock = gaps
            .clock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let echo = clock.echo();
        let until = last + echo + GAP_MARGIN;
        std::thread::sleep(until.saturating_duration_since(Instant::now()));
        let read = clock.idle();
        drop(clock);
        let user = match read {
            Ok(idle) => user_acted(Instant::now(), idle, last, Some(last), echo),
            Err(e) => {
                eprintln!("jcontrol: the user's input couldn't be watched: {e}");
                true
            }
        };
        if user {
            gaps.tap.report(&gaps.notes);
            return Err(PlatformError::Denied(
                "the user's own input took control back",
            ));
        }
        Ok(())
    }
}

impl<I: InputInject> InputInject for Recorded<I> {
    fn move_to(&mut self, at: Position) -> Result<(), jc_core::platform::PlatformError> {
        self.echoes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back((at, Instant::now()));
        self.act(true, |inner| inner.move_to(at))
    }

    fn motion(
        &mut self,
        by: jc_core::msg::PointerMotion,
    ) -> Result<(), jc_core::platform::PlatformError> {
        self.act(true, |inner| inner.motion(by))
    }

    fn button(
        &mut self,
        event: jc_core::msg::ButtonEvent,
    ) -> Result<(), jc_core::platform::PlatformError> {
        self.act(event.press == Press::Down, |inner| inner.button(event))
    }

    fn wheel(
        &mut self,
        wheel: jc_core::msg::Wheel,
    ) -> Result<(), jc_core::platform::PlatformError> {
        self.act(true, |inner| inner.wheel(wheel))
    }

    fn key(
        &mut self,
        event: jc_core::msg::KeyEvent,
    ) -> Result<(), jc_core::platform::PlatformError> {
        self.act(event.press == Press::Down, |inner| inner.key(event))
    }

    fn set_pointer_shown(&mut self, shown: bool) -> Result<(), jc_core::platform::PlatformError> {
        self.inner.set_pointer_shown(shown)
    }
}

/// Whether the reported position `at` is the echo of a move the agent made since `now -
/// ECHO_KEEP`; if so, that move is taken off the list. Older moves are dropped.
fn take_echo(echoes: &Echoes, at: Position, now: Instant) -> bool {
    let mut echoes = echoes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    while echoes
        .front()
        .is_some_and(|(_, when)| now.saturating_duration_since(*when) > ECHO_KEEP)
    {
        echoes.pop_front();
    }
    let close = |p: &Position| (p.x - at.x).abs() <= ECHO_SLOP && (p.y - at.y).abs() <= ECHO_SLOP;
    match echoes.iter().position(|(p, _)| close(p)) {
        Some(i) => {
            // The moves before it were reported, or never will be, once a later one is.
            echoes.drain(..=i);
            true
        }
        None => false,
    }
}

/// Watches the desktop's idle time while an agent is in control, where the capture can't
/// report the user's own input ([module docs](self)).
struct IdleWatch {
    clock: SharedClock,
    control: ControlSince,
    acted: LastAct,
    tap: Arc<Tap>,
    notes: std_mpsc::Sender<Note>,
}

impl IdleWatch {
    /// Runs until the service thread has gone.
    fn run(self) {
        // The service thread holds the other handle on `control` until it ends.
        while Arc::strong_count(&self.control) > 1 {
            std::thread::sleep(IDLE_EVERY);
            let Some(since) = read_stamp(&self.control) else {
                continue;
            };
            let mut clock = self
                .clock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let (read, echo) = (clock.idle(), clock.echo());
            drop(clock);
            let now = Instant::now();
            let user = match read {
                Ok(idle) => user_acted(now, idle, since, read_stamp(&self.acted), echo),
                Err(e) => {
                    // Not knowing must not leave the agent in control.
                    eprintln!("jcontrol: the user's input couldn't be watched: {e}");
                    true
                }
            };
            if user {
                self.tap.report(&self.notes);
            }
        }
    }
}

/// Whether input the desktop last saw `idle` before `now` is the user's: it came after
/// `since`, and more than the clock's `echo` after the agent's own last input at `acted`.
fn user_acted(
    now: Instant,
    idle: Duration,
    since: Instant,
    acted: Option<Instant>,
    echo: Duration,
) -> bool {
    let Some(last_input) = now.checked_sub(idle) else {
        return false;
    };
    last_input > since && acted.is_none_or(|acted| last_input > acted + echo)
}

/// Where the capture's relay reports the user's input, once the agent wiring runs.
static TAP: OnceLock<(Arc<Tap>, std_mpsc::Sender<Note>)> = OnceLock::new();

/// The capture reported one of the user's own events (the OS marks injected input, and the
/// capture passes on only its pointer positions). Never waits (R-INPUT-002).
pub(crate) fn user_input(event: &CapturedEvent) {
    if let Some((tap, notes)) = TAP.get() {
        match event {
            // Each position goes on its own, so the service thread can match it against the
            // agent's moves; an unbounded std channel never waits.
            CapturedEvent::PointerAt(at) | CapturedEvent::InjectedAt(at) => {
                let _ = notes.send(Note::Pointer(*at));
            }
            CapturedEvent::CaptureLost => {}
            _ => tap.report(notes),
        }
    }
}

/// The running agent wiring. Dropping it ends any agent's control and stops listening.
pub(crate) struct AgentWire {
    notes: std_mpsc::Sender<Note>,
    tap: Arc<Tap>,
    tasks: Vec<JoinHandle<()>>,
}

impl AgentWire {
    /// Passes on a session event that concerns agents.
    pub(crate) fn event(&self, event: &Event) {
        let note = match event {
            Event::Connected { peer, .. } => Note::Connected(*peer),
            Event::Disconnected(peer) => Note::Disconnected(*peer),
            Event::Received {
                from,
                message: Message::Agent(message),
            } => Note::Received(*from, message.clone()),
            // A paired PC's user is using this PC: an agent gives way. An `Active` alone
            // doesn't count, since every PC hears every crossing; the input that follows one
            // onto this PC does.
            Event::Received {
                message:
                    Message::Input(
                        Input::Motion(_) | Input::Button(_) | Input::Wheel(_) | Input::Key(_),
                    ),
                ..
            } => {
                self.tap.report(&self.notes);
                return;
            }
            Event::Paired(_) | Event::Unpaired(_) => Note::PairingsChanged,
            _ => return,
        };
        // The thread outlives the core's loop, so this only fails while quitting.
        let _ = self.notes.send(note);
    }

    /// The user pressed something on the MCP page or the agent pairing prompt.
    pub(crate) fn action(&self, action: McpAction) {
        let _ = self.notes.send(Note::Action(action));
    }

    /// Stop on the banner.
    pub(crate) fn stop_agent(&self) {
        let _ = self.notes.send(Note::Stop);
    }

    /// The clipboard agents' `set_clipboard` writes on this PC (ADR-0019). Without it,
    /// `set_clipboard` fails here.
    pub(crate) fn set_clipboard(&self, clipboard: Box<dyn AgentClipboard>) {
        let _ = self.notes.send(Note::Clipboard(clipboard));
    }

    /// Where agents' `send_file` hands its files (ADR-0019). Without it, `send_file` fails.
    pub(crate) fn set_files(&self, files: AgentFiles) {
        let _ = self.notes.send(Note::Files(files));
    }
}

impl Drop for AgentWire {
    fn drop(&mut self) {
        let _ = self.notes.send(Note::Quit);
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// The channel's host: what `serve` asks of the JControl process.
struct Host {
    me: Fingerprint,
    store: Arc<dyn WireStore>,
    notes: std_mpsc::Sender<Note>,
    pairing: Arc<AtomicBool>,
    links: Links,
}

/// The open network agents' links, closed together when the network switch turns off or an
/// agent is removed.
type Links = Arc<std::sync::Mutex<Vec<AgentLinkHandle>>>;

/// Closes every open network agent link. Each agent reconnects, and is checked again.
fn close_links(links: &Links) {
    let mut links = links
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for link in links.drain(..) {
        link.close();
    }
}

impl Host {
    /// Where a network agent stands (ADR-0024): approved here from the same machine, and
    /// only while the network switch is on.
    fn network_status(&self, agent: &Agent, machine: &AgentMachine) -> AgentStatus {
        let settings = self.store.agent_settings();
        if !(settings.switches.allow && settings.switches.network) {
            return AgentStatus::NetworkOff;
        }
        if settings.is_removed(&agent.fingerprint) {
            return AgentStatus::Removed;
        }
        let Some(hosted) = settings
            .paired_agent(&agent.fingerprint)
            .filter(|a| a.pc == self.me)
        else {
            return AgentStatus::NotPaired;
        };
        if hosted
            .machine
            .as_ref()
            .is_some_and(|m| m.fingerprint == machine.fingerprint)
        {
            let _ = self.notes.send(Note::Seen(agent.clone()));
            return AgentStatus::Approved;
        }
        // Approved from another machine, or on this PC's own channel.
        let _ = self.notes.send(Note::WrongMachine(agent.clone()));
        AgentStatus::WrongMachine
    }
}

impl AgentHost for Host {
    fn status(&self, agent: &Agent) -> AgentStatus {
        if let Some(machine) = &agent.machine {
            return self.network_status(agent, machine);
        }
        let settings = self.store.agent_settings();
        let hosted = settings
            .paired_agent(&agent.fingerprint)
            .filter(|a| a.pc == self.me);
        // An agent paired here before launchers were recorded has none: it pairs again.
        let Some(bound) = hosted.and_then(|a| a.launcher.as_ref()) else {
            return if settings.is_removed(&agent.fingerprint) {
                AgentStatus::Removed
            } else {
                AgentStatus::NotPaired
            };
        };
        let status = match &agent.launcher {
            Some(found) if bound.matches(found) => return AgentStatus::Approved,
            Some(_) => AgentStatus::WrongLauncher,
            None => AgentStatus::UnknownLauncher,
        };
        // The service thread logs the refusal; it outlives the channel but while quitting.
        let _ = self.notes.send(Note::WrongLauncher(agent.clone()));
        status
    }

    fn ask_to_pair(&self, agent: &Agent) -> Option<oneshot::Receiver<bool>> {
        if !self.pairing.load(Ordering::SeqCst) {
            return None;
        }
        let (answer, asked) = oneshot::channel();
        self.notes
            .send(Note::Ask {
                agent: agent.clone(),
                answer,
            })
            .ok()?;
        Some(asked)
    }

    async fn call(&self, agent: &Agent, call: Call) -> Reply {
        let (reply, replied) = oneshot::channel();
        let note = Note::Call {
            agent: agent.clone(),
            call,
            reply,
        };
        if self.notes.send(note).is_err() {
            return Reply::Failed(String::from("JControl is quitting"));
        }
        replied
            .await
            .unwrap_or_else(|_| Reply::Failed(String::from("JControl is quitting")))
    }
}

/// Starts agent control on this OS: the service thread, the local channel and the sending
/// task, with every update for the window going to `updates`. `None`, saying why, when the
/// audit log or the channel can't be set up; the rest of JControl runs either way. Must be
/// called inside a tokio runtime.
pub(crate) fn start_os(peers: &Peers, updates: Updates) -> Option<AgentWire> {
    let audit = match AuditLog::for_user() {
        Ok(audit) => audit,
        Err(e) => {
            eprintln!("jcontrol: agent control is off: {e}");
            return None;
        }
    };
    let listener = match jc_mcp::channel::Endpoint::for_this_user()
        .map_err(|e| e.to_string())
        .and_then(|endpoint| jc_mcp::channel::Listener::bind(&endpoint).map_err(|e| e.to_string()))
    {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("jcontrol: agent control is off: {e}");
            return None;
        }
    };
    let connections_log = connections_log(audit.path());
    let backend = crate::platform::agents().unwrap_or_else(|e| {
        eprintln!("jcontrol: agents can't act on this PC: {e}");
        let refused = Unsupported(e);
        crate::platform::AgentBackend::new(refused.clone(), refused.clone(), refused, None)
    });
    let store: Arc<dyn WireStore> = peers.store().clone();
    let started = match start(
        peers.fingerprint(),
        store,
        audit,
        (backend.inject, backend.screen, backend.displays),
        backend.idle,
        updates,
        {
            let peers = peers.clone();
            Box::new(move |on| peers.set_agent_pairing(on))
        },
    ) {
        Ok(started) => started,
        Err(e) => {
            eprintln!("jcontrol: agent control is off: {e}");
            return None;
        }
    };
    let Started {
        mut wire,
        sends,
        host,
    } = started;
    let links = peers.take_agent_links(AgentLinkHello::ours(
        env!("CARGO_PKG_VERSION"),
        &peers.store().name(),
    ));
    wire.tasks.push(tokio::spawn(serve_links(
        links,
        Arc::clone(&host),
        connections_log.clone(),
    )));
    // The capture's relay reports the user's input here from now on.
    let _ = TAP.set((Arc::clone(&wire.tap), wire.notes.clone()));
    wire.tasks
        .push(tokio::spawn(send_loop(peers.clone(), sends)));
    wire.tasks.push(tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok(stream) => {
                    let host = Arc::clone(&host);
                    let log = connections_log.clone();
                    let peer = launcher::peer_pid(&stream);
                    tokio::spawn(async move {
                        let launcher = find_launcher(peer, &log).await;
                        if let Err(e) = serve(stream, launcher, &*host).await {
                            note_connection(&log, &format!("an agent's connection ended: {e}"));
                        }
                    });
                }
                Err(e) => {
                    eprintln!("jcontrol: couldn't take an agent's connection: {e}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }));
    Some(wire)
}

/// Serves each network agent's link the accept loop hands on (ADR-0024), each on a task of
/// its own, and logs each one refused for its protocol version.
async fn serve_links(
    mut links: mpsc::UnboundedReceiver<AgentIncoming>,
    host: Arc<Host>,
    log: std::path::PathBuf,
) {
    while let Some(incoming) = links.recv().await {
        let link = match incoming {
            AgentIncoming::Link(link) => link,
            AgentIncoming::Refused {
                machine,
                address,
                mismatch,
            } => {
                note_connection(&log, &format!("a network agent was refused: {mismatch}"));
                let _ = host.notes.send(Note::LinkRefused {
                    machine,
                    name: machine_name(&mismatch.theirs.name),
                    address: address.ip().to_string(),
                });
                continue;
            }
        };
        let tag_secret = match jc_core::pairing::agent_tag_secret_of(&link) {
            Ok(secret) => secret,
            Err(e) => {
                note_connection(&log, &format!("a network agent's link failed: {e}"));
                continue;
            }
        };
        let machine = AgentMachine {
            fingerprint: link.peer(),
            name: machine_name(&link.hello().name),
            address: link.remote_address().ip().to_string(),
            tag_secret,
        };
        let (stream, handle) = link.into_parts();
        host.links
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(handle.clone());
        let host = Arc::clone(&host);
        let log = log.clone();
        tokio::spawn(async move {
            if let Err(e) = serve_link(stream, &handle, machine, &*host).await {
                note_connection(&log, &format!("a network agent's connection ended: {e}"));
            }
            host.links
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .retain(|open| !open.same(&handle));
        });
    }
}

/// How long a network agent's link stays open after its serve ends, for the agent to take
/// the last frame: the status that turns it away, which it reads within a round trip.
const LINK_GRACE: Duration = Duration::from_secs(2);

/// Serves one network agent's link, then closes it. The last frame, such as the status that
/// turns the agent away (Removed, `PairingOff`, `NetworkOff`…), is delivered first: closing
/// the connection at once throws away stream data the agent hasn't acknowledged, and the
/// agent would read a broken link instead of why. The network switch turning off, or the
/// user removing the agent, still closes the link at once through its handle.
async fn serve_link<H: AgentHost>(
    mut stream: AgentStream,
    handle: &AgentLinkHandle,
    machine: AgentMachine,
    host: &H,
) -> Result<(), jc_mcp::channel::ChannelError> {
    let served = serve_network(&mut stream, machine, host).await;
    let _ = tokio::time::timeout(LINK_GRACE, stream.finish()).await;
    handle.close();
    served
}

/// A network agent's machine name as its hello gave it, made safe to show and log: control
/// characters dropped, trimmed, and something in its place when nothing is left.
fn machine_name(raw: &str) -> String {
    let name: String = raw.chars().filter(|c| !c.is_control()).collect();
    let name = name.trim();
    if name.is_empty() {
        String::from("an unnamed machine")
    } else {
        name.to_owned()
    }
}

/// The program that started the `jcontrol mcp` whose process id is `peer`, or `None`, noting
/// why in `log`, when it can't be found: then the agent is refused, never trusted.
async fn find_launcher(
    peer: std::io::Result<u32>,
    log: &std::path::Path,
) -> Option<launcher::AgentLauncher> {
    let found = match peer {
        // Reading the process table, and on Windows checking a signature, blocks.
        Ok(pid) => tokio::task::spawn_blocking(move || launcher::find(pid))
            .await
            .unwrap_or(Err(launcher::LauncherError::Unsupported)),
        Err(e) => Err(launcher::LauncherError::Peer(e)),
    };
    found
        .inspect_err(|e| note_connection(log, &format!("an agent was refused: {e}")))
        .ok()
}

/// The file, beside the agent log, where JControl notes each agent connection it refused or
/// lost, and why. On Windows the window has no console, so stderr is lost: without this file
/// an agent refused before it could ask to pair left no trace on this PC.
const CONNECTIONS_LOG: &str = "agent-connections.log";

/// The size [`CONNECTIONS_LOG`] is started over at.
const MAX_CONNECTIONS_LOG: u64 = 256 * 1024;

/// Where [`CONNECTIONS_LOG`] is, beside the agent log at `audit`.
fn connections_log(audit: &std::path::Path) -> std::path::PathBuf {
    audit
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join(CONNECTIONS_LOG)
}

/// Notes `what` on stderr and, with the time, in the connections log at `log`, starting it
/// over once it reaches [`MAX_CONNECTIONS_LOG`].
fn note_connection(log: &std::path::Path, what: &str) {
    use std::io::Write as _;
    eprintln!("jcontrol: {what}");
    let full = std::fs::metadata(log).is_ok_and(|m| m.len() >= MAX_CONNECTIONS_LOG);
    let line = format!("{} {what}\n", jiff::Timestamp::now());
    let written = log
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| {
            std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(!full)
                .truncate(full)
                .open(log)
        })
        .and_then(|mut file| file.write_all(line.as_bytes()));
    if let Err(e) = written {
        eprintln!("jcontrol: the agent connections log wasn't written: {e}");
    }
}

/// Sends each peer message, in the order the service gave them.
async fn send_loop(peers: Peers, mut sends: mpsc::UnboundedReceiver<(Fingerprint, Message)>) {
    while let Some((to, message)) = sends.recv().await {
        if let Some(connection) = peers.connection(&to) {
            // A failed send is a session ending; its Disconnected event follows.
            let _ = connection.send(&message).await;
        }
    }
}

/// The started wiring, before it is joined to the sessions and the channel.
struct Started {
    wire: AgentWire,
    sends: mpsc::UnboundedReceiver<(Fingerprint, Message)>,
    host: Arc<Host>,
}

/// Starts the service thread for the PC `me` on `platform` (injector, screen capture,
/// monitors), with its settings in `store` and its log in `audit`, and the idle watcher when
/// the desktop's `idle` time is how the user's own input is seen.
fn start<I, S, D>(
    me: Fingerprint,
    store: Arc<dyn WireStore>,
    audit: AuditLog,
    platform: (I, S, D),
    idle: Option<Box<dyn IdleClock>>,
    updates: Updates,
    net_pairing: NetPairing,
) -> std::io::Result<Started>
where
    I: InputInject + 'static,
    S: ScreenCapture + 'static,
    D: Displays + 'static,
{
    let (inject, screen, displays) = platform;
    let (notes, received) = std_mpsc::channel();
    let (sends, sent) = mpsc::unbounded_channel();
    let pairing = Arc::new(AtomicBool::new(false));
    let links = Links::default();
    let tap = Arc::new(Tap::default());
    let echoes = Echoes::default();
    let acted = LastAct::default();
    let control = ControlSince::default();
    let clock: Option<SharedClock> = idle.map(|clock| Arc::new(std::sync::Mutex::new(clock)));
    let inject = Recorded {
        inner: inject,
        echoes: Arc::clone(&echoes),
        acted: Arc::clone(&acted),
        gaps: clock.as_ref().map(|clock| Gaps {
            clock: Arc::clone(clock),
            tap: Arc::clone(&tap),
            notes: notes.clone(),
        }),
    };
    let service_store: Arc<dyn AgentStore> = store.clone();
    let mut agents = Agents {
        me,
        service: AgentService::new(me, service_store, audit.clone(), inject, screen),
        store: Arc::clone(&store),
        audit,
        displays,
        monitors: Monitors(Vec::new()),
        sends,
        updates,
        pairing: Arc::clone(&pairing),
        pairing_until: None,
        prompts: BTreeMap::new(),
        next_prompt: 0,
        tickets: HashMap::new(),
        next_ticket: 0,
        tap: Arc::clone(&tap),
        echoes,
        control: Arc::clone(&control),
        log_dirty: false,
        log_sent: None,
        pruned: None,
        files: None,
        sending: HashMap::new(),
        net_pairing,
        links: Arc::clone(&links),
    };
    std::thread::Builder::new()
        .name(String::from("jcontrol-agents"))
        .spawn(move || agents.run(&received))?;
    if let Some(clock) = clock {
        let watch = IdleWatch {
            clock,
            control,
            acted,
            tap: Arc::clone(&tap),
            notes: notes.clone(),
        };
        std::thread::Builder::new()
            .name(String::from("jcontrol-agent-idle"))
            .spawn(move || watch.run())?;
    }
    let host = Arc::new(Host {
        me,
        store,
        notes: notes.clone(),
        pairing,
        links,
    });
    Ok(Started {
        wire: AgentWire {
            notes,
            tap,
            tasks: Vec::new(),
        },
        sends: sent,
        host,
    })
}

/// The service thread's state.
struct Agents<I: InputInject, S: ScreenCapture, D> {
    me: Fingerprint,
    service: AgentService<Recorded<I>, S>,
    store: Arc<dyn WireStore>,
    audit: AuditLog,
    displays: D,
    /// This PC's monitors, as last read.
    monitors: Monitors,
    sends: mpsc::UnboundedSender<(Fingerprint, Message)>,
    updates: Updates,
    /// Whether Agent pairing is on, for the channel's host.
    pairing: Arc<AtomicBool>,
    /// When Agent pairing turns off by itself.
    pairing_until: Option<Instant>,
    /// Agents asking to pair, by prompt number.
    prompts: BTreeMap<u64, (Agent, oneshot::Sender<bool>)>,
    next_prompt: u64,
    /// Tool calls under way: where each reply goes, and the PC it named.
    tickets: HashMap<Ticket, (oneshot::Sender<Reply>, String)>,
    next_ticket: u64,
    tap: Arc<Tap>,
    /// Where the agent's own moves put the pointer, for telling their echoes from the user.
    echoes: Echoes,
    /// When the agent in control took it, for the idle watcher.
    control: ControlSince,
    /// Entries were written since the page's log was last read.
    log_dirty: bool,
    log_sent: Option<Instant>,
    pruned: Option<Instant>,
    /// Where `send_file` hands its files, once the transfer wiring runs.
    files: Option<AgentFiles>,
    /// `send_file` calls waiting on their target's answer: the file, its length and target.
    sending: HashMap<Ticket, (std::path::PathBuf, u64, Fingerprint)>,
    /// Lets unknown machines connect to ask to pair, and names this PC in the advert.
    net_pairing: NetPairing,
    /// The open network agents' links.
    links: Links,
}

/// Turns network agent pairing on or off on the sessions ([`Peers::set_agent_pairing`]).
type NetPairing = Box<dyn Fn(bool) + Send>;

impl<I: InputInject, S: ScreenCapture, D: Displays> Agents<I, S, D> {
    fn run(&mut self, notes: &std_mpsc::Receiver<Note>) {
        self.hello();
        let mut next_tick = Instant::now() + TICK;
        loop {
            let wait = next_tick.saturating_duration_since(Instant::now());
            match notes.recv_timeout(wait) {
                Ok(Note::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(note) => self.note(note, Instant::now()),
                Err(RecvTimeoutError::Timeout) => {}
            }
            let now = Instant::now();
            if now >= next_tick {
                self.tick(now);
                next_tick = now + TICK;
            }
        }
        // Quitting ends an agent's control, letting go of what it holds (R-INPUT-001).
        let mut out = Vec::new();
        self.service.stop(Instant::now(), &mut out);
        self.dispatch(out);
    }

    /// Everything the page needs at start.
    fn hello(&mut self) {
        self.refresh_monitors();
        self.send_switches();
        self.send_agents();
        self.show(McpUpdate::AgentPairing(None));
        self.send_log();
    }

    fn show(&self, update: McpUpdate) {
        self.send(ShellUpdate::Mcp(Box::new(update)));
    }

    fn send(&self, update: ShellUpdate) {
        // A window that closed doesn't need telling.
        let _ = self.updates.send(update);
    }

    fn note(&mut self, note: Note, now: Instant) {
        let mut out = Vec::new();
        match note {
            Note::Call { agent, call, reply } => self.call(&agent, call, reply, now, &mut out),
            Note::Ask { agent, answer } => self.ask(agent, answer),
            Note::WrongLauncher(agent) => self.refused(&agent, AuditOutcome::WrongLauncher),
            Note::WrongMachine(agent) => self.refused(&agent, AuditOutcome::WrongMachine),
            Note::Seen(agent) => {
                if let Some(machine) = &agent.machine {
                    self.service
                        .network_agent_seen(agent.fingerprint, &machine.address, &mut out);
                }
            }
            Note::LinkRefused {
                machine,
                name,
                address,
            } => self.log_connect(
                machine,
                String::new(),
                Some(AuditMachine { name, address }),
                AuditOutcome::WrongVersion,
            ),
            Note::Action(action) => self.action(action, now, &mut out),
            Note::Stop => self.service.stop(now, &mut out),
            Note::Connected(peer) => self.service.connected(peer, &mut out),
            Note::Disconnected(peer) => self.service.disconnected(peer, &mut out),
            Note::Received(from, message) => {
                let request = matches!(message, AgentMessage::Request(_));
                if request {
                    self.refresh_monitors();
                }
                self.service.received(from, message, now, &mut out);
                if request {
                    self.log_dirty = true;
                }
            }
            Note::PairingsChanged => self.send_agents(),
            Note::User => {
                self.tap.take();
                self.service.user_input(now, &mut out);
            }
            Note::Pointer(at) => {
                if !take_echo(&self.echoes, at, now) {
                    self.service.user_input(now, &mut out);
                }
            }
            Note::Clipboard(clipboard) => self.service.set_clipboard(clipboard),
            Note::Files(files) => self.files = Some(files),
            // The loop ends on it before it gets here.
            Note::Quit => {}
        }
        self.dispatch(out);
    }

    fn call(
        &mut self,
        agent: &Agent,
        call: Call,
        reply: oneshot::Sender<Reply>,
        now: Instant,
        out: &mut Vec<Output>,
    ) {
        self.log_dirty = true;
        match call {
            Call::ListPcs => {
                let answer = match self.service.list_pcs(agent.fingerprint, out) {
                    Ok(pcs) => Reply::Pcs(self.pc_infos(&pcs)),
                    Err(why) => Reply::Refused {
                        pc: self.store.name(),
                        why,
                    },
                };
                let _ = reply.send(answer);
            }
            Call::SendFile { pc, path } => self.send_file(agent, &pc, path, reply, now, out),
            Call::SetClipboardImage { pc, png } => {
                let (target, name) = match self.resolve(&pc) {
                    Ok(found) => found,
                    Err(why) => {
                        let _ = reply.send(Reply::Failed(why));
                        return;
                    }
                };
                let ticket = self.ticket(reply, name);
                self.service
                    .request_image(ticket, agent.fingerprint, target, png, now, out);
            }
            Call::Act { pc, action } => {
                let (target, name) = match self.resolve(&pc) {
                    Ok(found) => found,
                    Err(why) => {
                        let _ = reply.send(Reply::Failed(why));
                        return;
                    }
                };
                let here = target == self.me;
                if here {
                    self.refresh_monitors();
                }
                let ticket = self.ticket(reply, name);
                self.service
                    .request(ticket, agent.fingerprint, target, action, now, out);
            }
        }
    }

    /// A new ticket for a call whose reply goes to `reply`, naming the PC `name`.
    fn ticket(&mut self, reply: oneshot::Sender<Reply>, name: String) -> Ticket {
        let ticket = Ticket(self.next_ticket);
        self.next_ticket = self.next_ticket.wrapping_add(1);
        self.tickets.insert(ticket, (reply, name));
        ticket
    }

    /// `send_file`: reads the file's length here, then asks the target to take it. Its
    /// answer comes back through [`Agents::dispatch`], which sends the file on acceptance.
    fn send_file(
        &mut self,
        agent: &Agent,
        pc: &str,
        path: String,
        reply: oneshot::Sender<Reply>,
        now: Instant,
        out: &mut Vec<Output>,
    ) {
        let fail = |reply: oneshot::Sender<Reply>, why: String| {
            let _ = reply.send(Reply::Failed(why));
        };
        let (target, name) = match self.resolve(pc) {
            Ok(found) => found,
            Err(why) => return fail(reply, why),
        };
        if self.files.is_none() {
            return fail(
                reply,
                String::from("file transfers aren't running on this PC"),
            );
        }
        let path = std::path::PathBuf::from(path);
        if !path.is_absolute() {
            return fail(reply, String::from("give the file's full path on this PC"));
        }
        let len = match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => meta.len(),
            Ok(_) => return fail(reply, String::from("only a file can be sent, not a folder")),
            Err(e) => return fail(reply, format!("that file can't be read: {e}")),
        };
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ticket = self.ticket(reply, name);
        self.sending.insert(ticket, (path, len, target));
        let action = jc_core::msg::AgentAction::SendFile {
            name: file_name,
            len,
        };
        self.service
            .request(ticket, agent.fingerprint, target, action, now, out);
    }

    /// The target took a `send_file`'s file: send it, and answer the agent once it arrived.
    fn file_accepted(&mut self, ticket: Ticket, folder: String) {
        let Some((reply, pc)) = self.tickets.remove(&ticket) else {
            return;
        };
        let Some((path, bytes, target)) = self.sending.remove(&ticket) else {
            let _ = reply.send(Reply::Failed(String::from(
                "no file was waiting to be sent",
            )));
            return;
        };
        let Some(files) = &self.files else {
            let _ = reply.send(Reply::Failed(String::from(
                "file transfers aren't running on this PC",
            )));
            return;
        };
        let to = (target != self.me).then_some(target);
        let arrived = files.send(to, path);
        // The answer waits for the file, which may take minutes; this thread doesn't.
        let waited = std::thread::Builder::new()
            .name(String::from("jcontrol-agent-file"))
            .spawn(move || {
                let answer = match arrived.blocking_recv() {
                    Ok(Ok(Some(landed))) => Reply::FileSent(FileSent {
                        pc,
                        bytes,
                        landed: landed.display().to_string(),
                        exact: true,
                    }),
                    Ok(Ok(None)) => Reply::FileSent(FileSent {
                        pc,
                        bytes,
                        landed: folder,
                        exact: false,
                    }),
                    Ok(Err(why)) => Reply::Failed(format!("the file wasn't sent: {why}")),
                    Err(_) => Reply::Failed(String::from("JControl is quitting")),
                };
                // `jcontrol mcp` may have gone; then nobody waits.
                let _ = reply.send(answer);
            });
        if let Err(e) = waited {
            eprintln!("jcontrol: couldn't wait for an agent's file: {e}");
        }
    }

    /// `list_pcs`: the service's list, which holds this PC and the connected paired PCs,
    /// then the paired PCs that aren't connected.
    fn pc_infos(&self, pcs: &[AgentPc]) -> Vec<PcInfo> {
        let mut infos: Vec<PcInfo> = pcs
            .iter()
            .map(|pc| PcInfo {
                id: pc.pc.short().to_string(),
                name: pc.name.clone(),
                this_pc: pc.this_pc,
                online: true,
            })
            .collect();
        for (pc, name) in self.store.paired_pcs() {
            if !pcs.iter().any(|p| p.pc == pc) {
                infos.push(PcInfo {
                    id: pc.short().to_string(),
                    name,
                    this_pc: false,
                    online: false,
                });
            }
        }
        infos
    }

    /// The PC a tool call names, among this PC and the paired PCs.
    fn resolve(&self, wanted: &str) -> Result<(Fingerprint, String), String> {
        let mut pcs = vec![(self.me, self.store.name())];
        pcs.extend(self.store.paired_pcs());
        find_pc(&pcs, wanted)
    }

    fn ask(&mut self, agent: Agent, answer: oneshot::Sender<bool>) {
        if self.pairing_until.is_none() {
            // Agent pairing turned off while the ask was on its way.
            let _ = answer.send(false);
            return;
        }
        let n = self.next_prompt;
        self.next_prompt += 1;
        let prompt = match &agent.machine {
            Some(machine) => AgentPrompt {
                prompt: n,
                id: agent.fingerprint,
                name: agent.name.clone(),
                host: machine.name.clone(),
                host_id: machine.fingerprint,
                host_colour: Color32::TRANSPARENT,
                fingerprint: shown(&agent.fingerprint),
                launcher: None,
                address: Some(machine.address.clone()),
            },
            None => AgentPrompt {
                prompt: n,
                id: agent.fingerprint,
                name: agent.name.clone(),
                host: self.store.name(),
                host_id: self.me,
                host_colour: Color32::TRANSPARENT,
                fingerprint: shown(&agent.fingerprint),
                launcher: agent.launcher.as_ref().map(ToString::to_string),
                address: None,
            },
        };
        self.prompts.insert(n, (agent, answer));
        self.show(McpUpdate::Prompt(prompt));
    }

    fn action(&mut self, action: McpAction, now: Instant, out: &mut Vec<Output>) {
        match action {
            McpAction::SetSwitches(switches) => {
                if let Err(e) = self.store.set_switches(to_core(switches)) {
                    eprintln!("jcontrol: the agent switches weren't saved: {e}");
                }
                let saved = self.store.agent_settings().switches;
                if !(saved.allow && saved.network) {
                    // Network agents are refused from now on, mid-call included.
                    close_links(&self.links);
                }
                (self.net_pairing)(self.pairing_until.is_some() && saved.allow && saved.network);
                self.send_switches();
            }
            McpAction::SetAgentPairing(on) => self.set_pairing(on, now),
            McpAction::Remove(agent) => {
                let network = self
                    .store
                    .agent_settings()
                    .paired_agent(&agent)
                    .is_some_and(|a| a.machine.is_some());
                self.service.remove(agent, out);
                if network {
                    close_links(&self.links);
                }
            }
            McpAction::Answer { prompt, approve } => {
                let Some((agent, answer)) = self.prompts.remove(&prompt) else {
                    return;
                };
                if !approve {
                    let _ = answer.send(false);
                    return;
                }
                let approved = match (&agent.machine, &agent.launcher) {
                    (Some(machine), _) => self.approve_network(&agent, machine, out),
                    (None, Some(launcher)) => self
                        .service
                        .approve_here(agent.fingerprint, &agent.name, launcher.clone(), out)
                        .map_err(|e| e.to_string()),
                    // The channel never asks for a local agent whose launcher is unknown.
                    (None, None) => Err(String::from("its launcher is unknown")),
                };
                match approved {
                    Ok(()) => {
                        let _ = answer.send(true);
                        // One approval ends Agent pairing, as the page shows.
                        self.set_pairing(false, now);
                    }
                    Err(e) => {
                        eprintln!("jcontrol: \"{}\" wasn't paired: {e}", agent.name);
                        let _ = answer.send(false);
                    }
                }
            }
            McpAction::OpenLogFolder => {
                if let Some(folder) = self.audit.path().parent() {
                    open_folder(folder);
                }
            }
        }
    }

    /// Approves a network agent (ADR-0024): pins its key to `machine` and keeps the tag
    /// secret its link exported, so this PC's advertisement carries a tag it recognises.
    fn approve_network(
        &mut self,
        agent: &Agent,
        machine: &AgentMachine,
        out: &mut Vec<Output>,
    ) -> Result<(), String> {
        self.store
            .set_agent_machine_secret(&machine.fingerprint, &machine.tag_secret)
            .map_err(|e| e.to_string())?;
        self.service
            .approve_network(
                agent.fingerprint,
                &agent.name,
                PairedMachine {
                    fingerprint: machine.fingerprint,
                    name: machine.name.clone(),
                    address: machine.address.clone(),
                },
                out,
            )
            .map_err(|e| e.to_string())
    }

    /// Logs a paired agent's connection refused with `outcome`, under its paired name.
    fn refused(&mut self, agent: &Agent, outcome: AuditOutcome) {
        let settings = self.store.agent_settings();
        let name = settings
            .paired_agent(&agent.fingerprint)
            .map_or_else(|| agent.name.clone(), |a| a.name.clone());
        let machine = agent.machine.as_ref().map(|m| AuditMachine {
            name: m.name.clone(),
            address: m.address.clone(),
        });
        self.log_connect(agent.fingerprint, name, machine, outcome);
    }

    /// Logs a refused connection from `agent`, named `name`.
    fn log_connect(
        &mut self,
        agent: Fingerprint,
        name: String,
        machine: Option<AuditMachine>,
        outcome: AuditOutcome,
    ) {
        let entry = AuditEntry {
            time: SystemTime::now(),
            agent,
            agent_name: name,
            source_pc: self.me,
            action: AuditAction::Connect,
            target: jc_core::audit::AuditTarget {
                pc: self.me,
                monitor: None,
            },
            outcome,
            machine,
        };
        if let Err(e) = self.audit.append(&entry) {
            eprintln!("jcontrol: the agent log wasn't written: {e}");
        }
        self.log_dirty = true;
    }

    /// Turns Agent pairing on for [`AGENT_PAIRING_FOR`], or off, declining every open ask.
    fn set_pairing(&mut self, on: bool, now: Instant) {
        self.pairing_until = on.then(|| now + AGENT_PAIRING_FOR);
        self.pairing.store(on, Ordering::SeqCst);
        let switches = self.store.agent_settings().switches;
        (self.net_pairing)(on && switches.allow && switches.network);
        if !on {
            for (n, (_, answer)) in std::mem::take(&mut self.prompts) {
                let _ = answer.send(false);
                self.show(McpUpdate::PromptWithdrawn(n));
            }
        }
        self.show(McpUpdate::AgentPairing(on.then_some(AGENT_PAIRING_FOR)));
    }

    fn tick(&mut self, now: Instant) {
        let mut out = Vec::new();
        self.service.tick(now, &mut out);
        self.dispatch(out);
        if self.pairing_until.is_some_and(|until| now >= until) {
            self.set_pairing(false, now);
        }
        if self.log_dirty
            && self
                .log_sent
                .is_none_or(|at| now.saturating_duration_since(at) >= LOG_EVERY)
        {
            self.send_log();
            self.log_sent = Some(now);
        }
        if self
            .pruned
            .is_none_or(|at| now.saturating_duration_since(at) >= PRUNE_EVERY)
        {
            self.pruned = Some(now);
            match self.service.prune_audit(SystemTime::now()) {
                Ok(0) => {}
                Ok(_) => self.send_log(),
                Err(e) => eprintln!("jcontrol: the agent log wasn't pruned: {e}"),
            }
        }
    }

    /// Hands on what the service asked for.
    fn dispatch(&mut self, out: Vec<Output>) {
        for output in out {
            match output {
                Output::Send { to, message } => {
                    // The sending task ends only as JControl quits.
                    let _ = self.sends.send((to, message));
                }
                Output::Completed {
                    ticket,
                    result: AgentResult::FileAccepted { folder },
                } => self.file_accepted(ticket, folder),
                Output::Completed { ticket, result } => {
                    self.sending.remove(&ticket);
                    if let Some((reply, pc)) = self.tickets.remove(&ticket) {
                        // `jcontrol mcp` may have gone; then nobody waits.
                        let _ = reply.send(to_reply(result, pc));
                    }
                }
                Output::ControlStarted { agent, name, .. } => {
                    // A network agent is named with its machine (ADR-0024).
                    let name = match self
                        .store
                        .agent_settings()
                        .paired_agent(&agent)
                        .and_then(|a| a.machine.clone())
                    {
                        Some(machine) => format!("{name} on {}", machine.name),
                        None => name,
                    };
                    stamp(&self.control, Some(Instant::now()));
                    crate::tray::agent::publish(true);
                    self.send(ShellUpdate::AgentControl(Some(Controlling {
                        agent: name,
                        monitors: rects(&self.monitors),
                    })));
                }
                Output::ControlEnded { .. } => {
                    stamp(&self.control, None);
                    crate::tray::agent::publish(false);
                    self.send(ShellUpdate::AgentControl(None));
                    self.send_agents();
                }
                Output::AgentsChanged => self.send_agents(),
                Output::WriteFailed(why) => {
                    eprintln!("jcontrol: the agent settings or log weren't written: {why}");
                }
            }
        }
    }

    /// Reads this PC's monitors, which requests' monitor indexes count in.
    fn refresh_monitors(&mut self) {
        match self.displays.monitors() {
            Ok(monitors) => {
                self.service.set_monitors(monitors.clone());
                self.monitors = monitors;
            }
            Err(e) => eprintln!("jcontrol: this PC's monitors couldn't be read: {e}"),
        }
    }

    fn send_switches(&self) {
        let switches = self.store.agent_settings().switches;
        self.show(McpUpdate::Switches(from_core(switches)));
    }

    /// The paired agents, each with the PC it runs on and when it last acted here.
    fn send_agents(&self) {
        let settings = self.store.agent_settings();
        let entries = self.audit.entries().unwrap_or_else(|e| {
            eprintln!("jcontrol: the agent log couldn't be read: {e}");
            Vec::new()
        });
        let used = last_used(&entries, self.me);
        let now = SystemTime::now();
        let agents = settings
            .paired()
            .iter()
            .map(|a| AgentView {
                id: a.fingerprint,
                name: a.name.clone(),
                // A network agent runs on its machine, not on the PC it paired with.
                host: a
                    .machine
                    .as_ref()
                    .map_or_else(|| self.pc_name(&a.pc, &a.pc_name), |m| m.name.clone()),
                host_id: a.machine.as_ref().map_or(a.pc, |m| m.fingerprint),
                host_colour: Color32::TRANSPARENT,
                fingerprint: shown(&a.fingerprint),
                last_used: used
                    .get(&a.fingerprint)
                    .map(|at| now.duration_since(*at).unwrap_or_default()),
                address: a.machine.as_ref().map(|m| m.address.clone()),
            })
            .collect();
        self.show(McpUpdate::Agents(agents));
    }

    /// The latest entries of the activity log.
    fn send_log(&mut self) {
        self.log_dirty = false;
        let entries = self.audit.latest(LOG_SHOWN).unwrap_or_else(|e| {
            eprintln!("jcontrol: the agent log couldn't be read: {e}");
            Vec::new()
        });
        let lines = entries
            .iter()
            .map(|entry| LogLine {
                time: clock(entry.time),
                agent: match &entry.machine {
                    Some(m) if entry.agent_name.is_empty() => format!("{} ({})", m.name, m.address),
                    Some(m) => format!("{} ({}, {})", entry.agent_name, m.name, m.address),
                    None => entry.agent_name.clone(),
                },
                action: describe(entry, &self.pc_name(&entry.target.pc, "")),
            })
            .collect();
        self.show(McpUpdate::Log(lines));
    }

    /// A PC's name now: this PC's, a paired PC's, `fallback`, or its short id.
    fn pc_name(&self, pc: &Fingerprint, fallback: &str) -> String {
        if *pc == self.me {
            return self.store.name();
        }
        self.store
            .paired_pc_name(pc)
            .or_else(|| (!fallback.is_empty()).then(|| fallback.to_owned()))
            .unwrap_or_else(|| pc.short().to_string())
    }
}

/// The PC `wanted` names among `pcs`: by its id from `list_pcs` (the short fingerprint, in
/// any case, with or without its space), or by its name, in any case.
///
/// # Errors
/// What `jcontrol mcp` tells the agent when no PC, or more than one, has that name.
fn find_pc(pcs: &[(Fingerprint, String)], wanted: &str) -> Result<(Fingerprint, String), String> {
    let wanted = wanted.trim();
    let compact = |text: &str| -> String {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_uppercase()
    };
    let id = compact(wanted);
    if !id.is_empty()
        && let Some(found) = pcs
            .iter()
            .find(|(pc, _)| compact(&pc.short().to_string()) == id)
    {
        return Ok(found.clone());
    }
    let named: Vec<_> = pcs
        .iter()
        .filter(|(_, name)| name.trim().eq_ignore_ascii_case(wanted))
        .collect();
    match named.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(format!(
            "no PC is named \"{wanted}\"; call list_pcs for the PCs' names and ids"
        )),
        _ => Err(format!(
            "more than one PC is named \"{wanted}\"; name it by its id from list_pcs"
        )),
    }
}

/// The service's result as `jcontrol mcp`'s reply, the target being the PC `pc`.
fn to_reply(result: AgentResult, pc: String) -> Reply {
    match result {
        AgentResult::Done => Reply::Done,
        AgentResult::Monitors(monitors) => Reply::Monitors(monitors),
        AgentResult::Windows(windows) => Reply::Windows(windows),
        AgentResult::Screenshot(shot) => Reply::Screenshot(Screenshot {
            png: shot.png,
            width: shot.width,
            height: shot.height,
        }),
        AgentResult::WindowShot { shot, place } => Reply::WindowShot {
            shot: Screenshot {
                png: shot.png,
                width: shot.width,
                height: shot.height,
            },
            place,
        },
        AgentResult::Refused(why) => Reply::Refused { pc, why },
        AgentResult::Failed(why) => Reply::Failed(why),
        // `file_accepted` answers a file; this is never reached.
        AgentResult::FileAccepted { .. } => Reply::Done,
    }
}

/// The page's switches as the settings keep them.
fn to_core(s: Switches) -> AgentSwitches {
    AgentSwitches {
        allow: s.allowed,
        screenshots: s.screenshots,
        mouse: s.mouse,
        keyboard: s.keyboard,
        other_pcs: s.other_pcs,
        clipboard: s.clipboard,
        files: s.files,
        network: s.network,
    }
}

/// The settings' switches as the page shows them.
fn from_core(s: AgentSwitches) -> Switches {
    Switches {
        allowed: s.allow,
        screenshots: s.screenshots,
        mouse: s.mouse,
        keyboard: s.keyboard,
        other_pcs: s.other_pcs,
        clipboard: s.clipboard,
        files: s.files,
        network: s.network,
    }
}

/// Each monitor's left, top, width and height, with its DPI where the OS gives one, for the
/// banner's border, which is placed at each monitor's own scale.
fn rects(monitors: &Monitors) -> Vec<ControlMonitor> {
    monitors
        .0
        .iter()
        .map(|m| {
            let rect = [
                m.origin.x,
                m.origin.y,
                i32::try_from(m.width).unwrap_or(i32::MAX),
                i32::try_from(m.height).unwrap_or(i32::MAX),
            ];
            ControlMonitor {
                rect,
                dpi: monitor_dpi(rect),
            }
        })
        .collect()
}

/// A monitor's DPI from Windows, which scales each monitor on its own.
#[cfg(windows)]
fn monitor_dpi(rect: [i32; 4]) -> Option<u32> {
    jc_platform_windows::monitor_dpi(rect)
}

/// Elsewhere the main window's scale stands in for every monitor's.
#[cfg(not(windows))]
const fn monitor_dpi(_rect: [i32; 4]) -> Option<u32> {
    None
}

/// When each agent last acted on the PC `me`, from the log.
fn last_used(entries: &[AuditEntry], me: Fingerprint) -> HashMap<Fingerprint, SystemTime> {
    let mut used: HashMap<Fingerprint, SystemTime> = HashMap::new();
    for entry in entries {
        if entry.outcome == AuditOutcome::Done && entry.target.pc == me {
            let at = used.entry(entry.agent).or_insert(entry.time);
            if entry.time > *at {
                *at = entry.time;
            }
        }
    }
    used
}

/// "17:52:08": the time in this PC's time zone.
fn clock(at: SystemTime) -> String {
    match jiff::Timestamp::try_from(at) {
        Ok(ts) => ts
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%H:%M:%S")
            .to_string(),
        Err(_) => String::from("--:--:--"),
    }
}

/// What a log entry says the agent did on the PC `pc`: "Screenshot of Main-PC 1", "Click on
/// Office-PC (refused: Mouse)".
fn describe(entry: &AuditEntry, pc: &str) -> String {
    let monitor = entry
        .target
        .monitor
        .map_or_else(String::new, |m| format!(" {}", m.saturating_add(1)));
    let what = match entry.action {
        AuditAction::ListPcs => String::from("Listed PCs"),
        AuditAction::ListMonitors => format!("Listed the monitors of {pc}"),
        AuditAction::ListWindows { count: Some(count) } => {
            format!("Listed {count} windows on {pc}")
        }
        AuditAction::ListWindows { count: None } => format!("Listed the windows of {pc}"),
        AuditAction::ScreenshotWindow { .. } => format!("Screenshot of a window on {pc}"),
        AuditAction::FocusWindow => format!("Brought a window to the front on {pc}"),
        AuditAction::Screenshot { .. } => format!("Screenshot of {pc}{monitor}"),
        AuditAction::MouseMove => format!("Mouse move on {pc}{monitor}"),
        AuditAction::MouseClick => format!("Click on {pc}{monitor}"),
        AuditAction::MouseDrag => format!("Drag on {pc}{monitor}"),
        AuditAction::Scroll => format!("Scroll on {pc}{monitor}"),
        AuditAction::KeyPress => format!("Keys pressed on {pc}"),
        AuditAction::TypeText { chars } => format!("Typed {chars} characters on {pc}"),
        AuditAction::Connect => format!("Connection to {pc}"),
        AuditAction::SetClipboard { chars } => {
            format!("Put {chars} characters on the clipboard of {pc}")
        }
        AuditAction::SendFile { bytes } => format!("Sent a file of {bytes} bytes to {pc}"),
        AuditAction::SetClipboardImage { size } => match size {
            Some(s) => format!(
                "Put a {} by {} image on the clipboard of {pc}",
                s.width, s.height
            ),
            None => format!("Put an image on the clipboard of {pc}"),
        },
    };
    match entry.outcome {
        AuditOutcome::Done => what,
        AuditOutcome::Refused(switch) => format!("{what} (refused: {})", switch.label()),
        AuditOutcome::NotApproved => format!("{what} (refused: not paired)"),
        AuditOutcome::Failed => format!("{what} (failed)"),
        AuditOutcome::WrongLauncher => {
            format!("{what} (refused: not started by the program it was paired from)")
        }
        AuditOutcome::WrongMachine => {
            format!("{what} (refused: not from the machine it was paired from)")
        }
        AuditOutcome::WrongVersion => {
            format!("{what} (refused: another JControl version)")
        }
    }
}

/// Opens `folder` in the file manager, creating it first if the log isn't written yet.
fn open_folder(folder: &std::path::Path) {
    if let Err(e) = std::fs::create_dir_all(folder) {
        eprintln!("jcontrol: the log folder couldn't be made: {e}");
        return;
    }
    let opener = if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    if let Err(e) = std::process::Command::new(opener).arg(folder).spawn() {
        eprintln!("jcontrol: the log folder couldn't be opened: {e}");
    }
}

/// Agents can't act on this desktop: every call says why, and no monitors are listed.
#[derive(Debug, Clone)]
struct Unsupported(PlatformError);

impl InputInject for Unsupported {
    fn move_to(&mut self, _: jc_core::msg::Position) -> Result<(), PlatformError> {
        Err(self.0.clone())
    }

    fn motion(&mut self, _: jc_core::msg::PointerMotion) -> Result<(), PlatformError> {
        Err(self.0.clone())
    }

    fn button(&mut self, _: jc_core::msg::ButtonEvent) -> Result<(), PlatformError> {
        Err(self.0.clone())
    }

    fn wheel(&mut self, _: jc_core::msg::Wheel) -> Result<(), PlatformError> {
        Err(self.0.clone())
    }

    fn key(&mut self, _: jc_core::msg::KeyEvent) -> Result<(), PlatformError> {
        Err(self.0.clone())
    }

    fn set_pointer_shown(&mut self, _: bool) -> Result<(), PlatformError> {
        Ok(())
    }
}

impl ScreenCapture for Unsupported {
    fn capture(
        &mut self,
        _: &jc_core::msg::Monitor,
    ) -> Result<jc_core::platform::Screenshot, PlatformError> {
        Err(self.0.clone())
    }

    fn windows(&mut self) -> Result<Vec<jc_core::platform::DesktopWindow>, PlatformError> {
        Err(self.0.clone())
    }

    fn capture_window(&mut self, _: u64) -> Result<jc_core::platform::WindowShot, PlatformError> {
        Err(self.0.clone())
    }

    fn focus_window(&mut self, _: u64) -> Result<(), PlatformError> {
        Err(self.0.clone())
    }
}

impl Displays for Unsupported {
    fn monitors(&mut self) -> Result<Monitors, PlatformError> {
        Ok(Monitors(Vec::new()))
    }

    fn watch(
        &mut self,
        _: jc_core::platform::Sink<jc_core::platform::DisplaysChanged>,
    ) -> Result<(), PlatformError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    /// A refusal before an agent could ask to pair left no trace on Windows, whose window
    /// has no stderr: it is now noted, with its reason, in a file beside the agent log.
    #[test]
    fn a_refused_connection_is_noted_beside_the_agent_log() {
        let dir = tempfile::tempdir().expect("temp dir");
        let log = connections_log(&dir.path().join("logs").join("agent-log.txt"));
        assert_eq!(log, dir.path().join("logs").join(CONNECTIONS_LOG));
        note_connection(&log, "an agent was refused: it has exited");
        note_connection(&log, "an agent's connection ended: timed out");
        let noted = std::fs::read_to_string(&log).expect("written");
        let lines: Vec<&str> = noted.lines().collect();
        assert_eq!(lines.len(), 2, "{noted}");
        assert!(lines[0].ends_with(" an agent was refused: it has exited"));
        // A full log starts over rather than growing without end.
        std::fs::write(
            &log,
            vec![b'x'; usize::try_from(MAX_CONNECTIONS_LOG).expect("fits")],
        )
        .expect("filled");
        note_connection(&log, "an agent was refused: again");
        let noted = std::fs::read_to_string(&log).expect("written");
        assert_eq!(noted.lines().count(), 1, "{noted}");
    }

    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::sync::Mutex;

    use jc_core::agents::MemoryAgentStore;
    use jc_core::audit::AuditTarget;
    use jc_core::msg::{
        AgentAction, AgentRefusal, AgentReply, Button, Monitor, MonitorPoint, Orientation, Position,
    };
    use jc_core::platform::fake::{FakeDisplays, FakeInject, FakeScreen, Injected};
    use jc_core::settings::{AgentSettings, AgentSwitch, PairedAgent};

    use super::*;
    use crate::ui::shell::link::{ShellLink, pair};

    fn fp(byte: u8) -> Fingerprint {
        Fingerprint([byte; 32])
    }

    /// The settings in memory, with the paired PCs listed.
    struct FakeStore {
        inner: MemoryAgentStore,
        pcs: Vec<(Fingerprint, String)>,
        /// The agent machines' tag secrets kept, in order.
        secrets: Arc<Mutex<Vec<Kept>>>,
    }

    /// An agent machine and the tag secret kept for it.
    type Kept = (Fingerprint, [u8; 32]);

    impl AgentStore for FakeStore {
        fn agent_settings(&self) -> AgentSettings {
            self.inner.agent_settings()
        }

        fn pair_agent(&self, agent: PairedAgent) -> Result<(), StoreError> {
            self.inner.pair_agent(agent)
        }

        fn remove_agent(&self, agent: &Fingerprint) -> Result<Option<PairedAgent>, StoreError> {
            self.inner.remove_agent(agent)
        }

        fn name(&self) -> String {
            self.inner.name()
        }

        fn paired_pc_name(&self, pc: &Fingerprint) -> Option<String> {
            self.inner.paired_pc_name(pc)
        }

        fn landing_folder(&self) -> Option<std::path::PathBuf> {
            self.inner.landing_folder()
        }
    }

    impl WireStore for FakeStore {
        fn set_switches(&self, switches: AgentSwitches) -> Result<(), StoreError> {
            self.inner.set_switches(switches);
            Ok(())
        }

        fn paired_pcs(&self) -> Vec<(Fingerprint, String)> {
            self.pcs.clone()
        }

        fn set_agent_machine_secret(
            &self,
            machine: &Fingerprint,
            secret: &TagSecret,
        ) -> Result<(), StoreError> {
            self.secrets
                .lock()
                .expect("secrets")
                .push((*machine, *secret.as_bytes()));
            Ok(())
        }
    }

    const ME: u8 = 1;
    const OFFICE: u8 = 2;

    /// One PC, "Desk", paired with "Office-PC", with one 1920x1080 monitor.
    struct Pc {
        shell: ShellLink,
        wire: AgentWire,
        host: Arc<Host>,
        sends: mpsc::UnboundedReceiver<(Fingerprint, Message)>,
        inject: FakeInject,
        store: Arc<FakeStore>,
        /// What network agent pairing was turned to, in order.
        net_pairing: Arc<Mutex<Vec<bool>>>,
        _dir: tempfile::TempDir,
    }

    impl Pc {
        /// `paired` agents start approved here.
        fn start(paired: &[&Agent]) -> Self {
            Self::start_watching(paired, None)
        }

        /// As [`Pc::start`], with the user's input seen through `idle`, as on GNOME Wayland.
        fn start_watching(paired: &[&Agent], idle: Option<Box<dyn IdleClock>>) -> Self {
            let mut agents = AgentSettings::default();
            for agent in paired {
                agents.pair(PairedAgent {
                    fingerprint: agent.fingerprint,
                    name: agent.name.clone(),
                    pc: fp(ME),
                    pc_name: String::from("Desk"),
                    launcher: agent.launcher.clone(),
                    machine: agent.machine.as_ref().map(|m| PairedMachine {
                        fingerprint: m.fingerprint,
                        name: m.name.clone(),
                        address: m.address.clone(),
                    }),
                });
            }
            let office = (fp(OFFICE), String::from("Office-PC"));
            let store = Arc::new(FakeStore {
                inner: MemoryAgentStore::new("Desk", &[(office.0, office.1.as_str())], agents),
                pcs: vec![office],
                secrets: Arc::default(),
            });
            let net_pairing = Arc::new(Mutex::new(Vec::new()));
            let dir = tempfile::tempdir().expect("scratch folder");
            store
                .inner
                .set_landing_folder(Some(dir.path().join("Landing")));
            let audit = AuditLog::at(dir.path().join("agent-audit.log"));
            let inject = FakeInject::default();
            let displays = FakeDisplays::default();
            displays.set_monitors(Monitors(vec![Monitor {
                name: String::from("DELL"),
                origin: Position { x: 0, y: 0 },
                width: 1920,
                height: 1080,
                orientation: Orientation::Landscape,
                primary: true,
                scale_percent: 100,
            }]));
            let (shell, core) = pair();
            let keep = Arc::clone(&store);
            let started = start(
                fp(ME),
                store,
                audit,
                (inject.clone(), FakeScreen::default(), displays),
                idle,
                core.updates,
                {
                    let net_pairing = Arc::clone(&net_pairing);
                    Box::new(move |on| net_pairing.lock().expect("net pairing").push(on))
                },
            )
            .expect("started");
            started
                .wire
                .set_files(crate::wire::transfer::AgentFiles::landing_in(
                    jc_transfer::Landing::new(dir.path().join("Landing")),
                ));
            Self {
                shell,
                wire: started.wire,
                host: started.host,
                sends: started.sends,
                inject,
                store: keep,
                net_pairing,
                _dir: dir,
            }
        }

        /// The first MCP page update `wanted` picks, skipping the others.
        fn page<T>(&self, wanted: impl Fn(McpUpdate) -> Option<T>) -> T {
            self.update(|u| match u {
                ShellUpdate::Mcp(update) => wanted(*update),
                _ => None,
            })
        }

        fn update<T>(&self, wanted: impl Fn(ShellUpdate) -> Option<T>) -> T {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                let update = self
                    .shell
                    .updates
                    .recv_timeout(left)
                    .expect("the update came");
                if let Some(found) = wanted(update) {
                    return found;
                }
            }
        }

        fn switches(&self, switches: Switches) {
            self.wire.action(McpAction::SetSwitches(switches));
            self.page(|u| match u {
                McpUpdate::Switches(s) if s == switches => Some(()),
                _ => None,
            });
        }

        fn act(&self, agent: &Agent, pc: &str, action: AgentAction) -> Reply {
            let call = Call::Act {
                pc: pc.to_owned(),
                action,
            };
            futures_lite(self.host.call(agent, call))
        }

        /// The capture reports the pointer at (`x`, `y`), as the relay would.
        fn pointer_at(&self, x: i32, y: i32) {
            self.wire
                .notes
                .send(Note::Pointer(Position { x, y }))
                .expect("the service runs");
        }
    }

    /// Runs a future to its end on a small runtime of its own.
    fn futures_lite<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    fn claude_desktop() -> launcher::AgentLauncher {
        launcher::AgentLauncher {
            name: String::from("Claude.exe"),
            publisher: Some(String::from("Anthropic, PBC")),
            path: None,
        }
    }

    /// An agent started by Claude Desktop.
    fn claude() -> Agent {
        Agent {
            fingerprint: fp(9),
            name: String::from("Claude"),
            launcher: Some(claude_desktop()),
            machine: None,
        }
    }

    fn click() -> AgentAction {
        AgentAction::MouseClick {
            at: MonitorPoint {
                monitor: 0,
                x: 10,
                y: 20,
            },
            button: Button::Left,
            count: 1,
        }
    }

    fn everything() -> Switches {
        Switches {
            allowed: true,
            screenshots: true,
            mouse: true,
            keyboard: true,
            other_pcs: false,
            clipboard: true,
            files: true,
            network: false,
        }
    }

    #[test]
    fn an_agent_pairs_only_while_agent_pairing_is_on_and_then_acts_within_the_switches() {
        let pc = Pc::start(&[]);
        let agent = claude();
        pc.page(|u| matches!(u, McpUpdate::Switches(_)).then_some(()));
        assert_eq!(pc.host.status(&agent), AgentStatus::NotPaired);
        assert!(
            pc.host.ask_to_pair(&agent).is_none(),
            "Agent pairing is off"
        );

        pc.wire.action(McpAction::SetAgentPairing(true));
        pc.page(|u| matches!(u, McpUpdate::AgentPairing(Some(_))).then_some(()));
        let asked = pc.host.ask_to_pair(&agent).expect("Agent pairing is on");
        let prompt = pc.page(|u| match u {
            McpUpdate::Prompt(p) => Some(p),
            _ => None,
        });
        assert_eq!(
            (prompt.id, prompt.name.as_str(), prompt.host.as_str()),
            (agent.fingerprint, "Claude", "Desk")
        );
        assert_eq!(prompt.host_id, fp(ME));
        assert_eq!(
            prompt.launcher.as_deref(),
            Some("Claude.exe, signed by Anthropic, PBC")
        );
        pc.wire.action(McpAction::Answer {
            prompt: prompt.prompt,
            approve: true,
        });
        assert_eq!(futures_lite(asked), Ok(true));
        pc.page(|u| matches!(u, McpUpdate::AgentPairing(None)).then_some(()));
        assert_eq!(pc.host.status(&agent), AgentStatus::Approved);
        assert_eq!(
            pc.host
                .store
                .agent_settings()
                .paired_agent(&agent.fingerprint)
                .and_then(|a| a.launcher.clone()),
            Some(claude_desktop()),
            "approving binds the agent to its launcher"
        );
        assert!(
            pc.host.ask_to_pair(&agent).is_none(),
            "one approval ends it"
        );

        let Reply::Pcs(pcs) = futures_lite(pc.host.call(&agent, Call::ListPcs)) else {
            panic!("expected the PCs");
        };
        assert_eq!(
            pcs.iter()
                .map(|p| (p.name.as_str(), p.this_pc, p.online))
                .collect::<Vec<_>>(),
            [("Desk", true, true), ("Office-PC", false, false)]
        );

        // Every switch is off on install.
        assert_eq!(
            pc.act(&agent, "desk", click()),
            Reply::Refused {
                pc: String::from("Desk"),
                why: AgentRefusal::AgentsOff
            }
        );
        pc.switches(everything());
        assert_eq!(pc.act(&agent, "desk", click()), Reply::Done);
        assert!(
            pc.inject
                .take()
                .iter()
                .any(|i| matches!(i, Injected::Button(_))),
            "the click was played"
        );
        let control = pc.update(|u| match u {
            ShellUpdate::AgentControl(Some(c)) => Some(c),
            _ => None,
        });
        assert_eq!(control.agent, "Claude");
        assert_eq!(
            control.monitors.iter().map(|m| m.rect).collect::<Vec<_>>(),
            [[0, 0, 1920, 1080]]
        );

        // Stop ends control, and agents wait until the user is idle.
        pc.wire.stop_agent();
        pc.update(|u| matches!(u, ShellUpdate::AgentControl(None)).then_some(()));
        assert_eq!(
            pc.act(&agent, "desk", click()),
            Reply::Refused {
                pc: String::from("Desk"),
                why: AgentRefusal::StoppedByUser
            }
        );
    }

    #[test]
    fn the_agents_own_pointer_isnt_the_users_but_a_key_is() {
        let agent = claude();
        let pc = Pc::start(&[&agent]);
        pc.switches(everything());
        assert_eq!(pc.act(&agent, "Desk", click()), Reply::Done);
        // Windows reports where the injected click left the pointer.
        pc.pointer_at(10, 20);
        assert_eq!(pc.act(&agent, "Desk", click()), Reply::Done);
        pc.wire.tap.report(&pc.wire.notes);
        pc.update(|u| matches!(u, ShellUpdate::AgentControl(None)).then_some(()));
        assert_eq!(
            pc.act(&agent, "Desk", click()),
            Reply::Refused {
                pc: String::from("Desk"),
                why: AgentRefusal::StoppedByUser
            }
        );
    }

    #[test]
    fn the_users_move_inside_an_agents_burst_ends_its_control() {
        let agent = claude();
        let pc = Pc::start(&[&agent]);
        pc.switches(everything());
        assert_eq!(pc.act(&agent, "Desk", click()), Reply::Done);
        // The echo of the agent's click, then the user's hand, both straight after it.
        pc.pointer_at(11, 19);
        pc.pointer_at(600, 400);
        pc.update(|u| matches!(u, ShellUpdate::AgentControl(None)).then_some(()));
        assert_eq!(
            pc.act(&agent, "Desk", click()),
            Reply::Refused {
                pc: String::from("Desk"),
                why: AgentRefusal::StoppedByUser
            }
        );
    }

    #[test]
    fn an_echo_is_taken_once_and_only_near_the_agents_move() {
        let echoes = Echoes::default();
        let now = Instant::now();
        echoes
            .lock()
            .expect("unlocked")
            .push_back((Position { x: 10, y: 20 }, now));
        assert!(!take_echo(&echoes, Position { x: 13, y: 20 }, now));
        assert!(take_echo(&echoes, Position { x: 12, y: 18 }, now));
        assert!(!take_echo(&echoes, Position { x: 10, y: 20 }, now));
        echoes
            .lock()
            .expect("unlocked")
            .push_back((Position { x: 10, y: 20 }, now));
        let later = now + ECHO_KEEP + Duration::from_millis(1);
        assert!(!take_echo(&echoes, Position { x: 10, y: 20 }, later));
    }

    /// How late the fake clock may count the agent's own input.
    const FAKE_ECHO: Duration = Duration::from_millis(40);

    /// A desktop idle clock the test sets: the time of the last input it reports.
    #[derive(Clone)]
    struct FakeIdle(Arc<std::sync::Mutex<Instant>>);

    impl FakeIdle {
        fn new() -> Self {
            Self(Arc::new(std::sync::Mutex::new(Instant::now())))
        }

        /// The user touches the PC now.
        fn touch(&self) {
            *self.0.lock().expect("unlocked") = Instant::now();
        }
    }

    impl IdleClock for FakeIdle {
        fn idle(&mut self) -> Result<Duration, PlatformError> {
            let last = *self.0.lock().expect("unlocked");
            Ok(Instant::now().saturating_duration_since(last))
        }

        fn echo(&self) -> Duration {
            FAKE_ECHO
        }
    }

    #[test]
    fn idle_time_counts_as_the_user_only_after_control_and_the_agents_own_input() {
        let echo = Duration::from_millis(300);
        let since = Instant::now();
        let acted = since + Duration::from_millis(50);
        let now = since + Duration::from_secs(2);
        // Nothing since long before control started.
        assert!(!user_acted(
            now,
            Duration::from_secs(10),
            since,
            Some(acted),
            echo
        ));
        // The agent's own input, as the desktop counts it a little late.
        let late = now.saturating_duration_since(acted + echo);
        assert!(!user_acted(now, late, since, Some(acted), echo));
        // Input well after the agent's.
        assert!(user_acted(
            now,
            Duration::from_millis(10),
            since,
            Some(acted),
            echo
        ));
        // Input after control started, before the agent played any.
        assert!(user_acted(
            now,
            Duration::from_millis(10),
            since,
            None,
            echo
        ));
        // An idle time longer than the clock has run reads as nothing.
        assert!(!user_acted(
            since,
            Duration::from_secs(3_153_600_000),
            since,
            None,
            echo
        ));
    }

    #[test]
    fn the_users_input_seen_through_idle_time_ends_an_agents_control() {
        let agent = claude();
        let idle = FakeIdle::new();
        let pc = Pc::start_watching(&[&agent], Some(Box::new(idle.clone())));
        pc.switches(everything());
        assert_eq!(pc.act(&agent, "Desk", click()), Reply::Done);
        // The agent's own click counts as input, and is not the user.
        idle.touch();
        std::thread::sleep(IDLE_EVERY * 3);
        assert_eq!(pc.act(&agent, "Desk", click()), Reply::Done);
        // Now the user moves the mouse, well after the agent's last click.
        std::thread::sleep(FAKE_ECHO + IDLE_EVERY);
        idle.touch();
        std::thread::sleep(IDLE_EVERY * 4);
        assert_eq!(
            pc.act(&agent, "Desk", click()),
            Reply::Refused {
                pc: String::from("Desk"),
                why: AgentRefusal::StoppedByUser
            }
        );
    }

    #[test]
    fn the_user_is_seen_between_the_keys_of_a_long_type_text() {
        let agent = claude();
        let idle = FakeIdle::new();
        let pc = Pc::start_watching(&[&agent], Some(Box::new(idle.clone())));
        pc.switches(everything());
        // The user starts typing a moment into the agent's typing, and keeps on until the
        // agent stops. Idle time only knows the latest input, so a lone press that lands
        // within the echo after the agent's own key is hidden behind it; a typing user's
        // next press is seen. One touch at a fixed moment raced the agent's keys, and lost
        // when a slower runner's sleeps put it inside an echo.
        let user = idle.clone();
        let typing = Arc::new(AtomicBool::new(true));
        let still = Arc::clone(&typing);
        let hand = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            while still.load(Ordering::SeqCst) {
                user.touch();
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let text = "a".repeat(200);
        let reply = pc.act(
            &agent,
            "Desk",
            AgentAction::TypeText {
                text: jc_core::msg::AgentText(text),
            },
        );
        typing.store(false, Ordering::SeqCst);
        hand.join().expect("the hand");
        assert!(
            matches!(&reply, Reply::Failed(why) if why.contains("the user's own input")),
            "{reply:?}"
        );
        // It stopped long before 200 keys, and let go of every key it pressed.
        let played = pc.inject.take();
        let downs = played
            .iter()
            .filter(|i| matches!(i, Injected::Key(k) if k.press == Press::Down))
            .count();
        let ups = played
            .iter()
            .filter(|i| matches!(i, Injected::Key(k) if k.press == Press::Up))
            .count();
        assert!(downs < 50, "{downs} keys typed");
        assert_eq!(downs, ups);
        pc.update(|u| matches!(u, ShellUpdate::AgentControl(None)).then_some(()));
        assert_eq!(
            pc.act(&agent, "Desk", click()),
            Reply::Refused {
                pc: String::from("Desk"),
                why: AgentRefusal::StoppedByUser
            }
        );
    }

    #[test]
    fn a_paired_pcs_user_ends_an_agents_control() {
        let agent = claude();
        let pc = Pc::start(&[&agent]);
        pc.switches(everything());
        assert_eq!(pc.act(&agent, "Desk", click()), Reply::Done);
        pc.wire.event(&Event::Received {
            from: fp(OFFICE),
            message: Message::Input(Input::Key(jc_core::msg::KeyEvent {
                key: jc_core::msg::ScanCode(0x1E),
                press: jc_core::msg::Press::Down,
            })),
        });
        pc.update(|u| matches!(u, ShellUpdate::AgentControl(None)).then_some(()));
    }

    #[test]
    fn a_call_for_a_paired_pc_goes_over_its_session() {
        let agent = claude();
        let mut pc = Pc::start(&[&agent]);
        let office = fp(OFFICE);
        let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 4000);
        pc.wire.event(&Event::Connected {
            peer: office,
            address,
            platform: jc_core::msg::Platform::ours(),
        });
        // The connected peer hears this PC's agents first.
        let (to, message) = pc.sends.blocking_recv().expect("announced");
        assert_eq!(to, office);
        assert!(matches!(message, Message::Agent(AgentMessage::Approved(_))));

        let host = Arc::clone(&pc.host);
        let caller = agent.clone();
        let call = std::thread::spawn(move || {
            futures_lite(host.call(
                &caller,
                Call::Act {
                    pc: String::from("office-pc"),
                    action: AgentAction::ListMonitors,
                },
            ))
        });
        let (to, message) = pc.sends.blocking_recv().expect("relayed");
        assert_eq!(to, office);
        let Message::Agent(AgentMessage::Request(request)) = message else {
            panic!("expected a request, got {message:?}");
        };
        assert_eq!(request.agent, agent.fingerprint);
        let monitors = Monitors(Vec::new());
        pc.wire.event(&Event::Received {
            from: office,
            message: Message::Agent(AgentMessage::Reply(AgentReply::Monitors {
                id: request.id,
                monitors: monitors.clone(),
            })),
        });
        assert_eq!(call.join().expect("answered"), Reply::Monitors(monitors));
    }

    #[test]
    fn removing_an_agent_refuses_its_key_for_good() {
        let agent = claude();
        let pc = Pc::start(&[&agent]);
        pc.page(|u| match u {
            McpUpdate::Agents(list) if list.len() == 1 => Some(()),
            _ => None,
        });
        pc.wire.action(McpAction::Remove(agent.fingerprint));
        pc.page(|u| match u {
            McpUpdate::Agents(list) if list.is_empty() => Some(()),
            _ => None,
        });
        assert_eq!(pc.host.status(&agent), AgentStatus::Removed);
    }

    #[test]
    fn a_paired_agent_started_by_another_program_is_refused_and_logged() {
        let agent = claude();
        let pc = Pc::start(&[&agent]);
        pc.page(|u| matches!(u, McpUpdate::Log(_)).then_some(()));
        // An update in a new folder, signed by the same publisher, is the same launcher.
        assert_eq!(pc.host.status(&claude()), AgentStatus::Approved);
        let script = Agent {
            launcher: Some(launcher::AgentLauncher {
                name: String::from("python.exe"),
                publisher: None,
                path: Some(String::from(r"C:\Users\u\python.exe")),
            }),
            ..claude()
        };
        assert_eq!(pc.host.status(&script), AgentStatus::WrongLauncher);
        let unknown = Agent {
            launcher: None,
            ..claude()
        };
        assert_eq!(pc.host.status(&unknown), AgentStatus::UnknownLauncher);
        let lines = pc.page(|u| match u {
            McpUpdate::Log(lines) if lines.len() == 2 => Some(lines),
            _ => None,
        });
        for line in lines {
            assert_eq!(line.agent, "Claude");
            assert_eq!(
                line.action,
                "Connection to Desk (refused: not started by the program it was paired from)"
            );
        }
    }

    #[test]
    fn an_agent_paired_before_launchers_were_recorded_pairs_again() {
        let agent = claude();
        let old = Agent {
            launcher: None,
            ..claude()
        };
        let pc = Pc::start(&[&old]);
        pc.page(|u| matches!(u, McpUpdate::Switches(_)).then_some(()));
        assert_eq!(pc.host.status(&agent), AgentStatus::NotPaired);
        pc.wire.action(McpAction::SetAgentPairing(true));
        pc.page(|u| matches!(u, McpUpdate::AgentPairing(Some(_))).then_some(()));
        let asked = pc.host.ask_to_pair(&agent).expect("Agent pairing is on");
        let prompt = pc.page(|u| match u {
            McpUpdate::Prompt(p) => Some(p.prompt),
            _ => None,
        });
        pc.wire.action(McpAction::Answer {
            prompt,
            approve: true,
        });
        assert_eq!(futures_lite(asked), Ok(true));
        pc.page(|u| matches!(u, McpUpdate::AgentPairing(None)).then_some(()));
        assert_eq!(pc.host.status(&agent), AgentStatus::Approved);
        assert_eq!(pc.host.store.agent_settings().paired().len(), 1);
    }

    /// JBrain, an agent on the home server "jbrain", which isn't one of the PCs (ADR-0024).
    fn jbrain(address: &str) -> Agent {
        Agent {
            fingerprint: fp(0x44),
            name: String::from("JBrain"),
            launcher: None,
            machine: Some(AgentMachine {
                fingerprint: fp(0x33),
                name: String::from("jbrain"),
                address: address.to_owned(),
                tag_secret: TagSecret::from_bytes([7; 32]),
            }),
        }
    }

    #[test]
    fn a_network_agent_pairs_only_with_its_switch_on_and_is_named_with_its_machine() {
        let pc = Pc::start(&[]);
        let agent = jbrain("192.168.1.40");
        pc.switches(Switches {
            network: false,
            ..everything()
        });
        assert_eq!(pc.host.status(&agent), AgentStatus::NetworkOff);
        pc.wire.action(McpAction::SetAgentPairing(true));
        pc.page(|u| matches!(u, McpUpdate::AgentPairing(Some(_))).then_some(()));
        assert_eq!(
            pc.net_pairing.lock().expect("net pairing").last(),
            Some(&false),
            "unknown machines stay out while the network switch is off"
        );
        pc.switches(Switches {
            network: true,
            ..everything()
        });
        assert_eq!(
            pc.net_pairing.lock().expect("net pairing").last(),
            Some(&true)
        );
        assert_eq!(pc.host.status(&agent), AgentStatus::NotPaired);
        let asked = pc.host.ask_to_pair(&agent).expect("Agent pairing is on");
        let prompt = pc.page(|u| match u {
            McpUpdate::Prompt(p) => Some(p),
            _ => None,
        });
        assert_eq!(
            (
                prompt.name.as_str(),
                prompt.host.as_str(),
                prompt.address.as_deref(),
                prompt.launcher.as_deref()
            ),
            ("JBrain", "jbrain", Some("192.168.1.40"), None)
        );
        assert_eq!(prompt.host_id, fp(0x33));
        pc.wire.action(McpAction::Answer {
            prompt: prompt.prompt,
            approve: true,
        });
        assert_eq!(futures_lite(asked), Ok(true));
        pc.page(|u| matches!(u, McpUpdate::AgentPairing(None)).then_some(()));
        assert_eq!(
            pc.net_pairing.lock().expect("net pairing").last(),
            Some(&false)
        );
        assert_eq!(
            *pc.store.secrets.lock().expect("secrets"),
            [(fp(0x33), [7; 32])],
            "the machine's tag secret is kept, for this PC's advert"
        );
        assert_eq!(pc.host.status(&agent), AgentStatus::Approved);
        let views = pc.page(|u| match u {
            McpUpdate::Agents(views) if !views.is_empty() => Some(views),
            _ => None,
        });
        assert_eq!(
            (views[0].host.as_str(), views[0].address.as_deref()),
            ("jbrain", Some("192.168.1.40"))
        );

        assert_eq!(pc.act(&agent, "desk", click()), Reply::Done);
        let control = pc.update(|u| match u {
            ShellUpdate::AgentControl(Some(c)) => Some(c),
            _ => None,
        });
        assert_eq!(control.agent, "JBrain on jbrain");
        pc.wire.stop_agent();
        pc.update(|u| matches!(u, ShellUpdate::AgentControl(None)).then_some(()));

        // The switch off refuses the next call.
        pc.switches(Switches {
            network: false,
            ..everything()
        });
        assert_eq!(pc.host.status(&agent), AgentStatus::NetworkOff);
    }

    #[test]
    fn a_network_agent_from_another_machine_is_refused_and_logged_with_it() {
        let agent = jbrain("192.168.1.40");
        let pc = Pc::start(&[&agent]);
        pc.switches(Switches {
            network: true,
            ..everything()
        });
        assert_eq!(pc.host.status(&agent), AgentStatus::Approved);
        let elsewhere = Agent {
            machine: Some(AgentMachine {
                fingerprint: fp(0x55),
                name: String::from("laptop"),
                address: String::from("192.168.1.77"),
                tag_secret: TagSecret::from_bytes([8; 32]),
            }),
            ..jbrain("192.168.1.77")
        };
        assert_eq!(pc.host.status(&elsewhere), AgentStatus::WrongMachine);
        let line = pc.page(|u| match u {
            McpUpdate::Log(lines) if !lines.is_empty() => Some(lines[0].clone()),
            _ => None,
        });
        assert_eq!(line.agent, "JBrain (laptop, 192.168.1.77)");
        assert_eq!(
            line.action,
            "Connection to Desk (refused: not from the machine it was paired from)"
        );
    }

    #[test]
    fn agent_pairing_declines_open_asks_when_it_ends() {
        let pc = Pc::start(&[]);
        pc.wire.action(McpAction::SetAgentPairing(true));
        pc.page(|u| matches!(u, McpUpdate::AgentPairing(Some(_))).then_some(()));
        let asked = pc.host.ask_to_pair(&claude()).expect("asked");
        let prompt = pc.page(|u| match u {
            McpUpdate::Prompt(p) => Some(p.prompt),
            _ => None,
        });
        pc.wire.action(McpAction::SetAgentPairing(false));
        pc.page(|u| match u {
            McpUpdate::PromptWithdrawn(n) if n == prompt => Some(()),
            _ => None,
        });
        assert_eq!(futures_lite(asked), Ok(false));
    }

    #[test]
    fn a_pc_is_named_by_its_id_or_its_name() {
        let pcs = [
            (fp(1), String::from("Desk")),
            (fp(2), String::from("Office-PC")),
            (fp(3), String::from("office-pc")),
        ];
        let id = fp(2).short().to_string();
        assert_eq!(find_pc(&pcs, &id).map(|f| f.0), Ok(fp(2)));
        assert_eq!(
            find_pc(&pcs, &id.replace(' ', "").to_lowercase()).map(|f| f.0),
            Ok(fp(2))
        );
        assert_eq!(find_pc(&pcs, " desk ").map(|f| f.0), Ok(fp(1)));
        assert!(find_pc(&pcs, "Office-PC").is_err_and(|e| e.contains("more than one")));
        assert!(find_pc(&pcs, "Den").is_err_and(|e| e.contains("list_pcs")));
    }

    #[test]
    fn log_entries_read_like_the_mockup() {
        let entry = |action, monitor, outcome| AuditEntry {
            time: SystemTime::now(),
            agent: fp(9),
            agent_name: String::from("Claude"),
            source_pc: fp(1),
            action,
            target: AuditTarget { pc: fp(1), monitor },
            outcome,
            machine: None,
        };
        assert_eq!(
            describe(
                &entry(
                    AuditAction::Screenshot { size: None },
                    Some(0),
                    AuditOutcome::Done
                ),
                "Main-PC"
            ),
            "Screenshot of Main-PC 1"
        );
        assert_eq!(
            describe(
                &entry(
                    AuditAction::MouseClick,
                    Some(1),
                    AuditOutcome::Refused(AgentSwitch::Mouse)
                ),
                "Office-PC"
            ),
            "Click on Office-PC 2 (refused: Mouse)"
        );
        assert_eq!(
            describe(
                &entry(
                    AuditAction::TypeText { chars: 12 },
                    None,
                    AuditOutcome::Failed
                ),
                "Desk"
            ),
            "Typed 12 characters on Desk (failed)"
        );
        assert_eq!(
            describe(
                &entry(AuditAction::Connect, None, AuditOutcome::WrongLauncher),
                "Desk"
            ),
            "Connection to Desk (refused: not started by the program it was paired from)"
        );
        let time = clock(SystemTime::now());
        assert_eq!(time.len(), 8, "{time}");
        assert_eq!(time.matches(':').count(), 2, "{time}");
    }

    #[test]
    fn the_settings_save_the_switches() {
        let store = PairingStore::new(
            jc_core::settings::Settings::new(String::from("Desk")),
            Arc::new(jc_core::settings::MemorySecretStore::new()),
            None,
        );
        let switches = AgentSwitches {
            allow: true,
            mouse: true,
            ..AgentSwitches::default()
        };
        WireStore::set_switches(&store, switches).expect("saved");
        assert_eq!(store.agent_settings().switches, switches);
        assert_eq!(
            from_core(switches),
            Switches {
                allowed: true,
                mouse: true,
                ..Switches::default()
            }
        );
        assert_eq!(to_core(from_core(switches)), switches);
    }

    #[test]
    fn a_file_sent_to_this_pc_lands_in_its_landing_folder_and_the_agent_hears_where() {
        let agent = claude();
        let pc = Pc::start(&[&agent]);
        pc.switches(everything());
        let source = pc._dir.path().join("notes.txt");
        std::fs::write(&source, b"hello").expect("writes");
        let call = Call::SendFile {
            pc: String::from("Desk"),
            path: source.display().to_string(),
        };
        let reply = futures_lite(pc.host.call(&agent, call));
        let landed = pc._dir.path().join("Landing").join("notes.txt");
        assert_eq!(
            reply,
            Reply::FileSent(FileSent {
                pc: String::from("Desk"),
                bytes: 5,
                landed: landed.display().to_string(),
                exact: true,
            })
        );
        assert_eq!(std::fs::read(&landed).expect("landed"), b"hello");
    }

    #[test]
    fn send_file_is_refused_by_the_files_switch_and_needs_a_real_file() {
        let agent = claude();
        let pc = Pc::start(&[&agent]);
        pc.switches(Switches {
            files: false,
            ..everything()
        });
        let source = pc._dir.path().join("notes.txt");
        std::fs::write(&source, b"hello").expect("writes");
        let send = |path: String| {
            futures_lite(pc.host.call(
                &agent,
                Call::SendFile {
                    pc: String::from("Desk"),
                    path,
                },
            ))
        };
        assert_eq!(
            send(source.display().to_string()),
            Reply::Refused {
                pc: String::from("Desk"),
                why: AgentRefusal::FilesOff,
            }
        );
        pc.switches(everything());
        assert!(matches!(
            send(pc._dir.path().display().to_string()),
            Reply::Failed(_)
        ));
        assert!(matches!(send(String::from("notes.txt")), Reply::Failed(_)));
        assert!(!pc._dir.path().join("Landing").exists());
    }

    /// A PC turning a network agent away: the status says why, over a real QUIC link.
    mod turned_away {
        use jc_mcp::agent_key::AgentKey;
        use jc_mcp::channel::agent::AgentConnection;
        use jc_mcp::channel::host::{Agent, AgentHost, AgentMachine};
        use jc_mcp::relay::{AgentStatus, Call, Reply};
        use jc_net::identity::Identity;
        use jc_net::transport::{Accepted, AgentEndpoint, Endpoint, PinSet};
        use jc_proto::TagSecret;
        use jc_proto::msg::AgentLinkHello;
        use tokio::sync::oneshot;

        use super::super::serve_link;

        /// A PC that gives every agent one status, and whose Agent pairing is off.
        struct Refusing(AgentStatus);

        impl AgentHost for Refusing {
            fn status(&self, _: &Agent) -> AgentStatus {
                self.0
            }

            fn ask_to_pair(&self, _: &Agent) -> Option<oneshot::Receiver<bool>> {
                None
            }

            async fn call(&self, _: &Agent, _: Call) -> Reply {
                Reply::Done
            }
        }

        /// Links an agent to a PC that answers `status`, serving it as the PC does, and
        /// returns what the agent read.
        async fn status_read(status: AgentStatus, ask_to_pair: bool) -> AgentStatus {
            let pc = Identity::generate().expect("pc");
            let server = Endpoint::bind(
                "127.0.0.1:0".parse().expect("addr"),
                &pc,
                std::sync::Arc::new(PinSet::new()),
            )
            .expect("binds");
            server.set_accepting_agent_pairing(true);
            let machine = Identity::generate().expect("machine");
            let client = AgentEndpoint::client_on("127.0.0.1:0".parse().expect("addr"), &machine)
                .expect("binds");
            let accepting = async {
                let incoming = server.accept().await.expect("incoming");
                let hello = AgentLinkHello::ours(env!("CARGO_PKG_VERSION"), "NEWMUSIC");
                match incoming
                    .handshake_any(Some(&hello))
                    .await
                    .expect("accepted")
                {
                    Accepted::Agent(link) => link,
                    _ => panic!("not an agent link"),
                }
            };
            let ours = AgentLinkHello::ours(env!("CARGO_PKG_VERSION"), "jbrain");
            let connecting =
                client.connect(server.local_addr().expect("addr"), pc.fingerprint(), &ours);
            let (at_pc, at_agent) = tokio::join!(accepting, connecting);
            let at_agent = at_agent.expect("connected");
            let from = AgentMachine {
                fingerprint: at_pc.peer(),
                name: at_pc.hello().name.clone(),
                address: at_pc.remote_address().ip().to_string(),
                tag_secret: TagSecret::from_bytes([0; 32]),
            };
            let (pc_stream, pc_handle) = at_pc.into_parts();
            let (agent_stream, _agent_handle) = at_agent.into_parts();
            let host = Refusing(status);
            let key = AgentKey::generate().expect("key");
            let serving = serve_link(pc_stream, &pc_handle, from, &host);
            let opening = async {
                AgentConnection::open(agent_stream, &key, "JBrain", ask_to_pair)
                    .await
                    .map(|(_, status)| status)
            };
            let (served, read) = tokio::join!(serving, opening);
            served.expect("served");
            read.expect("the agent reads the status, not a broken link")
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_removed_agent_is_told_it_was_removed() {
            assert_eq!(
                status_read(AgentStatus::Removed, true).await,
                AgentStatus::Removed
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn an_agent_asking_while_pairing_is_off_is_told_so() {
            assert_eq!(
                status_read(AgentStatus::NotPaired, true).await,
                AgentStatus::PairingOff
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn an_agent_from_a_machine_whose_switch_is_off_is_told_so() {
            assert_eq!(
                status_read(AgentStatus::NetworkOff, false).await,
                AgentStatus::NetworkOff
            );
        }
    }
}
