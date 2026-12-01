# Commands

runa-gdb carries each command to a run as one request of the [debug protocol](protocol.md) and prints what comes back: compact text for a person, or, with `--json`, the response's `body` and the protocol `events` the command caused.

## Finding the run

Every command but `start` and `dap` names the agent it acts on. runa-gdb looks for it in this order:

1. **On this machine**: a session of that id that runa-rt drives a run for, or a run of that id, in runa-rt's state directory (`--state-dir`, else `RUNA_RT_STATE_DIR`, else `$XDG_STATE_HOME/runa-rt`, else `~/.local/state/runa-rt`). If `runa-rt debug-serve` listens on the run's socket the request goes over it; otherwise runa-gdb runs `runa-rt debug-request` (`--runa-rt`, else `RUNA_GDB_RUNA_RT`, else `runa-rt` on the path).
2. **Through roost**: the agent of that id, or the latest of that name, on the roost `rook connect` set up (`~/.config/rook/connect.json`). The request goes to the agent's rook as a `caw` message, and runa-gdb waits for its answer (`--timeout`, 60 s by default).

`--local` and `--remote` keep to one of the two. Through roost an agent sends as itself with `--as-agent` (or `ROOK_AGENT_ID`); roost lets an agent debug only a session started under runa-gdb.

## Starting

`runa-gdb start <cookbook> --name <agent> --rook <rook> --cwd <dir> [--harness codex] [--no-stop-on-entry] [--arg NAME=VALUE ...] [--args JSON] [--prompt TEXT | --prompt-file FILE] [prompt]` asks the rook, through roost, to start the harness in `<dir>` with the cookbook's program under the debugger, as an agent named `<agent>`, and waits until the rook has started it.

The program stops at entry: once the session starts, its run is stopped before its first statement, before any `@OnStart` handler or the start task, so breakpoints can be set before anything runs. The agent works on its first prompt as it would, and is handed nothing until you go on: `continue` runs to the first breakpoint, `step` stops at the first statement. `--no-stop-on-entry` runs the program straight on instead.

When the cookbook's program starts a task that takes parameters, give each a value with `--arg NAME=VALUE` (repeatable; the value is text), or all of them with `--args '{"version": "2.4", "files": ["a"], "count": 3}'`, where a string is taken as it is and any other value as its JSON text; an `--arg` wins over `--args` for its name. The spawn carries them as `args`, and the rook hands them to the run, which parses each by its parameter's annotation (`int`, `float`, `bool` from `true` or `false`, JSON for a `list` or a `dict`; an unannotated parameter stays `str`). It does not start without a value for each parameter that has no default, with a value that does not parse, or with one for a parameter the task does not take.

Every run has a prompt, the words it starts from, which its program reads as `prompt`. The session's first prompt, the last argument, is the run's prompt too; `--prompt TEXT`, or `--prompt-file FILE` for a long one (`-` reads standard input), gives the run another, which the spawn carries as `prompt` and the rook hands runa-rt as `RUNA_RT_PROMPT`. With neither, the run takes the first prompt the session's user submits.

```
$ runa-gdb start release --name ship --rook studio --cwd /src/app "Ship version 2.4."
Started claude on studio under the debugger, in /src/app, as ship (d-Qm9x3kTq).
Its program is paused at entry, before its first statement, once the session starts.
Set breakpoints with runa-gdb break ship ..., then runa-gdb continue ship (or step ship).
$ runa-gdb inspect ship
run ship-1795688652123 of cookbook release, debug mode: stopped at entry, before anything has run
```

## The prompt

`prompt <agent>` shows the run's prompt and where it came from (given at launch, the session's first prompt, or set from the debugger), as `info prompt <agent>` and `inspect` do; `prompt <agent> TEXT` (or `--file FILE`, `-` for standard input) gives it another while the run is stopped at entry, before anything has run, as the protocol's `setPrompt`. Once the run has begun its prompt is fixed, and giving another is refused. `print <agent> prompt` reads it as the program does.

```
$ runa-gdb info prompt ship
prompt: none yet; the run takes the session's first prompt
$ runa-gdb prompt ship "Ship version 2.4 tonight."
The run's prompt is now "Ship version 2.4 tonight.".
$ runa-gdb inspect ship
run ship-1795688652123 of cookbook release, debug mode: stopped at entry, before anything has run
prompt: "Ship version 2.4 tonight." (set from the debugger)
```

## Breakpoints

`break <agent> <line>` (a line of the entry), `break <agent> <file>:<line>`, `break <agent> ask` (before every question: `Ask`, `AskText`, `AskList`, `AskChoice`, `AskWindow`, `AskWindows`), `break <agent> on <event> [pattern]` (`start`, `edit`, `command`, `prompt`, `idle`, the handlers of `@OnStart`, `@OnEdit`, `@OnCommand`, `@OnPrompt`, `@OnIdle`; the pattern a glob on what set the handler off), `watch <agent> <name>`, `info breakpoints <agent>`, `delete <agent> <number>`, `clear <agent> <line>` or `clear <agent> <file>:<line>`, `list <agent> [<line> | <file>:<line> | <file>]`.

```
$ runa-gdb break ship 4
Breakpoint 1 at line 4:
     4      build(version)
$ runa-gdb break ship ask
Breakpoint 2 at every ask.
$ runa-gdb watch ship check
Watchpoint 3 on check.
$ runa-gdb info breakpoints ship
Num  What                        Hits
1    line 4                      0    build(version)
2    every ask                   0
3    watch check                 0
```

A line with no statement is refused: `runa-gdb: no statement is on line 99`.

In a cookbook of many files, a file is named by its path from the cookbook root (`optimize/diagnose.runa`), the end of that path when only one file ends so (`diagnose.runa`), or its module (`optimize.diagnose`); a bare line is the entry's, as in a program of one file. Wherever runa-gdb shows a place in another file than the entry (a breakpoint, a stop, a frame, what a thread waits on, the trace), it names the file; a place in the entry shows its line alone, as before.

```
$ runa-gdb break ship optimize/diagnose.runa:6
Breakpoint 1 at optimize/diagnose.runa line 6:
     6      Do(f"Diagnose {signal} above {threshold}.")
$ runa-gdb info breakpoints ship
Num  What                        Hits
1    optimize/diagnose.runa:6    0    Do(f"Diagnose {signal} above {threshold}.")
$ runa-gdb backtrace ship
#0  optimize.diagnose.diagnose  optimize/diagnose.runa line 6    Do(f"Diagnose {signal} above {threshold}.")
      found: str = 'memory'
      signal: str = 'memory'
#1  main                        line 6    diagnose("memory")
$ runa-gdb list ship
optimize/diagnose.runa:
     2  threshold = 0.8
     3  
     4  def diagnose(signal):
     5      found = signal
>    6      Do(f"Diagnose {signal} above {threshold}.")
     7      Do("Done diagnosing.")
```

`list` shows ten lines of a file around a line, the line the run is stopped before marked `>`: where the run is stopped when no place is given, else the line of the entry, the `file:line`, or the top of the file named.

## Going on

`step` (into the tasks a statement runs), `next` (over them), `finish` (until this task ends), `continue` (to the next breakpoint), each `<agent> [--wait [SECONDS]] [--no-type]`; `pause <agent>` stops the run before its next statement.

A stopped run leaves its agent idle. Going on either stops again at once (the run needed no agent to get there) or hands the agent a step or a question. On this machine runa-gdb types that into the agent's tmux pane, the one runa-rt's hooks last saw the run's session in (the `panes/` records in its state directory, which `runa-rt answer` reads too); through roost, the agent's rook types it. With `--no-type`, or with no such pane, runa-gdb prints it for you to hand over. Once the agent ends its turn, the run moves on and may stop again; `--wait` waits for that and prints where.

```
$ runa-gdb continue ship
question: Which version is this?
Typed it into the agent's pane %7.
$ runa-gdb continue ship --wait
$ echo built 2.4 (exit 0)
Stopped at watch 3 on check in build:
     9      Do(f"Build version {version}.")
```

## Looking

`print <agent> <expression> [--job J]`, `backtrace <agent> [--job J]`, `inspect <agent>`, `events <agent> [--after N]`.

Values show as Python's `repr()` writes them, with their Python type, as an annotated assignment writes it: `version: str = '2.4'`, `files: list = ['a.rs', 'b.rs']`, `counts: dict = {'a': 1}`, `check: ShResult = ShResult(ok=True, out='built 2.4\n', code=0)`. Frames, `context`'s globals and the trace's assignments show them so; `diff` shows the two values alone, side by side.

`print` evaluates a Python expression where the run is (the innermost frame of the agent's thread, or of `--job`'s subagent), as the program's own expressions are evaluated, on a copy of the frame, so nothing the expression does is kept: a variable, a global (of the frame's module by its own name, another module's as `module.name`), `prompt`, `error`, `subject`, `agent.model`, `agent.harness`, and fields, indexing, slicing, operators, conditional expressions, methods and built-ins over them (`check.out`, `issues[0]`, `len(files) + 1`, `counts["a"]`, `files[-1] if files else None`); f-strings and comprehensions are not read there. The words after the agent are joined by spaces and sent whole, so an expression may go unquoted where the shell leaves it alone; quote it when it holds quotes, brackets or `*` the shell would read, and put it after `--` when it starts with `-` (`print ship -- -count`). A failure shows as the run gives it (`KeyError: 'missing'`, `no variable named nothing where the run is`).

```
$ runa-gdb backtrace ship
#0  build    line 9    Do(f"Build version {version}.")
      check: ShResult = ShResult(ok=True, out='built 2.4\n', code=0)
      version: str = '2.4'
#1  release  line 4    build(version)
      version: str = '2.4'
$ runa-gdb print ship check.out
check.out: str = 'built 2.4\n'
$ runa-gdb print ship 'len(version.split(".")) + check.code'
len(version.split(".")) + check.code: int = 2
$ runa-gdb inspect ship
run ship-1795688652123 of cookbook release, debug mode: stopped at line 4 (breakpoint 1)
agent:
  #0  release  line 4    build(version)
        version: str = '2.4'
breakpoints: 1 line 4 (1 hit), 2 every ask (1 hit), 3 watch check
latest:
  #12   line 3    debugger continue
  #13   line 3    went on (continue)
  #14   line 3    told question: Which version is this?
  #15   line 3    answer "2.4" by agent: from the tag
  #16   line 3    answered "2.4" by agent: from the tag
  #17   line 3    turn ended
  #18   line 3    version: str = '2.4'
  #19   line 4    stopped (breakpoint)
```

## Changing

`set <agent> <name> <value> [--job J]` gives a variable of the innermost task a value, written as a Python literal and sent as that text: `'2.4.1'`, `3`, `2.5`, `['a', 'b']`, `{'a': 1, 'b': None}`, `(1, True)`, `True`, `None`. The run reads the literal and shows the variable as it now stands, with its type; anything that is not a literal (a name, a call, bare text such as `two`) is refused with the run's reason, and the variable keeps its value.

`answer <agent> <value> [--why W] [--job J]` answers a question in the agent's place, in JSON: `true` or `yes`, `false` or `no` for `Ask`; `["a", "b"]` for `AskList`; a string, `"text"`, for `AskText`, and for `AskChoice`, one of its options (any other is asked again); a window by its number in the list the question gives, `1`, for `AskWindow`, `[1, 3]` for `AskWindows`, and `null` for none. Text that is not JSON is taken as a string. Stopped before a question (at `break ask`, a line breakpoint or a step on it), it answers the question the run is about to put, and the agent is never asked: the run stays stopped, records the question as answered by the debugger with your reason, and goes on from there with `continue` or `step`. A question already put to the agent is answered the same way, and the run takes the answer as the agent ends its turn.

```
$ runa-gdb set ship version "'2.4.1'"
version: str = '2.4.1'
$ runa-gdb set ship files "['a.rs', 'b.rs']"
files: list = ['a.rs', 'b.rs']
$ runa-gdb answer ship yes --why "all green"
Answered Do the tests pass?: yes, in the agent's place. The run is stopped; it goes on with the answer at continue or step.
answered Do the tests pass?: yes, by debugger: all green
$ runa-gdb continue ship
step: Tag version 2.4.1.
Typed it into the agent's pane %7.
```

## Data flow

`context <agent> [--seq N | --at TASK:PC[#HIT]]` shows what the run knew at a point (the end by default): every frame's variables, what the agent was told, each answer with its reason, each command with what it printed. `fork <agent> --seq N (--answer JSON [--why W] | --set NAME=VALUE [--job J]) [--session S] [--run-id ID]` (the answer JSON as `answer` takes it, the value a Python literal as `set` takes it: `--set "version='9'"`) makes a new run that is where the run was at event N, changed, and moved on (an answer is forked at its `answer` input, the agent's or the debugger's, which `events` and `context` number; a fork at an answer the debugger gave at a stop goes on from there with the new one and hands back its next step); `diff <agent> <other run> [--base RUN]` shows where two runs part and what came of it.

```
$ runa-gdb fork ship --seq 15 --answer '"2.5"' --why "the tag moved" --run-id v25
Forked run v25 from ship-1795688652123 at event #15.
$ runa-gdb diff ship v25
ship-1795688652123 and v25 share 13 events, then part:
  ship-1795688652123: #15   line 3    answer "2.4" by agent: from the tag
  v25: #15   line 3    answer "2.5" by fork: the tag moved
  ship-1795688652123 told step: Build version 2.4.1.
  ship-1795688652123 told question: Do the tests pass?
  ship-1795688652123 told step: Tag version 2.4.
  ship-1795688652123 answered Which version is this? -> "2.4"
  ship-1795688652123 answered Do the tests pass? -> yes
  v25 answered Which version is this? -> "2.5"
variables that end up different:
  release.version: '2.4' | unset
status: waiting on the agent | waiting on the agent
time after parting: 192 ms | 0 ms
```

## The agent's context

`agent <agent> [--seq N | --at TASK:PC[#HIT]] [--job J] [--limit N] [--memory-only | --context-only]` shows what the agent itself worked from at a point (the end by default): its conversation, read from the transcript its harness writes, as it stood then, and the instruction and memory files its harness loads for the project (`CLAUDE.md`, `CLAUDE.local.md`, `.claude/rules`, auto memory for Claude Code; `AGENTS.md` for Codex), with the skills installed. Each entry shows its place in the conversation, its role and its text; the steps the program handed the agent are marked `(the program's)`, and entries a compaction has since summed up are dimmed (in a terminal; elsewhere a line after them says so). `--job` shows a job's subagent, `--limit` how many of the latest entries (200 by default), and `--memory-only` or `--context-only` one of the two parts. When the transcript cannot be read, it says why first and still shows the memory.

```
$ runa-gdb agent ship --context-only
claude agent on claude-opus-5-5, after event #19: 48211 tokens in its context window
transcript /home/u/.claude/projects/-src-app/5b1c….jsonl
(37 earlier entries left out)
[37] user
    Ship version 2.4.
[38] system  (the program's)
    Stop hook feedback:
    [cookbook release, line 4] Build version 2.4.
[39] toolCall Bash
    make build VERSION=2.4
[40] toolResult Bash
    built 2.4
$ runa-gdb agent ship --memory-only
user     /home/u/.claude/CLAUDE.md (812 bytes)
    Keep commits to one line.
project  /src/app/CLAUDE.md (5120 bytes)
    …
skills:
  release              Cut a release of the app
```

## For an editor

`runa-gdb dap` speaks the Debug Adapter Protocol on stdin and stdout. It answers `initialize` itself; `attach` with `{"agent": "<name>"}` finds the run as any command does, on this machine or through roost, and from then every request goes to the run and every event it writes comes back within a second. `attach` with `"stopOnEntry": false` also goes on with a run stopped at entry, as `continue` would. An editor extension runs it as its debug adapter executable, with an attach configuration naming the agent:

```json
{"type": "runa", "request": "attach", "name": "Debug ship", "agent": "ship"}
```

Every frame's scopes also hold `Agent`: the agent's `model`, its `context` (each entry of its conversation) and its `memory` (each file), as they are now. Line breakpoints are DAP's; `ask` and event breakpoints are the exception filters `ask` and `event` (its condition `edit CHANGELOG.md`); watches are data breakpoints. [protocol.md](protocol.md) has the whole mapping.
