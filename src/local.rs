use crate::link::{Link, LinkError};
use runa_rt_core::RunStore;
use runa_rt_debug::{Codec, Command, DebugServer, Exchange, Message, Request};
use serde_json::Value as Json;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::time::Duration;

/// A run on this machine: served by `runa-rt debug-serve` on its socket when one is listening, else
/// carried out by `runa-rt debug-request`, one request at a time.
pub struct LocalLink {
    runa_rt: PathBuf,
    store: RunStore,
    target: LocalTarget,
}

/// How a local run is named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalTarget {
    /// The run a session drives.
    Session(String),
    /// A run by its id.
    Run(String),
}

impl LocalLink {
    /// The environment variable naming runa-rt's state directory, as runa-rt reads it.
    pub const LOCAL_STATE_ENV: &'static str = "RUNA_RT_STATE_DIR";
    /// How long a request over the socket may take: a step may run a cookbook's commands.
    pub const LOCAL_SOCKET_TIMEOUT: Duration = Duration::from_secs(600);

    /// The state directory runa-rt keeps runs in: the one given, else `RUNA_RT_STATE_DIR`, else
    /// `$XDG_STATE_HOME/runa-rt`, else `~/.local/state/runa-rt`, as runa-rt finds it.
    pub fn state_dir(given: Option<&Path>) -> PathBuf {
        given
            .map(Path::to_path_buf)
            .or_else(|| std::env::var_os(LocalLink::LOCAL_STATE_ENV).map(PathBuf::from))
            .or_else(|| {
                std::env::var_os("XDG_STATE_HOME").map(|dir| PathBuf::from(dir).join("runa-rt"))
            })
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join(".local/state/runa-rt"))
            })
            .unwrap_or_else(|| PathBuf::from(".runa-rt"))
    }

    /// The run an agent names here: the run its session drives, or a run of that id.
    ///
    /// # Returns
    ///
    /// The link, or `None` when no such session or run is kept here.
    pub fn find(runa_rt: &Path, state_dir: &Path, agent: &str) -> Option<LocalLink> {
        let store = RunStore::new(state_dir);
        let is_session = store.run_of_session(agent).ok().flatten().is_some();
        let target = if is_session {
            LocalTarget::Session(agent.to_string())
        } else if store.run_dir(agent).join(RunStore::STORE_LOG_FILE).exists() {
            LocalTarget::Run(agent.to_string())
        } else {
            return None;
        };
        Some(LocalLink {
            runa_rt: runa_rt.to_path_buf(),
            store,
            target,
        })
    }

    fn run_id(&self) -> Option<String> {
        match &self.target {
            LocalTarget::Run(run_id) => Some(run_id.clone()),
            LocalTarget::Session(session) => self.store.run_of_session(session).ok().flatten(),
        }
    }

    /// The request and a `disconnect` over the socket; what comes before the `disconnect`'s
    /// response is the request's.
    fn over_socket(&self, stream: UnixStream, request: &Request) -> Result<Exchange, LinkError> {
        let path = self.socket_path().unwrap_or_default();
        let socket_error = |source| LinkError::Socket {
            path: path.clone(),
            source,
        };
        let io_error = |source: std::io::Error| socket_error(source.into());
        stream
            .set_read_timeout(Some(LocalLink::LOCAL_SOCKET_TIMEOUT))
            .map_err(io_error)?;
        let mut writer = stream.try_clone().map_err(io_error)?;
        let disconnect = Request::new(request.seq + 1, Command::Disconnect, Json::Null);
        Codec::write(&mut writer, &Message::Request(request.clone())).map_err(socket_error)?;
        Codec::write(&mut writer, &Message::Request(disconnect.clone())).map_err(socket_error)?;
        let mut reader = BufReader::new(stream);
        let mut response = None;
        let mut list_events = Vec::new();
        loop {
            let message = Codec::read::<Message>(&mut reader)
                .map_err(socket_error)?
                .ok_or_else(|| io_error(std::io::Error::from(std::io::ErrorKind::UnexpectedEof)))?;
            match message {
                Message::Response(answer) if answer.request_seq == disconnect.seq => break,
                Message::Response(answer) if answer.request_seq == request.seq => {
                    response = Some(answer);
                }
                Message::Event(event) => list_events.push(event),
                Message::Response(_) | Message::Request(_) => {}
            }
        }
        let response = response
            .ok_or_else(|| io_error(std::io::Error::other("the server gave no response")))?;
        Ok(Exchange {
            response,
            list_events,
        })
    }

    fn by_runa_rt(&self, request: &Request) -> Result<Exchange, LinkError> {
        let text = serde_json::to_string(&Message::Request(request.clone()))?;
        let (flag, name) = match &self.target {
            LocalTarget::Session(session) => ("--session", session),
            LocalTarget::Run(run_id) => ("--run", run_id),
        };
        let output = Process::new(&self.runa_rt)
            .arg("--state-dir")
            .arg(self.store.root())
            .args(["debug-request", flag, name, "--json", &text])
            .output()
            .map_err(|source| LinkError::Spawn {
                program: self.runa_rt.clone(),
                source,
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(LinkError::RunaRt {
                message: stderr.trim().trim_start_matches("runa-rt: ").to_string(),
            });
        }
        Ok(serde_json::from_slice(&output.stdout)?)
    }

    fn socket_path(&self) -> Option<PathBuf> {
        self.run_id()
            .map(|run_id| DebugServer::socket_path(&self.store, &run_id))
    }
}

impl Link for LocalLink {
    fn exchange(&mut self, request: &Request) -> Result<Exchange, LinkError> {
        match self
            .socket_path()
            .and_then(|path| UnixStream::connect(path).ok())
        {
            Some(stream) => self.over_socket(stream, request),
            None => self.by_runa_rt(request),
        }
    }

    fn local_session(&self) -> Option<String> {
        match &self.target {
            LocalTarget::Session(session) => Some(session.clone()),
            LocalTarget::Run(run_id) => self
                .store
                .open(run_id)
                .ok()
                .and_then(|run| run.machine.state().session_id.clone()),
        }
    }
}
