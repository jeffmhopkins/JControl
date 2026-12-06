//! The MCP server: its tools, the user-only local channel, agent pairing requests and the audit log.
//!
//! An agent's MCP client starts `jcontrol mcp`, which runs [`run::run`]: an MCP server on
//! stdio ([`server`]) that relays each tool call to the running JControl process over the
//! [`channel`], as one [`relay::Call`]. The process serves its end with
//! [`channel::host::serve`]. The agent proves itself with its own key ([`agent_key`]) and
//! names keys for `key_press` as in [`keys`] (ADR-0015).
//!
//! Docs: CRATE-JC-MCP#overview
#![cfg_attr(
    windows,
    expect(
        unsafe_code,
        reason = "the named pipe's owner-only security descriptor (Win32)"
    )
)]

pub mod agent_key;
pub mod channel;
pub mod keys;
pub mod relay;
pub mod run;
pub mod server;
