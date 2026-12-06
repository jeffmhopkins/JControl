//! `jcontrol mcp`'s side of the channel: prove the agent's key, learn where it stands, then
//! send calls one at a time.

use tokio::io::{AsyncRead, AsyncWrite};

use super::{ChannelError, MAX_FROM_MAIN, MAX_TO_MAIN, read_frame, write_frame};
use crate::agent_key::AgentKey;
use crate::relay::{AgentStatus, Call, FromMain, Hello, LOCAL_VERSION, Reply, ToMain};

/// A connection to the JControl process on which the agent has proved its key.
#[derive(Debug)]
pub struct AgentConnection<S> {
    stream: S,
}

impl<S: AsyncRead + AsyncWrite + Unpin> AgentConnection<S> {
    /// Says hello as the agent `name` with `key`, answers the challenge, and returns the
    /// connection with where the agent stands.
    ///
    /// # Errors
    ///
    /// [`ChannelError`] if the channel fails or the process answers out of turn.
    pub async fn open(
        mut stream: S,
        key: &AgentKey,
        name: &str,
        ask_to_pair: bool,
    ) -> Result<(Self, AgentStatus), ChannelError> {
        let hello = Hello {
            version: LOCAL_VERSION,
            name: name.to_owned(),
            public_key: key.public_key(),
            ask_to_pair,
        };
        write_frame(&mut stream, &ToMain::Hello(hello), MAX_TO_MAIN).await?;
        let nonce = match read_frame(&mut stream, MAX_FROM_MAIN).await? {
            FromMain::Challenge(nonce) => nonce,
            // A process of another version, or one that refused the hello, answers at once.
            FromMain::Status(status) => return Ok((Self { stream }, status)),
            FromMain::Reply(_) => {
                return Err(ChannelError::Protocol("a reply before the challenge"));
            }
        };
        let proof = key
            .sign_challenge(&nonce)
            .map_err(|_| ChannelError::Protocol("the agent key couldn't sign"))?;
        write_frame(&mut stream, &ToMain::Proof(proof), MAX_TO_MAIN).await?;
        let mut connection = Self { stream };
        let status = connection.next_status().await?;
        Ok((connection, status))
    }

    /// The next status: after [`AgentStatus::PairingAsked`], the user's answer.
    ///
    /// # Errors
    ///
    /// [`ChannelError`] if the channel fails or the process sends something else.
    pub async fn next_status(&mut self) -> Result<AgentStatus, ChannelError> {
        match read_frame(&mut self.stream, MAX_FROM_MAIN).await? {
            FromMain::Status(status) => Ok(status),
            _ => Err(ChannelError::Protocol("expected a status")),
        }
    }

    /// Sends one call and waits for its reply. Only an approved agent's calls are answered.
    ///
    /// # Errors
    ///
    /// [`ChannelError`] if the channel fails or the process answers out of turn.
    pub async fn call(&mut self, call: Call) -> Result<Reply, ChannelError> {
        write_frame(&mut self.stream, &ToMain::Call(call), MAX_TO_MAIN).await?;
        match read_frame(&mut self.stream, MAX_FROM_MAIN).await? {
            FromMain::Reply(reply) => Ok(reply),
            _ => Err(ChannelError::Protocol("expected a reply")),
        }
    }
}
