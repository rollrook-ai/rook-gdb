# rook-gdb

rook-gdb is the RookLang debugger. It stops a playbook's run where you ask (on a line, at every `ask`, on an event, when a variable changes), shows where the run is and what it knows, changes it before it goes on, and forks a run at a judgement to compare what the other answer would have done. It debugs runs of [rookrt](https://github.com/rollrook-ai/rookrt) on this machine, or on any rook through roost.

## Usage

    CARGO_NET_GIT_FETCH_WITH_CLI=true cargo install --git https://github.com/rollrook-ai/rook-gdb
    rook-gdb start release --name ship --rook studio --cwd ~/src/app "Ship version 2.4."
    rook-gdb break ship ask
    rook-gdb continue ship --wait
    rook-gdb inspect ship

Every command but `start` names the agent it acts on. See [docs/commands.md](docs/commands.md) for each command and what it prints, [docs/protocol.md](docs/protocol.md) for the debug protocol it speaks to rookrt, and [docs/development.md](docs/development.md) for building and testing.

Pushing a tag `vX.Y.Z` builds `rook-gdb-<target>.tar.gz` for macOS and Linux, arm64 and x86-64, into a GitHub release (`.github/workflows/release.yml`), which rook's setup (rookrt's `host/setup.sh`) installs. Since rookrt and rookcc are private, the workflow reads them with the repository secret `ROLLROOK_READ_TOKEN`, a token that can read both.
