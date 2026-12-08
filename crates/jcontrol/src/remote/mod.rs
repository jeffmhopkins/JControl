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
pub(crate) mod relay;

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

/// Serves MCP on stdio for the PC named `pc`, relaying each call to it over the LAN.
fn serve(
    keys: &KeyDir,
    machine: &jc_net::identity::Identity,
    pc: &str,
    name: Option<String>,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("jcontrol-mcp")
        .enable_all()
        .build()
        .map_err(|e| format!("couldn't start: {e}"))?;
    runtime.block_on(async {
        let endpoint = jc_net::transport::AgentEndpoint::client(machine)
            .map_err(|e| format!("couldn't open a network socket: {e}"))?;
        let relay = std::sync::Arc::new(relay::RemoteRelay::new(
            keys.clone(),
            endpoint,
            &machine_name(),
            pc.to_owned(),
            name,
            std::sync::Arc::new(|line: String| eprintln!("jcontrol mcp: {line}")),
        ));
        jc_mcp::run::serve_stdio(relay)
            .await
            .map_err(|e| e.to_string())
    })
}

/// This machine's name, which the PC's prompt, banner and audit log show beside its address.
fn machine_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .or_else(|_| std::fs::read_to_string("/etc/hostname"))
        .map(|name| name.chars().filter(|c| !c.is_control()).collect::<String>())
        .map(|name| name.trim().to_owned())
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Linux machine".to_owned())
}
