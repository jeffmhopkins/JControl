//! The JControl process's side of the channel: check the agent's proof, tell it where it
//! stands, ask the user to pair it when it asks and **Agent pairing** is on, then hand an
//! approved agent's calls to the [`AgentHost`], which acts on them.
//!
//! The host, `jc-core`'s agent service once wired, checks the target PC's switches on every
//! call (ADR-0015 › Decision). This side checks only what the channel can: the proof, the
//! agent's standing, and that a call is well formed.

use std::future::Future;
use std::time::Duration;

use jc_proto::msg::Fingerprint;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::oneshot;

use super::{ChannelError, MAX_FROM_MAIN, MAX_TO_MAIN, read_frame, write_frame};
use crate::agent_key::{fingerprint_of, new_challenge, verify_challenge};
use crate::keys::MAX_CHORD_KEYS;
use crate::relay::{
    AgentStatus, Call, FromMain, Hello, LOCAL_VERSION, MAX_NAME_CHARS, MAX_TEXT_CHARS, Reply,
    ToMain,
};

/// How long a new connection has to say hello and answer the challenge.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// The most clicks one `mouse_click` makes.
pub const MAX_CLICKS: u8 = 3;

/// The most notches one `scroll` turns, each way.
pub const MAX_SCROLL_NOTCHES: i32 = 50;

/// An agent that proved it holds the key behind its fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// The SHA-256 of its public key.
    pub fingerprint: Fingerprint,
    /// The name it gave, checked to be short and printable.
    pub name: String,
}

/// What the JControl process does for the channel.
pub trait AgentHost: Send + Sync {
    /// Whether `agent` is paired: [`AgentStatus::Approved`] or [`AgentStatus::NotPaired`].
    fn status(&self, agent: &Agent) -> AgentStatus;

    /// Asks the user to pair `agent`, if **Agent pairing** is on: the receiver gets `true`
    /// for Approve, and `false` for Decline or a prompt that closed unanswered. `None` when
    /// Agent pairing is off.
    fn ask_to_pair(&self, agent: &Agent) -> Option<oneshot::Receiver<bool>>;

    /// Acts on one call from an approved agent, checking the target PC's switches.
    fn call(&self, agent: &Agent, call: Call) -> impl Future<Output = Reply> + Send;
}

/// Serves one connection until `jcontrol mcp` closes it.
///
/// # Errors
///
/// [`ChannelError`] if the channel fails, the agent is too slow to prove its key, or it
/// breaks the protocol. A refused agent is not an error: it is told why, and the connection
/// ends.
pub async fn serve<S, H>(mut stream: S, host: &H) -> Result<(), ChannelError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    H: AgentHost,
{
    let handshake = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake(&mut stream));
    let (agent, ask_to_pair) = match handshake.await.map_err(|_| ChannelError::TimedOut)?? {
        Ok(found) => found,
        Err(refused) => return send_status(&mut stream, refused).await,
    };
    match host.status(&agent) {
        AgentStatus::Approved => send_status(&mut stream, AgentStatus::Approved).await?,
        _ if !ask_to_pair => return send_status(&mut stream, AgentStatus::NotPaired).await,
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
async fn handshake<S>(stream: &mut S) -> Result<Result<(Agent, bool), AgentStatus>, ChannelError>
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

/// Whether a call is well formed; `Err` says what isn't. The host still checks it against
/// the target PC's monitors and switches.
fn check(call: &Call) -> Result<(), String> {
    match call {
        Call::MouseClick { clicks, .. } if !(1..=MAX_CLICKS).contains(clicks) => {
            Err(format!("clicks must be 1 to {MAX_CLICKS}"))
        }
        Call::Scroll { dx, dy, .. }
            if dx.abs() > MAX_SCROLL_NOTCHES || dy.abs() > MAX_SCROLL_NOTCHES =>
        {
            Err(format!(
                "scroll at most {MAX_SCROLL_NOTCHES} notches each way"
            ))
        }
        Call::Scroll { dx: 0, dy: 0, .. } => Err("scroll by at least one notch".into()),
        Call::KeyPress { keys, .. } if keys.is_empty() || keys.len() > MAX_CHORD_KEYS => {
            Err(format!("press 1 to {MAX_CHORD_KEYS} keys"))
        }
        Call::TypeText { text, .. } if text.is_empty() => Err("there is no text to type".into()),
        Call::TypeText { text, .. } if text.chars().count() > MAX_TEXT_CHARS => Err(format!(
            "type at most {MAX_TEXT_CHARS} characters at a time"
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use jc_proto::msg::ScanCode;

    use super::*;
    use crate::agent_key::AgentKey;
    use crate::channel::agent::AgentConnection;

    /// A host that approves the agents it is told to, and records what it acts on.
    #[derive(Default)]
    struct FakeHost {
        approved: Mutex<Vec<Fingerprint>>,
        pairing: Option<bool>,
        asked: Mutex<Vec<Agent>>,
        calls: Mutex<Vec<Call>>,
    }

    impl AgentHost for FakeHost {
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

    async fn connect(host: &FakeHost, key: &AgentKey, name: &str, ask: bool) -> AgentStatus {
        let (agent_side, host_side) = tokio::io::duplex(64 * 1024);
        let serving = serve(host_side, host);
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
                name: "Claude".into()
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
        let serving = serve(host_side, &host);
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
        let serving = serve(host_side, &host);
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
            serve(host_side, &host).await,
            Err(ChannelError::TimedOut)
        ));
    }

    #[test]
    fn malformed_calls_never_reach_the_host() {
        let pc = || "Desk".to_owned();
        for call in [
            Call::MouseClick {
                pc: pc(),
                monitor: 0,
                at: None,
                button: jc_proto::msg::Button::Left,
                clicks: 0,
            },
            Call::Scroll {
                pc: pc(),
                monitor: 0,
                at: None,
                dx: 0,
                dy: MAX_SCROLL_NOTCHES + 1,
            },
            Call::Scroll {
                pc: pc(),
                monitor: 0,
                at: None,
                dx: 0,
                dy: 0,
            },
            Call::KeyPress {
                pc: pc(),
                keys: vec![],
            },
            Call::KeyPress {
                pc: pc(),
                keys: vec![ScanCode(1); MAX_CHORD_KEYS + 1],
            },
            Call::TypeText {
                pc: pc(),
                text: String::new(),
            },
            Call::TypeText {
                pc: pc(),
                text: "x".repeat(MAX_TEXT_CHARS + 1),
            },
        ] {
            assert!(check(&call).is_err(), "{call:?}");
        }
        assert!(
            check(&Call::TypeText {
                pc: pc(),
                text: "é".repeat(MAX_TEXT_CHARS)
            })
            .is_ok()
        );
    }
}
