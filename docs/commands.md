# Commands

rook-gdb carries each command to a run as one request of the [debug protocol](protocol.md) and prints what comes back: compact text for a person, or, with `--json`, the response's `body` and the protocol `events` the command caused.

## Finding the run

Every command but `start` and `dap` names the agent it acts on. rook-gdb looks for it in this order:

1. **On this machine**: a session of that id that rookrt drives a run for, or a run of that id, in rookrt's state directory (`--state-dir`, else `ROOKRT_STATE_DIR`, else `$XDG_STATE_HOME/rookrt`, else `~/.local/state/rookrt`). If `rookrt debug-serve` listens on the run's socket the request goes over it; otherwise rook-gdb runs `rookrt debug-request` (`--rookrt`, else `ROOK_GDB_ROOKRT`, else `rookrt` on the path).
2. **Through roost**: the agent of that id, or the latest of that name, on the roost `rook connect` set up (`~/.config/rook/connect.json`). The request goes to the agent's rook as a `caw` message, and rook-gdb waits for its answer (`--timeout`, 60 s by default).

`--local` and `--remote` keep to one of the two. Through roost an agent sends as itself with `--as-agent` (or `ROOK_AGENT_ID`); roost lets an agent debug only a session started under rook-gdb.

## Starting

`rook-gdb start <playbook> --name <agent> --rook <rook> --cwd <dir> [--harness codex] [--no-stop-on-entry] [--arg NAME=VALUE ...] [--args JSON] [prompt]` asks the rook, through roost, to start the harness in `<dir>` with the playbook's program under the debugger, as an agent named `<agent>`, and waits until the rook has started it.

The program stops at entry: once the session starts, its run is stopped before its first statement, before any `on start` handler or the start task, so breakpoints can be set before anything runs. The agent works on its first prompt as it would, and is handed nothing until you go on: `continue` runs to the first breakpoint, `step` stops at the first statement. `--no-stop-on-entry` runs the program straight on instead.

When the playbook's program starts a task that takes parameters, give each a value with `--arg NAME=VALUE` (repeatable; the value is text), or all of them with `--args '{"version": "2.4", "files": ["a"], "signed": true}'`, whose values are strings (text), arrays of strings (lists) or booleans (yes or no); an `--arg` wins over `--args` for its name. The spawn carries them as `args`, and the rook hands them to the run, which does not start without a value for each parameter (`task release takes version; give it a value`) or with one for a parameter the task does not take.

```
$ rook-gdb start release --name ship --rook studio --cwd /src/app "Ship version 2.4."
Started claude on studio under the debugger, in /src/app, as ship (d-Qm9x3kTq).
Its program is paused at entry, before its first statement, once the session starts.
Set breakpoints with rook-gdb break ship ..., then rook-gdb continue ship (or step ship).
$ rook-gdb inspect ship
run ship-1795688652123 of playbook release, debug mode: stopped at entry, before anything has run
```

## Breakpoints

`break <agent> <line>`, `break <agent> ask`, `break <agent> on <event> [pattern]` (`start`, `edit`, `command`, `prompt`, `idle`; the pattern a glob on what set the handler off), `watch <agent> <name>`, `info breakpoints <agent>`, `delete <agent> <number>`, `clear <agent> <line>`.

```
$ rook-gdb break ship 3
Breakpoint 1 at line 3:
     3    run build(version)
$ rook-gdb break ship ask
Breakpoint 2 at every ask.
$ rook-gdb watch ship check
Watchpoint 3 on check.
$ rook-gdb info breakpoints ship
Num  What                        Hits
1    line 3                      0    run build(version)
2    every ask                   0
3    watch check                 0
```

A line with no statement is refused: `rook-gdb: no statement is on line 99`.

## Going on

`step` (into the tasks a statement runs), `next` (over them), `finish` (until this task ends), `continue` (to the next breakpoint), each `<agent> [--wait [SECONDS]] [--no-type]`; `pause <agent>` stops the run before its next statement.

A stopped run leaves its agent idle. Going on either stops again at once (the run needed no agent to get there) or hands the agent a step or a question. On this machine rook-gdb types that into the agent's tmux pane, the one rookrt's hooks last saw the run's session in (the `panes/` records in its state directory, which `rookrt answer` reads too); through roost, the agent's rook types it. With `--no-type`, or with no such pane, rook-gdb prints it for you to hand over. Once the agent ends its turn, the run moves on and may stop again; `--wait` waits for that and prints where.

```
$ rook-gdb continue ship
question: Which version is this?
Typed it into the agent's pane %7.
$ rook-gdb continue ship --wait
$ echo built 2.4 (exit 0)
Stopped at watch 3 on check in build:
     9    do "Build version {version}."
```

## Looking

`print <agent> <name> [--job J]` (a variable, a part as `check.out` or `issues[0]`, a global, `error`, `subject`, `agent.model`, `agent.harness`), `backtrace <agent> [--job J]`, `inspect <agent>`, `events <agent> [--after N]`.

```
$ rook-gdb backtrace ship
#0  build    line 9    do "Build version {version}."
      check = ok, exit 0
      version = "2.4"
#1  release  line 3    run build(version)
      version = "2.4"
$ rook-gdb print ship check.out
check.out = "built 2.4\n"
$ rook-gdb inspect ship
run ship-1795688652123 of playbook release, debug mode: stopped at line 3 (breakpoint 1)
agent:
  #0  release  line 3    run build(version)
        version = "2.4"
breakpoints: 1 line 3 (1 hit), 2 every ask (1 hit), 3 watch check
latest:
  #12   line 2    debugger continue
  #13   line 2    went on (continue)
  #14   line 2    told question: Which version is this?
  #15   line 2    answer "2.4" by agent: from the tag
  #16   line 2    answered "2.4" by agent: from the tag
  #17   line 2    turn ended
  #18   line 2    version = "2.4"
  #19   line 3    stopped (breakpoint)
```

## Changing

`set <agent> <name> <value> [--job J]` gives a variable of the innermost task a value, JSON (`"2.4.1"`, `["a", "b"]`) or bare text; `answer <agent> <value> [--why W] [--job J]` answers a question in the agent's place: `true` or `yes`, `false` or `no`, `["a", "b"]`, `"text"`. Stopped before an `ask` (at `break ask`, a line breakpoint or a step on it), it answers the question the run is about to put, and the agent is never asked: the run stays stopped, records the question as answered by the debugger with your reason, and goes on from there with `continue` or `step`. A question already put to the agent is answered the same way, and the run takes the answer as the agent ends its turn.

```
$ rook-gdb set ship version '"2.4.1"'
version = "2.4.1"
$ rook-gdb answer ship yes --why "all green"
Answered Do the tests pass?: yes, in the agent's place. The run is stopped; it goes on with the answer at continue or step.
answered Do the tests pass?: yes, by debugger: all green
$ rook-gdb continue ship
step: Tag version 2.4.1.
Typed it into the agent's pane %7.
```

## Data flow

`context <agent> [--seq N | --at TASK:PC[#HIT]]` shows what the run knew at a point (the end by default): every frame's variables, what the agent was told, each answer with its reason, each command with what it printed. `fork <agent> --seq N (--answer JSON [--why W] | --set NAME=VALUE [--job J]) [--session S] [--run-id ID]` makes a new run that is where the run was at event N, changed, and moved on (an answer is forked at its `answer` input, the agent's or the debugger's, which `events` and `context` number; a fork at an answer the debugger gave at a stop goes on from there with the new one and hands back its next step); `diff <agent> <other run> [--base RUN]` shows where two runs part and what came of it.

```
$ rook-gdb fork ship --seq 15 --answer '"2.5"' --why "the tag moved" --run-id v25
Forked run v25 from ship-1795688652123 at event #15.
$ rook-gdb diff ship v25
ship-1795688652123 and v25 share 13 events, then part:
  ship-1795688652123: #15   line 2    answer "2.4" by agent: from the tag
  v25: #15   line 2    answer "2.5" by fork: the tag moved
  ship-1795688652123 told step: Build version 2.4.1.
  ship-1795688652123 told question: Do the tests pass?
  ship-1795688652123 told step: Tag version 2.4.
  ship-1795688652123 answered Which version is this? -> "2.4"
  ship-1795688652123 answered Do the tests pass? -> yes
  v25 answered Which version is this? -> "2.5"
variables that end up different:
  release.version: "2.4" | unset
status: waiting on the agent | waiting on the agent
time after parting: 192 ms | 0 ms
```

## The agent's context

`agent <agent> [--seq N | --at TASK:PC[#HIT]] [--job J] [--limit N] [--memory-only | --context-only]` shows what the agent itself worked from at a point (the end by default): its conversation, read from the transcript its harness writes, as it stood then, and the instruction and memory files its harness loads for the project (`CLAUDE.md`, `CLAUDE.local.md`, `.claude/rules`, auto memory for Claude Code; `AGENTS.md` for Codex), with the skills installed. Each entry shows its place in the conversation, its role and its text; the steps the program handed the agent are marked `(the program's)`, and entries a compaction has since summed up are dimmed (in a terminal; elsewhere a line after them says so). `--job` shows a job's subagent, `--limit` how many of the latest entries (200 by default), and `--memory-only` or `--context-only` one of the two parts. When the transcript cannot be read, it says why first and still shows the memory.

```
$ rook-gdb agent ship --context-only
claude agent on claude-opus-5-5, after event #19: 48211 tokens in its context window
transcript /home/u/.claude/projects/-src-app/5b1c….jsonl
(37 earlier entries left out)
[37] user
    Ship version 2.4.
[38] system  (the program's)
    Stop hook feedback:
    [playbook release, line 3] Run build(version).
[39] toolCall Bash
    make build VERSION=2.4
[40] toolResult Bash
    built 2.4
$ rook-gdb agent ship --memory-only
user     /home/u/.claude/CLAUDE.md (812 bytes)
    Keep commits to one line.
project  /src/app/CLAUDE.md (5120 bytes)
    …
skills:
  release              Cut a release of the app
```

## For an editor

`rook-gdb dap` speaks the Debug Adapter Protocol on stdin and stdout. It answers `initialize` itself; `attach` with `{"agent": "<name>"}` finds the run as any command does, on this machine or through roost, and from then every request goes to the run and every event it writes comes back within a second. `attach` with `"stopOnEntry": false` also goes on with a run stopped at entry, as `continue` would. An editor extension runs it as its debug adapter executable, with an attach configuration naming the agent:

```json
{"type": "rooklang", "request": "attach", "name": "Debug ship", "agent": "ship"}
```

Every frame's scopes also hold `Agent`: the agent's `model`, its `context` (each entry of its conversation) and its `memory` (each file), as they are now. Line breakpoints are DAP's; `ask` and event breakpoints are the exception filters `ask` and `event` (its condition `edit CHANGELOG.md`); watches are data breakpoints. [protocol.md](protocol.md) has the whole mapping.
