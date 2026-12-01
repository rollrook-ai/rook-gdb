# The debug protocol, version 1

runa-gdb and runa-rt speak a protocol shaped like the [Debug Adapter Protocol](https://microsoft.github.io/debug-adapter-protocol/specification) (DAP): the same envelope, the same framing, DAP's own requests and events for what DAP already has words for, and requests of runa-rt's own for what it has not (answering in the agent's place, the context at a point, the agent's own context window and memory, forking, diffing). A DAP client can attach to runa-rt's socket as it is; `runa-gdb dap` adds what an editor needs to find the run. The Rust types are in runa-rt's `crates/runa-rt-debug` (`protocol.rs`); runa-rt's server is `session.rs` and `server.rs` there.

## Where it runs

| Mode | Command | Carries |
|---|---|---|
| socket | `runa-rt debug-serve --run R` or `--session S` [`--socket PATH`] [`--once`] | DAP framing over a unix socket, `debug/<16 hex digits>.sock` in runa-rt's state directory (the digits are the FNV-1a hash of the run id), many connections at once; prints `{"socket": PATH, "run": R}` once listening, and with `--once` stops when its first connection ends |
| one request | `runa-rt debug-request --run R` or `--session S` `--json '<request>'` | one request; prints an exchange (below) |
| relay | `POST /v1/messages` to roost, kind `caw`, below | one request, carried to the agent's rook, which runs `runa-rt debug-request` and hands back its exchange |

Served `--session S`, the server looks up the session's run for each request, so a fork given the session is served as soon as it takes over.

## Messages

A message is DAP's: a request `{"seq", "type": "request", "command", "arguments"}`, a response `{"seq", "type": "response", "request_seq", "success", "command", "message", "body"}`, or an event `{"seq", "type": "event", "event", "body"}`. On the socket each is framed as DAP frames it, `Content-Length: N\r\n\r\n` and N bytes of JSON. A request runa-rt refuses gets `success: false` and the reason in `message`.

An **exchange** is what one request gave, in one JSON object: `{"response": {...}, "events": [...]}`, the events those the request caused, after the response. `runa-rt debug-request` prints one; a relay carries one back. On the socket the same events follow the response as messages of their own.

Events carry `logSeq`, the event of the run's log they came from. A connection that has sent `attach` is told every event the run writes from then on, whoever's input wrote it, the agent's hooks included; any other connection is told only those its own requests caused. A client without a socket catches up with `events` (below), from the last `logSeq` it saw.

## Runa on DAP

| DAP | Runa |
|---|---|
| thread | the session's own agent (id 1, `agent`), and each subagent running a job (`job j1 (task)`); ids are runa-rt's thread numbers plus one. A job run in turn is frames on the thread that started it. The run stops and goes on as one: `allThreadsStopped` and `allThreadsContinued` are always true |
| stack frame | a frame of a task or handler, innermost first; `id` is runa-rt's frame id, unique in the run; `line`, `column`, `endLine`, `endColumn` the span of its next instruction; `instructionPointerReference` is `FUNCTION:PC`, as `context` takes it; `lineText` the line's source; `file` and `source` the file it is in |
| source | one of the program's files, carried in the runa-bin's `sources`: `name` its path from the cookbook root (`optimize/diagnose.runa`), `sourceReference` 1 for the entry and one more for each file after it, read with `source` |
| scopes | `Locals` (the frame's variables that are not parameters), `Parameters` (left out when the task takes none), `Run` (`agent.harness`, `agent.model`, the frame's `error` and `subject`, and the run's `prompt`), `Agent` (below), `Globals` |
| scope `Agent` | the agent of the frame's thread, as it is now: `model`; `context` (`N entries · T tokens`), whose parts are the conversation's entries, `[index] role` with the entry's text, newest last; `memory` (`N files`), whose parts are the memory files, each by its path with its text. Marked `expensive`, as reading it reads the agent's transcript; it is what `agentContext` gives at the end |
| variable | a name's value as Python's `repr()` writes it (`'2.4'`, `3`, `['a', 'b']`, `{'a': 1}`, `True`, `None`, `ShResult(ok=True, out='ok\n', code=0)`), a job with its status and result; `type` is its Python type (`str`, `int`, `list`, `dict`, `ShResult`, `Job`, `Window`, …). A list's items (`[0]`…), a command's `ok`, `out` and `code`, a job's `status`, `result` and `error` are its parts, read with its `variablesReference` |
| line breakpoint | `break LINE` (the entry's) or `break FILE:LINE`: stops before the statements on a line of a file; `setBreakpoints`, one file at a time |
| exception filter `ask` | `break ask`: stops before every question; `setExceptionBreakpoints` with `filters: ["ask"]` |
| exception filter `event`, with a condition | `break on EVENT [PATTERN]`: stops before a handler an event sets off; `setExceptionBreakpoints` with `filterOptions: [{"filterId": "event", "condition": "edit CHANGELOG.md"}]`, one per breakpoint |
| data breakpoint | `watch NAME`: stops after a write of a variable of that name, in any frame; `dataId` is the name; `dataBreakpointInfo`, `setDataBreakpoints` |
| `stepIn`, `next`, `stepOut`, `continue`, `pause` | `step`, `next`, `finish`, `continue`, `pause` |
| `setVariable` | `set NAME VALUE` on the innermost frame of a thread, its Locals or Parameters; the value is a Python literal, sent as text (`"'2.4.1'"`, `"['a', 'b']"`, `"{'a': 1}"`), and anything else is refused |
| `evaluate` | `print EXPRESSION`: a Python expression (variables, globals, run names, fields, indexing, operators, methods and built-ins: `check.out`, `len(files) + 1`), evaluated on a copy of the frame given, else of the innermost frame of the agent's thread, or of `job`'s |

A reference (`variablesReference`) is worked out from the run, not kept, so it means the same on every connection and in `debug-request`, which keeps nothing; a part reference names its variable by its place among its scope's names, so it holds while the run stays stopped, as DAP asks.

The `set…Breakpoints` requests replace every breakpoint of their kind, as DAP's do: those not asked for are removed, those already set kept, the rest set; `setBreakpoints` only those of the file its `source` names. Each is a debugger input of its own in the run's log. A line with no statement is refused: its breakpoint comes back `verified: false` with the reason.

## Requests

DAP's:

| Request | Arguments | Body |
|---|---|---|
| `initialize` | | the capabilities: `supportsConfigurationDoneRequest`, `supportsSetVariable`, `supportsDataBreakpoints`, `supportsEvaluateForHovers`, `supportsExceptionFilterOptions`, `exceptionBreakpointFilters` (`ask`; `event`, which takes a condition); then the `initialized` event |
| `attach` | (any); `stopOnEntry: false` goes on with a run stopped at entry | none, or, when it went on, a `continue`'s body (`allThreadsContinued`, `instruction`) and its events; the connection is told every event from then on |
| `launch` | | refused: a debugged session is started with `runa-gdb start` |
| `configurationDone`, `disconnect` | | none; `disconnect` ends the connection |
| `threads` | | `threads` |
| `stackTrace` | `threadId`, `startFrame`, `levels` | `stackFrames`, `totalFrames` |
| `scopes` | `frameId` | `scopes` |
| `variables` | `variablesReference` | `variables` |
| `source` | `sourceReference`, or `source` (`sourceReference`, `name` or `path`); the entry when neither | `content`, `mimeType` (`text/x-runa`) |
| `setBreakpoints` | `source` (`sourceReference`, `name` or `path`; the entry when left out), `breakpoints`: `[{"line"}]` | `breakpoints`: `id`, `verified`, `line`, `file`, `message` |
| `setExceptionBreakpoints` | `filters`, `filterOptions` | `breakpoints` |
| `dataBreakpointInfo` | `name` | `dataId`, `description`, `accessTypes` (`write`), `canPersist` |
| `setDataBreakpoints` | `breakpoints`: `[{"dataId"}]` | `breakpoints` |
| `continue`, `next`, `stepIn`, `stepOut` | `threadId` | `allThreadsContinued`, `instruction` (below) |
| `pause` | `threadId` | none |
| `setVariable` | `variablesReference`, `name`, `value`; or `variablesReference` 0 and `job`, for the innermost frame of the agent's thread or of `job`'s | `value`, `type`, `variablesReference` |
| `evaluate` | `expression`, `frameId`, `job` | `result` (its `repr()`), `type` (its Python type), `variablesReference`, and `value` as runa-rt keeps it (`{"type": "str", "value": "prod"}`, `{"type": "list", "items": […]}`) |

runa-rt's own:

| Request | Arguments | Body |
|---|---|---|
| `inspect` | | `run`: the run as `runa-rt status --json` shows it (its `prompt`, `null` while it waits for the session's first prompt, and `prompt_by`: `launch`, `first_prompt`, `debugger` or `none`; status, threads with frames and variables, what each waits on, breakpoints, stepping, where it stopped, jobs, its last 40 events, and `entry`, the entry file's name); `lines`: the text of each line of the entry it names; `files`: the text of each line it names, file by file (`{"optimize/diagnose.runa": {"5": "…"}}`) |
| `breakpoints` | | `breakpoints` as runa-rt keeps them (`id`, `target`, `places`, `hits`), `lines`, `files`, `entry` |
| `addBreakpoint` | `target`: `{"type": "line", "line": 5}` (the entry's), `{"type": "line", "line": 5, "file": "optimize/diagnose.runa"}`, `{"type": "ask"}`, `{"type": "event", "event": "edit", "pattern": "*.md"}`, `{"type": "watch", "name": "version"}` | as `breakpoints`, with `added` |
| `removeBreakpoint` | `{"id"}`, or `{"line"}` with `file` for a file other than the entry | as `breakpoints` |
| `setPrompt` | `prompt` | `prompt`: the run's prompt now. Gives the run its prompt, or another, before it begins (in debug mode, stopped at entry); refused once anything has run |
| `answer` | `value` (JSON: `true` for a yes or no, `["a"]` for a list, `"text"` for a text or a choice, a window's number, a list of them, or `null` for none), `why`, `job` | `pending`: what the thread waits on, the answer in it; `stopped`: whether the run is stopped, so it takes the answer as it goes on rather than as the agent ends its turn |
| `context` | `seq`, or `at` (`FUNCTION:PC` or `FUNCTION:PC#HIT`), or neither for the end | the context at the point, as `runa-rt context` prints it ([runa-rt's data-flow.md](https://github.com/rollrook-ai/runa-rt/blob/main/docs/data-flow.md)) |
| `fork` | `seq`, `change` (`{"type": "answer", "value", "why"}`, `{"type": "variable", "name", "value", "job"}`, its `value` a Python literal as `setVariable` takes it, `{"type": "nothing"}`), `session`, `runId` | `run`, `parent`, `session`, `instruction` |
| `diff` | `other`, `base` (the served run by default) | the diff, as `runa-rt diff` prints it |
| `agentContext` | `seq`, or `at`, or neither for the end (as `context`); `job`, for that job's subagent; `limit`, at most this many entries (200 when left out, 1000 at most) | what the agent had in its context window at the point, and the memory its harness loads, as `runa-rt agent-context` prints it (below) |
| `events` | `afterSeq` | `events` the run wrote after it, as protocol events, and `lastSeq`; with no `afterSeq`, only `lastSeq` |

`addBreakpoint` and `removeBreakpoint` add or remove one breakpoint, so `runa-gdb break`, `watch`, `delete` and `clear` take one round trip each, through roost too; an editor uses DAP's replacing requests.

## The agent's context

`agentContext` reads the agent's own side of the run: its conversation, from the transcript its harness writes (Claude Code's session jsonl, Codex's rollout), as it stood at the point, and the instruction and memory files its harness loads for the project. runa-rt learns where they are from the agent's hooks. The body:

| Field | Is |
|---|---|
| `harness`, `model` | the harness (`claude`, `codex`); the model of the agent's last model call before the point |
| `seq`, `atMs` | the point's event and its time; transcript lines after it are left out, but at the end |
| `transcript` | the transcript read |
| `contextTokens` | what the window held at the agent's last model call before the point; `null` when unknown |
| `entries` | the latest entries, oldest first, each `{"index", "atMs", "role", "text", "tool", "isTruncated", "fromProgram", "isCompactedAway"}`: `role` one of `user`, `assistant`, `thinking`, `toolCall`, `toolResult`, `system`, `summary` (a compaction's summary); `tool` the tool of a call or result, a call's `text` its input in short; `fromProgram` a prompt runa-rt handed the agent; `isCompactedAway` an entry before the last compaction, no longer in the window as itself |
| `omitted` | how many entries before them are left out |
| `memory` | each file the harness loads, in its order: `{"scope", "path", "text", "bytes", "isTruncated", "changedAfter"}`, `scope` one of `user`, `project`, `local`, `rules`, `auto` |
| `skills` | each skill installed: `{"name", "path", "description"}` |
| `problem` | why the conversation could not be read, in one sentence (no transcript known yet, a transcript gone); `null` when it was. The request does not fail for it: the rest comes back |

The body stays under 200,000 characters, so a relay through roost carries it whole: texts are cut (an entry's to 4,000 characters, a memory file's to 16,000) and the oldest entries left out first. Which files and which transcript lines are read is in [runa-rt's data-flow.md](https://github.com/rollrook-ai/runa-rt/blob/main/docs/data-flow.md#the-agents-context-and-memory).

A file is named by its path as the runa-bin's `sources` name it, which every `file` in a reply is; a request may also name it by the end of that path when only one file ends so (`diagnose.runa`), by a longer path ending in it (an editor's absolute path), or by its module (`optimize.diagnose`). A name that fits no file, or more than one, is refused, listing the files. Every `file` beside a `line` names the file of that line; in a program of one file it is that file's name.

## Events

| Event | From the log | Body |
|---|---|---|
| `stopped` | `paused` | `reason` (`breakpoint`, `data breakpoint`, `step`, `pause`, `entry` for a run stopped as it starts and for a fork at its point), `description` in runa-rt's words (`breakpoint 2`, `watch 3 on version`, `next`, `entry`, `fork`), `threadId`, `allThreadsStopped`, `hitBreakpointIds`, `line`, `file`, `entry` (the entry file's name), `lineText`, `function` |
| `continued` | `resumed` | `threadId`, `allThreadsContinued`, `by` |
| `output` | `told` (`console`: `step: …`, `question: …`, `prompt: …`), `answered` (`console`), `prompt_set` (`console`: `prompt, by first_prompt: …`; none for a run that began with no prompt), `sh` (`stdout`: `$ command (exit 0)`), `warned` (`important`), `unanswered`, `runtime_error`, `run_failed` (`stderr`) | `category`, `output`, `line`, `file`, and `data`: the log event as runa-rt wrote it |
| `terminated` | `finished` (`status: done`; a done run goes on when a handler is set off again), `run_failed` (`failed`) | `status` |
| `thread` | `job_attached` (`started`), `job_done` (`exited`) | `reason`, `threadId` |
| `breakpoint` | `breakpoint_set` (`new`), `breakpoint_cleared` (`removed`) | `reason`, `breakpoint` |
| `initialized` | after `initialize` | |

Every other log event is left out; `context` and `inspect` read them.

## Stopping at entry

A run started in debug mode stops before its first statement, before its `@OnStart` handlers and its start task: a `stopped` event with reason `entry`, and no line or function, as nothing has run. The agent's turns end with nothing handed until a client goes on, so breakpoints can be set first. A run started with `runa-rt run start --no-stop-on-entry`, or with `RUNA_RT_STOP_ON_ENTRY=0` in its environment, runs straight on; an `attach` with `stopOnEntry: false` moves a run stopped at entry on, as `continue` would.

## Answering at a stop

`answer` answers the question a thread waits on, or, when the run is stopped before a question (`Ask`, `AskText`, …) and the question has not been put to the agent, that question: runa-rt fills it in, writes it `answered` with `by: debugger` and the reason, and leaves the run stopped (`stopped: true`), with no `told` and nothing typed. Going on (`continue`, `next`, `stepIn`, `stepOut`) then runs from the answered question as if the agent had answered it. `fork` takes the debugger's `answer` input as an answer point too; a fork there takes the new answer at the same stop and goes on, its `instruction` the step it then hands.

## Going on hands the agent a step

A run stopped leaves its agent idle. Going on (`continue`, `next`, `stepIn`, `stepOut`) runs what needs no agent, then either stops again, in the same request (a `stopped` event follows), or hands the agent its next step or question. The response's `instruction` is then `{"text", "threadId", "job"}`: the text to type into the agent's pane, as rook-link typed rook-caw's. **Whoever holds the agent's pane types it**: on a relay the rook does; on this machine runa-gdb types it into the tmux pane runa-rt's hooks last saw the run's session in (its `panes/` records), as rook-link would, or prints it when it finds none (see [commands.md](commands.md)). Once the agent ends its turn, its Stop hook moves the run on, and it may stop again; that `stopped` comes to an attached connection, or to `events`.

## Through roost

runa-gdb carries one request to a session's rook as a `caw` message:

```json
POST /v1/messages
{"kind": "caw", "to": "<agent id>",
 "options": {"command": "request", "request": {"seq": 1, "type": "request", "command": "stackTrace", "arguments": {"threadId": 1}}},
 "actor": {"kind": "agent", "id": "<the sending agent, when one sends it>"}}
```

and polls `GET /v1/messages/<id>` until the delivery is `delivered`, `failed`, `expired` or `cancelled`, as rook-client's `GdbCommands` does. What each side does:

* **roost** takes `command: "request"` beside runa-gdb's old commands, with `request` an object (at most the delivery's result size), checks it as it checks any `caw` (an agent debugs only a session under runa-gdb), and holds `{"command": "request", "request": …}` for the rook as the delivery's options.
* **the rook** (rook-link) runs `runa-rt debug-request --session <the agent's session> --json '<request>'`, reports the delivery `delivered` with `detail.result` the exchange it printed, and `failed` with `detail.reason` when runa-rt exits non-zero (its stderr). When the response's body has an `instruction` for thread 1, it types `instruction.text` into the agent's pane, as it typed rook-caw's `continue`; an instruction for a subagent's thread is not typed: the subagent is handed it when it next ends a turn.
* **runa-gdb** reads `detail.result` as an exchange.

`runa-gdb start` asks for the session with `{"kind": "spawn", "rook", "text": <prompt>, "options": {"cwd", "harness", "cookbook", "debug": true, "name": <agent>}}`, with `"stop_on_entry": false` added for `--no-stop-on-entry`: the rook starts the harness with the program in debug mode (`RUNA_RT_MODE=debug`, and `RUNA_RT_STOP_ON_ENTRY=0` for the latter), and roost names the agent `<agent>`. Every other command names the agent; runa-gdb finds its id with `GET /v1/resources?kind=agent&q=<name>`, taking the agent whose id or name is exactly that.

The token is read from `~/.config/rook/connect.json` (`$XDG_CONFIG_HOME/rook/connect.json`), as rook connect wrote it, and is never printed.

## Versioning

This is version 1. Requests, arguments, body fields and events are only added; a request is never renamed or given another meaning. A change an old client would misread is a new version of this page.

| Added | Version |
|---|---|
| `agentContext`, and the `Agent` scope of every frame | stays 1: an old client never sends the request, and shows the scope as any other |
| `setPrompt`, `prompt` in the `Run` scope, `prompt` and `prompt_by` in `inspect`'s `run` | stays 1: an old client never sends the request, and shows the variable and ignores the fields |
