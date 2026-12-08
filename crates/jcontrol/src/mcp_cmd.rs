//! `jcontrol mcp`: the MCP server an agent's MCP client starts (ADR-0017).
//!
//! It runs `jc-mcp`'s server on stdio, relaying to the JControl process already running for
//! this user, and keeps the agent's key in the OS credential store. Stdout carries MCP, so
//! everything it says to a person goes to stderr: on the first start, the agent's
//! fingerprint and colour squares, to compare with the pairing prompt.

use std::sync::Arc;

use jc_mcp::channel::Endpoint;
use jc_mcp::relay::AgentStatus;
use jc_mcp::run::{ChannelRelay, Notice, Store, run};
use jc_net::identity::FingerprintExt as _;
use jc_proto::msg::Fingerprint;

/// The subcommand's name: `jcontrol mcp`.
pub(crate) const SUBCOMMAND: &str = "mcp";

const USAGE: &str = "\
Usage: jcontrol mcp [--name <agent name>]

Runs JControl's MCP server on stdin and stdout, for an AI agent's MCP client to start.
It relays to the JControl already running for this user. The agent's name defaults to
the name its MCP client gives; each name has its own key and is paired separately.";

/// What the command line asked for.
#[derive(Debug, PartialEq, Eq)]
enum Args {
    Run { name: Option<String> },
    Help,
}

/// Reads the arguments after `mcp`.
fn parse(args: &[String]) -> Result<Args, String> {
    match args {
        [] => Ok(Args::Run { name: None }),
        [flag] if flag == "--help" || flag == "-h" => Ok(Args::Help),
        [flag, name] if flag == "--name" => Ok(Args::Run {
            name: Some(name.clone()),
        }),
        _ => Err(format!("unexpected arguments: {}", args.join(" "))),
    }
}

/// Runs `jcontrol mcp` with the arguments after `mcp`, and returns its exit code: 0, 1 when
/// it failed, 2 for bad arguments.
pub(crate) fn main(args: &[String]) -> i32 {
    let name = match parse(args) {
        Ok(Args::Run { name }) => name,
        Ok(Args::Help) => {
            eprintln!("{USAGE}");
            return 0;
        }
        Err(e) => {
            eprintln!("jcontrol mcp: {e}\n\n{USAGE}");
            return 2;
        }
    };
    let endpoint = match Endpoint::for_this_user() {
        Ok(endpoint) => endpoint,
        Err(e) => {
            eprintln!("jcontrol mcp: {e}");
            return 1;
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("jcontrol-mcp")
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("jcontrol mcp: couldn't start: {e}");
            return 1;
        }
    };
    let relay = Arc::new(ChannelRelay::new(
        endpoint,
        store(),
        name,
        Arc::new(|notice| eprintln!("jcontrol mcp: {}", describe(&notice))),
    ));
    match runtime.block_on(run(relay)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("jcontrol mcp: {e}");
            1
        }
    }
}

/// A notice, for a person reading the MCP client's log.
fn describe(notice: &Notice) -> String {
    match notice {
        Notice::Asking { name } => format!("asking JControl to pair \"{name}\"…"),
        Notice::Failed(why) => format!("couldn't ask to pair: {why}"),
        Notice::Standing {
            name,
            fingerprint,
            status,
        } => standing(name, &shown(fingerprint), *status),
    }
}

/// Where the agent `name`, whose fingerprint is `shown`, stands.
fn standing(name: &str, shown: &str, status: AgentStatus) -> String {
    match status {
        AgentStatus::Approved => format!("\"{name}\" ({shown}) is paired with this PC."),
        AgentStatus::PairingAsked => format!(
            "asked this PC to pair \"{name}\". Approve it in JControl's prompt if the prompt \
             shows {shown}."
        ),
        AgentStatus::PairingOff | AgentStatus::NotPaired => format!(
            "\"{name}\" ({shown}) isn't paired. Turn on Agent pairing on JControl's MCP page, \
             then restart this agent."
        ),
        AgentStatus::Declined => format!("pairing \"{name}\" ({shown}) was declined."),
        AgentStatus::WrongVersion(_) => {
            "the running JControl is another version; restart JControl.".to_owned()
        }
        AgentStatus::BadProof => format!("JControl refused the key of \"{name}\" ({shown})."),
        AgentStatus::Removed => {
            format!("\"{name}\" ({shown}) was removed on your PCs; making a new key to pair again.")
        }
        AgentStatus::WrongLauncher => format!(
            "JControl refused \"{name}\" ({shown}): it was paired from another program than \
             the one that started this agent."
        ),
        AgentStatus::UnknownLauncher => format!(
            "JControl refused \"{name}\" ({shown}): it couldn't tell which program started \
             this agent, or this jcontrol isn't the one running."
        ),
        AgentStatus::NetworkOff => format!(
            "\"{name}\" ({shown}): this PC doesn't allow agents from other machines on your \
             network. Turn on that switch on JControl's MCP page."
        ),
        AgentStatus::WrongMachine => {
            format!("JControl refused \"{name}\" ({shown}): it was paired from another machine.")
        }
    }
}

/// The short fingerprint and its colour squares' names, as the pairing prompt shows them.
fn shown(fingerprint: &Fingerprint) -> String {
    let short = fingerprint.short();
    let colours: Vec<&str> = short.swatches().iter().map(|s| s.name()).collect();
    format!("fingerprint {short}, squares {}", colours.join(", "))
}

/// The OS credential store, for the agent's key (R-SEC-001).
fn store() -> Store {
    #[cfg(target_os = "linux")]
    {
        // The Secret Service's blocking calls must run off the tokio runtime
        // (wire::pairing::OffRuntime says why).
        Arc::new(crate::wire::pairing::OffRuntime(
            crate::linux::secrets::SecretServiceStore,
        ))
    }
    #[cfg(windows)]
    {
        Arc::new(windows_store::CredentialManager)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        Arc::new(jc_core::settings::MemorySecretStore::new())
    }
}

#[cfg(windows)]
mod windows_store {
    //! The agent's key in Windows Credential Manager, through `keyring-core`'s Windows store,
    //! under the service the pairings' tag secrets use.

    use std::sync::Arc;

    use jc_core::settings::{CREDENTIAL_SERVICE, SecretStore, SecretStoreError};
    use keyring_core::{CredentialStore, Entry, Error};

    /// Windows Credential Manager: one generic credential per account.
    #[derive(Debug, Default, Clone, Copy)]
    pub(super) struct CredentialManager;

    /// A keyring error as text, never the stored bytes.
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

    fn entry(account: &str) -> Result<Entry, SecretStoreError> {
        let store: Arc<CredentialStore> = windows_native_keyring_store::Store::new()
            .map_err(|e| SecretStoreError::Unavailable(failed(&e)))?;
        Entry::new_in_store(&store, CREDENTIAL_SERVICE, account).map_err(|e| backend(account, &e))
    }

    fn backend(account: &str, err: &Error) -> SecretStoreError {
        SecretStoreError::Backend {
            account: account.to_owned(),
            source: failed(err),
        }
    }

    impl SecretStore for CredentialManager {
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
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_arguments_are_read() {
        assert_eq!(parse(&args(&[])), Ok(Args::Run { name: None }));
        assert_eq!(
            parse(&args(&["--name", "Claude Desktop"])),
            Ok(Args::Run {
                name: Some("Claude Desktop".into())
            })
        );
        assert_eq!(parse(&args(&["--help"])), Ok(Args::Help));
        assert!(parse(&args(&["--name"])).is_err());
        assert!(parse(&args(&["--port", "80"])).is_err());
    }

    #[test]
    fn the_first_start_prints_the_fingerprint_the_prompt_shows() {
        let fingerprint = Fingerprint([
            0x5B, 0x20, 0xE7, 0xD1, 0x00, 0x20, 0x40, 0xE0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ]);
        let asked = describe(&Notice::Standing {
            name: "Claude".into(),
            fingerprint,
            status: AgentStatus::PairingAsked,
        });
        assert!(
            asked.contains("fingerprint 5B20 E7D1, squares black, orange, sky blue, pink"),
            "{asked}"
        );
        let off = describe(&Notice::Standing {
            name: "Claude".into(),
            fingerprint,
            status: AgentStatus::PairingOff,
        });
        assert!(off.contains("Agent pairing"));
        assert!(
            describe(&Notice::Failed("JControl isn't running".into())).contains("isn't running")
        );
    }
}
