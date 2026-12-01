# runa-gdb

runa-gdb is the debugger for Runa, the language a cookbook's procedure is written in (called RookLang before, and CawLang before that). It stops a cookbook's run where you ask (on a line, before every question the program asks the agent, on an event, when a variable changes; a session it starts waits at entry until you have set them), shows where the run is and what it knows, changes it or answers for the agent before it goes on, and forks a run at a judgement to compare what the other answer would have done. It debugs runs of [runa-rt](https://github.com/rollrook-ai/runa-rt) on this machine, or on any rook through roost.

runa-gdb was called rook-gdb before.

## Usage

    CARGO_NET_GIT_FETCH_WITH_CLI=true cargo install --git https://github.com/rollrook-ai/runa-gdb
    runa-gdb start release --name ship --rook studio --cwd ~/src/app "Ship version 2.4."
    runa-gdb break ship ask
    runa-gdb continue ship --wait
    runa-gdb inspect ship

Every command but `start` names the agent it acts on. See [docs/commands.md](docs/commands.md) for each command and what it prints, [docs/protocol.md](docs/protocol.md) for the debug protocol it speaks to runa-rt, and [docs/development.md](docs/development.md) for building and testing.
