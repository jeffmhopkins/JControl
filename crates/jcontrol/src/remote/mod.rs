//! `jcontrol mcp --remote`: an agent on another machine on the LAN (ADR-0024).
//!
//! It runs on a machine with no JControl desktop, such as a headless Linux server, and
//! speaks MCP on stdio to the agent's MCP client, as `jcontrol mcp` does on a PC. Its calls go
//! to one PC's QUIC endpoint over the agent connection, with the machine's own identity as the
//! TLS client certificate. Its keys are in files ([`keys`]); it finds PCs over mDNS
//! ([`find`]). Stdout carries MCP, so everything it says to a person goes to stderr.

pub(crate) mod find;
pub(crate) mod keys;
pub(crate) mod pins;

use keys::{KeyDir, MachineKey};

/// What `jcontrol mcp --remote` was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Remote {
    /// `--remote --list`: list the PCs offering to pair.
    List,
    /// `--remote <pc>`: serve MCP for the PC named `pc`.
    Serve {
        /// The PC's name, as its This PC page shows it.
        pc: String,
        /// The agent's name from `--name`, which wins over the MCP client's own.
        name: Option<String>,
    },
}

/// Runs `jcontrol mcp --remote`, and returns its exit code: 0, or 1 when it failed.
pub(crate) fn main(remote: Remote) -> i32 {
    match run(remote) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("jcontrol mcp: {e}");
            1
        }
    }
}

fn run(remote: Remote) -> Result<(), String> {
    match remote {
        Remote::List => {
            let heard = find::listen(find::LISTEN)?;
            eprintln!("{}", find::describe(&heard.named()));
            Ok(())
        }
        Remote::Serve { pc, name } => {
            let keys = KeyDir::from_env().map_err(|e| e.to_string())?;
            // Refuse before anything is read or made, naming the file and the mode it needs.
            keys.check().map_err(|e| e.to_string())?;
            let machine = jc_net::identity::Identity::load_or_create(&MachineKey(keys.clone()))
                .map_err(|e| format!("this machine's identity: {e}"))?;
            serve(&keys, &machine, &pc, name)
        }
    }
}

/// Serves MCP for the PC named `pc`. The agent connection is ADR-0024 part 1's; until its
/// messages land this says so rather than pretending to connect.
fn serve(
    _keys: &KeyDir,
    _machine: &jc_net::identity::Identity,
    pc: &str,
    _name: Option<String>,
) -> Result<(), String> {
    Err(format!(
        "can't connect to {pc}: this build has no agent connection yet (ADR-0024 part 1)"
    ))
}
