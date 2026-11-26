//! rook-gdb, the RookLang debugger: it stops a playbook's run where you ask, shows where it is
//! and what it knows, changes it, and forks and compares runs, speaking rookrt's debug protocol
//! to a run on this machine or, through roost, on any rook. `rook-gdb dap` speaks the Debug
//! Adapter Protocol, for an editor.

mod adapter;
mod app;
mod cli;
mod link;
mod local;
mod pane;
mod render;
mod roost;

use adapter::DapAdapter;
use app::App;
use clap::Parser;
use cli::{Cli, Command};
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let app = App::new(cli.options.clone());
    if let Command::Dap = cli.command {
        let mut stdin = std::io::stdin().lock();
        return match DapAdapter::new(&app).serve(&mut stdin, Box::new(std::io::stdout())) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("rook-gdb dap: {error}");
                ExitCode::FAILURE
            }
        };
    }
    match app.run(cli.command) {
        Ok(text) => {
            // A closed stdout leaves nothing to tell.
            let _ = std::io::stdout().write_all(text.as_bytes());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("rook-gdb: {error}");
            ExitCode::FAILURE
        }
    }
}
