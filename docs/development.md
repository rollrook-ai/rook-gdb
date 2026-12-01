# Development

    cargo build
    cargo test
    cargo clippy --all-targets -- -D warnings
    cargo fmt --check

runa-gdb takes the protocol (`runa-rt-debug`) and runa-rt's core from [runa-rt](https://github.com/rollrook-ai/runa-rt) at a pinned revision; runa-rt and runa-cc are private, so `.cargo/config.toml` lets cargo fetch them with git's own credentials. A change to the protocol lands in runa-rt first, then runa-gdb moves its `rev` to it. To try a runa-rt commit not yet pushed, point git at the local checkout for one command, with nothing kept: `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=url./path/to/runa-rt/.insteadOf GIT_CONFIG_VALUE_0=https://github.com/rollrook-ai/runa-rt.git cargo test`.

## Tests

The tests run runa-gdb's binary against a real runa-rt, built once per test run from the same runa-rt source the `runa-rt-debug` dependency comes from (found with `cargo metadata`), so client and server always speak the same protocol; `RUNA_RT_BIN` names another runa-rt instead. Programs are compiled with runa-cc in the test. The agent is played by the tests: they fire runa-rt's hooks (`runa-rt hook claude Stop`, `PostToolUse`) as Claude Code would.

| File | Covers |
|---|---|
| `tests/commands.rs` | every command on this machine: breakpoints of each kind, step against next against finish over a task call, print of a name and of a whole expression, typed values (`int`, `dict`, `list`, `ShResult`) with their Python type, backtrace, inspect, set from Python literals (and its refusal of anything else), answer, prompt, context, fork (with a literal), diff, `--wait`, typing into the agent's pane |
| `tests/transports.rs` | the debug socket (`runa-rt debug-serve --once`), and the relay through a fake roost that carries `caw` requests out with `runa-rt debug-request`, as a rook does: name lookup, `start`'s spawn, refusals, the token kept out of what is printed |
| `tests/dap.rs` | `runa-gdb dap` answering an editor's `initialize`, `attach`, `setBreakpoints`, `setExceptionBreakpoints`, `dataBreakpointInfo`, `threads`, `stackTrace`, `scopes`, `variables`, `source`, `setVariable`, `evaluate`, `continue` and the `stopped` event |
| `tests/protocol.rs` | every request of the protocol against a stopped run, each body read as its type and written back unchanged |
| `tests/modules.rs` | a cookbook of two files: `break FILE:LINE`, `clear`, `list`, `inspect`, `backtrace` and `print` in a module, and the `file` the protocol carries beside each line; with `RUNA_GDB_SMOKE_COOKBOOKS` set to cookbook directories joined by `:`, each is compiled, run with a fake agent until it stops at the head of a module's task, then inspected, listed and stepped |

Each test keeps to a directory of its own under `/tmp` (short enough for a unix socket), with its own runa-rt state, `HOME`, `XDG_CONFIG_HOME` and a fake `tmux` (`RUNA_GDB_TMUX`) that records what it is asked, so nothing touches the user's tmux, roost or runs.
