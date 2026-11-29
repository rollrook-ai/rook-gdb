use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Types a run's next step into its agent's tmux pane, as rook-link does for a run debugged
/// through roost: the pane runa-rt last saw the run's session in (its `panes/` records), on the tmux
/// server runa-gdb runs under.
pub struct PaneTyper {
    tmux: PathBuf,
}

/// Why a step could not be typed.
#[derive(Debug, thiserror::Error)]
pub enum PaneError {
    /// tmux could not be run.
    #[error("cannot run {program}: {source}")]
    Spawn {
        /// The program.
        program: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// tmux refused.
    #[error("tmux {command} failed: {message}")]
    Refused {
        /// The tmux command.
        command: String,
        /// What it said.
        message: String,
    },
}

impl PaneTyper {
    /// The environment variable naming the tmux to run, `tmux` on the path by default.
    pub const PANE_TMUX_ENV: &'static str = "RUNA_GDB_TMUX";
    /// Where runa-rt notes the session its hooks last saw in each tmux pane, under its state directory.
    pub const PANE_RECORDS_DIR: &'static str = "panes";
    /// How long the pasted text settles before it is submitted.
    pub const PANE_SETTLE: Duration = Duration::from_millis(300);

    /// The typer for the tmux `RUNA_GDB_TMUX` names, or `tmux`.
    pub fn from_env() -> PaneTyper {
        PaneTyper {
            tmux: std::env::var_os(PaneTyper::PANE_TMUX_ENV)
                .map_or_else(|| PathBuf::from("tmux"), PathBuf::from),
        }
    }

    /// The pane a session's agent runs in: one of this tmux server's panes that runa-rt's hooks saw the
    /// session in, as `runa-rt answer` finds the session from the pane.
    ///
    /// # Returns
    ///
    /// The pane's id, or `None` when no pane of this server is noted with the session, or no tmux
    /// server runs.
    pub fn pane_of(&self, session_id: &str, state_dir: &Path) -> Option<String> {
        let listed = self
            .tmux(
                &["list-panes", "-a", "-F", "#{socket_path} #{pane_id}"],
                None,
            )
            .ok()?;
        listed.lines().find_map(|line| {
            let (socket, pane) = line.rsplit_once(' ')?;
            let record = state_dir
                .join(PaneTyper::PANE_RECORDS_DIR)
                .join(PaneTyper::record_key(&format!("{socket}{pane}")));
            let noted = std::fs::read_to_string(record).ok()?;
            (noted.trim() == session_id).then(|| pane.to_string())
        })
    }

    /// The file name runa-rt keeps a pane's record under: the socket and pane with every character
    /// but letters, digits, `-`, `_` and `.` made `_`, as runa-rt's `RunStore::key_of`.
    pub fn record_key(name: &str) -> String {
        name.chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || "-_.".contains(character) {
                    character
                } else {
                    '_'
                }
            })
            .collect()
    }

    /// Paste text into a pane and submit it.
    ///
    /// # Errors
    ///
    /// [`PaneError`] when tmux cannot be run or refuses.
    pub fn type_into(&self, pane: &str, text: &str) -> Result<(), PaneError> {
        let buffer = format!("runa-gdb-{}", std::process::id());
        self.tmux(&["load-buffer", "-b", &buffer, "-"], Some(text))?;
        self.tmux(
            &["paste-buffer", "-p", "-d", "-b", &buffer, "-t", pane],
            None,
        )?;
        std::thread::sleep(PaneTyper::PANE_SETTLE);
        self.tmux(&["send-keys", "-t", pane, "Enter"], None)?;
        Ok(())
    }

    fn tmux(&self, list_arguments: &[&str], stdin: Option<&str>) -> Result<String, PaneError> {
        let spawn_error = |source| PaneError::Spawn {
            program: self.tmux.clone(),
            source,
        };
        let mut child = Command::new(&self.tmux)
            .args(list_arguments)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(spawn_error)?;
        if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
            pipe.write_all(text.as_bytes()).map_err(spawn_error)?;
        }
        let output = child.wait_with_output().map_err(spawn_error)?;
        if !output.status.success() {
            return Err(PaneError::Refused {
                command: list_arguments
                    .first()
                    .copied()
                    .unwrap_or_default()
                    .to_string(),
                message: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}
