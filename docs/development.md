# Development

    cargo build
    cargo test
    cargo clippy --all-targets -- -D warnings
    cargo fmt --check

rook-gdb takes the protocol (`rookrt-debug`) and rookrt's core from [rookrt](https://github.com/rollrook-ai/rookrt) at a pinned revision; rookrt and rookcc are private, so `.cargo/config.toml` lets cargo fetch them with git's own credentials. A change to the protocol lands in rookrt first, then rook-gdb moves its `rev` to it.

## Tests

The tests run rook-gdb's binary against a real rookrt, built once per test run from the same rookrt source the `rookrt-debug` dependency comes from (found with `cargo metadata`), so client and server always speak the same protocol; `ROOKRT_BIN` names another rookrt instead. Programs are compiled with rookcc in the test. The agent is played by the tests: they fire rookrt's hooks (`rookrt hook claude Stop`, `PostToolUse`) as Claude Code would.

| File | Covers |
|---|---|
| `tests/commands.rs` | every command on this machine: breakpoints of each kind, step against next against finish over `run`, print, backtrace, inspect, set, answer, context, fork, diff, `--wait`, typing into the agent's pane |
| `tests/transports.rs` | the debug socket (`rookrt debug-serve --once`), and the relay through a fake roost that carries `caw` requests out with `rookrt debug-request`, as a rook does: name lookup, `start`'s spawn, refusals, the token kept out of what is printed |
| `tests/dap.rs` | `rook-gdb dap` answering an editor's `initialize`, `attach`, `setBreakpoints`, `setExceptionBreakpoints`, `dataBreakpointInfo`, `threads`, `stackTrace`, `scopes`, `variables`, `source`, `setVariable`, `evaluate`, `continue` and the `stopped` event |
| `tests/protocol.rs` | every request of the protocol against a stopped run, each body read as its type and written back unchanged |

Each test keeps to a directory of its own under `/tmp` (short enough for a unix socket), with its own rookrt state, `HOME`, `XDG_CONFIG_HOME` and a fake `tmux` (`ROOK_GDB_TMUX`) that records what it is asked, so nothing touches the user's tmux, roost or runs.
