#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use runa_cc::compiler::Compiler;
use runa_cc::cookbook::{Cookbook, DependencyPaths};
use runa_cc::source::SourceFile;
use serde_json::{Value as Json, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A directory of its own under `/tmp`, short enough for a unix socket's path, removed when dropped.
pub struct TempDir {
    pub path: PathBuf,
}

impl TempDir {
    pub fn new() -> TempDir {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let path = PathBuf::from(format!(
            "/tmp/rgdb-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        TempDir { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// What a command printed and how it exited.
pub struct Ran {
    pub stdout: String,
    pub stderr: String,
    pub is_ok: bool,
}

/// The runa-rt binary the tests run: `RUNA_RT_BIN`, else built from the runa-rt source the
/// runa-rt-debug dependency comes from, so client and server are the same protocol.
pub fn runa_rt() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(path) = std::env::var_os("RUNA_RT_BIN") {
            return PathBuf::from(path);
        }
        let cargo = env!("CARGO");
        let metadata = Command::new(cargo)
            .args(["metadata", "--format-version", "1"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .unwrap();
        let metadata: Json = serde_json::from_slice(&metadata.stdout).unwrap();
        let manifest = metadata["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|package| package["name"] == "runa-rt-debug")
            .unwrap()["manifest_path"]
            .as_str()
            .unwrap()
            .to_string();
        let workspace = Path::new(&manifest)
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .unwrap()
            .to_path_buf();
        let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("runa-rt");
        let built = Command::new(cargo)
            .args(["build", "-q", "-p", "runa-rt", "--manifest-path"])
            .arg(workspace.join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&target)
            .status()
            .unwrap();
        assert!(built.success(), "runa-rt does not build");
        target.join("debug").join("runa-rt")
    })
}

/// A machine of a test's own: runa-rt's state, a project, a home with rook's configuration, and a
/// tmux that only records what it is asked.
pub struct Machine {
    pub root: TempDir,
}

impl Machine {
    pub fn new() -> Machine {
        let machine = Machine {
            root: TempDir::new(),
        };
        for dir in ["state", "project", "home", "config/rook"] {
            std::fs::create_dir_all(machine.root.path.join(dir)).unwrap();
        }
        let tmux = machine.root.path.join("tmux");
        std::fs::write(
            &tmux,
            "#!/bin/sh\nlog=\"$(dirname \"$0\")/tmux.log\"\nif [ \"$1\" = list-panes ]; then cat \"$(dirname \"$0\")/panes\" 2>/dev/null; exit 0; fi\necho \"$*\" >> \"$log\"\nif [ \"$1\" = load-buffer ]; then cat >> \"$log\"; echo >> \"$log\"; fi\n",
        )
        .unwrap();
        Command::new("chmod").arg("+x").arg(&tmux).status().unwrap();
        machine
    }

    pub fn state(&self) -> PathBuf {
        self.root.path.join("state")
    }

    pub fn project(&self) -> PathBuf {
        self.root.path.join("project")
    }

    /// List a pane on the fake tmux, and note it as runa-rt's hooks do for the session they saw in it.
    pub fn pane(&self, pane: &str, session: &str) {
        let socket = "/tmp/tmux-501/default";
        std::fs::write(self.root.path.join("panes"), format!("{socket} {pane}\n")).unwrap();
        let records = self.state().join("panes");
        std::fs::create_dir_all(&records).unwrap();
        let key: String = format!("{socket}{pane}")
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        std::fs::write(records.join(key), format!("{session}\n")).unwrap();
    }

    pub fn tmux_log(&self) -> String {
        std::fs::read_to_string(self.root.path.join("tmux.log")).unwrap_or_default()
    }

    /// Compile a program and start a run of it under the debugger, as the run a session drives,
    /// running straight on.
    pub fn start(&self, source: &str, session: &str) -> String {
        self.start_with(source, session, &["--no-stop-on-entry"])
    }

    /// The same, stopped at entry, as `runa-gdb start` starts one.
    pub fn start_at_entry(&self, source: &str, session: &str) -> String {
        self.start_with(source, session, &[])
    }

    fn start_with(&self, source: &str, session: &str, list_extra: &[&str]) -> String {
        let build = Compiler::build(&SourceFile::new(Some("pb.runa".to_string()), source));
        let runa_bin = build
            .runa_bin
            .unwrap_or_else(|| panic!("does not compile: {:#?}", build.analysis.list_diagnostics));
        self.start_program(&runa_bin, session, list_extra)
    }

    /// Compile a cookbook of files held in memory and start a run of it under the debugger,
    /// running straight on.
    pub fn start_cookbook(&self, list_files: &[(&str, &str)], session: &str) -> String {
        let map_files: std::collections::BTreeMap<&str, &str> =
            list_files.iter().copied().collect();
        let json = json!({ "files": map_files }).to_string();
        let build = Compiler::build_cookbook(&Cookbook::from_json(&json).unwrap());
        let runa_bin = build
            .runa_bin
            .unwrap_or_else(|| panic!("does not compile: {:#?}", build.unit.list_diagnostics));
        self.start_program(&runa_bin, session, &["--no-stop-on-entry"])
    }

    /// Compile a cookbook directory and start a run of it under the debugger, running straight
    /// on; the program, and the run.
    pub fn start_cookbook_dir(&self, root: &Path, session: &str) -> (runa_bin::RunaBin, String) {
        let paths = DependencyPaths {
            map_given: Default::default(),
            home: None,
        };
        let build = Compiler::build_cookbook(&Cookbook::from_directory(root, &paths).unwrap());
        let runa_bin = build.runa_bin.unwrap_or_else(|| {
            panic!(
                "{} does not compile: {:#?}",
                root.display(),
                build.unit.list_diagnostics
            )
        });
        let run = self.start_program(&runa_bin, session, &["--no-stop-on-entry"]);
        (runa_bin, run)
    }

    fn start_program(
        &self,
        runa_bin: &runa_bin::RunaBin,
        session: &str,
        list_extra: &[&str],
    ) -> String {
        let path = self.project().join(format!("{session}.runabin"));
        std::fs::write(&path, runa_bin.to_json().unwrap()).unwrap();
        let project = self.project();
        let mut list_args = vec![
            "run",
            "start",
            "--program",
            path.to_str().unwrap(),
            "--session",
            session,
            "--cookbook",
            "pb",
            "--project",
            project.to_str().unwrap(),
            "--mode",
            "debug",
        ];
        list_args.extend_from_slice(list_extra);
        let ran = self.runa_rt(&list_args, "");
        assert!(ran.is_ok, "the run does not start: {}", ran.stderr);
        let started: Json = serde_json::from_str(&ran.stdout).unwrap();
        started["run"].as_str().unwrap().to_string()
    }

    pub fn runa_rt(&self, list_args: &[&str], stdin: &str) -> Ran {
        let mut command = Command::new(runa_rt());
        command.arg("--state-dir").arg(self.state()).args(list_args);
        self.isolate(&mut command);
        Machine::ran(command, stdin)
    }

    /// The agent ends its turn: the Stop hook, and what it hands the agent next.
    pub fn stop(&self, session: &str) -> Option<String> {
        let payload = json!({
            "session_id": session,
            "hook_event_name": "Stop",
            "cwd": self.project(),
        });
        let ran = self.runa_rt(&["hook", "claude", "Stop"], &payload.to_string());
        assert!(ran.is_ok, "the hook failed: {}", ran.stderr);
        if ran.stdout.trim().is_empty() {
            return None;
        }
        let output: Json = serde_json::from_str(&ran.stdout).unwrap();
        output["reason"].as_str().map(str::to_string)
    }

    /// The agent edits a file: the PostToolUse hook.
    pub fn edit(&self, session: &str, file: &str) {
        let payload = json!({
            "session_id": session,
            "hook_event_name": "PostToolUse",
            "cwd": self.project(),
            "tool_name": "Edit",
            "tool_input": {"file_path": self.project().join(file)},
        });
        let ran = self.runa_rt(&["hook", "claude", "PostToolUse"], &payload.to_string());
        assert!(ran.is_ok, "the hook failed: {}", ran.stderr);
    }

    pub fn gdb(&self, list_args: &[&str]) -> Ran {
        let mut command = Command::new(env!("CARGO_BIN_EXE_runa-gdb"));
        command.args(list_args);
        self.isolate(&mut command);
        Machine::ran(command, "")
    }

    #[track_caller]
    pub fn gdb_ok(&self, list_args: &[&str]) -> String {
        let ran = self.gdb(list_args);
        assert!(
            ran.is_ok,
            "runa-gdb {list_args:?} failed: {}{}",
            ran.stderr, ran.stdout
        );
        ran.stdout
    }

    #[track_caller]
    pub fn gdb_json(&self, list_args: &[&str]) -> Json {
        let mut list_all = vec!["--json"];
        list_all.extend_from_slice(list_args);
        serde_json::from_str(&self.gdb_ok(&list_all)).unwrap()
    }

    /// A command with this machine's state, home, configuration and tmux, and none of the user's.
    pub fn isolate(&self, command: &mut Command) {
        command
            .env("RUNA_RT_STATE_DIR", self.state())
            .env("RUNA_GDB_RUNA_RT", runa_rt())
            .env("RUNA_GDB_TMUX", self.root.path.join("tmux"))
            .env("HOME", self.root.path.join("home"))
            .env("XDG_CONFIG_HOME", self.root.path.join("config"))
            .env_remove("XDG_STATE_HOME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("RUNA_RT_MODE")
            .env_remove("ROOK_CAW_MODE")
            .env_remove("RUNA_RT_STOP_ON_ENTRY")
            .env_remove("ROOK_AGENT_ID")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE");
    }

    fn ran(mut command: Command, stdin: &str) -> Ran {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        Ran {
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            is_ok: output.status.success(),
        }
    }
}

#[track_caller]
pub fn assert_has(text: &str, fragment: &str) {
    assert!(text.contains(fragment), "expected {fragment:?} in:\n{text}");
}
