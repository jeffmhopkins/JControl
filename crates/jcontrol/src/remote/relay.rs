//! The headless agent's relay: each MCP tool call goes to one PC over the agent connection
//! (ADR-0024 › Two transports, Agents pair like PCs).
//!
//! Like `jcontrol mcp`'s local relay, it holds no session: each call opens a QUIC agent link
//! to the PC, proves the agent's key on it with `jc-mcp`'s [`AgentConnection`], and sends
//! the call. On start it asks to pair. The PC's address comes from its hourly mDNS tags, or
//! its last address, once pinned; at the first pairing, from its discoverable advert, found
//! by name. The PC's certificate must be the pinned fingerprint, or at the first pairing the
//! advertised one.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

use jc_core::pairing::{AGENT_TAG_CONTEXT, TAG_SECRET_LABEL};
use jc_core::settings::SecretStore;
use jc_discovery::tag::Hour;
use jc_mcp::agent_key::{AgentKey, key_account};
use jc_mcp::channel::agent::AgentConnection;
use jc_mcp::relay::{AgentStatus, Call, MAX_NAME_CHARS, Reply};
use jc_mcp::run::{DEFAULT_AGENT_NAME, not_approved};
use jc_mcp::server::{BoxFuture, Relay};
use jc_net::identity::FingerprintExt as _;
use jc_net::transport::{AgentEndpoint, AgentLinkHandle, AgentStream, TransportError};
use jc_proto::msg::AgentLinkHello;
use jc_proto::{Fingerprint, TAG_SECRET_LEN, TagSecret};

use super::find::{self, Heard};
use super::keys::KeyDir;
use super::pins::PinnedPc;

/// Something to tell the person reading the MCP client's log, on stderr.
pub(crate) type Report = Arc<dyn Fn(String) + Send + Sync>;

/// Where the PC is, and which certificate it must show.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    fingerprint: Fingerprint,
    addresses: BTreeSet<SocketAddr>,
    /// Whether it is the pinned PC, rather than one found by name for a first pairing.
    pinned: bool,
}

/// An open, proved agent link.
struct Open {
    connection: AgentConnection<AgentStream>,
    handle: AgentLinkHandle,
    status: AgentStatus,
    address: SocketAddr,
    fingerprint: Fingerprint,
    pinned: bool,
}

/// How the ask to pair made at start went, for the refusals of later calls.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Asked {
    NotYet,
    Asking,
    Ended(Result<AgentStatus, String>),
}

/// The relay to one PC on the LAN.
pub(crate) struct RemoteRelay {
    keys: KeyDir,
    endpoint: AgentEndpoint,
    hello: AgentLinkHello,
    pc: String,
    name: Option<String>,
    client_name: OnceLock<String>,
    key: tokio::sync::Mutex<Option<Arc<(String, AgentKey)>>>,
    /// The address that last worked, tried first.
    last: Mutex<Option<SocketAddr>>,
    asked: Mutex<Asked>,
    report: Report,
}

impl std::fmt::Debug for RemoteRelay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteRelay")
            .field("pc", &self.pc)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl RemoteRelay {
    /// A relay to the PC named `pc`, from this machine (`machine`, its hostname), keeping
    /// keys in `keys`. `name` is `--name`, which wins over the MCP client's own.
    pub(crate) fn new(
        keys: KeyDir,
        endpoint: AgentEndpoint,
        machine: &str,
        pc: String,
        name: Option<String>,
        report: Report,
    ) -> Self {
        Self {
            keys,
            endpoint,
            hello: AgentLinkHello::ours(env!("CARGO_PKG_VERSION"), machine),
            pc,
            name,
            client_name: OnceLock::new(),
            key: tokio::sync::Mutex::new(None),
            last: Mutex::new(None),
            asked: Mutex::new(Asked::NotYet),
            report,
        }
    }

    /// The agent's name and key, loaded or made on first use; with `fresh`, a new key.
    async fn key(&self, fresh: bool) -> Result<Arc<(String, AgentKey)>, String> {
        let mut slot = self.key.lock().await;
        if let Some(key) = slot.as_ref().filter(|_| !fresh) {
            return Ok(Arc::clone(key));
        }
        let name = agent_name(
            self.name
                .as_deref()
                .or_else(|| self.client_name.get().map(String::as_str)),
        );
        let keys = self.keys.clone();
        let account_name = name.clone();
        let key = tokio::task::spawn_blocking(move || {
            if fresh {
                keys.delete(&key_account(&account_name))?;
            }
            AgentKey::load_or_create(&keys, &account_name)
        })
        .await
        .map_err(|e| format!("the agent key couldn't be loaded: {e}"))?
        .map_err(|e| format!("the agent key couldn't be loaded: {e}"))?;
        let loaded = Arc::new((name, key));
        *slot = Some(Arc::clone(&loaded));
        Ok(loaded)
    }

    /// The pinned record for the PC, if any.
    async fn pinned(&self) -> Result<Option<PinnedPc>, String> {
        let keys = self.keys.clone();
        let pc = self.pc.clone();
        tokio::task::spawn_blocking(move || PinnedPc::load(&keys, &pc))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
    }

    /// Where the PC is: the pinned one by its tags and last address, or for a first pairing,
    /// the discoverable PC with that name.
    async fn target(&self, pinned: Option<&PinnedPc>) -> Result<Target, String> {
        let heard = tokio::task::spawn_blocking(|| find::listen(find::LISTEN))
            .await
            .map_err(|e| e.to_string())??;
        target_from(&heard, &self.pc, pinned, SystemTime::now())
    }

    /// Opens a link to the PC and proves the agent's key on it.
    async fn open(&self, ask_to_pair: bool) -> Result<Open, String> {
        let pinned = self.pinned().await?;
        let mut target = None;
        // The address that worked last time, before listening for adverts.
        let remembered = self
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .or_else(|| pinned.as_ref().and_then(|p| p.last_address));
        if let (Some(address), Some(pin)) = (remembered, pinned.as_ref()) {
            target = Some(Target {
                fingerprint: pin.fingerprint,
                addresses: BTreeSet::from([address]),
                pinned: true,
            });
        }
        let mut tried_adverts = false;
        loop {
            let current = match target.take() {
                Some(t) => t,
                None => {
                    tried_adverts = true;
                    self.target(pinned.as_ref()).await?
                }
            };
            match self.connect(&current, ask_to_pair).await {
                Ok(open) => return Ok(open),
                Err(e) if tried_adverts || e.contains(REFUSED_HINT) => return Err(e),
                Err(_) => {}
            }
        }
    }

    /// Tries each of `target`'s addresses in turn.
    async fn connect(&self, target: &Target, ask_to_pair: bool) -> Result<Open, String> {
        let (name, key) = &*self.key(false).await?;
        let mut why = format!("{} wasn't heard on the network", self.pc);
        for &address in &target.addresses {
            let link = match self
                .endpoint
                .connect(address, target.fingerprint, &self.hello)
                .await
            {
                Ok(link) => link,
                // Both versions, and which side to update: said in full, never retried.
                Err(TransportError::LinkMismatch(mismatch)) => return Err(mismatch.to_string()),
                Err(e) => {
                    why = format!(
                        "couldn't reach {} at {address}: {e}{}",
                        self.pc,
                        if target.pinned && refused(&e) {
                            REFUSED_HINT
                        } else {
                            ""
                        }
                    );
                    continue;
                }
            };
            let (stream, handle) = link.into_parts();
            let (connection, status) = AgentConnection::open(stream, key, name, ask_to_pair)
                .await
                .map_err(|e| format!("{} broke off: {e}", self.pc))?;
            *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(address);
            return Ok(Open {
                connection,
                handle,
                status,
                address,
                fingerprint: target.fingerprint,
                pinned: target.pinned,
            });
        }
        Err(why)
    }

    /// Asks to pair, reporting each step. A key the user removed is never approved again:
    /// the agent makes a new key and asks once more.
    async fn ask_to_pair(&self) {
        self.set_asked(Asked::Asking);
        let ended = self.ask_until_answered().await;
        if let Err(why) = &ended {
            (self.report)(format!("couldn't ask {} to pair: {why}", self.pc));
        }
        self.set_asked(Asked::Ended(ended));
    }

    async fn ask_until_answered(&self) -> Result<AgentStatus, String> {
        for attempt in 0..2 {
            match self.ask_once().await? {
                AgentStatus::Removed if attempt == 0 => {
                    let keys = self.keys.clone();
                    let pc = self.pc.clone();
                    tokio::task::spawn_blocking(move || PinnedPc::forget(&keys, &pc))
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())?;
                    self.key(true).await?;
                }
                status => return Ok(status),
            }
        }
        Ok(AgentStatus::Removed)
    }

    /// One ask to pair; returns the last status. On the link where the user approves it,
    /// pins the PC with the tag secret both ends derive from that link.
    async fn ask_once(&self) -> Result<AgentStatus, String> {
        let identity = self.key(false).await?;
        let (name, key) = &*identity;
        (self.report)(format!("asking {} to pair \"{name}\"…", self.pc));
        let mut open = self.open(true).await?;
        let agent_shown = shown(&key.fingerprint());
        let pc_shown = shown(&open.fingerprint);
        let mut status = open.status;
        (self.report)(standing(name, &self.pc, &agent_shown, &pc_shown, status));
        let mut asked = false;
        while status == AgentStatus::PairingAsked {
            asked = true;
            status = open
                .connection
                .next_status()
                .await
                .map_err(|e| e.to_string())?;
            (self.report)(standing(name, &self.pc, &agent_shown, &pc_shown, status));
        }
        if status == AgentStatus::Approved {
            self.pin(&open, asked).await?;
        }
        open.handle.close();
        Ok(status)
    }

    /// Pins the PC after an approval: with a new tag secret when this link was the one
    /// approved, or with the new address of an already pinned PC.
    async fn pin(&self, open: &Open, approved_here: bool) -> Result<(), String> {
        let keys = self.keys.clone();
        let pinned = self.pinned().await?;
        let record = if approved_here {
            let mut bytes = [0u8; TAG_SECRET_LEN];
            open.handle
                .export_keying_material(&mut bytes, TAG_SECRET_LABEL, AGENT_TAG_CONTEXT)
                .map_err(|e| e.to_string())?;
            PinnedPc {
                name: self.pc.clone(),
                fingerprint: open.fingerprint,
                tag_secret: TagSecret::from_bytes(bytes),
                last_address: Some(open.address),
            }
        } else if let Some(pin) = pinned.filter(|_| open.pinned) {
            if pin.last_address == Some(open.address) {
                return Ok(());
            }
            PinnedPc {
                last_address: Some(open.address),
                ..pin
            }
        } else {
            // Approved, but this machine kept no record of the PC, and the secret can only be
            // derived on the link the user approved.
            (self.report)(format!(
                "{} has this agent approved, but this machine has no record of it, so it can \
                 only reach it while {} is offering to pair. Remove the agent on its MCP page \
                 and pair again.",
                self.pc, self.pc
            ));
            return Ok(());
        };
        tokio::task::spawn_blocking(move || record.save(&keys))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("couldn't keep the pairing: {e}"))
    }

    fn set_asked(&self, asked: Asked) {
        *self.asked.lock().unwrap_or_else(PoisonError::into_inner) = asked;
    }

    /// What a call refused with `status` adds about the ask to pair made at start.
    fn asked_hint(&self, status: AgentStatus) -> String {
        match &*self.asked.lock().unwrap_or_else(PoisonError::into_inner) {
            Asked::NotYet => " (this MCP server hasn't asked to pair yet: its MCP client \
                              never finished starting it)"
                .to_owned(),
            Asked::Asking => String::new(),
            Asked::Ended(Err(why)) => format!(" (its ask to pair at start failed: {why})"),
            Asked::Ended(Ok(asked)) if *asked == status => String::new(),
            Asked::Ended(Ok(asked)) => format!(
                " (when it asked to pair at start, the PC answered: {})",
                if *asked == AgentStatus::Declined {
                    "declined".to_owned()
                } else {
                    not_approved(*asked)
                }
            ),
        }
    }
}

impl Relay for RemoteRelay {
    fn started(self: Arc<Self>, client_name: &str) {
        let _ = self.client_name.set(client_name.to_owned());
        tokio::spawn(async move { self.ask_to_pair().await });
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Result<Reply, String>> {
        Box::pin(async move {
            let mut open = self.open(false).await?;
            if open.status != AgentStatus::Approved {
                open.handle.close();
                return Err(format!(
                    "{}{}",
                    not_approved(open.status),
                    self.asked_hint(open.status)
                ));
            }
            let reply = open
                .connection
                .call(call)
                .await
                .map_err(|e| format!("{} broke off: {e}", self.pc));
            open.handle.close();
            reply
        })
    }
}

/// What a refusal at the handshake by the paired PC most likely means.
const REFUSED_HINT: &str = ". The PC refused this machine: its \"Agents from other machines on \
     my network\" switch, or \"Allow agents to control this PC\", may be off, or this agent \
     was removed there";

/// Whether the PC answered and refused this machine, as a paired PC does at the handshake
/// while its network agents switch is off (ADR-0024), rather than not answering at all.
fn refused(e: &TransportError) -> bool {
    use jc_net::transport::{CLOSE_UNPAIRED, ConnectionError};
    // The connection's own error, wherever it sits: the handshake, or a read or write after.
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(error) = source {
        if let Some(connection) = error.downcast_ref::<ConnectionError>() {
            return match connection {
                ConnectionError::ApplicationClosed(close) => close.error_code == CLOSE_UNPAIRED,
                // A TLS alert: the PC's verifier didn't take this machine's certificate.
                ConnectionError::ConnectionClosed(_) => true,
                _ => false,
            };
        }
        source = error.source();
    }
    false
}

/// Where the PC named `pc` is, from what a listen heard at `now`: the pinned PC by its
/// tags, falling back to its last address; with no pin, the one discoverable PC of that
/// name.
fn target_from(
    heard: &Heard,
    pc: &str,
    pinned: Option<&PinnedPc>,
    now: SystemTime,
) -> Result<Target, String> {
    if let Some(pin) = pinned {
        let hour = Hour::at(now).map_err(|e| e.to_string())?;
        let mut addresses = heard.by_tag(&pin.tag_secret, hour);
        addresses.extend(pin.last_address);
        return Ok(Target {
            fingerprint: pin.fingerprint,
            addresses,
            pinned: true,
        });
    }
    match heard.by_name(pc).as_slice() {
        [] => Err(format!(
            "no PC named \"{pc}\" is offering to pair. On it, turn on \"Agents from other \
             machines on my network\" and Agent pairing on JControl's MCP page; \
             jcontrol mcp --remote --list shows the PCs that are"
        )),
        [one] => Ok(Target {
            fingerprint: one.fingerprint,
            addresses: one.addresses.clone(),
            pinned: false,
        }),
        _ => Err(format!(
            "more than one PC named \"{pc}\" is offering to pair; turn off Agent pairing on \
             all but one"
        )),
    }
}

/// The agent's name: the one given, cut to what the PC accepts, or the default.
fn agent_name(given: Option<&str>) -> String {
    let cleaned: String = given
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        DEFAULT_AGENT_NAME.to_owned()
    } else {
        cleaned.to_owned()
    }
}

/// A short fingerprint and its colour squares' names, as the PC's screens show them.
fn shown(fingerprint: &Fingerprint) -> String {
    let short = fingerprint.short();
    let colours: Vec<&str> = short.swatches().iter().map(|s| s.name()).collect();
    format!("fingerprint {short}, squares {}", colours.join(", "))
}

/// Where the agent `name` stands with the PC `pc`, for the person reading the log.
fn standing(name: &str, pc: &str, shown: &str, pc_shown: &str, status: AgentStatus) -> String {
    match status {
        AgentStatus::Approved => format!("\"{name}\" ({shown}) is paired with {pc}."),
        AgentStatus::PairingAsked => format!(
            "asked {pc} ({pc_shown}; check it matches its This PC page) to pair \"{name}\". \
             Approve it in JControl's prompt there if the prompt shows {shown}."
        ),
        AgentStatus::Declined => format!("pairing \"{name}\" ({shown}) was declined on {pc}."),
        AgentStatus::Removed => {
            format!("\"{name}\" ({shown}) was removed on your PCs; making a new key to pair again.")
        }
        other => format!("{pc}: {}", not_approved(other)),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::net::IpAddr;
    use std::time::Duration;

    use jc_discovery::advert::{Found, Sighting};
    use jc_discovery::service::Event;
    use jc_discovery::tag::PairingTag;

    use super::*;

    fn heard(events: Vec<Event>) -> Heard {
        let mut heard = Heard::default();
        for event in events {
            heard.add(event);
        }
        heard
    }

    fn advert(fullname: &str, ip: [u8; 4], sighting: Sighting) -> Event {
        Event::Found(Found {
            fullname: fullname.into(),
            addresses: HashSet::from([IpAddr::from(ip)]),
            port: 47000,
            sighting,
        })
    }

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(3600 * 500_000)
    }

    fn pin() -> PinnedPc {
        PinnedPc {
            name: "Desk PC".into(),
            fingerprint: Fingerprint([7; 32]),
            tag_secret: TagSecret::from_bytes([3; 32]),
            last_address: Some(SocketAddr::from(([192, 168, 1, 9], 47000))),
        }
    }

    #[test]
    fn a_first_pairing_takes_the_advertised_fingerprint_of_the_named_pc() {
        let heard = heard(vec![advert(
            "a",
            [192, 168, 1, 20],
            Sighting::Discoverable {
                name: "Desk PC".into(),
                fingerprint: Fingerprint([5; 32]),
            },
        )]);
        let target = target_from(&heard, "desk pc", None, now()).expect("found");
        assert_eq!(target.fingerprint, Fingerprint([5; 32]));
        assert!(!target.pinned);
        let missing = target_from(&heard, "Laptop", None, now()).expect_err("not found");
        assert!(missing.contains("--list"), "{missing}");
    }

    #[test]
    fn two_pcs_of_one_name_are_refused_rather_than_guessed() {
        let heard = heard(vec![
            advert(
                "a",
                [192, 168, 1, 20],
                Sighting::Discoverable {
                    name: "PC".into(),
                    fingerprint: Fingerprint([5; 32]),
                },
            ),
            advert(
                "b",
                [192, 168, 1, 21],
                Sighting::Discoverable {
                    name: "PC".into(),
                    fingerprint: Fingerprint([6; 32]),
                },
            ),
        ]);
        assert!(target_from(&heard, "PC", None, now()).is_err());
    }

    #[test]
    fn a_pinned_pc_keeps_its_fingerprint_whatever_advertises_its_name() {
        let hour = Hour::at(now()).expect("hour");
        let heard = heard(vec![
            // Someone else advertising the same name is never connected to.
            advert(
                "x",
                [192, 168, 1, 66],
                Sighting::Discoverable {
                    name: "Desk PC".into(),
                    fingerprint: Fingerprint([6; 32]),
                },
            ),
            advert(
                "p",
                [192, 168, 1, 20],
                Sighting::Private {
                    tags: vec![PairingTag::of(&pin().tag_secret, hour)],
                },
            ),
        ]);
        let target = target_from(&heard, "Desk PC", Some(&pin()), now()).expect("found");
        assert_eq!(target.fingerprint, Fingerprint([7; 32]));
        assert!(target.pinned);
        assert_eq!(
            target.addresses,
            BTreeSet::from([
                SocketAddr::from(([192, 168, 1, 9], 47000)),
                SocketAddr::from(([192, 168, 1, 20], 47000)),
            ])
        );
    }

    #[test]
    fn the_log_says_what_to_compare_and_what_to_do() {
        let asked = standing(
            "JBrain",
            "Desk PC",
            "fp A",
            "fp B",
            AgentStatus::PairingAsked,
        );
        assert!(asked.contains("fp A") && asked.contains("fp B"), "{asked}");
        let off = standing("JBrain", "Desk PC", "a", "b", AgentStatus::NetworkOff);
        assert!(off.contains("other machines on my network"), "{off}");
        assert_eq!(agent_name(Some(" ")), DEFAULT_AGENT_NAME);
    }

    /// The whole relay against a real PC endpoint on loopback: the user approves the ask to
    /// pair, the agent pins the tag secret both ends derive, and a call is answered.
    mod over_quic {
        use std::sync::Mutex as StdMutex;

        use jc_mcp::channel::host::{Agent, AgentHost, AgentMachine, serve_network};
        use jc_net::identity::{Identity, KeyStore as _};
        use jc_net::transport::{Accepted, Endpoint, PinSet};
        use tokio::sync::oneshot;

        use super::*;
        use crate::remote::keys::MachineKey;

        /// A PC whose user approves every ask, and that answers every call.
        #[derive(Default)]
        struct Pc {
            approved: StdMutex<Vec<Fingerprint>>,
            calls: StdMutex<Vec<Call>>,
        }

        impl AgentHost for Pc {
            fn status(&self, agent: &Agent) -> AgentStatus {
                if self
                    .approved
                    .lock()
                    .expect("lock")
                    .contains(&agent.fingerprint)
                {
                    AgentStatus::Approved
                } else {
                    AgentStatus::NotPaired
                }
            }

            fn ask_to_pair(&self, agent: &Agent) -> Option<oneshot::Receiver<bool>> {
                self.approved.lock().expect("lock").push(agent.fingerprint);
                let (tx, rx) = oneshot::channel();
                let _ = tx.send(true);
                Some(rx)
            }

            async fn call(&self, _: &Agent, call: Call) -> Reply {
                self.calls.lock().expect("lock").push(call);
                Reply::Done
            }
        }

        /// Serves `count` agent links one after another; returns the tag secret each link
        /// exported, as the PC derives it.
        async fn serve_links(server: &Endpoint, pc: &Pc, count: usize) -> Vec<TagSecret> {
            let mut secrets = Vec::new();
            for _ in 0..count {
                let incoming = server.accept().await.expect("incoming");
                let hello = AgentLinkHello::ours(env!("CARGO_PKG_VERSION"), "Desk-PC");
                let Accepted::Agent(link) = incoming
                    .handshake_any(Some(&hello))
                    .await
                    .expect("accepted")
                else {
                    panic!("not an agent link");
                };
                let secret = jc_core::pairing::agent_tag_secret_of(&link).expect("secret");
                let machine = AgentMachine {
                    fingerprint: link.peer(),
                    name: link.hello().name.clone(),
                    address: link.remote_address().ip().to_string(),
                    tag_secret: secret.clone(),
                };
                secrets.push(secret);
                let (stream, _handle) = link.into_parts();
                // The agent closes the link once it has its answer, which ends the serve
                // with the connection closed: not a failure here.
                let _ = serve_network(stream, machine, pc).await;
            }
            secrets
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_agent_pairs_pins_the_pc_and_its_calls_are_answered() {
            let scratch = tempfile::tempdir().expect("tempdir");
            let keys = KeyDir::at(scratch.path().join("keys"));
            keys.check().expect("key folder");
            let machine = Identity::load_or_create(&MachineKey(keys.clone())).expect("machine");
            assert!(MachineKey(keys.clone()).load().expect("load").is_some());

            let pc_identity = Identity::generate().expect("pc");
            let server = Endpoint::bind(
                "127.0.0.1:0".parse().expect("addr"),
                &pc_identity,
                Arc::new(PinSet::new()),
            )
            .expect("binds");
            server.set_accepting_agent_pairing(true);
            let address = server.local_addr().expect("addr");
            // Pinned already (say, from an earlier pairing the user removed on the PC), so
            // the test needs no mDNS: the relay tries the last address first.
            let stale = PinnedPc {
                name: "Desk PC".into(),
                fingerprint: pc_identity.fingerprint(),
                tag_secret: TagSecret::from_bytes([9; 32]),
                last_address: Some(address),
            };
            stale.save(&keys).expect("pin");

            let endpoint = AgentEndpoint::client_on("127.0.0.1:0".parse().expect("addr"), &machine)
                .expect("client");
            let said = Arc::new(StdMutex::new(Vec::<String>::new()));
            let log = Arc::clone(&said);
            let relay = RemoteRelay::new(
                keys.clone(),
                endpoint,
                "jbrain",
                "Desk PC".into(),
                Some("JBrain".into()),
                Arc::new(move |line| log.lock().expect("lock").push(line)),
            );
            let pc = Pc::default();
            let agent = async {
                let status = relay.ask_until_answered().await.expect("asked");
                let reply = relay.call(Call::ListPcs).await.expect("answered");
                (status, reply)
            };
            let (secrets, (status, reply)) = tokio::join!(serve_links(&server, &pc, 2), agent);
            assert_eq!(status, AgentStatus::Approved);
            assert_eq!(reply, Reply::Done);
            assert_eq!(*pc.calls.lock().expect("lock"), [Call::ListPcs]);

            let pinned = PinnedPc::load(&keys, "desk pc")
                .expect("load")
                .expect("pinned");
            assert_eq!(pinned.fingerprint, pc_identity.fingerprint());
            assert_eq!(
                pinned.tag_secret, secrets[0],
                "the secret of the link the user approved, as the PC derived it"
            );
            assert_ne!(secrets[0], secrets[1], "a later link's export differs");
            let said = said.lock().expect("lock").join("\n");
            assert!(said.contains("Approve it in JControl's prompt"), "{said}");
            assert!(said.contains("is paired with Desk PC"), "{said}");
            keys.check().expect("every key file is still 0600");

            // The PC stops taking this machine (its network agents switch is off, which
            // here means pairing off and no pin for the machine): refused at the handshake.
            server.set_accepting_agent_pairing(false);
            let refusing = async {
                let incoming = server.accept().await.expect("incoming");
                let hello = AgentLinkHello::ours(env!("CARGO_PKG_VERSION"), "Desk-PC");
                assert!(incoming.handshake_any(Some(&hello)).await.is_err());
            };
            let ((), refused) = tokio::join!(refusing, relay.call(Call::ListPcs));
            let refused = refused.expect_err("refused");
            assert!(refused.contains("refused this machine"), "{refused}");
            assert!(refused.contains("Agents from other machines"), "{refused}");
        }
    }
}
