//! `jcontrol mcp` itself: serve MCP on stdio and relay each tool call to the JControl
//! process over the local channel.
//!
//! It holds no state of its own. Once the MCP client has started and named itself, it loads
//! the agent's key (making it on the first start), and asks the JControl process to pair it.
//! The binary reports how that goes on stderr, since stdout carries MCP ([`Notice`]).

use std::sync::{Arc, OnceLock};

use jc_core::settings::SecretStore;
use jc_proto::msg::Fingerprint;
use rmcp::ServiceExt as _;
use tokio::sync::Mutex;

use crate::agent_key::{AgentKey, key_account};
use crate::channel::agent::AgentConnection;
use crate::channel::{ChannelError, Endpoint, connect};
use crate::relay::{AgentStatus, Call, MAX_NAME_CHARS, Reply};
use crate::server::{BoxFuture, McpServer, Relay};

/// The agent's name when neither `--name` nor the MCP client gives one.
pub const DEFAULT_AGENT_NAME: &str = "MCP agent";

/// The credential store `jcontrol mcp` keeps the agent's key in.
pub type Store = Arc<dyn SecretStore + Send + Sync>;

/// How the agent's pairing went, for the binary to print.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The agent is about to ask the JControl process to pair it, so a log that stops here
    /// shows the ask began but never got an answer.
    Asking {
        /// The agent's name.
        name: String,
    },
    /// Where the agent stands with this PC, once it has proved its key.
    Standing {
        /// The agent's name.
        name: String,
        /// The agent's fingerprint, which the pairing prompt also shows.
        fingerprint: Fingerprint,
        /// Where it stands: [`AgentStatus::PairingAsked`] means the prompt is on screen,
        /// and a second notice follows with the answer.
        status: AgentStatus,
    },
    /// Pairing couldn't be asked, such as JControl not running; the message says why.
    Failed(String),
}

/// Prints a [`Notice`].
pub type Report = Arc<dyn Fn(Notice) + Send + Sync>;

/// How the ask to pair, made when the MCP client started, went: a refused call says, so the
/// agent and its user see why no prompt appeared without reading the MCP client's log.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Asked {
    /// The MCP client hasn't finished starting, so nothing was asked.
    NotYet,
    /// The ask is under way: being sent, or waiting for the user's answer.
    Asking,
    /// The ask ended with this status, or failed, saying why.
    Ended(Result<AgentStatus, String>),
}

/// The agent's name and key, made once.
struct Identity {
    name: String,
    key: AgentKey,
}

/// The relay to the running JControl process: one connection per call.
pub struct ChannelRelay {
    endpoint: Endpoint,
    store: Store,
    name: Option<String>,
    client_name: OnceLock<String>,
    identity: Mutex<Option<Arc<Identity>>>,
    asked: std::sync::Mutex<Asked>,
    report: Report,
}

impl std::fmt::Debug for ChannelRelay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelRelay")
            .field("endpoint", &self.endpoint)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl ChannelRelay {
    /// A relay to the process at `endpoint`, keeping the key in `store`. `name` is the
    /// agent's name from `--name`, which wins over the MCP client's own.
    #[must_use]
    pub fn new(endpoint: Endpoint, store: Store, name: Option<String>, report: Report) -> Self {
        Self {
            endpoint,
            store,
            name,
            client_name: OnceLock::new(),
            identity: Mutex::new(None),
            asked: std::sync::Mutex::new(Asked::NotYet),
            report,
        }
    }

    /// The agent's name and key, loaded or made on first use.
    async fn identity(&self) -> Result<Arc<Identity>, String> {
        let mut identity = self.identity.lock().await;
        if let Some(identity) = identity.as_ref() {
            return Ok(Arc::clone(identity));
        }
        let loaded = Arc::new(self.load(false).await?);
        *identity = Some(Arc::clone(&loaded));
        Ok(loaded)
    }

    /// Replaces the agent's key with a new one, for an agent whose old key was removed.
    async fn new_key(&self) -> Result<Arc<Identity>, String> {
        let mut identity = self.identity.lock().await;
        let made = Arc::new(self.load(true).await?);
        *identity = Some(Arc::clone(&made));
        Ok(made)
    }

    /// Loads the key for the agent's name, or makes it; with `fresh`, deletes the stored one
    /// first.
    async fn load(&self, fresh: bool) -> Result<Identity, String> {
        let name = agent_name(
            self.name
                .as_deref()
                .or_else(|| self.client_name.get().map(String::as_str)),
        );
        let store = Arc::clone(&self.store);
        let account_name = name.clone();
        // The credential store may block, such as on a keyring's unlock dialog.
        let key = tokio::task::spawn_blocking(move || {
            if fresh {
                store.delete(&key_account(&account_name))?;
            }
            AgentKey::load_or_create(store.as_ref(), &account_name)
        })
        .await
        .map_err(|e| format!("the agent key couldn't be loaded: {e}"))?
        .map_err(|e| format!("the agent key couldn't be loaded: {e}"))?;
        Ok(Identity { name, key })
    }

    /// Asks to pair, reporting each step, and waits for the user's answer. A key the user
    /// removed is never approved again: the agent makes a new key and asks once more.
    async fn ask_to_pair(&self) {
        self.set_asked(Asked::Asking);
        let ended = self.ask_until_answered().await;
        if let Err(why) = &ended {
            (self.report)(Notice::Failed(why.clone()));
        }
        self.set_asked(Asked::Ended(ended));
    }

    /// [`Self::ask_to_pair`]'s asks: the last status, or why asking failed.
    async fn ask_until_answered(&self) -> Result<AgentStatus, String> {
        let mut identity = self.identity().await?;
        (self.report)(Notice::Asking {
            name: identity.name.clone(),
        });
        for attempt in 0..2 {
            match self.ask_once(&identity).await? {
                AgentStatus::Removed if attempt == 0 => {}
                status => return Ok(status),
            }
            identity = self.new_key().await?;
        }
        Ok(AgentStatus::Removed)
    }

    fn set_asked(&self, asked: Asked) {
        *self
            .asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = asked;
    }

    /// What a call refused with `status` adds about the ask to pair.
    fn asked_hint(&self, status: AgentStatus) -> String {
        let asked = self
            .asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        ask_hint(&asked, status)
    }

    /// One ask to pair with `identity`, reporting each status; returns the last.
    async fn ask_once(&self, identity: &Identity) -> Result<AgentStatus, String> {
        let notice = |status| Notice::Standing {
            name: identity.name.clone(),
            fingerprint: identity.key.fingerprint(),
            status,
        };
        let stream = connect(&self.endpoint).await.map_err(|e| e.to_string())?;
        let (mut connection, mut status) =
            AgentConnection::open(stream, &identity.key, &identity.name, true)
                .await
                .map_err(|e| e.to_string())?;
        (self.report)(notice(status));
        if status == AgentStatus::PairingAsked {
            self.set_asked(Asked::Asking);
        }
        while status == AgentStatus::PairingAsked {
            status = connection.next_status().await.map_err(|e| e.to_string())?;
            (self.report)(notice(status));
        }
        Ok(status)
    }
}

impl Relay for ChannelRelay {
    fn started(self: Arc<Self>, client_name: &str) {
        let _ = self.client_name.set(client_name.to_owned());
        tokio::spawn(async move { self.ask_to_pair().await });
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Result<Reply, String>> {
        Box::pin(async move {
            let identity = self.identity().await?;
            let stream = connect(&self.endpoint).await.map_err(|e| why_not(&e))?;
            let (mut connection, status) =
                AgentConnection::open(stream, &identity.key, &identity.name, false)
                    .await
                    .map_err(|e| why_not(&e))?;
            if status != AgentStatus::Approved {
                return Err(format!(
                    "{}{}",
                    not_approved(status),
                    self.asked_hint(status)
                ));
            }
            connection.call(call).await.map_err(|e| why_not(&e))
        })
    }
}

/// The agent's name: the one given, cut to what the process accepts, or the default.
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

/// What a refused call adds about the ask to pair made at start, after `asked`, when the
/// call was refused with `status`: empty when it would only repeat the refusal.
fn ask_hint(asked: &Asked, status: AgentStatus) -> String {
    match asked {
        Asked::NotYet => " (this MCP server hasn't asked to pair yet: its MCP client never \
                          finished starting it)"
            .to_owned(),
        Asked::Asking if status == AgentStatus::PairingAsked => String::new(),
        Asked::Asking => {
            " (its ask to pair, made when this MCP server started, is still waiting for \
             JControl)"
                .to_owned()
        }
        Asked::Ended(Err(why)) => {
            format!(" (its ask to pair, made when this MCP server started, failed: {why})")
        }
        Asked::Ended(Ok(asked)) if *asked == status => String::new(),
        Asked::Ended(Ok(AgentStatus::PairingOff)) => " (Agent pairing was off when this MCP \
                                                       server asked to pair)"
            .to_owned(),
        Asked::Ended(Ok(asked)) => format!(
            " (when this MCP server started and asked to pair, JControl answered: {})",
            ask_answer(*asked)
        ),
    }
}

/// What JControl's answer to an ask to pair means, in a few words.
fn ask_answer(status: AgentStatus) -> String {
    match status {
        AgentStatus::Approved => "approved".to_owned(),
        AgentStatus::Declined => "the user declined, or the prompt closed".to_owned(),
        other => not_approved(other),
    }
}

/// What the agent is told when the channel fails.
fn why_not(e: &ChannelError) -> String {
    match e {
        ChannelError::NotRunning => {
            "JControl isn't running on this PC; ask the user to start it".to_owned()
        }
        ChannelError::Elevated => "JControl is running as administrator, so this MCP server, \
             which isn't, can't reach it; ask the user to quit JControl from its tray menu and \
             start it again from the Start menu, not as administrator"
            .to_owned(),
        other => format!("couldn't reach JControl: {other}"),
    }
}

/// What the agent is told when it isn't approved.
pub fn not_approved(status: AgentStatus) -> String {
    match status {
        AgentStatus::Approved => String::new(),
        AgentStatus::NotPaired | AgentStatus::PairingOff | AgentStatus::Declined => {
            "this agent isn't paired with this PC: ask the user to turn on Agent pairing on \
             JControl's MCP page, then restart this MCP server and approve the prompt"
                .to_owned()
        }
        AgentStatus::PairingAsked => {
            "the user hasn't answered the pairing prompt on this PC yet".to_owned()
        }
        AgentStatus::WrongVersion(_) => {
            "this jcontrol mcp is from another JControl version than the one running; \
             ask the user to restart JControl"
                .to_owned()
        }
        AgentStatus::BadProof => "JControl refused this agent's key".to_owned(),
        AgentStatus::Removed => {
            "this agent was removed from the user's PCs: restart this MCP server to pair it \
             again"
                .to_owned()
        }
        AgentStatus::WrongLauncher => {
            "JControl refused this agent: it was paired from another program than the one \
             that started this MCP server. Start it from the MCP client it was paired from, \
             or remove the agent on JControl's MCP page and pair it again"
                .to_owned()
        }
        AgentStatus::UnknownLauncher => {
            "JControl refused this agent: it couldn't tell which program started this MCP \
             server. Start it from the MCP client, with the jcontrol that is running"
                .to_owned()
        }
        AgentStatus::NetworkOff => {
            "that PC doesn't take agents from other machines on the network: ask the user to \
             turn on \"Agents from other machines on my network\" on JControl's MCP page there"
                .to_owned()
        }
        AgentStatus::WrongMachine => {
            "that PC refused this agent: it was approved from another machine. Remove it on \
             JControl's MCP page and pair it again from this one"
                .to_owned()
        }
    }
}

/// Why `jcontrol mcp` stopped.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RunError {
    /// The MCP client never finished starting.
    #[error("the MCP client didn't start: {0}")]
    Start(String),
    /// The MCP session ended with an error.
    #[error("the MCP session failed: {0}")]
    Session(String),
}

/// Serves MCP on stdin and stdout until the client closes them.
///
/// # Errors
///
/// [`RunError`] if the client never starts or the session fails.
pub async fn run(relay: Arc<ChannelRelay>) -> Result<(), RunError> {
    serve_stdio(relay).await
}

/// Serves MCP on stdin and stdout over any relay, until the client closes them:
/// `jcontrol mcp --remote` passes its relay to a PC on the LAN (ADR-0024).
///
/// # Errors
///
/// [`RunError`] if the client never starts or the session fails.
pub async fn serve_stdio(relay: Arc<dyn Relay>) -> Result<(), RunError> {
    let server = McpServer::new(relay);
    let service = server
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|e| RunError::Start(e.to_string()))?;
    service
        .waiting()
        .await
        .map_err(|e| RunError::Session(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_name_is_cleaned_and_falls_back() {
        assert_eq!(agent_name(Some("claude-ai")), "claude-ai");
        assert_eq!(agent_name(Some("  Claude\nCode ")), "ClaudeCode");
        assert_eq!(agent_name(Some("")), DEFAULT_AGENT_NAME);
        assert_eq!(agent_name(None), DEFAULT_AGENT_NAME);
        assert_eq!(
            agent_name(Some(&"x".repeat(100))).chars().count(),
            MAX_NAME_CHARS
        );
    }

    #[test]
    fn every_refusal_tells_the_agent_what_to_do() {
        for status in [
            AgentStatus::NotPaired,
            AgentStatus::PairingOff,
            AgentStatus::Declined,
            AgentStatus::PairingAsked,
            AgentStatus::WrongVersion(2),
            AgentStatus::BadProof,
            AgentStatus::WrongLauncher,
            AgentStatus::UnknownLauncher,
        ] {
            assert!(!not_approved(status).is_empty(), "{status:?}");
        }
        assert!(why_not(&ChannelError::NotRunning).contains("isn't running"));
        assert!(why_not(&ChannelError::Elevated).contains("running as administrator"));
        assert!(!why_not(&ChannelError::Elevated).contains("local channel failed"));
    }

    #[test]
    fn a_refused_call_says_how_the_ask_to_pair_went() {
        let not_paired = AgentStatus::NotPaired;
        assert!(ask_hint(&Asked::NotYet, not_paired).contains("hasn't asked"));
        assert!(ask_hint(&Asked::Asking, not_paired).contains("still waiting"));
        assert_eq!(ask_hint(&Asked::Asking, AgentStatus::PairingAsked), "");
        let failed = Asked::Ended(Err("couldn't reach JControl: Access is denied".into()));
        assert!(ask_hint(&failed, not_paired).contains("Access is denied"));
        let unknown = Asked::Ended(Ok(AgentStatus::UnknownLauncher));
        assert!(
            ask_hint(&unknown, not_paired).contains("couldn't tell which program started"),
            "{}",
            ask_hint(&unknown, not_paired)
        );
        assert!(ask_hint(&Asked::Ended(Ok(AgentStatus::PairingOff)), not_paired).contains("off"));
        assert!(
            ask_hint(&Asked::Ended(Ok(AgentStatus::Declined)), not_paired).contains("declined")
        );
        assert_eq!(ask_hint(&Asked::Ended(Ok(not_paired)), not_paired), "");
    }

    /// The whole relay on a real socket: pairing on start, then a stateless call.
    #[cfg(unix)]
    mod over_a_socket {
        use std::sync::Mutex;
        use std::time::Duration;

        use jc_core::settings::MemorySecretStore;
        use tokio::sync::oneshot;

        use super::*;
        use crate::agent_key::key_account;
        use crate::channel::Listener;
        use crate::channel::host::{Agent, AgentHost, serve};

        /// The MCP client the tests' `jcontrol mcp` is started by.
        fn node() -> crate::channel::launcher::AgentLauncher {
            crate::channel::launcher::AgentLauncher {
                name: "node".into(),
                publisher: None,
                path: Some("/usr/bin/node".into()),
            }
        }

        /// A host whose user approves every prompt, and that answers every call.
        #[derive(Default)]
        struct Host {
            approved: Mutex<Vec<Fingerprint>>,
            calls: Mutex<Vec<(String, Call)>>,
        }

        impl AgentHost for Host {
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

            async fn call(&self, agent: &Agent, call: Call) -> Reply {
                self.calls
                    .lock()
                    .expect("lock")
                    .push((agent.name.clone(), call));
                Reply::Done
            }
        }

        #[tokio::test]
        async fn an_agent_pairs_on_start_then_its_calls_are_relayed() {
            let dir = tempfile::tempdir().expect("temp dir");
            let endpoint = Endpoint::in_dir(dir.path());
            let listener = Listener::bind(&endpoint).expect("bound");
            let host = Arc::new(Host::default());
            let serving = Arc::clone(&host);
            tokio::spawn(async move {
                loop {
                    let Ok(stream) = listener.accept().await else {
                        return;
                    };
                    let host = Arc::clone(&serving);
                    tokio::spawn(async move { serve(stream, Some(node()), host.as_ref()).await });
                }
            });
            let store = Arc::new(MemorySecretStore::new());
            let notices = Arc::new(Mutex::new(Vec::new()));
            let seen = Arc::clone(&notices);
            let relay = Arc::new(ChannelRelay::new(
                endpoint,
                Arc::clone(&store) as Store,
                None,
                Arc::new(move |n| seen.lock().expect("lock").push(n)),
            ));

            // Before pairing, a call is refused with what to do, and raises no prompt.
            let early = relay.call(Call::ListPcs).await;
            assert!(early.expect_err("not paired").contains("Agent pairing"));
            assert!(host.approved.lock().expect("lock").is_empty());

            Arc::clone(&relay).started("claude-ai");
            for _ in 0..200 {
                if notices.lock().expect("lock").len() >= 3 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let statuses: Vec<AgentStatus> = notices
                .lock()
                .expect("lock")
                .iter()
                .filter(|n| !matches!(n, Notice::Asking { .. }))
                .map(|n| match n {
                    Notice::Standing { status, .. } => *status,
                    Notice::Failed(why) => panic!("failed: {why}"),
                    Notice::Asking { .. } => unreachable!("filtered out"),
                })
                .collect();
            assert_eq!(statuses, [AgentStatus::PairingAsked, AgentStatus::Approved]);

            assert_eq!(relay.call(Call::ListPcs).await, Ok(Reply::Done));
            // The name the client gave arrived after the first call made the key, so the
            // agent keeps the default name; the key is stored under it.
            assert_eq!(
                *host.calls.lock().expect("lock"),
                [(DEFAULT_AGENT_NAME.to_owned(), Call::ListPcs)]
            );
            assert!(
                store
                    .get(&key_account(DEFAULT_AGENT_NAME))
                    .expect("read")
                    .is_some()
            );
        }

        /// The bug where the pairing prompt never appeared and every call said only "isn't
        /// paired": the ask made at start was refused, and nothing said why. Now a refused
        /// call carries JControl's answer to that ask.
        #[tokio::test]
        async fn a_refused_call_carries_the_answer_to_the_ask_made_at_start() {
            let dir = tempfile::tempdir().expect("temp dir");
            let endpoint = Endpoint::in_dir(dir.path());
            let listener = Listener::bind(&endpoint).expect("bound");
            let host = Arc::new(Host::default());
            let serving = Arc::clone(&host);
            tokio::spawn(async move {
                loop {
                    let Ok(stream) = listener.accept().await else {
                        return;
                    };
                    let host = Arc::clone(&serving);
                    // The launcher couldn't be found, so the ask is refused.
                    tokio::spawn(async move { serve(stream, None, host.as_ref()).await });
                }
            });
            let store = Arc::new(MemorySecretStore::new());
            let relay = Arc::new(ChannelRelay::new(
                endpoint,
                store as Store,
                None,
                Arc::new(|_| {}),
            ));
            relay.ask_to_pair().await;
            let refused = relay.call(Call::ListPcs).await.expect_err("not paired");
            assert!(refused.contains("isn't paired"), "{refused}");
            assert!(
                refused.contains("couldn't tell which program started"),
                "{refused}"
            );
            assert!(host.approved.lock().expect("lock").is_empty());
        }

        #[tokio::test]
        async fn a_failed_ask_says_why_on_the_next_call() {
            let dir = tempfile::tempdir().expect("temp dir");
            // Nothing listens: JControl isn't running.
            let endpoint = Endpoint::in_dir(dir.path());
            let notices = Arc::new(Mutex::new(Vec::new()));
            let seen = Arc::clone(&notices);
            let relay = Arc::new(ChannelRelay::new(
                endpoint,
                Arc::new(MemorySecretStore::new()) as Store,
                None,
                Arc::new(move |n| seen.lock().expect("lock").push(n)),
            ));
            relay.ask_to_pair().await;
            let notices = notices.lock().expect("lock").clone();
            assert!(
                matches!(notices.first(), Some(Notice::Asking { .. })),
                "{notices:?}"
            );
            assert!(
                matches!(notices.last(), Some(Notice::Failed(_))),
                "{notices:?}"
            );
        }

        /// A host on which the user removed one key: it is never approved again.
        struct RemovedOnce {
            removed: Fingerprint,
            inner: Host,
        }

        impl AgentHost for RemovedOnce {
            fn status(&self, agent: &Agent) -> AgentStatus {
                if agent.fingerprint == self.removed {
                    AgentStatus::Removed
                } else {
                    self.inner.status(agent)
                }
            }

            fn ask_to_pair(&self, agent: &Agent) -> Option<oneshot::Receiver<bool>> {
                assert_ne!(
                    agent.fingerprint, self.removed,
                    "a removed key is never asked"
                );
                self.inner.ask_to_pair(agent)
            }

            async fn call(&self, agent: &Agent, call: Call) -> Reply {
                self.inner.call(agent, call).await
            }
        }

        #[tokio::test]
        async fn a_removed_agent_pairs_again_with_a_new_key() {
            let dir = tempfile::tempdir().expect("temp dir");
            let endpoint = Endpoint::in_dir(dir.path());
            let listener = Listener::bind(&endpoint).expect("bound");
            let store = Arc::new(MemorySecretStore::new());
            let old = AgentKey::load_or_create(store.as_ref(), "Claude").expect("made");
            let host = Arc::new(RemovedOnce {
                removed: old.fingerprint(),
                inner: Host::default(),
            });
            let serving = Arc::clone(&host);
            tokio::spawn(async move {
                loop {
                    let Ok(stream) = listener.accept().await else {
                        return;
                    };
                    let host = Arc::clone(&serving);
                    tokio::spawn(async move { serve(stream, Some(node()), host.as_ref()).await });
                }
            });
            let notices = Arc::new(Mutex::new(Vec::new()));
            let seen = Arc::clone(&notices);
            let relay = Arc::new(ChannelRelay::new(
                endpoint,
                Arc::clone(&store) as Store,
                Some("Claude".into()),
                Arc::new(move |n| seen.lock().expect("lock").push(n)),
            ));
            relay.ask_to_pair().await;
            let seen: Vec<(Fingerprint, AgentStatus)> = notices
                .lock()
                .expect("lock")
                .iter()
                .filter(|n| !matches!(n, Notice::Asking { .. }))
                .map(|n| match n {
                    Notice::Standing {
                        fingerprint,
                        status,
                        ..
                    } => (*fingerprint, *status),
                    Notice::Failed(why) => panic!("failed: {why}"),
                    Notice::Asking { .. } => unreachable!("filtered out"),
                })
                .collect();
            let new = AgentKey::load_or_create(store.as_ref(), "Claude").expect("stored");
            assert_ne!(new.fingerprint(), old.fingerprint());
            assert_eq!(
                seen,
                [
                    (old.fingerprint(), AgentStatus::Removed),
                    (new.fingerprint(), AgentStatus::PairingAsked),
                    (new.fingerprint(), AgentStatus::Approved),
                ]
            );
            assert_eq!(relay.call(Call::ListPcs).await, Ok(Reply::Done));
        }

        #[tokio::test]
        async fn with_nothing_listening_the_agent_is_told_jcontrol_isnt_running() {
            let dir = tempfile::tempdir().expect("temp dir");
            let relay = ChannelRelay::new(
                Endpoint::in_dir(dir.path()),
                Arc::new(MemorySecretStore::new()),
                Some("Claude".into()),
                Arc::new(|_| {}),
            );
            let failed = relay.call(Call::ListPcs).await.expect_err("not running");
            assert!(failed.contains("isn't running"));
        }
    }
}
