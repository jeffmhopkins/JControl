//! The JControl process's side of the channel: check the agent's proof, tell it where it
//! stands, ask the user to pair it when it asks and **Agent pairing** is on, then hand an
//! approved agent's calls to the [`AgentHost`], which acts on them.
//!
//! The host, `jc-core`'s agent service, checks the target PC's switches on every call, and
//! that the program that started this `jcontrol mcp` is the one the agent was paired from
//! (ADR-0018 › Decision). This side checks only what the channel can: the proof, the
//! agent's standing, that an agent whose launcher is unknown is never paired, and that a
//! call is well formed.
//!
//! A network agent (ADR-0024) is served the same way over its QUIC link
//! ([`serve_network`]): it has no launcher, and is bound instead to the [`AgentMachine`] it
//! connects from, which the host checks.

use std::future::Future;
use std::time::Duration;

use jc_proto::msg::{
    AgentAction, Fingerprint, MAX_AGENT_CLIPBOARD_LEN, MAX_CHORD_KEYS, MAX_CLIPBOARD_LEN,
    MAX_TYPED_TEXT_LEN, WHEEL_NOTCH,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::oneshot;

use super::launcher::AgentLauncher;
use super::{ChannelError, MAX_FROM_MAIN, MAX_TO_MAIN, read_frame, write_frame};
use crate::agent_key::{fingerprint_of, new_challenge, verify_challenge};
use crate::relay::{
    AgentStatus, Call, FromMain, Hello, LOCAL_VERSION, MAX_NAME_CHARS, Reply, ToMain,
};

/// How long a new connection has to say hello and answer the challenge.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// The most clicks one `mouse_click` makes.
pub const MAX_CLICKS: u8 = 3;

/// The most notches one `scroll` turns, each way.
pub const MAX_SCROLL_NOTCHES: i32 = 50;

/// [`MAX_SCROLL_NOTCHES`] in wheel units.
const MAX_SCROLL: i32 = MAX_SCROLL_NOTCHES * WHEEL_NOTCH;

/// An agent that proved it holds the key behind its fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// The SHA-256 of its public key.
    pub fingerprint: Fingerprint,
    /// The name it gave, checked to be short and printable.
    pub name: String,
    /// The program that started its `jcontrol mcp` ([`super::launcher::find`]), or `None`
    /// when it couldn't be found, in which case a local agent is never trusted. Always
    /// `None` for a network agent.
    pub launcher: Option<AgentLauncher>,
    /// For a network agent (ADR-0024), the machine it connects from; `None` for an agent
    /// on this PC's local channel.
    pub machine: Option<AgentMachine>,
}

/// The machine a network agent connects from (ADR-0024), as its link showed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMachine {
    /// The fingerprint of the machine's identity, which authenticated the link.
    pub fingerprint: Fingerprint,
    /// The name its hello gave. Untrusted text, checked like an agent's name.
    pub name: String,
    /// The address it connected from, such as `192.168.1.40`.
    pub address: String,
    /// The tag secret this link's TLS session exports for the agent's pairing. Kept only
    /// when the user approves the agent here: both ends derive it, so the PC can advertise
    /// a tag the agent finds it by (ADR-0024). Its `Debug` never shows the bytes.
    pub tag_secret: jc_proto::TagSecret,
}

/// What the JControl process does for the channel.
pub trait AgentHost: Send + Sync {
    /// Whether `agent` is paired: [`AgentStatus::Approved`], [`AgentStatus::NotPaired`],
    /// [`AgentStatus::Removed`] for a fingerprint the user removed, which is never approved
    /// again, or [`AgentStatus::WrongLauncher`] or [`AgentStatus::UnknownLauncher`] for a
    /// paired agent whose launcher isn't the one it was paired from, which the host logs.
    fn status(&self, agent: &Agent) -> AgentStatus;

    /// Asks the user to pair `agent`, if **Agent pairing** is on: the receiver gets `true`
    /// for Approve, and `false` for Decline or a prompt that closed unanswered. `None` when
    /// Agent pairing is off. Only asked for an agent whose launcher was found; approving it
    /// binds it to that launcher.
    fn ask_to_pair(&self, agent: &Agent) -> Option<oneshot::Receiver<bool>>;

    /// Acts on one call from an approved agent, checking the target PC's switches.
    fn call(&self, agent: &Agent, call: Call) -> impl Future<Output = Reply> + Send;
}

/// Serves one connection until `jcontrol mcp` closes it. `launcher` is the program that
/// started it ([`super::launcher::find`]), or `None` when it couldn't be found.
///
/// # Errors
///
/// [`ChannelError`] if the channel fails, the agent is too slow to prove its key, or it
/// breaks the protocol. A refused agent is not an error: it is told why, and the connection
/// ends.
pub async fn serve<S, H>(
    stream: S,
    launcher: Option<AgentLauncher>,
    host: &H,
) -> Result<(), ChannelError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    H: AgentHost,
{
    serve_from(stream, launcher, None, host).await
}

/// Serves one network agent's link (ADR-0024) until the agent closes it: as [`serve`], with
/// no launcher, the agent bound instead to `machine`, which [`AgentHost::status`] checks.
///
/// # Errors
///
/// As [`serve`].
pub async fn serve_network<S, H>(
    stream: S,
    machine: AgentMachine,
    host: &H,
) -> Result<(), ChannelError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    H: AgentHost,
{
    serve_from(stream, None, Some(machine), host).await
}

async fn serve_from<S, H>(
    mut stream: S,
    launcher: Option<AgentLauncher>,
    machine: Option<AgentMachine>,
    host: &H,
) -> Result<(), ChannelError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    H: AgentHost,
{
    let handshake =
        tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake(&mut stream, launcher, machine));
    let (agent, ask_to_pair) = match handshake.await.map_err(|_| ChannelError::TimedOut)?? {
        Ok(found) => found,
        Err(refused) => return send_status(&mut stream, refused).await,
    };
    match host.status(&agent) {
        AgentStatus::Approved => send_status(&mut stream, AgentStatus::Approved).await?,
        // A removed key never raises a prompt: the agent makes a new key and asks with it.
        // Nor does a paired agent started by another program: it is refused (ADR-0018).
        // Nor does a network agent from another machine, or one whose PC refuses network
        // agents (ADR-0024).
        refused @ (AgentStatus::Removed
        | AgentStatus::WrongLauncher
        | AgentStatus::UnknownLauncher
        | AgentStatus::WrongMachine
        | AgentStatus::NetworkOff) => return send_status(&mut stream, refused).await,
        _ if !ask_to_pair => return send_status(&mut stream, AgentStatus::NotPaired).await,
        // A local agent whose launcher is unknown is never offered to the user to pair.
        _ if agent.launcher.is_none() && agent.machine.is_none() => {
            return send_status(&mut stream, AgentStatus::UnknownLauncher).await;
        }
        _ => {
            let Some(answer) = host.ask_to_pair(&agent) else {
                return send_status(&mut stream, AgentStatus::PairingOff).await;
            };
            send_status(&mut stream, AgentStatus::PairingAsked).await?;
            if answer.await != Ok(true) {
                return send_status(&mut stream, AgentStatus::Declined).await;
            }
            send_status(&mut stream, AgentStatus::Approved).await?;
        }
    }
    loop {
        let call = match read_frame(&mut stream, MAX_TO_MAIN).await {
            Ok(ToMain::Call(call)) => call,
            Ok(_) => return Err(ChannelError::Protocol("expected a call")),
            Err(ChannelError::Closed) => return Ok(()),
            Err(e) => return Err(e),
        };
        let reply = match check(&call) {
            Ok(()) => host.call(&agent, call).await,
            Err(why) => Reply::Failed(why),
        };
        write_frame(&mut stream, &FromMain::Reply(reply), MAX_FROM_MAIN).await?;
    }
}

/// Reads the hello, challenges the key and checks the proof. The inner `Err` is the status
/// a refused agent is told.
async fn handshake<S>(
    stream: &mut S,
    launcher: Option<AgentLauncher>,
    machine: Option<AgentMachine>,
) -> Result<Result<(Agent, bool), AgentStatus>, ChannelError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let hello = match read_frame(stream, MAX_TO_MAIN).await? {
        ToMain::Hello(hello) => hello,
        _ => return Err(ChannelError::Protocol("expected a hello")),
    };
    if hello.version != LOCAL_VERSION {
        return Ok(Err(AgentStatus::WrongVersion(LOCAL_VERSION)));
    }
    let Some(name) = checked_name(&hello) else {
        return Ok(Err(AgentStatus::BadProof));
    };
    let nonce = new_challenge().map_err(|_| ChannelError::Protocol("no random challenge"))?;
    write_frame(stream, &FromMain::Challenge(nonce), MAX_FROM_MAIN).await?;
    let ToMain::Proof(signature) = read_frame(stream, MAX_TO_MAIN).await? else {
        return Err(ChannelError::Protocol("expected a proof"));
    };
    if !verify_challenge(&hello.public_key, &nonce, &signature) {
        return Ok(Err(AgentStatus::BadProof));
    }
    let agent = Agent {
        fingerprint: fingerprint_of(&hello.public_key),
        name,
        launcher,
        machine,
    };
    Ok(Ok((agent, hello.ask_to_pair)))
}

/// The hello's name, trimmed, if it is non-empty, at most [`MAX_NAME_CHARS`] characters and
/// has no control characters, so a prompt or log line can't be spoofed with it.
fn checked_name(hello: &Hello) -> Option<String> {
    let name = hello.name.trim();
    let ok = !name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && !name.chars().any(char::is_control);
    ok.then(|| name.to_owned())
}

async fn send_status<S>(stream: &mut S, status: AgentStatus) -> Result<(), ChannelError>
where
    S: AsyncWrite + Unpin,
{
    write_frame(stream, &FromMain::Status(status), MAX_FROM_MAIN).await
}

/// Whether a call is well formed, by `jc-proto`'s limits; `Err` says what isn't. The host
/// still checks it against the target PC's monitors and switches, as a peer does.
fn check(call: &Call) -> Result<(), String> {
    let action = match call {
        Call::Act { action, .. } => action,
        Call::SetClipboardImage { png, .. } if png.is_empty() => {
            return Err("there is no image to put on the clipboard".into());
        }
        Call::SetClipboardImage { png, .. } if png.len() > MAX_CLIPBOARD_LEN as usize => {
            return Err(format!(
                "an image for the clipboard is at most {MAX_CLIPBOARD_LEN} bytes"
            ));
        }
        _ => return Ok(()),
    };
    match action {
        // Each has its own call, which carries what the action only names.
        AgentAction::SendFile { .. } | AgentAction::SetClipboardImage { .. } => {
            Err("use send_file or set_clipboard for that".into())
        }
        AgentAction::SetClipboard { text } if text.0.len() > MAX_AGENT_CLIPBOARD_LEN => {
            Err(format!(
                "put at most {MAX_AGENT_CLIPBOARD_LEN} bytes of text on the clipboard at a time"
            ))
        }
        AgentAction::MouseClick { count, .. } if !(1..=MAX_CLICKS).contains(count) => {
            Err(format!("clicks must be 1 to {MAX_CLICKS}"))
        }
        AgentAction::Scroll { wheel, .. }
            if wheel.dx.abs() > MAX_SCROLL || wheel.dy.abs() > MAX_SCROLL =>
        {
            Err(format!(
                "scroll at most {MAX_SCROLL_NOTCHES} notches each way"
            ))
        }
        AgentAction::Scroll { wheel, .. } if wheel.dx == 0 && wheel.dy == 0 => {
            Err("scroll by at least one notch".into())
        }
        AgentAction::KeyPress { keys } if keys.is_empty() || keys.len() > MAX_CHORD_KEYS => {
            Err(format!("press 1 to {MAX_CHORD_KEYS} keys"))
        }
        AgentAction::TypeText { text } if text.0.is_empty() => {
            Err("there is no text to type".into())
        }
        AgentAction::TypeText { text } if text.0.len() > MAX_TYPED_TEXT_LEN => Err(format!(
            "type at most {MAX_TYPED_TEXT_LEN} bytes of text at a time"
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use jc_proto::msg::{AgentText, Button, MonitorPoint, ScanCode, Wheel};

    use super::*;
    use crate::agent_key::AgentKey;
    use crate::channel::agent::AgentConnection;

    /// A host that approves the agents it is told to, each bound to [`claude`], and records
    /// what it acts on.
    #[derive(Default)]
    struct FakeHost {
        approved: Mutex<Vec<Fingerprint>>,
        pairing: Option<bool>,
        asked: Mutex<Vec<Agent>>,
        calls: Mutex<Vec<Call>>,
    }

    fn claude() -> AgentLauncher {
        AgentLauncher {
            name: "Claude.exe".into(),
            publisher: Some("Anthropic, PBC".into()),
            path: None,
        }
    }

    impl AgentHost for FakeHost {
        fn status(&self, agent: &Agent) -> AgentStatus {
            if agent
                .machine
                .as_ref()
                .is_some_and(|m| m.fingerprint != MACHINE)
            {
                return AgentStatus::WrongMachine;
            }
            if !self
                .approved
                .lock()
                .expect("lock")
                .contains(&agent.fingerprint)
            {
                return AgentStatus::NotPaired;
            }
            if agent.machine.is_some() {
                return AgentStatus::Approved;
            }
            match &agent.launcher {
                Some(launcher) if claude().matches(launcher) => AgentStatus::Approved,
                Some(_) => AgentStatus::WrongLauncher,
                None => AgentStatus::UnknownLauncher,
            }
        }

        fn ask_to_pair(&self, agent: &Agent) -> Option<oneshot::Receiver<bool>> {
            let answer = self.pairing?;
            self.asked.lock().expect("lock").push(agent.clone());
            let (tx, rx) = oneshot::channel();
            let _ = tx.send(answer);
            Some(rx)
        }

        async fn call(&self, _: &Agent, call: Call) -> Reply {
            self.calls.lock().expect("lock").push(call);
            Reply::Done
        }
    }

    /// The machine [`FakeHost`] approved network agents from.
    const MACHINE: Fingerprint = Fingerprint([0x33; 32]);

    fn machine(fingerprint: Fingerprint) -> AgentMachine {
        AgentMachine {
            fingerprint,
            name: "jbrain".into(),
            address: "192.168.1.40".into(),
            tag_secret: jc_proto::TagSecret::from_bytes([5; 32]),
        }
    }

    /// Opens a network agent's link to `host` over a duplex pipe, as from `from`.
    async fn connect_network(
        host: &FakeHost,
        key: &AgentKey,
        ask: bool,
        from: Fingerprint,
    ) -> AgentStatus {
        let (agent_side, host_side) = tokio::io::duplex(64 * 1024);
        let serving = serve_network(host_side, machine(from), host);
        let opening = async {
            let (mut connection, status) = AgentConnection::open(agent_side, key, "JBrain", ask)
                .await
                .expect("opened");
            let status = if status == AgentStatus::PairingAsked {
                connection.next_status().await.expect("answered")
            } else {
                status
            };
            drop(connection);
            status
        };
        let (served, status) = tokio::join!(serving, opening);
        served.expect("served");
        status
    }

    #[tokio::test]
    async fn a_network_agent_with_no_launcher_may_ask_to_pair_and_names_its_machine() {
        let key = AgentKey::generate().expect("key");
        let host = FakeHost {
            pairing: Some(true),
            ..FakeHost::default()
        };
        let status = connect_network(&host, &key, true, Fingerprint([0x44; 32])).await;
        // The fake host refuses any machine but MACHINE before asking.
        assert_eq!(status, AgentStatus::WrongMachine);
        assert!(host.asked.lock().expect("lock").is_empty());

        let status = connect_network(&host, &key, false, MACHINE).await;
        assert_eq!(status, AgentStatus::NotPaired);
        let status = connect_network(&host, &key, true, MACHINE).await;
        assert_eq!(status, AgentStatus::Approved);
        let asked = host.asked.lock().expect("lock").clone();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].launcher, None);
        assert_eq!(asked[0].machine, Some(machine(MACHINE)));
    }

    #[tokio::test]
    async fn a_network_agent_is_served_over_its_quic_link() {
        use jc_net::identity::Identity;
        use jc_net::transport::{Accepted, AgentEndpoint, Endpoint, PinSet};
        use jc_proto::msg::AgentLinkHello;

        let pc = Identity::generate().expect("identity");
        let pins = PinSet::new();
        let server = Endpoint::bind(
            "127.0.0.1:0".parse().expect("addr"),
            &pc,
            std::sync::Arc::new(pins),
        )
        .expect("binds");
        server.set_accepting_agent_pairing(true);
        let machine_id = Identity::generate().expect("identity");
        let client = AgentEndpoint::client_on("127.0.0.1:0".parse().expect("addr"), &machine_id)
            .expect("binds");
        let key = AgentKey::generate().expect("key");
        let host = FakeHost::default();
        host.approved.lock().expect("lock").push(key.fingerprint());

        let accepting = {
            let server = server.clone();
            async move {
                let incoming = server.accept().await.expect("incoming");
                let hello = AgentLinkHello::ours("0.1.5", "Desk-PC");
                match incoming
                    .handshake_any(Some(&hello))
                    .await
                    .expect("accepted")
                {
                    Accepted::Agent(link) => link,
                    _ => panic!("not an agent link"),
                }
            }
        };
        let ours = AgentLinkHello::ours("0.1.5", "jbrain");
        let connecting =
            client.connect(server.local_addr().expect("addr"), pc.fingerprint(), &ours);
        let (at_pc, at_agent) = tokio::join!(accepting, connecting);
        let at_agent = at_agent.expect("connected");
        let from = AgentMachine {
            fingerprint: at_pc.peer(),
            name: at_pc.hello().name.clone(),
            address: at_pc.remote_address().ip().to_string(),
            tag_secret: jc_proto::TagSecret::from_bytes([0; 32]),
        };
        assert_eq!(from.fingerprint, machine_id.fingerprint());
        // The fake host approves only MACHINE's agents; pin this machine for it.
        let (pc_stream, _pc_handle) = at_pc.into_parts();
        let (agent_stream, _agent_handle) = at_agent.into_parts();
        let host = FakeHost {
            approved: std::sync::Mutex::new(vec![key.fingerprint()]),
            ..FakeHost::default()
        };
        let serving = serve_network(
            pc_stream,
            AgentMachine {
                fingerprint: MACHINE,
                ..from
            },
            &host,
        );
        let opening = async {
            let (mut connection, status) =
                AgentConnection::open(agent_stream, &key, "JBrain", false)
                    .await
                    .expect("opened");
            assert_eq!(status, AgentStatus::Approved);
            assert_eq!(
                connection.call(Call::ListPcs).await.expect("replied"),
                Reply::Done
            );
            drop(connection);
        };
        let (served, ()) = tokio::join!(serving, opening);
        served.expect("served");
        assert_eq!(*host.calls.lock().expect("lock"), [Call::ListPcs]);
    }

    async fn connect(host: &FakeHost, key: &AgentKey, name: &str, ask: bool) -> AgentStatus {
        connect_from(host, key, name, ask, Some(claude())).await
    }

    async fn connect_from(
        host: &FakeHost,
        key: &AgentKey,
        name: &str,
        ask: bool,
        launcher: Option<AgentLauncher>,
    ) -> AgentStatus {
        let (agent_side, host_side) = tokio::io::duplex(64 * 1024);
        let serving = serve(host_side, launcher, host);
        let opening = async {
            let (mut connection, status) = AgentConnection::open(agent_side, key, name, ask)
                .await
                .expect("opened");
            let status = if status == AgentStatus::PairingAsked {
                connection.next_status().await.expect("answered")
            } else {
                status
            };
            if status == AgentStatus::Approved {
                assert_eq!(
                    connection.call(Call::ListPcs).await.expect("replied"),
                    Reply::Done
                );
            }
            drop(connection);
            status
        };
        let (served, status) = tokio::join!(serving, opening);
        served.expect("served");
        status
    }

    #[tokio::test]
    async fn an_approved_agents_calls_reach_the_host() {
        let key = AgentKey::generate().expect("key");
        let host = FakeHost::default();
        host.approved.lock().expect("lock").push(key.fingerprint());
        let status = connect(&host, &key, "Claude", false).await;
        assert_eq!(status, AgentStatus::Approved);
        assert_eq!(*host.calls.lock().expect("lock"), [Call::ListPcs]);
    }

    #[tokio::test]
    async fn an_unknown_agent_that_doesnt_ask_is_not_paired_and_raises_no_prompt() {
        let key = AgentKey::generate().expect("key");
        let host = FakeHost {
            pairing: Some(true),
            ..FakeHost::default()
        };
        let status = connect(&host, &key, "Claude", false).await;
        assert_eq!(status, AgentStatus::NotPaired);
        assert!(host.asked.lock().expect("lock").is_empty());
        assert!(host.calls.lock().expect("lock").is_empty());
    }

    #[tokio::test]
    async fn asking_to_pair_while_agent_pairing_is_off_says_so() {
        let key = AgentKey::generate().expect("key");
        let host = FakeHost::default();
        let status = connect(&host, &key, "Claude", true).await;
        assert_eq!(status, AgentStatus::PairingOff);
    }

    #[tokio::test]
    async fn the_users_answer_to_the_prompt_decides() {
        let key = AgentKey::generate().expect("key");
        let host = FakeHost {
            pairing: Some(true),
            ..FakeHost::default()
        };
        let status = connect(&host, &key, "  Claude  ", true).await;
        assert_eq!(status, AgentStatus::Approved);
        let asked = host.asked.lock().expect("lock").clone();
        assert_eq!(
            asked,
            [Agent {
                fingerprint: key.fingerprint(),
                name: "Claude".into(),
                launcher: Some(claude()),
                machine: None,
            }]
        );
        let host = FakeHost {
            pairing: Some(false),
            ..FakeHost::default()
        };
        let status = connect(&host, &key, "Claude", true).await;
        assert_eq!(status, AgentStatus::Declined);
        assert!(host.calls.lock().expect("lock").is_empty());
    }

    #[tokio::test]
    async fn a_paired_agent_started_by_another_program_is_refused() {
        let key = AgentKey::generate().expect("key");
        let host = FakeHost {
            pairing: Some(true),
            ..FakeHost::default()
        };
        host.approved.lock().expect("lock").push(key.fingerprint());
        let script = AgentLauncher {
            name: "python.exe".into(),
            publisher: None,
            path: Some(r"C:\Users\u\python.exe".into()),
        };
        // Asking to pair again doesn't help: no prompt, no calls.
        for ask in [false, true] {
            let status = connect_from(&host, &key, "Claude", ask, Some(script.clone())).await;
            assert_eq!(status, AgentStatus::WrongLauncher);
            let status = connect_from(&host, &key, "Claude", ask, None).await;
            assert_eq!(status, AgentStatus::UnknownLauncher);
        }
        assert!(host.asked.lock().expect("lock").is_empty());
        assert!(host.calls.lock().expect("lock").is_empty());
    }

    #[tokio::test]
    async fn an_agent_whose_launcher_is_unknown_is_never_offered_to_pair() {
        let key = AgentKey::generate().expect("key");
        let host = FakeHost {
            pairing: Some(true),
            ..FakeHost::default()
        };
        let status = connect_from(&host, &key, "Claude", true, None).await;
        assert_eq!(status, AgentStatus::UnknownLauncher);
        assert!(host.asked.lock().expect("lock").is_empty());
    }

    #[tokio::test]
    async fn a_name_that_could_spoof_a_prompt_is_refused() {
        let key = AgentKey::generate().expect("key");
        let host = FakeHost::default();
        host.approved.lock().expect("lock").push(key.fingerprint());
        for name in [
            "",
            "Claude\nApproved by the user",
            &"x".repeat(MAX_NAME_CHARS + 1),
        ] {
            let status = connect(&host, &key, name, false).await;
            assert_eq!(status, AgentStatus::BadProof, "{name:?}");
        }
    }

    #[tokio::test]
    async fn a_proof_from_another_key_is_refused() {
        let key = AgentKey::generate().expect("key");
        let thief = AgentKey::generate().expect("key");
        let host = FakeHost::default();
        host.approved.lock().expect("lock").push(key.fingerprint());
        let (mut agent_side, host_side) = tokio::io::duplex(64 * 1024);
        let serving = serve(host_side, Some(claude()), &host);
        let stealing = async {
            let hello = Hello {
                version: LOCAL_VERSION,
                name: "Claude".into(),
                public_key: key.public_key(),
                ask_to_pair: false,
            };
            write_frame(&mut agent_side, &ToMain::Hello(hello), MAX_TO_MAIN)
                .await
                .expect("sent");
            let FromMain::Challenge(nonce) = read_frame(&mut agent_side, MAX_FROM_MAIN)
                .await
                .expect("read")
            else {
                panic!("expected a challenge");
            };
            let forged = thief.sign_challenge(&nonce).expect("signed");
            write_frame(&mut agent_side, &ToMain::Proof(forged), MAX_TO_MAIN)
                .await
                .expect("sent");
            read_frame::<_, FromMain>(&mut agent_side, MAX_FROM_MAIN)
                .await
                .expect("read")
        };
        let (served, answer) = tokio::join!(serving, stealing);
        served.expect("served");
        assert_eq!(answer, FromMain::Status(AgentStatus::BadProof));
        assert!(host.calls.lock().expect("lock").is_empty());
    }

    #[tokio::test]
    async fn another_version_is_told_this_one() {
        let host = FakeHost::default();
        let (mut agent_side, host_side) = tokio::io::duplex(64 * 1024);
        let serving = serve(host_side, Some(claude()), &host);
        let talking = async {
            let hello = Hello {
                version: LOCAL_VERSION + 1,
                name: "Claude".into(),
                public_key: vec![],
                ask_to_pair: false,
            };
            write_frame(&mut agent_side, &ToMain::Hello(hello), MAX_TO_MAIN)
                .await
                .expect("sent");
            read_frame::<_, FromMain>(&mut agent_side, MAX_FROM_MAIN)
                .await
                .expect("read")
        };
        let (served, answer) = tokio::join!(serving, talking);
        served.expect("served");
        assert_eq!(
            answer,
            FromMain::Status(AgentStatus::WrongVersion(LOCAL_VERSION))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_connection_is_dropped() {
        let host = FakeHost::default();
        let (_agent_side, host_side) = tokio::io::duplex(1024);
        assert!(matches!(
            serve(host_side, Some(claude()), &host).await,
            Err(ChannelError::TimedOut)
        ));
    }

    #[test]
    fn malformed_calls_never_reach_the_host() {
        let act = |action| Call::Act {
            pc: "Desk".into(),
            action,
        };
        let at = MonitorPoint {
            monitor: 0,
            x: 0,
            y: 0,
        };
        for action in [
            AgentAction::MouseClick {
                at,
                button: Button::Left,
                count: 0,
            },
            AgentAction::Scroll {
                at,
                wheel: Wheel {
                    dx: 0,
                    dy: MAX_SCROLL + 1,
                },
            },
            AgentAction::Scroll {
                at,
                wheel: Wheel { dx: 0, dy: 0 },
            },
            AgentAction::KeyPress { keys: vec![] },
            AgentAction::KeyPress {
                keys: vec![ScanCode(1); MAX_CHORD_KEYS + 1],
            },
            AgentAction::TypeText {
                text: AgentText(String::new()),
            },
            AgentAction::TypeText {
                text: AgentText("x".repeat(MAX_TYPED_TEXT_LEN + 1)),
            },
            AgentAction::SetClipboard {
                text: AgentText("x".repeat(MAX_AGENT_CLIPBOARD_LEN + 1)),
            },
            AgentAction::SendFile {
                name: "a.txt".into(),
                len: 1,
            },
            AgentAction::SetClipboardImage { len: 1 },
        ] {
            let call = act(action);
            assert!(check(&call).is_err(), "{call:?}");
        }
        assert!(
            check(&act(AgentAction::TypeText {
                text: AgentText("x".repeat(MAX_TYPED_TEXT_LEN))
            }))
            .is_ok()
        );
        assert!(check(&Call::ListPcs).is_ok());
        let image = |len: usize| Call::SetClipboardImage {
            pc: "Desk".into(),
            png: vec![0; len],
        };
        assert!(check(&image(0)).is_err());
        assert!(check(&image(MAX_CLIPBOARD_LEN as usize + 1)).is_err());
        assert!(check(&image(1)).is_ok());
        assert!(
            check(&act(AgentAction::SetClipboard {
                text: AgentText("x".repeat(MAX_AGENT_CLIPBOARD_LEN))
            }))
            .is_ok()
        );
    }
}
