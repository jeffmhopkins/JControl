//! `jcontrol mcp`: the MCP server an agent's MCP client starts (ADR-0017, ADR-0024).
//!
//! Without `--remote` it runs `jc-mcp`'s server on stdio, relaying to the JControl process
//! already running for this user, and keeps the agent's key in the OS credential store. With
//! `--remote <pc>`, on a machine that runs no JControl desktop, it relays to that PC over
//! the LAN instead (`crate::remote`). Stdout carries MCP, so everything it says to a person
//! goes to stderr: on the first start, the agent's fingerprint and colour squares, to compare
//! with the pairing prompt.

#[cfg(feature = "desktop")]
use std::sync::Arc;

#[cfg(feature = "desktop")]
use jc_mcp::channel::Endpoint;
#[cfg(feature = "desktop")]
use jc_mcp::relay::AgentStatus;
#[cfg(feature = "desktop")]
use jc_mcp::run::{ChannelRelay, Notice, Store, run};
#[cfg(feature = "desktop")]
use jc_net::identity::FingerprintExt as _;
#[cfg(feature = "desktop")]
use jc_proto::msg::Fingerprint;

/// The subcommand's name: `jcontrol mcp`.
pub(crate) const SUBCOMMAND: &str = "mcp";

const USAGE: &str = "\
Usage: jcontrol mcp [--name <agent name>]
       jcontrol mcp --remote <pc> [--name <agent name>]
       jcontrol mcp --remote --list

Runs JControl's MCP server on stdin and stdout, for an AI agent's MCP client to start.
It relays to the JControl already running for this user. The agent's name defaults to
the name its MCP client gives; each name has its own key and is paired separately.

With --remote, on another machine on the local network, it relays to the PC named <pc>
instead, once that PC's user approves it. Its keys are kept in files, under $JCONTROL_KEY_DIR
or $XDG_CONFIG_HOME/jcontrol (~/.config/jcontrol), readable by their owner only.
--remote --list lists the PCs offering to pair.";

/// What the command line asked for.
#[derive(Debug, PartialEq, Eq)]
enum Args {
    /// Relay to the JControl running on this PC.
    Run {
        name: Option<String>,
    },
    /// Relay to a PC on the LAN, or list them.
    Remote(Remote),
    Help,
}

/// `--remote`'s two forms.
#[derive(Debug, PartialEq, Eq)]
enum Remote {
    List,
    Serve { pc: String, name: Option<String> },
}

/// Reads the arguments after `mcp`.
fn parse(args: &[String]) -> Result<Args, String> {
    let mut name = None;
    let mut remote = None;
    let mut list = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--help" | "-h" if args.len() == 1 => return Ok(Args::Help),
            "--name" if name.is_none() => {
                name = Some(rest.next().ok_or("--name needs the agent's name")?.clone());
            }
            "--remote" if remote.is_none() => match rest.next().map(String::as_str) {
                Some("--list") => {
                    list = true;
                    remote = Some(String::new());
                }
                Some(pc) if !pc.starts_with("--") && !pc.trim().is_empty() => {
                    remote = Some(pc.to_owned());
                }
                _ => return Err("--remote needs the PC's name, or --list".to_owned()),
            },
            _ => return Err(format!("unexpected arguments: {}", args.join(" "))),
        }
    }
    match (remote, list) {
        (None, _) => Ok(Args::Run { name }),
        (Some(_), true) if name.is_some() => Err("--list takes no --name".to_owned()),
        (Some(_), true) => Ok(Args::Remote(Remote::List)),
        (Some(pc), false) => Ok(Args::Remote(Remote::Serve { pc, name })),
    }
}

/// Runs `jcontrol mcp` with the arguments after `mcp`, and returns its exit code: 0, 1 when
/// it failed, 2 for bad arguments.
pub(crate) fn main(args: &[String]) -> i32 {
    let name = match parse(args) {
        Ok(Args::Run { name }) => name,
        Ok(Args::Remote(remote)) => return remote_main(remote),
        Ok(Args::Help) => {
            eprintln!("{USAGE}");
            return 0;
        }
        Err(e) => {
            eprintln!("jcontrol mcp: {e}\n\n{USAGE}");
            return 2;
        }
    };
    local_main(name)
}

/// `jcontrol mcp --remote`, on a Unix machine (ADR-0024 › Keys on a headless machine: the
/// key files' mode checks are Unix's).
#[cfg(unix)]
fn remote_main(remote: Remote) -> i32 {
    crate::remote::main(match remote {
        Remote::List => crate::remote::Remote::List,
        Remote::Serve { pc, name } => crate::remote::Remote::Serve { pc, name },
    })
}

#[cfg(not(unix))]
fn remote_main(_: Remote) -> i32 {
    eprintln!("jcontrol mcp: --remote runs on Linux; on a PC with JControl, run jcontrol mcp");
    1
}

/// The headless build has no JControl running beside it to relay to.
#[cfg(not(feature = "desktop"))]
fn local_main(_: Option<String>) -> i32 {
    eprintln!(
        "jcontrol mcp: this is the headless build, which only relays to a PC on the network: \
         jcontrol mcp --remote <pc>\n\n{USAGE}"
    );
    2
}

/// `jcontrol mcp` on a PC: relay to the JControl running for this user.
#[cfg(feature = "desktop")]
fn local_main(name: Option<String>) -> i32 {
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
#[cfg(feature = "desktop")]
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
#[cfg(feature = "desktop")]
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
#[cfg(feature = "desktop")]
fn shown(fingerprint: &Fingerprint) -> String {
    let short = fingerprint.short();
    let colours: Vec<&str> = short.swatches().iter().map(|s| s.name()).collect();
    format!("fingerprint {short}, squares {}", colours.join(", "))
}

/// The OS credential store, for the agent's key (R-SEC-001).
#[cfg(feature = "desktop")]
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

#[cfg(all(windows, feature = "desktop"))]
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
    fn the_remote_arguments_are_read() {
        assert_eq!(
            parse(&args(&["--remote", "Desk PC"])),
            Ok(Args::Remote(Remote::Serve {
                pc: "Desk PC".into(),
                name: None
            }))
        );
        let named = Ok(Args::Remote(Remote::Serve {
            pc: "Desk PC".into(),
            name: Some("JBrain".into()),
        }));
        assert_eq!(
            parse(&args(&["--remote", "Desk PC", "--name", "JBrain"])),
            named
        );
        assert_eq!(
            parse(&args(&["--name", "JBrain", "--remote", "Desk PC"])),
            named
        );
        assert_eq!(
            parse(&args(&["--remote", "--list"])),
            Ok(Args::Remote(Remote::List))
        );
        assert!(parse(&args(&["--remote"])).is_err());
        assert!(parse(&args(&["--remote", ""])).is_err());
        assert!(parse(&args(&["--remote", "--name", "x"])).is_err());
        assert!(parse(&args(&["--remote", "a", "--remote", "b"])).is_err());
        assert!(parse(&args(&["--remote", "--list", "--name", "x"])).is_err());
        assert!(parse(&args(&["--remote", "a", "--help"])).is_err());
        assert!(USAGE.contains("--remote --list"));
    }

    #[cfg(feature = "desktop")]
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
