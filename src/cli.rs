use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

/// The Runa debugger: stop a cookbook's run, see where it is and what it knows, change it,
/// and fork and compare runs, on this machine or on any rook roost reaches.
#[derive(Debug, Parser)]
#[command(name = "runa-gdb", version)]
pub struct Cli {
    /// How the commands reach the run.
    #[command(flatten)]
    pub options: Options,
    /// What to do.
    #[command(subcommand)]
    pub command: Command,
}

/// How the commands reach the run, and how they print.
#[derive(Debug, Args, Clone)]
pub struct Options {
    /// Print what the run gave as JSON: the response's body and the events.
    #[arg(long, global = true)]
    pub json: bool,
    /// runa-rt's state directory for runs on this machine; else `RUNA_RT_STATE_DIR`, else
    /// `~/.local/state/runa-rt`.
    #[arg(long, global = true)]
    pub state_dir: Option<PathBuf>,
    /// The runa-rt to run for runs on this machine.
    #[arg(
        long,
        global = true,
        env = "RUNA_GDB_RUNA_RT",
        default_value = "runa-rt"
    )]
    pub runa_rt: PathBuf,
    /// Only look for the run on this machine.
    #[arg(long, global = true, conflicts_with = "remote")]
    pub local: bool,
    /// Only reach the run through roost.
    #[arg(long, global = true)]
    pub remote: bool,
    /// The agent sending the commands through roost, as Raven; else `ROOK_AGENT_ID`.
    #[arg(long, global = true, env = "ROOK_AGENT_ID")]
    pub as_agent: Option<String>,
    /// How long to wait for the agent's rook, in seconds.
    #[arg(long, global = true, default_value_t = 60)]
    pub timeout: u64,
}

/// A command. Every command but `start` and `dap` names the agent it acts on: its name or id on
/// roost, or here, a session or run runa-rt keeps.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Start a session on a rook under the debugger, as an agent of a name.
    Start(StartArgs),
    /// Set a breakpoint: `LINE` (of the entry), `FILE:LINE`, `ask`, or `on EVENT [PATTERN]`.
    Break {
        /// The agent.
        agent: String,
        /// What to stop on.
        #[arg(num_args = 1..=3, required = true)]
        list_words: Vec<String>,
    },
    /// Stop after a variable is written.
    Watch {
        /// The agent.
        agent: String,
        /// The variable.
        name: String,
    },
    /// Show something about the run: `info breakpoints`, `info prompt`.
    Info {
        /// What to show.
        what: InfoWhat,
        /// The agent.
        agent: String,
    },
    /// Remove a breakpoint by its number.
    Delete {
        /// The agent.
        agent: String,
        /// The breakpoint's number.
        id: usize,
    },
    /// Remove the breakpoints on a line: `LINE` (of the entry) or `FILE:LINE`.
    Clear {
        /// The agent.
        agent: String,
        /// The line.
        place: String,
    },
    /// Show the source around a line: `LINE` (of the entry), `FILE:LINE` or `FILE`; where the run
    /// is stopped when left out.
    List {
        /// The agent.
        agent: String,
        /// The place.
        place: Option<String>,
    },
    /// Go on to the next statement, into the tasks it runs.
    Step(ResumeArgs),
    /// Go on to the next statement of this task, over the tasks it runs.
    Next(ResumeArgs),
    /// Go on until this task ends.
    Finish(ResumeArgs),
    /// Go on to the next breakpoint.
    Continue(ResumeArgs),
    /// Stop at the next statement.
    Pause {
        /// The agent.
        agent: String,
    },
    /// Show the run's prompt, the words it starts from, or give it another before the run begins,
    /// while it is stopped at entry.
    Prompt {
        /// The agent.
        agent: String,
        /// The new prompt; the prompt is shown when left out.
        #[arg(conflicts_with = "file")]
        prompt: Option<String>,
        /// Read the new prompt from a file, `-` for standard input.
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Show the value of a Python expression where the run is, with its type: a variable, a
    /// global, `prompt`, `error`, `subject`, `agent.model`, or any expression over them, as
    /// `check.out`, `issues[0]`, `len(files) + 1` or `counts["a"]`.
    Print {
        /// The agent.
        agent: String,
        /// The expression; words after the agent are joined by spaces, so it may be left unquoted
        /// where the shell leaves it whole; after `--` when it starts with `-`.
        #[arg(required = true, num_args = 1.., value_name = "EXPRESSION")]
        list_words: Vec<String>,
        /// Read it in this job's subagent.
        #[arg(long)]
        job: Option<String>,
    },
    /// Show the tasks that led to where the run is, innermost first, with their variables.
    Backtrace {
        /// The agent.
        agent: String,
        /// Show this job's subagent.
        #[arg(long)]
        job: Option<String>,
    },
    /// Show everything: where the run is, every frame's variables, what it waits on, the
    /// breakpoints, the jobs and the latest of its trace.
    Inspect {
        /// The agent.
        agent: String,
    },
    /// Give a variable of the innermost task a value, written as a Python literal: `'2.4.1'`,
    /// `3`, `['a', 'b']`, `{'a': 1}`, `True`, `None`.
    Set {
        /// The agent.
        agent: String,
        /// The variable.
        name: String,
        /// Its value, a Python literal.
        #[arg(allow_hyphen_values = true)]
        value: String,
        /// Set it in this job's subagent.
        #[arg(long)]
        job: Option<String>,
    },
    /// Answer the question the run waits on, in the agent's place, as JSON: `true` for a judgement,
    /// `["a", "b"]` for a list, `"text"` for a text or a choice (one of its options), a window's
    /// number for a window, `[1, 3]` for windows, `null` for none.
    Answer {
        /// The agent.
        agent: String,
        /// The answer, as JSON; `yes` and `no` as true and false, other text not JSON as a string.
        value: String,
        /// Why.
        #[arg(long)]
        why: Option<String>,
        /// Answer the question of this job's subagent.
        #[arg(long)]
        job: Option<String>,
    },
    /// Show the context at a point of the run: every variable, what the agent was told, each
    /// answer with its reason, each command with what it printed.
    Context {
        /// The agent.
        agent: String,
        /// Just after this event.
        #[arg(long, conflicts_with = "at")]
        seq: Option<u64>,
        /// Just after the run was at an instruction: `TASK:PC` or `TASK:PC#HIT`.
        #[arg(long)]
        at: Option<String>,
    },
    /// Show the agent's own context window at a point of the run, as its transcript had it (the
    /// conversation, the program's steps marked, compacted-away entries dimmed), and the memory
    /// files its harness loads.
    Agent(AgentArgs),
    /// Fork the run at an event, with another answer or a variable changed, into a run of its own.
    Fork(ForkArgs),
    /// Compare the run with another: where they part and what came of it.
    Diff {
        /// The agent.
        agent: String,
        /// The run to compare it with.
        other: String,
        /// Compare this run instead of the agent's.
        #[arg(long)]
        base: Option<String>,
    },
    /// Show the run's events, as the debugger is told them.
    Events {
        /// The agent.
        agent: String,
        /// Only those after this one.
        #[arg(long, default_value_t = 0)]
        after: u64,
    },
    /// Speak the Debug Adapter Protocol on stdin and stdout, for an editor; `attach` names the
    /// agent.
    Dap,
}

/// What `info` shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum InfoWhat {
    /// The breakpoints and watches.
    Breakpoints,
    /// The run's prompt, and where it came from.
    Prompt,
}

/// What a session started under the debugger is.
#[derive(Debug, Args)]
pub struct StartArgs {
    /// The cookbook whose program to debug.
    pub cookbook: String,
    /// The agent's name, which every other command names.
    #[arg(long)]
    pub name: String,
    /// The rook to start it on.
    #[arg(long)]
    pub rook: String,
    /// The directory there, an absolute path.
    #[arg(long)]
    pub cwd: String,
    /// The harness to start.
    #[arg(long, value_enum, default_value_t = Harness::Claude)]
    pub harness: Harness,
    /// Run the program straight on, instead of stopping it before its first statement.
    #[arg(long)]
    pub no_stop_on_entry: bool,
    /// A value, as text, for a parameter of the task the cookbook's program starts, as
    /// `NAME=VALUE`, parsed by the parameter's annotation (`int`, `bool` from true or false, JSON
    /// for a list or a dict); repeatable, one for each parameter.
    #[arg(long = "arg", value_name = "NAME=VALUE")]
    pub list_args: Vec<String>,
    /// The values for the start task's parameters as a JSON object: a string as it is, any other
    /// value as its JSON text, each parsed by its parameter's annotation; an `--arg` for the same
    /// name wins.
    #[arg(long = "args", value_name = "JSON")]
    pub args_json: Option<String>,
    /// The run's prompt, the words its program reads as `prompt`; the session's first prompt when
    /// left out.
    #[arg(long, conflicts_with = "prompt_file")]
    pub prompt: Option<String>,
    /// Read the run's prompt from a file, `-` for standard input, for a long one.
    #[arg(long)]
    pub prompt_file: Option<PathBuf>,
    /// The session's first prompt.
    pub list_prompt: Vec<String>,
}

/// How a run goes on.
#[derive(Debug, Args)]
pub struct ResumeArgs {
    /// The agent.
    pub agent: String,
    /// Wait until the run stops again or ends, at most this many seconds (300 when no number).
    #[arg(long, num_args = 0..=1, default_missing_value = "300")]
    pub wait: Option<u64>,
    /// Print the step the agent is handed, without typing it into its pane.
    #[arg(long)]
    pub no_type: bool,
}

/// What of the agent's context and memory to show.
#[derive(Debug, Args)]
pub struct AgentArgs {
    /// The agent.
    pub agent: String,
    /// Just after this event.
    #[arg(long, conflicts_with = "at")]
    pub seq: Option<u64>,
    /// Just after the run was at an instruction: `TASK:PC` or `TASK:PC#HIT`.
    #[arg(long)]
    pub at: Option<String>,
    /// Show this job's subagent instead.
    #[arg(long)]
    pub job: Option<String>,
    /// At most this many conversation entries, the latest (200 by default, 1000 at most).
    #[arg(long)]
    pub limit: Option<usize>,
    /// Show only the memory files and skills.
    #[arg(long, conflicts_with = "context_only")]
    pub memory_only: bool,
    /// Show only the conversation.
    #[arg(long)]
    pub context_only: bool,
}

/// A fork to make.
#[derive(Debug, Args)]
pub struct ForkArgs {
    /// The agent.
    pub agent: String,
    /// The event to fork at: an answer to replace, or the point after which to change a variable.
    #[arg(long)]
    pub seq: u64,
    /// The new answer, as JSON, as `answer` takes it: `true`, `["a", "b"]`, `"text"` (a text or a
    /// choice), a window's number, `null`.
    #[arg(long, conflicts_with = "set")]
    pub answer: Option<String>,
    /// The new answer's reason.
    #[arg(long, default_value = "")]
    pub why: String,
    /// A variable to change: `NAME=VALUE`, the value a Python literal (`version='9'`).
    #[arg(long)]
    pub set: Option<String>,
    /// The job whose subagent the variable is in.
    #[arg(long)]
    pub job: Option<String>,
    /// The session the new run is in, which it then drives.
    #[arg(long)]
    pub session: Option<String>,
    /// The new run's id.
    #[arg(long)]
    pub run_id: Option<String>,
}

/// A harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Harness {
    /// Claude Code.
    Claude,
    /// Codex.
    Codex,
}

impl Harness {
    /// The harness's name, as roost takes it.
    pub fn name(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
        }
    }
}
