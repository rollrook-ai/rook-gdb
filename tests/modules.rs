#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_bin::RunaBin;
use serde_json::json;
use std::path::Path;

const MANIFEST: &str = "[cookbook]\nname = \"multi\"\nversion = \"0.1.0\"\ndescription = \"A cookbook of two files.\"\nentry = \"main.runa\"\n";
const MAIN: &str = r#"from runa import Do, Start
from optimize.diagnose import diagnose

def main():
    Do("Prepare.")
    diagnose("memory")
    Do("Deliver.")

Start(main)
"#;
const DIAGNOSE: &str = r#"from runa import Do
threshold = 0.8

def diagnose(signal):
    found = signal
    Do(f"Diagnose {signal} above {threshold}.")
    Do("Done diagnosing.")
"#;
/// The environment variable naming cookbook directories, joined by `:`, for the smoke test.
const SMOKE_COOKBOOKS: &str = "RUNA_GDB_SMOKE_COOKBOOKS";
/// How many turns the fake agent takes at most before a smoke run must have stopped.
const SMOKE_TURNS: usize = 60;

fn start(machine: &Machine, session: &str) {
    machine.start_cookbook(
        &[
            ("cookbook.toml", MANIFEST),
            ("main.runa", MAIN),
            ("optimize/diagnose.runa", DIAGNOSE),
        ],
        session,
    );
}

#[test]
fn a_breakpoint_on_a_file_and_line_stops_there_and_every_place_shows_its_file() {
    let machine = Machine::new();
    start(&machine, "m1");
    assert_eq!(
        machine.gdb_ok(&["break", "m1", "optimize/diagnose.runa:6"]),
        "Breakpoint 1 at optimize/diagnose.runa line 6:\n     6      Do(f\"Diagnose {signal} above {threshold}.\")\n"
    );
    assert_eq!(
        machine.gdb_ok(&["break", "m1", "7"]),
        "Breakpoint 2 at line 7:\n     7      Do(\"Deliver.\")\n"
    );
    assert_eq!(
        machine.gdb_ok(&["info", "breakpoints", "m1"]),
        "Num  What                        Hits\n\
         1    optimize/diagnose.runa:6    0    Do(f\"Diagnose {signal} above {threshold}.\")\n\
         2    line 7                      0    Do(\"Deliver.\")\n"
    );
    let refused = machine.gdb(&["break", "m1", "diagnose.runa:40"]);
    assert_eq!(
        refused.stderr,
        "runa-gdb: no statement is on line 40 of optimize/diagnose.runa\n"
    );
    let unknown = machine.gdb(&["break", "m1", "release.runa:1"]);
    assert_eq!(
        unknown.stderr,
        "runa-gdb: the program has no file release.runa; its files are main.runa, optimize/diagnose.runa\n"
    );
    machine.stop("m1");
    assert_eq!(machine.stop("m1"), None);
    let inspected = machine.gdb_ok(&["inspect", "m1"]);
    assert_has(
        &inspected,
        "debug mode: stopped at optimize/diagnose.runa line 6 (breakpoint 1)",
    );
    assert_has(
        &inspected,
        "  #0  optimize.diagnose.diagnose  optimize/diagnose.runa line 6    Do(f\"Diagnose {signal} above {threshold}.\")\n",
    );
    assert_has(
        &inspected,
        "  #1  main                        line 6    diagnose(\"memory\")\n",
    );
    let backtrace = machine.gdb_ok(&["backtrace", "m1"]);
    assert_has(
        &backtrace,
        "#0  optimize.diagnose.diagnose  optimize/diagnose.runa line 6    Do(f\"Diagnose {signal} above {threshold}.\")\n      found: str = 'memory'\n      signal: str = 'memory'\n",
    );
    assert_eq!(
        machine.gdb_ok(&["print", "m1", "threshold"]),
        "threshold: float = 0.8\n"
    );
    assert_eq!(
        machine.gdb_ok(&["list", "m1"]),
        "optimize/diagnose.runa:\n     2  threshold = 0.8\n     3  \n     4  def diagnose(signal):\n     5      found = signal\n>    6      Do(f\"Diagnose {signal} above {threshold}.\")\n     7      Do(\"Done diagnosing.\")\n"
    );
    assert_has(
        &machine.gdb_ok(&["list", "m1", "main.runa:7"]),
        "main.runa:\n     3  \n     4  def main():\n",
    );
    let json = machine.gdb_json(&["inspect", "m1"]);
    assert_eq!(
        json["body"]["run"]["paused"]["file"],
        "optimize/diagnose.runa"
    );
    assert_eq!(
        json["body"]["run"]["threads"][0]["frames"][1]["file"],
        "optimize/diagnose.runa"
    );
    let stepped = machine.gdb_ok(&["step", "m1", "--no-type"]);
    assert_has(
        &stepped,
        "[cookbook pb, optimize/diagnose.runa line 6] Diagnose memory above 0.8.",
    );
    assert_eq!(machine.stop("m1"), None);
    let after = machine.gdb_json(&["inspect", "m1"]);
    assert_eq!(after["body"]["run"]["paused"]["line"], 7);
    assert_eq!(
        after["body"]["run"]["paused"]["file"],
        "optimize/diagnose.runa"
    );
    assert_eq!(
        machine.gdb_ok(&["clear", "m1", "diagnose.runa:6"]),
        "Cleared the breakpoints on diagnose.runa line 6.\n"
    );
    assert_has(
        &machine.gdb_ok(&["info", "breakpoints", "m1"]),
        "2    line 7 ",
    );
}

#[test]
fn the_protocol_takes_and_gives_the_file_beside_the_line() {
    let machine = Machine::new();
    start(&machine, "m2");
    let added = machine.gdb_json(&["break", "m2", "optimize.diagnose:7"]);
    assert_eq!(
        added["body"]["added"]["target"],
        json!({"type": "line", "line": 7, "file": "optimize/diagnose.runa"})
    );
    assert_eq!(
        added["body"]["files"]["optimize/diagnose.runa"]["7"],
        "    Do(\"Done diagnosing.\")"
    );
    assert_eq!(added["body"]["entry"], "main.runa");
    machine.stop("m2");
    machine.stop("m2");
    machine.stop("m2");
    let events = machine.gdb_json(&["events", "m2", "--after", "0"]);
    let stopped = events["body"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["event"] == "stopped")
        .unwrap()
        .clone();
    assert_eq!(stopped["body"]["file"], "optimize/diagnose.runa");
    assert_eq!(stopped["body"]["line"], 7);
    assert_eq!(stopped["body"]["lineText"], "    Do(\"Done diagnosing.\")");
    let output = events["body"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| {
            event["event"] == "output"
                && event["body"]["output"]
                    .as_str()
                    .unwrap()
                    .contains("Diagnose memory")
        })
        .unwrap()
        .clone();
    assert_eq!(output["body"]["file"], "optimize/diagnose.runa");
    assert_eq!(
        output["body"]["data"]["location"]["file"],
        "optimize/diagnose.runa"
    );
    let removed = machine.gdb_json(&["clear", "m2", "optimize/diagnose.runa:7"]);
    assert_eq!(removed["body"]["breakpoints"], json!([]));
}

/// The first statement of each top-level task of a module other than the entry, as a breakpoint
/// takes it.
fn module_task_starts(program: &RunaBin) -> Vec<String> {
    program
        .list_functions
        .iter()
        .filter(|function| !function.module.is_empty() && function.parent.is_none())
        .filter_map(|function| {
            let map = program.source_map.function(function.id)?;
            let statement = map.list_statements.first()?;
            let file = program.list_sources.get(function.file)?.name.clone()?;
            Some(format!("{file}:{}", statement.span.start.line))
        })
        .collect()
}

/// Run a cookbook under the debugger with a fake agent that does every step and answers every
/// question, until it stops at the head of a task of another module; then inspect, list, step and
/// show the frames there.
fn smoke(root: &Path) {
    let machine = Machine::new();
    let (program, _) = machine.start_cookbook_dir(root, "k1");
    for place in module_task_starts(&program) {
        machine.gdb_ok(&["break", "k1", &place]);
    }
    let mut is_stopped = false;
    for _ in 0..SMOKE_TURNS {
        machine.stop("k1");
        let inspected = machine.gdb_json(&["inspect", "k1"]);
        let run = &inspected["body"]["run"];
        if run["status"]["status"] == "paused" {
            is_stopped = true;
            break;
        }
        let pending = &run["threads"][0]["pending"];
        if pending["kind"] == "ask" {
            let first_option = pending["options"][0].as_str().unwrap_or("one");
            let list_answer: Vec<&str> = match pending["form"].as_str().unwrap() {
                "yes" => vec!["yes"],
                "list" => vec!["--item", "one"],
                "choice" => vec!["--choice", first_option],
                "window" | "windows" => vec!["--none"],
                _ => vec!["--text", "/tmp/smoke"],
            };
            let mut list_args = vec!["answer", "--session", "k1"];
            list_args.extend(list_answer);
            list_args.extend(["--why", "smoke test"]);
            let ran = machine.runa_rt(&list_args, "");
            assert!(ran.is_ok, "the answer was refused: {}", ran.stderr);
        }
    }
    assert!(is_stopped, "{} never stopped in a module", root.display());
    let inspected = machine.gdb_json(&["inspect", "k1"]);
    let paused = inspected["body"]["run"]["paused"].clone();
    let file = paused["file"].as_str().unwrap().to_string();
    let line = paused["line"].as_u64().unwrap();
    assert_ne!(file, "main.runa");
    let shown = machine.gdb_ok(&["inspect", "k1"]);
    assert_has(
        &shown,
        &format!("stopped at {file} line {line} (breakpoint"),
    );
    let text = program
        .list_sources
        .iter()
        .find(|source| source.name.as_deref() == Some(file.as_str()))
        .unwrap()
        .text
        .lines()
        .nth(usize::try_from(line).unwrap() - 1)
        .unwrap()
        .to_string();
    assert_has(&shown, &format!("{file} line {line:<4} {}", text.trim()));
    assert_has(
        &machine.gdb_ok(&["list", "k1"]),
        &format!(">{line:>5}  {text}"),
    );
    let backtrace = machine.gdb_ok(&["backtrace", "k1"]);
    assert_has(&backtrace, &format!("{file} line {line}"));
    machine.gdb_ok(&["step", "k1", "--no-type"]);
    let stepped = machine.gdb_json(&["backtrace", "k1"]);
    assert!(stepped["body"]["run"]["threads"][0]["frames"].is_array());
}

#[test]
fn real_cookbooks_stop_step_and_inspect_in_their_modules() {
    let Ok(list_roots) = std::env::var(SMOKE_COOKBOOKS) else {
        return;
    };
    for root in list_roots.split(':').filter(|root| !root.is_empty()) {
        smoke(Path::new(root));
    }
}
