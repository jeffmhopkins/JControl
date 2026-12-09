//! The pairing flow and peer sessions, end to end: two (or three) PCs in one process, on
//! loopback (M1-7). Loopback only, as R-NET-001 allows. The discoverable window runs on
//! instants the tests pass in, never the wall clock; the only timeout is a guard that turns a
//! hang into a failure.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jc_core::pairing::{PairingStore, Prompt};
use jc_core::session::{AskError, Event, MAX_OPEN_PROMPTS, Peers, ReconnectError};
use jc_core::settings::{Fingerprint, MemorySecretStore, PairedPc, Settings};
use jc_discovery::advert::{Advert, Found, Sighting};
use jc_discovery::tag::Hour;
use jc_net::identity::Identity;
use jc_net::transport::{Connection, Endpoint, PinSet};
use jc_proto::TagSecret;
use jc_proto::msg::{Message, Monitors, PairRequest, Pairing};
use tokio::sync::mpsc::UnboundedReceiver;

const HOUR: Hour = Hour(500_000);
/// Turns a hang into a failure; nothing waits this long when the code is right.
const GUARD: Duration = Duration::from_secs(20);

/// One PC: its identity, its credential store and its running peers.
struct Pc {
    identity: Identity,
    secrets: Arc<MemorySecretStore>,
    peers: Peers,
    events: UnboundedReceiver<Event>,
}

impl Pc {
    fn new(name: &str) -> Self {
        let identity = Identity::generate().expect("identity");
        Self::start(
            identity,
            Settings::new(name),
            Arc::new(MemorySecretStore::new()),
        )
    }

    /// Starts a PC with this identity and these settings, as at program start.
    fn start(identity: Identity, settings: Settings, secrets: Arc<MemorySecretStore>) -> Self {
        Self::start_saving(identity, settings, secrets, None)
    }

    /// A PC whose settings file can never be written: it goes under a path that is a file.
    /// Keep the directory alive as long as the PC.
    fn unsavable(name: &str) -> (Self, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("temp dir");
        let blocker = dir.path().join("not-a-dir");
        std::fs::write(&blocker, b"").expect("blocker");
        let pc = Self::start_saving(
            Identity::generate().expect("identity"),
            Settings::new(name),
            Arc::new(MemorySecretStore::new()),
            Some(blocker.join("settings.toml")),
        );
        (pc, dir)
    }

    fn start_saving(
        identity: Identity,
        settings: Settings,
        secrets: Arc<MemorySecretStore>,
        path: Option<PathBuf>,
    ) -> Self {
        let store = Arc::new(PairingStore::new(settings, secrets.clone(), path));
        let endpoint = Endpoint::bind(
            "127.0.0.1:0".parse().expect("address"),
            &identity,
            store.clone(),
        )
        .expect("bind");
        let (peers, events) = Peers::start_with_timeout(endpoint, store, Duration::from_secs(5));
        Self {
            identity,
            secrets,
            peers,
            events,
        }
    }

    /// Stops this PC and starts it again from what it saved: same identity, same settings,
    /// same credential store.
    fn restart(self) -> Self {
        let settings = self.peers.store().settings();
        self.peers.close();
        Self::start(self.identity, settings, self.secrets)
    }

    fn id(&self) -> Fingerprint {
        self.peers.fingerprint()
    }

    fn addr(&self) -> SocketAddr {
        self.peers.local_addr().expect("local address")
    }

    fn is_pinned(&self, other: &Self) -> bool {
        self.peers.store().paired_pc(&other.id()).is_some()
    }

    fn secret_with(&self, other: &Self) -> TagSecret {
        self.peers
            .store()
            .tag_secret(&other.id())
            .expect("tag secret")
    }

    /// The next event that `wanted` picks, skipping the others.
    async fn wait_for(&mut self, wanted: impl Fn(&Event) -> bool) -> Event {
        tokio::time::timeout(GUARD, async {
            loop {
                let event = self.events.recv().await.expect("events open");
                if wanted(&event) {
                    return event;
                }
            }
        })
        .await
        .expect("the event came")
    }

    async fn prompt(&mut self) -> Prompt {
        match self.wait_for(|e| matches!(e, Event::PairRequest(_))).await {
            Event::PairRequest(prompt) => prompt,
            _ => unreachable!(),
        }
    }

    /// Events already delivered, without waiting.
    fn drain(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }

    /// Asks `other` to pair, on a task of its own, while the test answers on `other`.
    fn ask(&self, other: &Self) -> tokio::task::JoinHandle<Result<PairedPc, AskError>> {
        let peers = self.peers.clone();
        let (addr, id) = (other.addr(), other.id());
        tokio::spawn(async move { peers.ask_to_pair(addr, id, String::from("Office-PC")).await })
    }
}

/// A PC with no JControl logic on top: a bare endpoint, to send what the real flow never
/// would.
fn stranger() -> Endpoint {
    let identity = Identity::generate().expect("identity");
    Endpoint::bind(
        "127.0.0.1:0".parse().expect("address"),
        &identity,
        Arc::new(PinSet::new()),
    )
    .expect("bind")
}

/// Two PCs, paired through the real flow: `asker` asked, `discoverable` approved.
async fn paired() -> (Pc, Pc) {
    let (mut discoverable, mut asker) = (Pc::new("Office-PC"), Pc::new("Laptop"));
    discoverable.peers.set_discoverable(true, Instant::now());
    let asked = asker.ask(&discoverable);
    let prompt = discoverable.prompt().await;
    discoverable.peers.answer(prompt.id, true).expect("answers");
    asked.await.expect("task").expect("paired");
    // Each session names the platform the other PC said it runs: this build's, on both.
    let ours = jc_proto::msg::Platform::ours();
    discoverable
        .wait_for(|e| matches!(e, Event::Connected { platform, .. } if *platform == ours))
        .await;
    asker
        .wait_for(|e| matches!(e, Event::Connected { platform, .. } if *platform == ours))
        .await;
    (asker, discoverable)
}

/// A stranger's connection to `to`, with a valid request sent on it.
async fn request_from(stranger: &Endpoint, to: &Pc) -> Connection {
    let connection = stranger
        .connect_to_pair(to.addr(), to.id())
        .await
        .expect("connects while discoverable");
    let request = Message::Pairing(Pairing::Request(PairRequest {
        name: String::from("Laptop"),
        fingerprint: stranger.fingerprint(),
    }));
    connection.send(&request).await.expect("sends");
    connection
}

async fn closed(connection: &Connection) {
    tokio::time::timeout(GUARD, connection.closed())
        .await
        .expect("closed");
}

#[tokio::test]
async fn approve_pairs_both_pcs_with_one_shared_secret_and_shuts_the_window() {
    let (mut discoverable, mut asker) = (Pc::new("Office-PC"), Pc::new("Laptop"));
    let t0 = Instant::now();
    discoverable.peers.set_discoverable(true, t0);
    assert!(discoverable.peers.is_discoverable());

    let asked = asker.ask(&discoverable);
    let prompt = discoverable.prompt().await;
    // The prompt shows the asking PC's own name and the fingerprint its connection proved.
    assert_eq!(prompt.name, "Laptop");
    assert_eq!(prompt.fingerprint, asker.id());
    assert!(
        !discoverable.is_pinned(&asker),
        "nothing is pinned before Approve"
    );

    discoverable.peers.answer(prompt.id, true).expect("answers");
    let pc = asked.await.expect("task").expect("paired");
    assert_eq!(pc.fingerprint, discoverable.id());
    assert_eq!(pc.name, "Office-PC");
    assert_eq!(pc.last_address, Some(discoverable.addr()));

    assert!(discoverable.is_pinned(&asker) && asker.is_pinned(&discoverable));
    assert_eq!(
        discoverable.secret_with(&asker).as_bytes(),
        asker.secret_with(&discoverable).as_bytes(),
        "both derive the same tag secret, and it was never sent"
    );
    assert_eq!(
        discoverable
            .peers
            .store()
            .paired_pc(&asker.id())
            .map(|p| p.name),
        Some(String::from("Laptop"))
    );

    // The window has served its purpose.
    discoverable
        .wait_for(|e| *e == Event::Discoverable(false))
        .await;
    assert!(!discoverable.peers.is_discoverable());
    assert!(matches!(
        discoverable.peers.advert(47_100, HOUR),
        Advert::Private { ref tags, .. } if tags.len() == 1
    ));

    // The pairing connection is now a session: messages flow both ways.
    discoverable
        .wait_for(|e| matches!(e, Event::Connected { peer, .. } if *peer == asker.id()))
        .await;
    asker
        .wait_for(|e| matches!(e, Event::Connected { peer, .. } if *peer == discoverable.id()))
        .await;
    let monitors = Message::Monitors(Monitors(Vec::new()));
    let to_discoverable = asker.peers.connection(&discoverable.id()).expect("session");
    to_discoverable.send(&monitors).await.expect("sends");
    let got = discoverable
        .wait_for(|e| matches!(e, Event::Received { .. }))
        .await;
    assert_eq!(
        got,
        Event::Received {
            from: asker.id(),
            message: monitors
        }
    );
}

#[tokio::test]
async fn decline_pairs_nothing_on_either_side() {
    let (mut discoverable, asker) = (Pc::new("Office-PC"), Pc::new("Laptop"));
    discoverable.peers.set_discoverable(true, Instant::now());
    let asked = asker.ask(&discoverable);
    let prompt = discoverable.prompt().await;
    discoverable
        .peers
        .answer(prompt.id, false)
        .expect("answers");
    assert!(matches!(
        asked.await.expect("task"),
        Err(AskError::Declined)
    ));
    assert!(!discoverable.is_pinned(&asker) && !asker.is_pinned(&discoverable));
    assert!(
        discoverable.peers.is_discoverable(),
        "a decline leaves the window open"
    );
    assert!(
        discoverable.peers.answer(prompt.id, true).is_err(),
        "a prompt is answered once"
    );
}

#[tokio::test]
async fn a_pc_that_isnt_discoverable_is_never_asked() {
    let (mut quiet, asker) = (Pc::new("Office-PC"), Pc::new("Laptop"));
    let asked = asker.ask(&quiet).await.expect("task");
    assert!(matches!(asked, Err(AskError::Transport(_))), "{asked:?}");
    assert!(
        !quiet
            .drain()
            .iter()
            .any(|e| matches!(e, Event::PairRequest(_)))
    );
}

/// Issue #28 N1: an Approve counts only on a connection this PC opened to pair. A stranger
/// that sends one on its own connection pins nothing.
#[tokio::test]
async fn an_approve_from_an_unpinned_pc_on_its_own_connection_pins_nothing() {
    let mut discoverable = Pc::new("Office-PC");
    discoverable.peers.set_discoverable(true, Instant::now());
    let stranger = stranger();
    for first in [
        Message::Pairing(Pairing::Approve),
        Message::Pairing(Pairing::Decline),
        Message::Pairing(Pairing::Unpair),
    ] {
        let connection = stranger
            .connect_to_pair(discoverable.addr(), discoverable.id())
            .await
            .expect("connects while discoverable");
        connection.send(&first).await.expect("sends");
        closed(&connection).await;
        assert!(
            discoverable.peers.store().paired().is_empty(),
            "{first:?} pinned something"
        );
    }
    assert!(
        !discoverable
            .drain()
            .iter()
            .any(|e| matches!(e, Event::PairRequest(_) | Event::Paired(_))),
        "no prompt and no pairing"
    );
}

#[tokio::test]
async fn a_request_claiming_another_pcs_fingerprint_is_refused() {
    let mut discoverable = Pc::new("Office-PC");
    discoverable.peers.set_discoverable(true, Instant::now());
    let stranger = stranger();
    let connection = stranger
        .connect_to_pair(discoverable.addr(), discoverable.id())
        .await
        .expect("connects");
    let request = Message::Pairing(Pairing::Request(PairRequest {
        name: String::from("Laptop"),
        fingerprint: Fingerprint([0x42; 32]),
    }));
    connection.send(&request).await.expect("sends");
    closed(&connection).await;
    assert!(
        !discoverable
            .drain()
            .iter()
            .any(|e| matches!(e, Event::PairRequest(_)))
    );
}

#[tokio::test]
async fn the_prompt_is_withdrawn_when_the_asking_pc_goes_away() {
    let mut discoverable = Pc::new("Office-PC");
    discoverable.peers.set_discoverable(true, Instant::now());
    let stranger = stranger();
    let connection = stranger
        .connect_to_pair(discoverable.addr(), discoverable.id())
        .await
        .expect("connects");
    let request = Message::Pairing(Pairing::Request(PairRequest {
        name: String::from("Laptop"),
        fingerprint: stranger.fingerprint(),
    }));
    connection.send(&request).await.expect("sends");
    let prompt = discoverable.prompt().await;
    connection.close();
    let withdrawn = discoverable
        .wait_for(|e| matches!(e, Event::PromptWithdrawn(_)))
        .await;
    assert_eq!(withdrawn, Event::PromptWithdrawn(prompt.id));
    assert!(discoverable.peers.answer(prompt.id, true).is_err());
    assert!(discoverable.peers.store().paired().is_empty());
}

#[tokio::test]
async fn the_discoverable_window_shuts_by_itself() {
    let mut discoverable = Pc::new("Office-PC");
    let t0 = Instant::now();
    discoverable
        .peers
        .set_discoverable_for(true, t0, Duration::from_secs(60));
    assert!(!discoverable.peers.tick(t0 + Duration::from_secs(59)));
    assert!(discoverable.peers.is_discoverable());
    assert_eq!(
        discoverable
            .peers
            .discoverable_for(t0 + Duration::from_secs(59)),
        Some(Duration::from_secs(1))
    );
    assert!(discoverable.peers.tick(t0 + Duration::from_secs(60)));
    assert!(!discoverable.peers.is_discoverable());
    assert!(
        !discoverable.peers.tick(t0 + Duration::from_secs(61)),
        "once"
    );
    discoverable
        .wait_for(|e| *e == Event::Discoverable(false))
        .await;

    // Shut, it takes no requests: the handshake itself is refused.
    let asked = Pc::new("Laptop").ask(&discoverable).await.expect("task");
    assert!(matches!(asked, Err(AskError::Transport(_))), "{asked:?}");
}

#[tokio::test]
async fn unpairing_on_one_side_ends_it_on_both_and_the_other_refuses_from_then_on() {
    let (mut asker, mut discoverable) = paired().await;
    discoverable
        .peers
        .unpair(&asker.id())
        .await
        .expect("unpairs");
    assert!(!discoverable.is_pinned(&asker));
    let told = asker.wait_for(|e| matches!(e, Event::Unpaired(_))).await;
    assert_eq!(told, Event::Unpaired(discoverable.id()));
    assert!(!asker.is_pinned(&discoverable), "the other side honours it");
    discoverable
        .wait_for(|e| matches!(e, Event::Unpaired(_)))
        .await;

    // Even if the asker still trusted it, the PC that unpaired refuses it.
    asker
        .peers
        .store()
        .pair(
            PairedPc {
                fingerprint: discoverable.id(),
                name: String::from("Office-PC"),
                last_address: Some(discoverable.addr()),
                swap_command_ctrl: true,
            },
            &TagSecret::from_bytes([1; 32]),
        )
        .expect("re-pins on one side only");
    let again = asker.peers.reconnect(&discoverable.id(), &[], HOUR).await;
    assert!(matches!(again, Err(ReconnectError::NotFound)), "{again:?}");
}

#[tokio::test]
async fn at_start_a_paired_pc_is_reached_at_its_last_address() {
    let (asker, mut discoverable) = paired().await;
    let asker_id = asker.id();
    let mut asker = asker.restart();
    discoverable
        .wait_for(|e| *e == Event::Disconnected(asker_id))
        .await;
    assert!(asker.peers.connected().is_empty());

    let missed = asker.peers.reconnect_all(&[], HOUR).await;
    assert!(missed.is_empty(), "{missed:?}");
    asker
        .wait_for(|e| matches!(e, Event::Connected { peer, .. } if *peer == discoverable.id()))
        .await;
    discoverable
        .wait_for(|e| matches!(e, Event::Connected { peer, .. } if *peer == asker_id))
        .await;
}

#[tokio::test]
async fn when_the_last_address_is_stale_its_tag_finds_it() {
    let (asker, mut discoverable) = paired().await;
    // Another JControl PC now has the address the asker last reached the discoverable on.
    let elsewhere = Pc::new("Den");
    asker
        .peers
        .store()
        .set_last_address(&discoverable.id(), elsewhere.addr())
        .expect("records");
    let mut asker = asker.restart();

    // Nobody's tag, then the discoverable's own advert, at the real address.
    let tags = |advert: Advert| match advert {
        Advert::Private { tags, .. } => tags,
        Advert::Discoverable { .. } => panic!("not discoverable"),
    };
    let found = |pc: &Pc| Found {
        fullname: format!("{}._jcontrol._udp.local.", pc.addr().port()),
        addresses: HashSet::from([pc.addr().ip()]),
        port: pc.addr().port(),
        sighting: Sighting::Private {
            tags: tags(pc.peers.advert(pc.addr().port(), HOUR)),
        },
    };
    let sightings = [found(&elsewhere), found(&discoverable)];

    asker
        .peers
        .reconnect(&discoverable.id(), &sightings, HOUR)
        .await
        .expect("found by its tag");
    assert_eq!(
        asker
            .peers
            .connection(&discoverable.id())
            .map(|c| c.remote_address()),
        Some(discoverable.addr())
    );
    assert_eq!(
        asker
            .peers
            .store()
            .paired_pc(&discoverable.id())
            .and_then(|p| p.last_address),
        Some(discoverable.addr()),
        "the address that worked is remembered"
    );
    asker
        .wait_for(|e| matches!(e, Event::Connected { .. }))
        .await;
    discoverable
        .wait_for(|e| matches!(e, Event::Connected { .. }))
        .await;
}

#[tokio::test]
async fn a_pc_that_isnt_paired_is_not_reconnected() {
    let lonely = Pc::new("Office-PC");
    let other = Pc::new("Laptop");
    assert!(matches!(
        lonely.peers.reconnect(&other.id(), &[], HOUR).await,
        Err(ReconnectError::NotPaired(_))
    ));
}

#[tokio::test]
async fn a_paired_pc_sending_on_a_session_after_being_unpaired_is_cut_off() {
    let (asker, mut discoverable) = paired().await;
    let to_discoverable = asker.peers.connection(&discoverable.id()).expect("session");
    // The discoverable deletes the pairing; even a message the asker sends before it hears
    // so is never acted on.
    discoverable
        .peers
        .unpair(&asker.id())
        .await
        .expect("unpairs");
    let _ = to_discoverable
        .send(&Message::Monitors(Monitors(Vec::new())))
        .await;
    closed(&to_discoverable).await;
    assert!(
        !discoverable
            .drain()
            .iter()
            .any(|e| matches!(e, Event::Received { .. }))
    );
}

/// Issue #42 N1: the approving PC can't save, so it keeps nothing and tells the asker no.
#[tokio::test]
async fn an_approval_that_cant_be_saved_declines_and_pins_nothing() {
    let (mut discoverable, _dir) = Pc::unsavable("Office-PC");
    let asker = Pc::new("Laptop");
    discoverable.peers.set_discoverable(true, Instant::now());
    let asked = asker.ask(&discoverable);
    let prompt = discoverable.prompt().await;
    discoverable.peers.answer(prompt.id, true).expect("answers");
    assert!(matches!(
        asked.await.expect("task"),
        Err(AskError::Declined)
    ));
    assert!(!discoverable.is_pinned(&asker) && !asker.is_pinned(&discoverable));
    assert!(
        !discoverable
            .drain()
            .iter()
            .any(|e| matches!(e, Event::Paired(_))),
        "nothing paired"
    );
}

/// Issue #42, related: the asking PC can't save after the other approved, so it tells the
/// approving PC to unpair, and neither keeps a half pairing.
#[tokio::test]
async fn an_asker_that_cant_save_has_the_approver_unpair_too() {
    let mut discoverable = Pc::new("Office-PC");
    let (asker, _dir) = Pc::unsavable("Laptop");
    discoverable.peers.set_discoverable(true, Instant::now());
    let asked = asker.ask(&discoverable);
    let prompt = discoverable.prompt().await;
    discoverable.peers.answer(prompt.id, true).expect("answers");
    let result = asked.await.expect("task");
    assert!(matches!(result, Err(AskError::Store(_))), "{result:?}");
    assert!(!asker.is_pinned(&discoverable));
    let told = discoverable
        .wait_for(|e| matches!(e, Event::Unpaired(_)))
        .await;
    assert_eq!(told, Event::Unpaired(asker.id()));
    assert!(!discoverable.is_pinned(&asker));
}

/// Issue #42 N2: one open prompt per asking PC; a second request from it is refused.
#[tokio::test]
async fn a_pc_with_a_prompt_open_cant_open_another() {
    let mut discoverable = Pc::new("Office-PC");
    discoverable.peers.set_discoverable(true, Instant::now());
    let stranger = stranger();
    let _first = request_from(&stranger, &discoverable).await;
    let prompt = discoverable.prompt().await;
    let second = request_from(&stranger, &discoverable).await;
    closed(&second).await;
    assert!(
        !discoverable
            .drain()
            .iter()
            .any(|e| matches!(e, Event::PairRequest(_))),
        "no second prompt"
    );
    discoverable
        .peers
        .answer(prompt.id, false)
        .expect("the first is still open");
}

/// Issue #42 N2: at most MAX_OPEN_PROMPTS prompts at once, whoever asks.
#[tokio::test]
async fn open_prompts_are_capped() {
    let mut discoverable = Pc::new("Office-PC");
    discoverable.peers.set_discoverable(true, Instant::now());
    let strangers: Vec<Endpoint> = (0..MAX_OPEN_PROMPTS).map(|_| stranger()).collect();
    let mut open = Vec::new();
    let mut prompts = Vec::new();
    for s in &strangers {
        open.push(request_from(s, &discoverable).await);
        prompts.push(discoverable.prompt().await);
    }
    let one_too_many = stranger();
    let refused = request_from(&one_too_many, &discoverable).await;
    closed(&refused).await;
    assert!(
        !discoverable
            .drain()
            .iter()
            .any(|e| matches!(e, Event::PairRequest(_))),
        "no prompt past the cap"
    );

    // Once one is answered, there is room again.
    discoverable
        .peers
        .answer(prompts[0].id, false)
        .expect("answers");
    closed(&open[0]).await;
    let _later = request_from(&one_too_many, &discoverable).await;
    let prompt = discoverable.prompt().await;
    assert_eq!(prompt.fingerprint, one_too_many.fingerprint());
}

/// Issue #42 N3: discoverability is checked when the request arrives, so a prompt answered
/// after the window shut still pairs.
#[tokio::test]
async fn a_prompt_approved_after_the_window_shut_still_pairs() {
    let (mut discoverable, asker) = (Pc::new("Office-PC"), Pc::new("Laptop"));
    discoverable.peers.set_discoverable(true, Instant::now());
    let asked = asker.ask(&discoverable);
    let prompt = discoverable.prompt().await;
    discoverable.peers.set_discoverable(false, Instant::now());
    discoverable.peers.answer(prompt.id, true).expect("answers");
    asked.await.expect("task").expect("paired");
    assert!(discoverable.is_pinned(&asker) && asker.is_pinned(&discoverable));
}
