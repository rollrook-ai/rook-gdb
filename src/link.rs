use runa_rt_debug::{CodecError, Exchange, Request};
use std::path::PathBuf;

/// A way to a run's debugger: runa-rt on this machine, over its socket or one request at a time, or
/// the agent's rook, through roost.
pub trait Link {
    /// Carry one request to the run and bring back its response and the events it caused.
    ///
    /// # Errors
    ///
    /// [`LinkError`] when the request does not get there or nothing usable comes back; a request
    /// the run refuses comes back as a response with `success: false`.
    fn exchange(&mut self, request: &Request) -> Result<Exchange, LinkError>;

    /// The session whose agent's pane the run's steps are typed into, when the run is on this
    /// machine and has one; `None` for a run on another machine, whose rook types them.
    fn local_session(&self) -> Option<String>;
}

/// Why a request did not get to its run, or nothing usable came back.
#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    /// runa-rt could not be run.
    #[error("cannot run {program}: {source}")]
    Spawn {
        /// The program.
        program: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// runa-rt refused the request.
    #[error("runa-rt: {message}")]
    RunaRt {
        /// What it said.
        message: String,
    },
    /// The socket failed.
    #[error("the debug socket {path} failed: {source}")]
    Socket {
        /// The socket.
        path: PathBuf,
        /// Why.
        #[source]
        source: CodecError,
    },
    /// What came back does not read as an exchange.
    #[error("what came back does not read: {0}")]
    Unreadable(#[from] serde_json::Error),
    /// This machine is not connected to roost.
    #[error(
        "this machine is not connected to roost (no {path}); run rook connect, or debug a run on this machine"
    )]
    NotConnected {
        /// The connection file looked for.
        path: PathBuf,
    },
    /// roost could not be reached.
    #[error("cannot reach roost at {base_url}: {message}")]
    Unreachable {
        /// roost's address.
        base_url: String,
        /// Why.
        message: String,
    },
    /// roost refused the request.
    #[error("roost answered {status}: {detail}")]
    Refused {
        /// The HTTP status.
        status: u16,
        /// What it said.
        detail: String,
    },
    /// roost knows no agent by that name or id.
    #[error("roost knows no agent {agent}, and no run of that name or session is kept here")]
    NoAgent {
        /// The name given.
        agent: String,
    },
    /// The rook did not carry the request out.
    #[error("the agent's rook did not carry it out ({status}): {reason}")]
    Undelivered {
        /// The delivery's status.
        status: String,
        /// Why, as the rook said.
        reason: String,
    },
    /// The rook did not answer in time.
    #[error("the agent's rook did not answer in {seconds} s; is it online?")]
    Timeout {
        /// How long runa-gdb waited.
        seconds: u64,
    },
}
