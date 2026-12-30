use super::*;
use crate::platform::fake::{FakeInject, FakeScreen, Injected};
use crate::settings::AgentSwitches;
use jc_proto::msg::{AgentText, Orientation, ScanCode, Wheel};

const HOST: Fingerprint = Fingerprint([0xa0; 32]);
const TARGET: Fingerprint = Fingerprint([0xb0; 32]);
const THIRD: Fingerprint = Fingerprint([0xc0; 32]);
const AGENT: Fingerprint = Fingerprint([0x11; 32]);
const STRANGER: Fingerprint = Fingerprint([0x22; 32]);

const ALL_ON: AgentSwitches = AgentSwitches {
    allow: true,
    screenshots: true,
    mouse: true,
    keyboard: true,
    other_pcs: true,
    clipboard: true,
    files: true,
    network: false,
};

fn agent_on(pc: Fingerprint) -> PairedAgent {
    PairedAgent {
        fingerprint: AGENT,
        name: String::from("Claude Desktop"),
        pc,
        pc_name: String::from("pc"),
        launcher: None,
        machine: None,
    }
}

fn launcher() -> AgentLauncher {
    AgentLauncher {
        name: String::from("Claude.exe"),
        publisher: Some(String::from("Anthropic, PBC")),
        path: None,
    }
}

struct Pc {
    service: AgentService<FakeInject, FakeScreen>,
    store: Arc<MemoryAgentStore>,
    inject: FakeInject,
    screen: FakeScreen,
    _dir: tempfile::TempDir,
    audit: AuditLog,
}

/// A PC `me`, paired with `peers`, with `switches` and the agent approved on `agent_host`.
fn pc(
    me: Fingerprint,
    peers: &[Fingerprint],
    switches: AgentSwitches,
    agent_host: Option<Fingerprint>,
) -> Pc {
    let mut agents = AgentSettings::default();
    agents.switches = switches;
    if let Some(host) = agent_host {
        agents.pair(agent_on(host));
    }
    let pcs: Vec<_> = peers.iter().map(|p| (*p, "peer")).collect();
    let store = Arc::new(MemoryAgentStore::new("me", &pcs, agents));
    let dir = tempfile::tempdir().expect("temp dir");
    let audit = AuditLog::at(dir.path().join("audit.log"));
    let inject = FakeInject::default();
    let screen = FakeScreen::default();
    let mut service = AgentService::new(
        me,
        Arc::clone(&store) as Arc<dyn AgentStore>,
        audit.clone(),
        inject.clone(),
        screen.clone(),
    );
    service.set_monitors(monitors());
    Pc {
        service,
        store,
        inject,
        screen,
        _dir: dir,
        audit,
    }
}

fn monitors() -> Monitors {
    Monitors(vec![
        Monitor {
            name: String::from("left"),
            origin: Position { x: -1920, y: 0 },
            width: 1920,
            height: 1080,
            orientation: Orientation::Landscape,
            primary: false,
            scale_percent: 100,
        },
        Monitor {
            name: String::from("main"),
            origin: Position { x: 0, y: 0 },
            width: 2560,
            height: 1440,
            orientation: Orientation::Landscape,
            primary: true,
            scale_percent: 100,
        },
    ])
}

fn point(monitor: u16, x: u32, y: u32) -> MonitorPoint {
    MonitorPoint { monitor, x, y }
}

fn completed(out: &[Output]) -> Vec<AgentResult> {
    out.iter()
        .filter_map(|o| match o {
            Output::Completed { result, .. } => Some(result.clone()),
            _ => None,
        })
        .collect()
}

fn sent(out: &[Output]) -> Vec<(Fingerprint, Agent)> {
    out.iter()
        .filter_map(|o| match o {
            Output::Send {
                to,
                message: Message::Agent(agent),
            } => Some((*to, agent.clone())),
            _ => None,
        })
        .collect()
}

fn local(pc: &mut Pc, action: AgentAction, now: Instant) -> (AgentResult, Vec<Output>) {
    let mut out = Vec::new();
    pc.service
        .request(Ticket(1), AGENT, HOST, action, now, &mut out);
    let result = completed(&out).pop().expect("answered at once");
    (result, out)
}

/// Relays one request from `host` to `target` and back, returning what `jcontrol mcp` gets.
fn relayed(host: &mut Pc, target: &mut Pc, action: AgentAction, now: Instant) -> AgentResult {
    let mut out = Vec::new();
    host.service
        .request(Ticket(7), AGENT, TARGET, action, now, &mut out);
    let mut back = Vec::new();
    for (to, message) in sent(&out) {
        assert_eq!(to, TARGET);
        target.service.received(HOST, message, now, &mut back);
    }
    let mut answer = Vec::new();
    for (to, message) in sent(&back) {
        assert_eq!(to, HOST);
        host.service.received(TARGET, message, now, &mut answer);
    }
    let mut results = completed(&answer);
    assert_eq!(results.len(), 1, "{answer:?}");
    results.remove(0)
}

fn connected_pair(host_switches: AgentSwitches, target_switches: AgentSwitches) -> (Pc, Pc) {
    let mut host = pc(HOST, &[TARGET], host_switches, Some(HOST));
    let mut target = pc(TARGET, &[HOST], target_switches, Some(HOST));
    let mut out = Vec::new();
    host.service.connected(TARGET, &mut out);
    target.service.connected(HOST, &mut out);
    (host, target)
}

#[test]
fn a_local_click_lands_on_the_monitor_it_names() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    let now = Instant::now();
    let (result, out) = local(
        &mut host,
        AgentAction::MouseClick {
            at: point(0, 100, 50),
            button: Button::Left,
            count: 2,
        },
        now,
    );
    assert_eq!(result, AgentResult::Done);
    let at = Position { x: -1820, y: 50 };
    let down = Injected::Button(ButtonEvent {
        button: Button::Left,
        press: Press::Down,
    });
    let up = Injected::Button(ButtonEvent {
        button: Button::Left,
        press: Press::Up,
    });
    assert_eq!(
        host.inject.take(),
        vec![Injected::MoveTo(at), down, up, down, up]
    );
    assert!(out.contains(&Output::ControlStarted {
        agent: AGENT,
        name: String::from("Claude Desktop"),
        from: HOST,
    }));
}

#[test]
fn every_switch_refuses_by_name_and_is_logged() {
    let now = Instant::now();
    let cases = [
        (AgentSwitches::default(), AgentRefusal::AgentsOff),
        (
            AgentSwitches {
                mouse: false,
                ..ALL_ON
            },
            AgentRefusal::MouseOff,
        ),
    ];
    for (switches, expected) in cases {
        let mut host = pc(HOST, &[], switches, Some(HOST));
        let (result, _) = local(
            &mut host,
            AgentAction::MouseMove { to: point(1, 0, 0) },
            now,
        );
        assert_eq!(result, AgentResult::Refused(expected));
        assert!(host.inject.take().is_empty());
        let logged = host.audit.entries().expect("log reads");
        assert_eq!(logged.len(), 1);
        assert!(matches!(logged[0].outcome, AuditOutcome::Refused(_)));
    }
    let mut host = pc(
        HOST,
        &[],
        AgentSwitches {
            keyboard: false,
            ..ALL_ON
        },
        Some(HOST),
    );
    let (result, _) = local(
        &mut host,
        AgentAction::TypeText {
            text: AgentText(String::from("hi")),
        },
        now,
    );
    assert_eq!(result, AgentResult::Refused(AgentRefusal::KeyboardOff));
    let mut host = pc(
        HOST,
        &[],
        AgentSwitches {
            screenshots: false,
            ..ALL_ON
        },
        Some(HOST),
    );
    let (result, _) = local(&mut host, AgentAction::Screenshot { monitor: 0 }, now);
    assert_eq!(result, AgentResult::Refused(AgentRefusal::ScreenshotsOff));
    assert!(host.screen.asked().is_empty());
}

#[test]
fn an_agent_not_approved_here_is_refused_and_logged() {
    let mut host = pc(HOST, &[], ALL_ON, None);
    let mut out = Vec::new();
    host.service.request(
        Ticket(1),
        STRANGER,
        HOST,
        AgentAction::ListMonitors,
        Instant::now(),
        &mut out,
    );
    assert_eq!(
        completed(&out),
        vec![AgentResult::Refused(AgentRefusal::NotApproved)]
    );
    let logged = host.audit.entries().expect("log reads");
    assert_eq!(logged[0].outcome, AuditOutcome::NotApproved);
    assert!(host.service.list_pcs(STRANGER, &mut out).is_err());
}

#[test]
fn a_relayed_screenshot_arrives_whole() {
    let (mut host, mut target) = connected_pair(ALL_ON, ALL_ON);
    let png: Vec<u8> = (0..SCREENSHOT_CHUNK_LEN * 2 + 10)
        .map(|i| u8::try_from(i % 251).expect("small"))
        .collect();
    target.screen.answer(Ok(Screenshot {
        width: 2560,
        height: 1440,
        png: png.clone(),
    }));
    let result = relayed(
        &mut host,
        &mut target,
        AgentAction::Screenshot { monitor: 1 },
        Instant::now(),
    );
    assert_eq!(
        result,
        AgentResult::Screenshot(Screenshot {
            width: 2560,
            height: 1440,
            png,
        })
    );
    assert_eq!(target.screen.asked(), vec![monitors().0[1].clone()]);
    let logged = target.audit.entries().expect("log reads");
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].source_pc, HOST);
    assert_eq!(logged[0].target.pc, TARGET);
    assert_eq!(
        logged[0].action,
        AuditAction::Screenshot {
            size: Some(ImageSize {
                width: 2560,
                height: 1440
            })
        }
    );
}

#[test]
fn the_target_checks_its_own_switches_and_the_agents_host() {
    let other_pcs_off = AgentSwitches {
        other_pcs: false,
        ..ALL_ON
    };
    let (mut host, mut target) = connected_pair(ALL_ON, other_pcs_off);
    let now = Instant::now();
    assert_eq!(
        relayed(&mut host, &mut target, AgentAction::ListMonitors, now),
        AgentResult::Refused(AgentRefusal::OtherPcsOff)
    );
    // The same agent relayed by a PC it wasn't approved on is refused.
    let mut third = pc(TARGET, &[HOST, THIRD], ALL_ON, Some(HOST));
    let mut out = Vec::new();
    third.service.received(
        THIRD,
        Agent::Request(AgentRequest {
            id: 3,
            agent: AGENT,
            action: AgentAction::ListMonitors,
        }),
        now,
        &mut out,
    );
    assert_eq!(
        sent(&out),
        vec![(
            THIRD,
            Agent::Reply(AgentReply::Refused {
                id: 3,
                refusal: AgentRefusal::NotApproved
            })
        )]
    );
}

#[test]
fn the_users_own_input_ends_control_and_releases_what_is_held() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    let now = Instant::now();
    // The agent holds a button when the user moves the mouse.
    let _ = local(
        &mut host,
        AgentAction::MouseMove { to: point(1, 1, 1) },
        now,
    );
    host.inject.take();
    host.service
        .inject
        .button(ButtonEvent {
            button: Button::Left,
            press: Press::Down,
        })
        .expect("fake presses");
    host.inject.take();
    let mut out = Vec::new();
    host.service.user_input(now, &mut out);
    assert_eq!(out, vec![Output::ControlEnded { agent: AGENT }]);
    assert_eq!(
        host.inject.take(),
        vec![Injected::Button(ButtonEvent {
            button: Button::Left,
            press: Press::Up
        })]
    );
    assert_eq!(host.service.controlled_by(), None);
    // Agents stay refused while the user is active, and may act once they are idle.
    let (result, _) = local(
        &mut host,
        AgentAction::MouseMove { to: point(1, 1, 1) },
        now,
    );
    assert_eq!(result, AgentResult::Refused(AgentRefusal::StoppedByUser));
    let later = now + USER_QUIET;
    let (result, _) = local(
        &mut host,
        AgentAction::MouseMove { to: point(1, 1, 1) },
        later,
    );
    assert_eq!(result, AgentResult::Done);
}

#[test]
fn control_ends_after_idle_time() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    let now = Instant::now();
    let _ = local(
        &mut host,
        AgentAction::KeyPress {
            keys: vec![ScanCode(0x1E)],
        },
        now,
    );
    let mut out = Vec::new();
    host.service.tick(now + CONTROL_IDLE / 2, &mut out);
    assert!(out.is_empty());
    host.service.tick(now + CONTROL_IDLE, &mut out);
    assert_eq!(out, vec![Output::ControlEnded { agent: AGENT }]);
}

#[test]
fn a_chord_goes_down_in_order_and_up_in_reverse() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    let ctrl = ScanCode(0x1D);
    let c = ScanCode(0x2E);
    let (result, _) = local(
        &mut host,
        AgentAction::KeyPress {
            keys: vec![ctrl, c],
        },
        Instant::now(),
    );
    assert_eq!(result, AgentResult::Done);
    let key = |key, press| Injected::Key(KeyEvent { key, press });
    assert_eq!(
        host.inject.take(),
        vec![
            key(ctrl, Press::Down),
            key(c, Press::Down),
            key(c, Press::Up),
            key(ctrl, Press::Up)
        ]
    );
}

#[test]
fn typed_text_is_logged_by_length_only() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    let (result, _) = local(
        &mut host,
        AgentAction::TypeText {
            text: AgentText(String::from("Hi!")),
        },
        Instant::now(),
    );
    assert_eq!(result, AgentResult::Done);
    // Shift+H, i, Shift+1: each key down and up.
    assert_eq!(host.inject.take().len(), 4 + 2 + 4);
    let logged = host.audit.entries().expect("log reads");
    assert_eq!(logged[0].action, AuditAction::TypeText { chars: 3 });
    let file = std::fs::read_to_string(host.audit.path()).expect("log file");
    assert!(!file.contains("Hi!"));
}

#[test]
fn limits_and_bad_points_are_refused_before_any_input() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    let now = Instant::now();
    let refused = [
        (
            AgentAction::MouseMove {
                to: point(1, 2560, 0),
            },
            AgentRefusal::NoSuchMonitor,
        ),
        (
            AgentAction::Screenshot { monitor: 2 },
            AgentRefusal::NoSuchMonitor,
        ),
        (
            AgentAction::MouseClick {
                at: point(0, 0, 0),
                button: Button::Left,
                count: 0,
            },
            AgentRefusal::TooLarge,
        ),
        (
            AgentAction::KeyPress {
                keys: vec![ScanCode(0x1E); MAX_CHORD_KEYS + 1],
            },
            AgentRefusal::TooLarge,
        ),
        (
            AgentAction::TypeText {
                text: AgentText("a".repeat(MAX_TYPED_TEXT_LEN + 1)),
            },
            AgentRefusal::TooLarge,
        ),
    ];
    for (action, expected) in refused {
        let (result, _) = local(&mut host, action, now);
        assert_eq!(result, AgentResult::Refused(expected));
    }
    let (result, _) = local(
        &mut host,
        AgentAction::TypeText {
            text: AgentText(String::from("é")),
        },
        now,
    );
    assert!(matches!(result, AgentResult::Failed(_)));
    assert!(
        host.inject.take().is_empty(),
        "nothing typed before refusing"
    );
}

/// An injector that records like [`FakeInject`] but fails its `n`th call (from 0).
struct FailAt {
    inner: FakeInject,
    calls: usize,
    fail: usize,
}

impl FailAt {
    fn step(&mut self) -> Result<(), PlatformError> {
        self.calls += 1;
        if self.calls - 1 == self.fail {
            return Err(PlatformError::Denied("failed on purpose"));
        }
        Ok(())
    }
}

impl InputInject for FailAt {
    fn move_to(&mut self, at: Position) -> Result<(), PlatformError> {
        self.step()?;
        self.inner.move_to(at)
    }
    fn motion(&mut self, by: jc_proto::msg::PointerMotion) -> Result<(), PlatformError> {
        self.step()?;
        self.inner.motion(by)
    }
    fn button(&mut self, event: ButtonEvent) -> Result<(), PlatformError> {
        self.step()?;
        self.inner.button(event)
    }
    fn wheel(&mut self, wheel: Wheel) -> Result<(), PlatformError> {
        self.step()?;
        self.inner.wheel(wheel)
    }
    fn key(&mut self, event: KeyEvent) -> Result<(), PlatformError> {
        self.step()?;
        self.inner.key(event)
    }
    fn set_pointer_shown(&mut self, shown: bool) -> Result<(), PlatformError> {
        self.inner.set_pointer_shown(shown)
    }
}

#[test]
fn a_failed_injection_releases_what_it_pressed() {
    let mut agents = AgentSettings::default();
    agents.switches = ALL_ON;
    agents.pair(agent_on(HOST));
    let store = Arc::new(MemoryAgentStore::new("me", &[], agents));
    let dir = tempfile::tempdir().expect("temp dir");
    let fake = FakeInject::default();
    // The drag's move and press work; its first step fails.
    let inject = FailAt {
        inner: fake.clone(),
        calls: 0,
        fail: 2,
    };
    let mut service = AgentService::new(
        HOST,
        store as Arc<dyn AgentStore>,
        AuditLog::at(dir.path().join("audit.log")),
        inject,
        FakeScreen::default(),
    );
    service.set_monitors(monitors());
    let mut out = Vec::new();
    service.request(
        Ticket(1),
        AGENT,
        HOST,
        AgentAction::MouseDrag {
            from: point(1, 0, 0),
            to: point(1, 80, 0),
            button: Button::Left,
        },
        Instant::now(),
        &mut out,
    );
    assert!(matches!(
        completed(&out).as_slice(),
        [AgentResult::Failed(_)]
    ));
    let down = Injected::Button(ButtonEvent {
        button: Button::Left,
        press: Press::Down,
    });
    let up = Injected::Button(ButtonEvent {
        button: Button::Left,
        press: Press::Up,
    });
    assert_eq!(
        fake.take(),
        vec![Injected::MoveTo(Position { x: 0, y: 0 }), down, up]
    );
}

#[test]
fn a_disconnect_fails_what_is_pending() {
    let (mut host, _target) = connected_pair(ALL_ON, ALL_ON);
    let mut out = Vec::new();
    host.service.request(
        Ticket(9),
        AGENT,
        TARGET,
        AgentAction::ListMonitors,
        Instant::now(),
        &mut out,
    );
    assert!(completed(&out).is_empty());
    let mut out = Vec::new();
    host.service.disconnected(TARGET, &mut out);
    assert!(matches!(
        completed(&out).as_slice(),
        [AgentResult::Failed(_)]
    ));
    let mut out = Vec::new();
    host.service.request(
        Ticket(10),
        AGENT,
        TARGET,
        AgentAction::ListMonitors,
        Instant::now(),
        &mut out,
    );
    assert!(matches!(
        completed(&out).as_slice(),
        [AgentResult::Failed(_)]
    ));
}

#[test]
fn approval_reaches_peers_with_the_sender_as_host() {
    let mut host = pc(HOST, &[TARGET], ALL_ON, None);
    let mut target = pc(TARGET, &[HOST], ALL_ON, None);
    let mut out = Vec::new();
    host.service.connected(TARGET, &mut out);
    host.service
        .approve_here(AGENT, &"x".repeat(200), launcher(), &mut out)
        .expect("approves");
    let now = Instant::now();
    let mut seen = Vec::new();
    for (_, message) in sent(&out) {
        target.service.received(HOST, message, now, &mut seen);
    }
    let entry = target
        .store
        .agent_settings()
        .paired_agent(&AGENT)
        .cloned()
        .expect("recorded");
    assert_eq!(entry.pc, HOST);
    assert_eq!(entry.name.len(), MAX_AGENT_NAME_LEN);
    assert!(seen.contains(&Output::AgentsChanged));
    // The host binds the agent to its launcher; a peer never sees the launcher.
    assert_eq!(entry.launcher, None);
    let hosted = host
        .store
        .agent_settings()
        .paired_agent(&AGENT)
        .cloned()
        .expect("recorded");
    assert_eq!(hosted.launcher, Some(launcher()));
}

#[test]
fn a_removal_reaches_every_pc_once_and_does_not_loop() {
    // Three PCs, each paired and connected with the other two.
    let mut pcs = [
        pc(HOST, &[TARGET, THIRD], ALL_ON, Some(HOST)),
        pc(TARGET, &[HOST, THIRD], ALL_ON, Some(HOST)),
        pc(THIRD, &[HOST, TARGET], ALL_ON, Some(HOST)),
    ];
    let ids = [HOST, TARGET, THIRD];
    for (i, pc) in pcs.iter_mut().enumerate() {
        let mut out = Vec::new();
        for (j, id) in ids.iter().enumerate() {
            if i != j {
                pc.service.connected(*id, &mut out);
            }
        }
    }
    // The user removes the agent on the target.
    let mut queue: Vec<(Fingerprint, Fingerprint, Agent)> = Vec::new();
    let mut out = Vec::new();
    pcs[1].service.remove(AGENT, &mut out);
    queue.extend(sent(&out).into_iter().map(|(to, m)| (TARGET, to, m)));
    let now = Instant::now();
    let mut delivered = 0;
    while let Some((from, to, message)) = queue.pop() {
        delivered += 1;
        assert!(delivered < 20, "the removal loops");
        let index = ids.iter().position(|id| *id == to).expect("known PC");
        let mut out = Vec::new();
        pcs[index].service.received(from, message, now, &mut out);
        queue.extend(sent(&out).into_iter().map(|(next, m)| (to, next, m)));
    }
    for pc in &pcs {
        assert!(pc.store.agent_settings().paired_agent(&AGENT).is_none());
    }
    // After a restart (a new service over the same settings), a host that reconnects and
    // announces the agent again doesn't bring it back, and the removal is repeated to it.
    let restarted = Arc::clone(&pcs[1].store);
    pcs[1].service = AgentService::new(
        TARGET,
        restarted as Arc<dyn AgentStore>,
        pcs[1].audit.clone(),
        pcs[1].inject.clone(),
        pcs[1].screen.clone(),
    );
    let mut out = Vec::new();
    pcs[1].service.connected(HOST, &mut out);
    assert_eq!(sent(&out), vec![(HOST, Agent::Removed(AGENT))]);
    let mut out = Vec::new();
    pcs[1].service.received(
        HOST,
        Agent::Approved(ApprovedAgent {
            agent: AGENT,
            name: String::from("again"),
            machine: None,
        }),
        now,
        &mut out,
    );
    assert!(pcs[1].store.agent_settings().paired_agent(&AGENT).is_none());
}

#[test]
fn removing_the_agent_in_control_ends_its_control() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    let _ = local(
        &mut host,
        AgentAction::Scroll {
            at: point(1, 5, 5),
            wheel: Wheel { dx: 0, dy: 120 },
        },
        Instant::now(),
    );
    assert_eq!(host.service.controlled_by(), Some(AGENT));
    let mut out = Vec::new();
    host.service.remove(AGENT, &mut out);
    assert!(out.contains(&Output::ControlEnded { agent: AGENT }));
}

#[test]
fn messages_from_an_unpaired_pc_are_ignored() {
    let mut target = pc(TARGET, &[HOST], ALL_ON, Some(HOST));
    let mut out = Vec::new();
    target
        .service
        .received(STRANGER, Agent::Removed(AGENT), Instant::now(), &mut out);
    assert!(out.is_empty());
    assert!(target.store.agent_settings().paired_agent(&AGENT).is_some());
}

#[test]
fn list_pcs_names_this_pc_and_the_connected_ones() {
    let (mut host, _target) = connected_pair(ALL_ON, ALL_ON);
    let mut out = Vec::new();
    let pcs = host.service.list_pcs(AGENT, &mut out).expect("approved");
    assert_eq!(
        pcs.iter().map(|p| (p.pc, p.this_pc)).collect::<Vec<_>>(),
        vec![(HOST, true), (TARGET, false)]
    );
}

#[test]
fn names_and_reasons_are_capped_at_a_character_boundary() {
    assert_eq!(cap("ab\u{7}c", 10), "abc");
    assert_eq!(cap("éé", 3), "é");
}

#[test]
fn pruning_goes_through_the_service() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    let _ = local(&mut host, AgentAction::ListMonitors, Instant::now());
    let later = SystemTime::now() + crate::audit::RETENTION + Duration::from_secs(60);
    assert_eq!(host.service.prune_audit(later).expect("prunes"), 1);
    assert!(host.audit.entries().expect("log reads").is_empty());
}

#[test]
fn the_pairing_store_keeps_agents_and_saves_them() {
    use crate::settings::{MemorySecretStore, Settings};
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("settings.toml");
    let store = crate::pairing::PairingStore::new(
        Settings::new("desk"),
        Arc::new(MemorySecretStore::default()),
        Some(path.clone()),
    );
    let store: &dyn AgentStore = &store;
    store.pair_agent(agent_on(HOST)).expect("saves");
    assert_eq!(store.agent_settings().paired(), [agent_on(HOST)]);
    let saved = Settings::load(&path)
        .expect("loads")
        .expect("was saved")
        .settings;
    assert_eq!(saved.agents.paired(), [agent_on(HOST)]);
    assert_eq!(
        store.remove_agent(&AGENT).expect("saves"),
        Some(agent_on(HOST))
    );
    assert_eq!(store.remove_agent(&AGENT).expect("nothing to save"), None);
    assert_eq!(store.name(), "desk");
    assert_eq!(store.paired_pc_name(&TARGET), None);
}

#[test]
fn a_removal_made_while_the_host_is_away_survives_a_restart() {
    // B removes the agent while its host A is away, then restarts.
    let target = pc(TARGET, &[HOST], ALL_ON, Some(HOST));
    let mut out = Vec::new();
    let mut service = target.service;
    service.remove(AGENT, &mut out);
    drop(service);
    let mut restarted = AgentService::new(
        TARGET,
        Arc::clone(&target.store) as Arc<dyn AgentStore>,
        target.audit.clone(),
        target.inject.clone(),
        target.screen.clone(),
    );
    restarted.set_monitors(monitors());
    // A comes back, announces the agent and relays a request for it.
    let now = Instant::now();
    let mut out = Vec::new();
    restarted.connected(HOST, &mut out);
    assert_eq!(sent(&out), vec![(HOST, Agent::Removed(AGENT))]);
    restarted.received(
        HOST,
        Agent::Approved(ApprovedAgent {
            agent: AGENT,
            name: String::from("Claude Desktop"),
            machine: None,
        }),
        now,
        &mut out,
    );
    assert!(target.store.agent_settings().paired_agent(&AGENT).is_none());
    let mut out = Vec::new();
    restarted.received(
        HOST,
        Agent::Request(AgentRequest {
            id: 1,
            agent: AGENT,
            action: AgentAction::ListMonitors,
        }),
        now,
        &mut out,
    );
    assert_eq!(
        sent(&out),
        vec![(
            HOST,
            Agent::Reply(AgentReply::Refused {
                id: 1,
                refusal: AgentRefusal::NotApproved
            })
        )]
    );
    // The removed key is never approved again, not even by this PC's own user.
    let mut out = Vec::new();
    assert!(restarted.is_removed(&AGENT));
    assert!(matches!(
        restarted.approve_here(AGENT, "Claude Desktop", launcher(), &mut out),
        Err(ApproveError::Removed)
    ));
    assert!(out.is_empty());
}

#[test]
fn a_peer_cannot_take_over_an_agent_hosted_here() {
    let mut host = pc(HOST, &[TARGET], ALL_ON, Some(HOST));
    let mut out = Vec::new();
    host.service.received(
        TARGET,
        Agent::Approved(ApprovedAgent {
            agent: AGENT,
            name: String::from("impostor"),
            machine: None,
        }),
        Instant::now(),
        &mut out,
    );
    assert_eq!(
        host.store.agent_settings().paired_agent(&AGENT),
        Some(&agent_on(HOST))
    );
}

#[test]
fn a_request_that_fails_its_checks_takes_no_control() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    let (result, out) = local(
        &mut host,
        AgentAction::MouseMove { to: point(5, 0, 0) },
        Instant::now(),
    );
    assert_eq!(result, AgentResult::Refused(AgentRefusal::NoSuchMonitor));
    assert!(
        !out.iter()
            .any(|o| matches!(o, Output::ControlStarted { .. }))
    );
    assert_eq!(host.service.controlled_by(), None);
}

#[test]
fn an_unanswered_request_times_out() {
    let (mut host, _target) = connected_pair(ALL_ON, ALL_ON);
    let now = Instant::now();
    let mut out = Vec::new();
    host.service.request(
        Ticket(4),
        AGENT,
        TARGET,
        AgentAction::ListMonitors,
        now,
        &mut out,
    );
    let mut out = Vec::new();
    host.service.tick(now + REPLY_TIMEOUT / 2, &mut out);
    assert!(completed(&out).is_empty());
    host.service.tick(now + REPLY_TIMEOUT, &mut out);
    assert!(matches!(
        completed(&out).as_slice(),
        [AgentResult::Failed(_)]
    ));
}

#[test]
fn removed_agents_are_saved_in_the_settings_file() {
    use crate::settings::{MemorySecretStore, Settings};
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("settings.toml");
    let store = crate::pairing::PairingStore::new(
        Settings::new("desk"),
        Arc::new(MemorySecretStore::default()),
        Some(path.clone()),
    );
    store.pair_agent(agent_on(TARGET)).expect("saves");
    store.remove_agent(&AGENT).expect("saves");
    let saved = Settings::load(&path)
        .expect("loads")
        .expect("was saved")
        .settings;
    assert!(saved.agents.is_removed(&AGENT));
    assert!(saved.agents.paired_agent(&AGENT).is_none());
    // An agent never paired here can be recorded as removed too.
    store.remove_agent(&STRANGER).expect("saves");
    let saved = Settings::load(&path)
        .expect("loads")
        .expect("was saved")
        .settings;
    assert_eq!(saved.agents.removed().count(), 2);
}

#[test]
fn an_agent_paired_again_with_a_fresh_key_stays_approved_after_a_reconnect() {
    const FRESH: Fingerprint = Fingerprint([0x33; 32]);
    let (mut host, mut target) = connected_pair(ALL_ON, ALL_ON);
    let now = Instant::now();
    // The user removes the agent on the target; the host hears of it.
    let mut out = Vec::new();
    target.service.remove(AGENT, &mut out);
    for (_, message) in sent(&out) {
        host.service.received(TARGET, message, now, &mut Vec::new());
    }
    assert!(host.service.is_removed(&AGENT));
    // Re-approving the old key on its host is refused, so jcontrol mcp pairs a fresh key.
    let mut out = Vec::new();
    assert!(matches!(
        host.service
            .approve_here(AGENT, "Claude Desktop", launcher(), &mut out),
        Err(ApproveError::Removed)
    ));
    host.service
        .approve_here(FRESH, "Claude Desktop", launcher(), &mut out)
        .expect("a fresh key pairs");
    for (_, message) in sent(&out) {
        target.service.received(HOST, message, now, &mut Vec::new());
    }
    // The two reconnect: each repeats what it knows.
    let mut out = Vec::new();
    host.service.disconnected(TARGET, &mut out);
    target.service.disconnected(HOST, &mut out);
    let mut to_host = Vec::new();
    target.service.connected(HOST, &mut to_host);
    let mut to_target = Vec::new();
    host.service.connected(TARGET, &mut to_target);
    for (_, message) in sent(&to_host) {
        host.service.received(TARGET, message, now, &mut Vec::new());
    }
    for (_, message) in sent(&to_target) {
        target.service.received(HOST, message, now, &mut Vec::new());
    }
    for pc in [&host, &target] {
        let settings = pc.store.agent_settings();
        assert_eq!(settings.paired_agent(&FRESH).map(|a| a.pc), Some(HOST));
        assert!(settings.paired_agent(&AGENT).is_none());
    }
    // And the fresh key acts on the target.
    assert_eq!(
        {
            let mut out = Vec::new();
            host.service.request(
                Ticket(1),
                FRESH,
                TARGET,
                AgentAction::ListMonitors,
                now,
                &mut out,
            );
            let mut back = Vec::new();
            for (_, message) in sent(&out) {
                target.service.received(HOST, message, now, &mut back);
            }
            let mut done = Vec::new();
            for (_, message) in sent(&back) {
                host.service.received(TARGET, message, now, &mut done);
            }
            completed(&done)
        },
        vec![AgentResult::Monitors(monitors())]
    );
}

#[test]
fn a_peer_cannot_fill_the_removed_list() {
    let mut target = pc(TARGET, &[HOST], ALL_ON, Some(HOST));
    let mut out = Vec::new();
    for byte in 0..=255_u8 {
        target.service.received(
            HOST,
            Agent::Removed(Fingerprint([byte; 32])),
            Instant::now(),
            &mut out,
        );
    }
    // Only the agent paired here was recorded.
    let settings = target.store.agent_settings();
    assert_eq!(settings.removed().copied().collect::<Vec<_>>(), vec![AGENT]);
}

#[test]
fn the_removed_list_keeps_the_newest_records() {
    // `settings::agents::MAX_REMOVED_AGENTS`.
    const MAX_REMOVED_AGENTS: usize = 256;
    let mut settings = AgentSettings::default();
    for i in 0..=MAX_REMOVED_AGENTS {
        let mut bytes = [0; 32];
        bytes[..8].copy_from_slice(&u64::try_from(i).expect("small").to_le_bytes());
        settings.remove(&Fingerprint(bytes));
    }
    assert_eq!(settings.removed().count(), MAX_REMOVED_AGENTS);
    assert!(!settings.is_removed(&Fingerprint([0; 32])));
}

/// A clipboard that records what `set_clipboard` wrote, for the tests below.
#[derive(Debug, Clone, Default)]
struct FakeAgentClipboard(Arc<std::sync::Mutex<Vec<String>>>);

impl AgentClipboard for FakeAgentClipboard {
    fn write_text(&mut self, text: &str) -> Result<(), PlatformError> {
        self.0.lock().expect("lock").push(text.to_owned());
        Ok(())
    }

    fn write_png(&mut self, png: &[u8]) -> Result<(), PlatformError> {
        self.0
            .lock()
            .expect("lock")
            .push(format!("png:{}", png.len()));
        Ok(())
    }
}

/// A PNG file's first bytes, `width` by `height`, padded to `len` bytes.
fn png(width: u32, height: u32, len: usize) -> Vec<u8> {
    let mut bytes = vec![
        0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 0, 0, 0, 13,
    ];
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.resize(len.max(bytes.len()), 0);
    bytes
}

impl FakeAgentClipboard {
    fn written(&self) -> Vec<String> {
        self.0.lock().expect("lock").clone()
    }
}

fn clip(text: &str) -> AgentAction {
    AgentAction::SetClipboard {
        text: AgentText(text.to_owned()),
    }
}

fn file(name: &str, len: u64) -> AgentAction {
    AgentAction::SendFile {
        name: name.to_owned(),
        len,
    }
}

#[test]
fn set_clipboard_writes_this_pcs_clipboard_and_logs_its_size_only() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    let clipboard = FakeAgentClipboard::default();
    host.service.set_clipboard(Box::new(clipboard.clone()));
    let (result, out) = local(&mut host, clip("Grüße"), Instant::now());
    assert_eq!(result, AgentResult::Done);
    assert_eq!(clipboard.written(), vec![String::from("Grüße")]);
    assert!(
        out.iter()
            .any(|o| matches!(o, Output::ControlStarted { .. }))
    );
    let logged = host.audit.entries().expect("log reads");
    assert_eq!(logged[0].action, AuditAction::SetClipboard { chars: 5 });
    assert_eq!(logged[0].outcome, AuditOutcome::Done);
}

#[test]
fn set_clipboard_needs_its_switch_a_clipboard_and_a_size_within_the_limit() {
    let now = Instant::now();
    let mut host = pc(
        HOST,
        &[],
        AgentSwitches {
            clipboard: false,
            ..ALL_ON
        },
        Some(HOST),
    );
    let clipboard = FakeAgentClipboard::default();
    host.service.set_clipboard(Box::new(clipboard.clone()));
    let (result, _) = local(&mut host, clip("hi"), now);
    assert_eq!(result, AgentResult::Refused(AgentRefusal::ClipboardOff));
    let logged = host.audit.entries().expect("log reads");
    assert_eq!(
        logged[0].outcome,
        AuditOutcome::Refused(AgentSwitch::Clipboard)
    );

    host.store.set_switches(ALL_ON);
    let big = "x".repeat(MAX_AGENT_CLIPBOARD_LEN + 1);
    let (result, _) = local(&mut host, clip(&big), now);
    assert_eq!(result, AgentResult::Refused(AgentRefusal::TooLarge));
    assert!(clipboard.written().is_empty());

    let mut bare = pc(HOST, &[], ALL_ON, Some(HOST));
    let (result, out) = local(&mut bare, clip("hi"), now);
    assert!(matches!(result, AgentResult::Failed(_)), "{result:?}");
    assert!(
        !out.iter()
            .any(|o| matches!(o, Output::ControlStarted { .. })),
        "a failed check takes no control"
    );
}

#[test]
fn set_clipboard_on_a_paired_pc_writes_that_pcs_clipboard() {
    let (mut host, mut target) = connected_pair(ALL_ON, ALL_ON);
    let host_clip = FakeAgentClipboard::default();
    let target_clip = FakeAgentClipboard::default();
    host.service.set_clipboard(Box::new(host_clip.clone()));
    target.service.set_clipboard(Box::new(target_clip.clone()));
    let result = relayed(&mut host, &mut target, clip("hello"), Instant::now());
    assert_eq!(result, AgentResult::Done);
    assert!(host_clip.written().is_empty());
    assert_eq!(target_clip.written(), vec![String::from("hello")]);
}

#[test]
fn send_file_is_accepted_with_the_landing_folder_and_logs_its_length_only() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    host.store.set_landing_folder(Some(std::path::PathBuf::from(
        "/home/me/Downloads/JControl",
    )));
    let (result, _) = local(&mut host, file("secret plan.pdf", 1234), Instant::now());
    assert_eq!(
        result,
        AgentResult::FileAccepted {
            folder: String::from("/home/me/Downloads/JControl"),
        }
    );
    let logged = host.audit.entries().expect("log reads");
    assert_eq!(logged[0].action, AuditAction::SendFile { bytes: 1234 });
    let text = std::fs::read_to_string(host._dir.path().join("audit.log")).expect("reads");
    assert!(!text.contains("secret"), "{text}");
}

#[test]
fn send_file_needs_the_files_switch_a_usable_name_and_a_landing_folder() {
    let now = Instant::now();
    let (mut host, mut target) = connected_pair(
        ALL_ON,
        AgentSwitches {
            files: false,
            ..ALL_ON
        },
    );
    target
        .store
        .set_landing_folder(Some(std::path::PathBuf::from("D:\\Inbox")));
    assert_eq!(
        relayed(&mut host, &mut target, file("a.txt", 1), now),
        AgentResult::Refused(AgentRefusal::FilesOff)
    );
    target.store.set_switches(ALL_ON);
    assert_eq!(
        relayed(&mut host, &mut target, file("a.txt", 1), now),
        AgentResult::FileAccepted {
            folder: String::from("D:\\Inbox"),
        }
    );
    assert_eq!(
        relayed(&mut host, &mut target, file("", 1), now),
        AgentResult::Refused(AgentRefusal::TooLarge)
    );
    assert!(matches!(
        relayed(&mut host, &mut target, file("..", 1), now),
        AgentResult::Failed(_)
    ));
    target.store.set_landing_folder(None);
    assert!(matches!(
        relayed(&mut host, &mut target, file("a.txt", 1), now),
        AgentResult::Failed(_)
    ));
}

#[test]
fn an_image_goes_on_this_pcs_clipboard_and_logs_its_size_only() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    let clipboard = FakeAgentClipboard::default();
    host.service.set_clipboard(Box::new(clipboard.clone()));
    let mut out = Vec::new();
    host.service.request_image(
        Ticket(3),
        AGENT,
        HOST,
        png(640, 480, 1000),
        Instant::now(),
        &mut out,
    );
    assert_eq!(completed(&out), vec![AgentResult::Done]);
    assert_eq!(clipboard.written(), vec![String::from("png:1000")]);
    let logged = host.audit.entries().expect("log reads");
    assert_eq!(
        logged[0].action,
        AuditAction::SetClipboardImage {
            size: Some(ImageSize {
                width: 640,
                height: 480
            })
        }
    );

    let mut out = Vec::new();
    host.service.request_image(
        Ticket(4),
        AGENT,
        HOST,
        b"not a png".to_vec(),
        Instant::now(),
        &mut out,
    );
    assert!(matches!(completed(&out)[0], AgentResult::Failed(_)));
    assert_eq!(clipboard.written().len(), 1);
}

#[test]
fn an_image_for_a_paired_pc_goes_in_chunks_and_pastes_there() {
    let now = Instant::now();
    let (mut host, mut target) = connected_pair(ALL_ON, ALL_ON);
    let target_clip = FakeAgentClipboard::default();
    target.service.set_clipboard(Box::new(target_clip.clone()));
    let image = png(3840, 2160, SCREENSHOT_CHUNK_LEN * 2 + 5);
    let mut out = Vec::new();
    host.service
        .request_image(Ticket(9), AGENT, TARGET, image, now, &mut out);
    let messages = sent(&out);
    assert_eq!(messages.len(), 4, "the request, then three chunks");
    let mut back = Vec::new();
    for (to, message) in messages {
        assert_eq!(to, TARGET);
        target.service.received(HOST, message, now, &mut back);
    }
    assert_eq!(
        target_clip.written(),
        vec![format!("png:{}", SCREENSHOT_CHUNK_LEN * 2 + 5)]
    );
    let mut answer = Vec::new();
    for (_, message) in sent(&back) {
        host.service.received(TARGET, message, now, &mut answer);
    }
    assert_eq!(completed(&answer), vec![AgentResult::Done]);
}

#[test]
fn an_image_the_target_refuses_is_answered_at_once_and_its_chunks_dropped() {
    let now = Instant::now();
    let (mut host, mut target) = connected_pair(
        ALL_ON,
        AgentSwitches {
            clipboard: false,
            ..ALL_ON
        },
    );
    let target_clip = FakeAgentClipboard::default();
    target.service.set_clipboard(Box::new(target_clip.clone()));
    let mut out = Vec::new();
    host.service
        .request_image(Ticket(9), AGENT, TARGET, png(1, 1, 100), now, &mut out);
    let mut back = Vec::new();
    for (_, message) in sent(&out) {
        target.service.received(HOST, message, now, &mut back);
    }
    assert!(target_clip.written().is_empty());
    let mut answer = Vec::new();
    for (_, message) in sent(&back) {
        host.service.received(TARGET, message, now, &mut answer);
    }
    assert_eq!(
        completed(&answer),
        vec![AgentResult::Refused(AgentRefusal::ClipboardOff)]
    );
}

#[test]
fn an_image_over_the_limit_is_refused_before_it_is_sent() {
    let (mut host, _target) = connected_pair(ALL_ON, ALL_ON);
    let mut out = Vec::new();
    host.service.request_image(
        Ticket(9),
        AGENT,
        TARGET,
        vec![0; MAX_CLIPBOARD_LEN as usize + 1],
        Instant::now(),
        &mut out,
    );
    assert!(sent(&out).is_empty());
    assert_eq!(
        completed(&out),
        vec![AgentResult::Refused(AgentRefusal::TooLarge)]
    );
}

#[test]
fn an_image_is_checked_again_when_its_last_chunk_arrives() {
    let now = Instant::now();
    let (mut host, mut target) = connected_pair(ALL_ON, ALL_ON);
    let target_clip = FakeAgentClipboard::default();
    target.service.set_clipboard(Box::new(target_clip.clone()));
    let mut out = Vec::new();
    host.service.request_image(
        Ticket(9),
        AGENT,
        TARGET,
        png(10, 10, SCREENSHOT_CHUNK_LEN + 5),
        now,
        &mut out,
    );
    let mut messages = sent(&out).into_iter();
    let mut back = Vec::new();
    let (_, request) = messages.next().expect("the request");
    target.service.received(HOST, request, now, &mut back);
    // The user turns the clipboard switch off while the image arrives.
    target.store.set_switches(AgentSwitches {
        clipboard: false,
        ..ALL_ON
    });
    for (_, chunk) in messages {
        target.service.received(HOST, chunk, now, &mut back);
    }
    assert!(target_clip.written().is_empty());
    let mut answer = Vec::new();
    for (_, message) in sent(&back) {
        host.service.received(TARGET, message, now, &mut answer);
    }
    assert_eq!(
        completed(&answer),
        vec![AgentResult::Refused(AgentRefusal::ClipboardOff)]
    );
}

fn desktop_window(title: &str, x: i32, y: i32) -> crate::platform::DesktopWindow {
    crate::platform::DesktopWindow {
        title: title.to_owned(),
        program: String::from("notepad.exe"),
        focused: true,
        origin: Position { x, y },
        width: 800,
        height: 600,
        id: 0x0003_04a2,
    }
}

#[test]
fn a_relayed_window_list_arrives_in_monitor_pixels_and_logs_only_its_count() {
    let (mut host, mut target) = connected_pair(ALL_ON, ALL_ON);
    target
        .screen
        .set_windows(Ok(vec![desktop_window("Secret plans", -1800, 100)]));
    let result = relayed(
        &mut host,
        &mut target,
        AgentAction::ListWindows,
        Instant::now(),
    );
    assert_eq!(
        result,
        AgentResult::Windows(vec![AgentWindow {
            title: String::from("Secret plans"),
            program: String::from("notepad.exe"),
            focused: true,
            monitor: 0,
            x: 120,
            y: 100,
            width: 800,
            height: 600,
            window: 0x0003_04a2,
        }])
    );
    let logged = target.audit.entries().expect("log reads");
    assert_eq!(logged.len(), 1);
    assert_eq!(
        logged[0].action,
        AuditAction::ListWindows { count: Some(1) }
    );
    assert_eq!(logged[0].target.monitor, None);
    // Listing windows doesn't act on the PC, so it takes no control.
    assert!(target.service.controlled_by().is_none());
}

#[test]
fn listing_windows_needs_the_screenshots_switch_and_says_where_it_is_unsupported() {
    let now = Instant::now();
    let mut off = pc(
        HOST,
        &[],
        AgentSwitches {
            screenshots: false,
            ..ALL_ON
        },
        Some(HOST),
    );
    off.screen
        .set_windows(Ok(vec![desktop_window("Secret plans", 0, 0)]));
    let (result, _) = local(&mut off, AgentAction::ListWindows, now);
    assert_eq!(result, AgentResult::Refused(AgentRefusal::ScreenshotsOff));

    let mut wayland = pc(HOST, &[], ALL_ON, Some(HOST));
    let (result, _) = local(&mut wayland, AgentAction::ListWindows, now);
    let AgentResult::Failed(why) = result else {
        panic!("{result:?}");
    };
    assert!(why.contains("other programs' windows"), "{why}");
    let logged = wayland.audit.entries().expect("log reads");
    assert_eq!(logged[0].action, AuditAction::ListWindows { count: None });
    assert_eq!(logged[0].outcome, AuditOutcome::Failed);
}

#[test]
fn a_peers_window_list_over_the_limits_fails() {
    let (mut host, _target) = connected_pair(ALL_ON, ALL_ON);
    let now = Instant::now();
    let mut out = Vec::new();
    host.service.request(
        Ticket(7),
        AGENT,
        TARGET,
        AgentAction::ListWindows,
        now,
        &mut out,
    );
    let Some((_, Agent::Request(request))) = sent(&out).pop() else {
        panic!("{out:?}");
    };
    let long = AgentWindow {
        title: "x".repeat(jc_proto::msg::MAX_WINDOW_TEXT_LEN + 1),
        program: String::new(),
        focused: false,
        monitor: 0,
        x: 0,
        y: 0,
        width: 1,
        height: 1,
        window: 1,
    };
    let mut answer = Vec::new();
    host.service.received(
        TARGET,
        Agent::Reply(AgentReply::Windows {
            id: request.id,
            windows: vec![long],
        }),
        now,
        &mut answer,
    );
    assert_eq!(
        completed(&answer),
        vec![AgentResult::Failed(String::from(
            "the other PC sent a bad window list"
        ))]
    );
}

// ---- window capture and focus (ADR-0025) ----

#[test]
fn a_relayed_window_screenshot_arrives_whole_with_its_place() {
    let (mut host, mut target) = connected_pair(ALL_ON, ALL_ON);
    let png: Vec<u8> = (0..SCREENSHOT_CHUNK_LEN + 10)
        .map(|i| u8::try_from(i % 251).expect("small"))
        .collect();
    // Mostly on the left monitor, its frame starting 8 pixels above it.
    target.screen.answer_window(Ok(crate::platform::WindowShot {
        shot: Screenshot {
            width: 816,
            height: 616,
            png: png.clone(),
        },
        origin: Position { x: -1808, y: -8 },
    }));
    let result = relayed(
        &mut host,
        &mut target,
        AgentAction::ScreenshotWindow {
            window: 0x0003_04a2,
        },
        Instant::now(),
    );
    assert_eq!(
        result,
        AgentResult::WindowShot {
            shot: Screenshot {
                width: 816,
                height: 616,
                png,
            },
            place: WindowPlace {
                monitor: 0,
                x: 112,
                y: -8,
            },
        }
    );
    let logged = target.audit.entries().expect("log reads");
    assert_eq!(logged.len(), 1);
    assert_eq!(
        logged[0].action,
        AuditAction::ScreenshotWindow {
            size: Some(ImageSize {
                width: 816,
                height: 616
            })
        }
    );
    assert_eq!(logged[0].target.monitor, None);
}

#[test]
fn a_window_screenshot_needs_the_screenshots_switch_and_a_window_that_is_shown() {
    let now = Instant::now();
    let mut off = pc(
        HOST,
        &[],
        AgentSwitches {
            screenshots: false,
            ..ALL_ON
        },
        Some(HOST),
    );
    let (result, _) = local(&mut off, AgentAction::ScreenshotWindow { window: 1 }, now);
    assert_eq!(result, AgentResult::Refused(AgentRefusal::ScreenshotsOff));

    let mut on = pc(HOST, &[], ALL_ON, Some(HOST));
    on.screen.answer_window(Err(PlatformError::Minimized));
    let (result, _) = local(&mut on, AgentAction::ScreenshotWindow { window: 1 }, now);
    assert_eq!(
        result,
        AgentResult::Failed(String::from("window is minimized"))
    );
    // With nothing to answer, the fake knows no such window.
    let (result, _) = local(&mut on, AgentAction::ScreenshotWindow { window: 2 }, now);
    assert_eq!(result, AgentResult::Refused(AgentRefusal::NoSuchWindow));
    let logged = on.audit.entries().expect("log reads");
    assert_eq!(logged.len(), 2);
    assert!(
        logged
            .iter()
            .all(|e| e.action == AuditAction::ScreenshotWindow { size: None }
                && e.outcome == AuditOutcome::Failed)
    );
}

#[test]
fn a_window_off_every_monitor_fails_and_says_so() {
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    host.screen.answer_window(Ok(crate::platform::WindowShot {
        shot: Screenshot {
            width: 10,
            height: 10,
            png: Vec::new(),
        },
        origin: Position { x: 9000, y: 9000 },
    }));
    let (result, _) = local(
        &mut host,
        AgentAction::ScreenshotWindow { window: 1 },
        Instant::now(),
    );
    assert_eq!(
        result,
        AgentResult::Failed(String::from("the window is on no monitor"))
    );
}

#[test]
fn focusing_a_window_is_an_act_behind_the_mouse_switch() {
    let now = Instant::now();
    let mut off = pc(
        HOST,
        &[],
        AgentSwitches {
            mouse: false,
            ..ALL_ON
        },
        Some(HOST),
    );
    let (result, out) = local(&mut off, AgentAction::FocusWindow { window: 9 }, now);
    assert_eq!(result, AgentResult::Refused(AgentRefusal::MouseOff));
    assert!(off.screen.focused().is_empty());
    assert!(
        !out.iter()
            .any(|o| matches!(o, Output::ControlStarted { .. }))
    );
    let logged = off.audit.entries().expect("log reads");
    assert_eq!(logged[0].action, AuditAction::FocusWindow);
    assert_eq!(logged[0].outcome, AuditOutcome::Refused(AgentSwitch::Mouse));

    let mut on = pc(HOST, &[], ALL_ON, Some(HOST));
    let (result, out) = local(&mut on, AgentAction::FocusWindow { window: 9 }, now);
    assert_eq!(result, AgentResult::Done);
    assert_eq!(on.screen.focused(), vec![9]);
    // It takes control, so the banner shows and the user's own input ends it.
    assert!(
        out.iter()
            .any(|o| matches!(o, Output::ControlStarted { agent, .. } if *agent == AGENT))
    );
    assert_eq!(on.service.controlled_by(), Some(AGENT));
    let logged = on.audit.entries().expect("log reads");
    assert_eq!(logged[0].action, AuditAction::FocusWindow);
    assert_eq!(logged[0].outcome, AuditOutcome::Done);

    // Once the user takes control back, focusing is refused like any act.
    on.service.user_input(now, &mut Vec::new());
    let (result, _) = local(&mut on, AgentAction::FocusWindow { window: 9 }, now);
    assert_eq!(result, AgentResult::Refused(AgentRefusal::StoppedByUser));
    assert_eq!(on.screen.focused(), vec![9]);
}

#[test]
fn focusing_a_window_that_went_away_or_that_windows_refuses_fails() {
    let now = Instant::now();
    let mut host = pc(HOST, &[], ALL_ON, Some(HOST));
    host.screen.fail_focus(Some(PlatformError::NoSuchWindow));
    let (result, _) = local(&mut host, AgentAction::FocusWindow { window: 9 }, now);
    assert_eq!(result, AgentResult::Refused(AgentRefusal::NoSuchWindow));
    host.screen.fail_focus(Some(PlatformError::Os {
        op: "SetForegroundWindow",
        message: String::from("the foreground lock refused"),
    }));
    let (result, _) = local(&mut host, AgentAction::FocusWindow { window: 9 }, now);
    assert_eq!(
        result,
        AgentResult::Failed(String::from(
            "SetForegroundWindow failed: the foreground lock refused"
        ))
    );
}

#[test]
fn a_relayed_focus_reaches_the_target() {
    let (mut host, mut target) = connected_pair(ALL_ON, ALL_ON);
    let result = relayed(
        &mut host,
        &mut target,
        AgentAction::FocusWindow { window: 41 },
        Instant::now(),
    );
    assert_eq!(result, AgentResult::Done);
    assert_eq!(target.screen.focused(), vec![41]);
    assert!(host.screen.focused().is_empty());
}

// ---- network agents (ADR-0024) ----

const MACHINE: Fingerprint = Fingerprint([0x33; 32]);

fn machine(address: &str) -> AgentMachine {
    AgentMachine {
        fingerprint: MACHINE,
        name: String::from("jbrain"),
        address: address.to_owned(),
    }
}

/// A host and a target, connected, with the network agent approved on the host's prompt.
fn network_pair(host_switches: AgentSwitches, target_switches: AgentSwitches) -> (Pc, Pc) {
    let mut host = pc(HOST, &[TARGET], host_switches, None);
    let mut target = pc(TARGET, &[HOST], target_switches, None);
    let mut out = Vec::new();
    host.service.connected(TARGET, &mut out);
    target.service.connected(HOST, &mut out);
    host.service
        .approve_network(AGENT, "JBrain", machine("192.168.1.40"), &mut out)
        .expect("approves");
    let now = Instant::now();
    let mut seen = Vec::new();
    for (_, message) in sent(&out) {
        target.service.received(HOST, message, now, &mut seen);
    }
    (host, target)
}

#[test]
fn a_network_agent_reaches_its_pc_only_through_the_network_switch() {
    let (mut host, _) = network_pair(ALL_ON, ALL_ON);
    let now = Instant::now();
    let (result, _) = local(&mut host, AgentAction::ListMonitors, now);
    assert_eq!(result, AgentResult::Refused(AgentRefusal::NetworkOff));
    let logged = host.audit.entries().expect("reads");
    assert_eq!(
        logged[0].outcome,
        AuditOutcome::Refused(AgentSwitch::Network)
    );
    assert_eq!(
        logged[0].machine,
        Some(AuditMachine {
            name: String::from("jbrain"),
            address: String::from("192.168.1.40"),
        })
    );

    let on = AgentSwitches {
        network: true,
        other_pcs: false,
        ..ALL_ON
    };
    host.store.set_switches(on);
    let (result, _) = local(&mut host, AgentAction::ListMonitors, now);
    assert!(matches!(result, AgentResult::Monitors(_)), "{result:?}");
}

#[test]
fn a_relayed_network_agent_needs_the_targets_network_switch_not_other_pcs() {
    let host_on = AgentSwitches {
        network: true,
        ..ALL_ON
    };
    // The target allows agents on the user's other PCs, but not network agents.
    let (mut host, mut target) = network_pair(host_on, ALL_ON);
    let now = Instant::now();
    assert_eq!(
        relayed(&mut host, &mut target, AgentAction::ListMonitors, now),
        AgentResult::Refused(AgentRefusal::NetworkOff)
    );
    target.store.set_switches(AgentSwitches {
        network: true,
        other_pcs: false,
        ..ALL_ON
    });
    let result = relayed(&mut host, &mut target, AgentAction::ListMonitors, now);
    assert!(matches!(result, AgentResult::Monitors(_)), "{result:?}");
    let entry = target
        .store
        .agent_settings()
        .paired_agent(&AGENT)
        .cloned()
        .expect("announced");
    assert_eq!(entry.pc, HOST);
    assert_eq!(entry.machine, Some(machine("192.168.1.40")));
    assert_eq!(entry.launcher, None);
}

#[test]
fn a_new_address_is_recorded_and_announced_but_never_needed() {
    let on = AgentSwitches {
        network: true,
        ..ALL_ON
    };
    let (mut host, mut target) = network_pair(on, on);
    let mut out = Vec::new();
    host.service
        .network_agent_seen(AGENT, "192.168.1.41", &mut out);
    let now = Instant::now();
    let mut seen = Vec::new();
    for (_, message) in sent(&out) {
        target.service.received(HOST, message, now, &mut seen);
    }
    for store in [&host.store, &target.store] {
        let entry = store.agent_settings().paired_agent(&AGENT).cloned();
        assert_eq!(
            entry.and_then(|a| a.machine).map(|m| m.address),
            Some(String::from("192.168.1.41"))
        );
    }
    // The same address again changes nothing and sends nothing.
    let mut again = Vec::new();
    host.service
        .network_agent_seen(AGENT, "192.168.1.41", &mut again);
    assert!(again.is_empty(), "{again:?}");
}

#[test]
fn a_removed_network_agent_is_never_approved_again() {
    let (mut host, _) = network_pair(ALL_ON, ALL_ON);
    let mut out = Vec::new();
    host.service.remove(AGENT, &mut out);
    assert!(matches!(
        host.service
            .approve_network(AGENT, "JBrain", machine("192.168.1.40"), &mut out),
        Err(ApproveError::Removed)
    ));
}
