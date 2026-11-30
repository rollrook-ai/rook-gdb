#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use serde_json::{Value as Json, json};

const BREAKPOINTS: &str = "task release\n  let version = \"2.4\"\n  do \"Cut tmp-release and build it.\"\n  if ask \"Do the tests pass?\"\n    do \"Tag the release.\"\n\non edit \"CHANGELOG.md\"\n  do \"Check the changelog.\"\n\nstart release\n";

const STEPPING: &str = "task release\n  run build\n  run test\n  do \"Tag the release.\"\n\ntask build\n  do \"Build the app.\"\n\ntask test\n  do \"Run the tests.\"\n\nstart release\n";

const INSPECTING: &str = "task release\n  let version = ask text \"Which version is this?\"\n  run build(version)\n\ntask build(version)\n  let check = sh \"echo built {version}\"\n  do \"Build version {version}.\"\n\nstart release\n";

fn stopped(json: &Json) -> Option<&Json> {
    json["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["event"] == "stopped")
}

#[test]
fn breakpoints_on_a_line_an_ask_an_event_and_a_variable_are_set_shown_and_cleared() {
    let machine = Machine::new();
    machine.start(BREAKPOINTS, "s1");
    assert_eq!(
        machine.gdb_ok(&["break", "s1", "5"]),
        "Breakpoint 1 at line 5:\n     5      do \"Tag the release.\"\n"
    );
    assert_eq!(
        machine.gdb_ok(&["break", "s1", "ask"]),
        "Breakpoint 2 at every ask.\n"
    );
    assert_eq!(
        machine.gdb_ok(&["break", "s1", "on", "edit", "CHANGELOG.md"]),
        "Breakpoint 3 on edit CHANGELOG.md.\n"
    );
    assert_eq!(
        machine.gdb_ok(&["watch", "s1", "version"]),
        "Watchpoint 4 on version.\n"
    );
    let info = machine.gdb_ok(&["info", "breakpoints", "s1"]);
    assert_eq!(
        info,
        "Num  What                        Hits\n\
         1    line 5                      0    do \"Tag the release.\"\n\
         2    every ask                   0\n\
         3    on edit CHANGELOG.md        0\n\
         4    watch version               0\n"
    );
    let refused = machine.gdb(&["break", "s1", "99"]);
    assert!(!refused.is_ok);
    assert_eq!(refused.stderr, "runa-gdb: no statement is on line 99\n");
    let unknown = machine.gdb(&["break", "s1", "on", "lunch"]);
    assert_has(&unknown.stderr, "no event lunch");
    assert_eq!(
        machine.gdb_ok(&["clear", "s1", "5"]),
        "Cleared the breakpoints on line 5.\n"
    );
    assert_eq!(
        machine.gdb_ok(&["delete", "s1", "3"]),
        "Deleted breakpoint 3.\n"
    );
    let left = machine.gdb_json(&["info", "breakpoints", "s1"]);
    let list_ids: Vec<u64> = left["body"]["breakpoints"]
        .as_array()
        .unwrap()
        .iter()
        .map(|breakpoint| breakpoint["id"].as_u64().unwrap())
        .collect();
    assert_eq!(list_ids, [2, 4]);
}

#[test]
fn ask_event_and_watch_breakpoints_stop_the_run() {
    let machine = Machine::new();
    machine.start(BREAKPOINTS, "s1");
    machine.gdb_ok(&["watch", "s1", "version"]);
    machine.gdb_ok(&["break", "s1", "ask"]);
    machine.gdb_ok(&["break", "s1", "on", "edit", "CHANGELOG.md"]);
    assert_eq!(machine.stop("s1"), None);
    let inspected = machine.gdb_ok(&["inspect", "s1"]);
    assert_has(&inspected, "debug mode: stopped at line 3 (watch 1)");
    assert_has(&inspected, "      version = \"2.4\"");
    let continued = machine.gdb_ok(&["continue", "s1", "--no-type"]);
    assert_has(&continued, "step: Cut tmp-release and build it.");
    assert_has(&continued, "Hand the agent this:\n[cookbook pb, line 3]");
    assert_eq!(machine.stop("s1"), None);
    let at_ask = machine.gdb_json(&["inspect", "s1"]);
    assert_eq!(at_ask["body"]["run"]["paused"]["line"], 4);
    assert_eq!(
        at_ask["body"]["run"]["paused"]["reason"]["type"],
        "breakpoint"
    );
    machine.edit("s1", "CHANGELOG.md");
    let continued = machine.gdb_ok(&["continue", "s1", "--no-type"]);
    assert_has(
        &continued,
        "Stopped at breakpoint 3 in on edit \"CHANGELOG.md\":\n     8    do \"Check the changelog.\"\n",
    );
}

#[test]
fn step_goes_into_a_run_finish_out_of_it_and_next_over_one() {
    let machine = Machine::new();
    machine.start(STEPPING, "s1");
    machine.gdb_ok(&["break", "s1", "2"]);
    assert_eq!(machine.stop("s1"), None);
    let stepped = machine.gdb_json(&["step", "s1", "--no-type"]);
    let into = stopped(&stepped).unwrap();
    assert_eq!(
        (
            into["body"]["function"].clone(),
            into["body"]["line"].clone()
        ),
        (serde_json::json!("build"), serde_json::json!(7))
    );
    assert_eq!(
        machine.gdb_ok(&["backtrace", "s1"]),
        "#0  build    line 7    do \"Build the app.\"\n#1  release  line 2    run build\n"
    );
    let finished = machine.gdb_json(&["finish", "s1", "--no-type"]);
    assert!(stopped(&finished).is_none());
    assert!(
        finished["body"]["instruction"]["text"]
            .as_str()
            .unwrap()
            .contains("Build the app.")
    );
    assert_eq!(machine.stop("s1"), None);
    let out = machine.gdb_json(&["inspect", "s1"]);
    assert_eq!(out["body"]["run"]["paused"]["reason"]["type"], "finish");
    assert_eq!(out["body"]["run"]["paused"]["line"], 3);
    let nexted = machine.gdb_json(&["next", "s1", "--no-type"]);
    assert!(
        nexted["body"]["instruction"]["text"]
            .as_str()
            .unwrap()
            .contains("Run the tests.")
    );
    assert_eq!(machine.stop("s1"), None);
    let over = machine.gdb_ok(&["inspect", "s1"]);
    assert_has(&over, "stopped at line 4 (next)");
    assert_has(&over, "#0  release  line 4    do \"Tag the release.\"");
    let pause = machine.gdb_ok(&["pause", "s1"]);
    assert_eq!(pause, "The run stops before its next statement.\n");
}

#[test]
fn print_backtrace_inspect_set_and_answer_show_and_change_a_stopped_run() {
    let machine = Machine::new();
    machine.start(INSPECTING, "s1");
    machine.gdb_ok(&["break", "s1", "ask"]);
    machine.gdb_ok(&["break", "s1", "7"]);
    assert_eq!(machine.stop("s1"), None);
    let continued = machine.gdb_ok(&["continue", "s1", "--no-type"]);
    assert_has(&continued, "question: Which version is this?");
    assert_has(
        &machine.gdb_ok(&["inspect", "s1"]),
        "waiting on an answer, line 2: Which version is this?",
    );
    assert_eq!(
        machine.gdb_ok(&["answer", "s1", "\"2.4\"", "--why", "from the tag"]),
        "Answered Which version is this?: \"2.4\". The run takes it as the agent ends its turn.\n\
         answered Which version is this?: \"2.4\", by debugger: from the tag\n"
    );
    assert_eq!(machine.stop("s1"), None);
    assert_eq!(
        machine.gdb_ok(&["print", "s1", "version"]),
        "version = \"2.4\"\n"
    );
    assert_eq!(
        machine.gdb_ok(&["print", "s1", "check.out"]),
        "check.out = \"built 2.4\\n\"\n"
    );
    assert_eq!(
        machine.gdb_ok(&["print", "s1", "agent.harness"]),
        "agent.harness = \"claude\"\n"
    );
    let missing = machine.gdb(&["print", "s1", "nothing"]);
    assert_eq!(
        missing.stderr,
        "runa-gdb: no variable named nothing where the run is\n"
    );
    assert_eq!(
        machine.gdb_ok(&["backtrace", "s1"]),
        "#0  build    line 7    do \"Build version {version}.\"\n      check = ok, exit 0\n      version = \"2.4\"\n#1  release  line 3    run build(version)\n      version = \"2.4\"\n"
    );
    assert_eq!(
        machine.gdb_ok(&["set", "s1", "version", "\"2.4.1\""]),
        "version = \"2.4.1\"\n"
    );
    let inspected = machine.gdb_ok(&["inspect", "s1"]);
    assert_has(&inspected, "run s1-");
    assert_has(
        &inspected,
        "agent:\n  #0  build    line 7    do \"Build version {version}.\"\n",
    );
    assert_has(
        &inspected,
        "breakpoints: 1 every ask (1 hit), 2 line 7 (1 hit)\n",
    );
    assert_has(&inspected, "latest:\n");
    assert_has(&inspected, "debugger assign");
    let continued = machine.gdb_ok(&["continue", "s1", "--no-type"]);
    assert_has(&continued, "step: Build version 2.4.1.");
}

#[test]
fn going_on_types_the_step_into_the_agents_pane() {
    let machine = Machine::new();
    machine.start(STEPPING, "s1");
    machine.gdb_ok(&["break", "s1", "2"]);
    machine.stop("s1");
    machine.pane("%7", "s1");
    let continued = machine.gdb_ok(&["continue", "s1"]);
    assert_has(&continued, "step: Build the app.");
    assert_has(&continued, "Typed it into the agent's pane %7.");
    let log = machine.tmux_log();
    assert_has(&log, "load-buffer -b runa-gdb-");
    assert_has(&log, "[cookbook pb, line 7] Build the app.");
    assert_has(&log, "paste-buffer -p -d -b runa-gdb-");
    assert_has(&log, "send-keys -t %7 Enter");
    machine.gdb_ok(&["pause", "s1"]);
    std::fs::remove_file(machine.root.path.join("panes")).unwrap();
    machine.stop("s1");
    let continued = machine.gdb_ok(&["continue", "s1"]);
    assert_has(
        &continued,
        "No tmux pane runs session s1; hand the agent this:",
    );
}

#[test]
fn wait_follows_the_run_until_it_stops_again() {
    let machine = Machine::new();
    machine.start(STEPPING, "s1");
    machine.gdb_ok(&["break", "s1", "3"]);
    let child = std::thread::scope(|scope| {
        let waiting =
            scope.spawn(|| machine.gdb_ok(&["continue", "s1", "--no-type", "--wait", "20"]));
        std::thread::sleep(std::time::Duration::from_millis(600));
        machine.stop("s1");
        std::thread::sleep(std::time::Duration::from_millis(600));
        machine.stop("s1");
        waiting.join().unwrap()
    });
    assert_has(
        &child,
        "Stopped at breakpoint 1 in release:\n     3    run test\n",
    );
}

#[test]
fn context_fork_and_diff_show_what_a_judgement_decided() {
    let machine = Machine::new();
    let run = machine.start(BREAKPOINTS, "s1");
    machine.stop("s1");
    machine.stop("s1");
    machine.runa_rt(&["answer", "--session", "s1", "yes", "--why", "green"], "");
    machine.stop("s1");
    let context = machine.gdb_ok(&["context", "s1"]);
    assert_has(&context, &format!("run {run} after event #"));
    assert_has(&context, "told:\n");
    assert_has(&context, "question: Do the tests pass?");
    assert_has(&context, "Do the tests pass? -> yes, by agent: green");
    let at = machine.gdb_json(&["context", "s1", "--at", "release:1"]);
    assert_eq!(
        at["body"]["told"][0]["text"],
        "Cut tmp-release and build it."
    );
    let events = machine.gdb_ok(&["events", "s1"]);
    let answer_seq = machine
        .runa_rt(&["events", "--run", &run], "")
        .stdout
        .lines()
        .map(|line| serde_json::from_str::<Json>(line).unwrap())
        .find(|event| event["input"]["type"] == "answer")
        .unwrap()["seq"]
        .as_u64()
        .unwrap()
        .to_string();
    assert_has(&events, "step: Tag the release.");
    let forked = machine.gdb_ok(&[
        "fork",
        "s1",
        "--seq",
        &answer_seq,
        "--answer",
        "false",
        "--why",
        "red",
        "--run-id",
        "red-run",
    ]);
    assert_eq!(
        forked,
        format!("Forked run red-run from {run} at event #{answer_seq}.\n")
    );
    let diff = machine.gdb_ok(&["diff", "s1", "red-run"]);
    assert_has(&diff, &format!("{run} and red-run share "));
    assert_has(&diff, ", then part:\n");
    assert_has(&diff, "answer yes by agent: green");
    assert_has(&diff, "red-run: #");
    assert_has(&diff, "answer no by fork: red");
    let as_json = machine.gdb_json(&["diff", "s1", "red-run"]);
    assert_eq!(as_json["body"]["run_b"], "red-run");
    let varied = machine.gdb_ok(&[
        "fork",
        "s1",
        "--seq",
        "6",
        "--set",
        "version=\"9\"",
        "--run-id",
        "nine",
    ]);
    assert_has(&varied, "Forked run nine from ");
    assert_has(
        &varied,
        "It hands the agent: [cookbook pb, line 3] Cut tmp-release",
    );
    assert_eq!(
        machine.gdb_ok(&["print", "nine", "version"]),
        "version = \"9\"\n"
    );
}

#[test]
fn an_agent_nowhere_here_and_no_roost_says_so() {
    let machine = Machine::new();
    let local = machine.gdb(&["--local", "inspect", "ship"]);
    assert_has(&local.stderr, "no session or run ship is kept in");
    let remote = machine.gdb(&["inspect", "ship"]);
    assert_has(&remote.stderr, "this machine is not connected to roost");
    let refused = machine.gdb(&["inspect", "ship", "--remote", "--local"]);
    assert!(!refused.is_ok);
}

#[test]
fn a_run_started_under_the_debugger_waits_at_entry_for_breakpoints() {
    let machine = Machine::new();
    machine.start_at_entry(BREAKPOINTS, "s1");
    assert_eq!(machine.stop("s1"), None);
    assert_has(
        &machine.gdb_ok(&["inspect", "s1"]),
        "debug mode: stopped at entry, before anything has run\n",
    );
    machine.gdb_ok(&["break", "s1", "3"]);
    let continued = machine.gdb_ok(&["continue", "s1", "--no-type"]);
    assert_has(
        &continued,
        "Stopped at breakpoint 1 in release:\n     3    do \"Cut tmp-release and build it.\"\n",
    );
    let stepped = machine.gdb_ok(&["continue", "s1", "--no-type"]);
    assert_has(&stepped, "step: Cut tmp-release and build it.");
}

#[test]
fn answer_at_an_ask_breakpoint_goes_on_without_asking_the_agent_and_forks_there() {
    let machine = Machine::new();
    let run = machine.start(BREAKPOINTS, "s1");
    machine.gdb_ok(&["break", "s1", "ask"]);
    assert_has(&machine.stop("s1").unwrap(), "Cut tmp-release");
    assert_eq!(machine.stop("s1"), None);
    assert_eq!(
        machine.gdb_ok(&["answer", "s1", "yes", "--why", "green on CI"]),
        "Answered Do the tests pass?: yes, in the agent's place. The run is stopped; it goes on with the answer at continue or step.\n\
         answered Do the tests pass?: yes, by debugger: green on CI\n"
    );
    let continued = machine.gdb_ok(&["continue", "s1", "--no-type"]);
    assert_has(&continued, "step: Tag the release.");
    assert!(!continued.contains("question:"));
    let context = machine.gdb_ok(&["context", "s1"]);
    assert!(!context.contains("question: Do the tests pass?"));
    assert_has(
        &context,
        "Do the tests pass? -> yes, by debugger: green on CI",
    );
    let answer_seq = machine
        .runa_rt(&["events", "--run", &run], "")
        .stdout
        .lines()
        .map(|line| serde_json::from_str::<Json>(line).unwrap())
        .find(|event| event["input"]["command"]["command"] == "answer")
        .unwrap()["seq"]
        .as_u64()
        .unwrap()
        .to_string();
    let forked = machine.gdb_ok(&[
        "fork",
        "s1",
        "--seq",
        &answer_seq,
        "--answer",
        "false",
        "--run-id",
        "red-run",
    ]);
    assert_has(
        &forked,
        &format!("Forked run red-run from {run} at event #{answer_seq}"),
    );
    let diff = machine.gdb_ok(&["diff", "s1", "red-run"]);
    assert_has(&diff, "line 4    debugger answer");
    assert_has(&diff, "answer no by fork");
}

#[test]
fn agent_shows_the_agents_conversation_and_memory_at_a_point() {
    let machine = Machine::new();
    let run = machine.start(BREAKPOINTS, "s1");
    let transcript = machine.project().join("session.jsonl");
    let payload = json!({
        "session_id": "s1",
        "hook_event_name": "Stop",
        "cwd": machine.project(),
        "transcript_path": transcript,
    });
    let ran = machine.runa_rt(&["hook", "claude", "Stop"], &payload.to_string());
    assert!(ran.is_ok, "the hook failed: {}", ran.stderr);
    let step: Json = serde_json::from_str(&ran.stdout).unwrap();
    let step = step["reason"].as_str().unwrap().to_string();
    let config = machine.root.path.join("home/.claude");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("CLAUDE.md"), "Keep it short.").unwrap();
    std::fs::write(machine.project().join("CLAUDE.md"), "Run make test first.").unwrap();
    let lines = [
        json!({"type": "user", "timestamp": "2020-01-01T00:00:00Z",
               "message": {"role": "user", "content": "release it"}}),
        json!({"type": "system", "subtype": "compact_boundary", "timestamp": "2020-01-01T00:00:01Z"}),
        json!({"type": "user", "timestamp": "2020-01-01T00:00:02Z", "isMeta": true,
               "message": {"role": "user", "content": format!("Stop hook feedback:\n{step}")}}),
        json!({"type": "assistant", "timestamp": "2020-01-01T00:00:03Z",
               "message": {"model": "claude-opus-5-5", "usage": {"input_tokens": 30, "output_tokens": 4},
                           "content": [{"type": "tool_use", "id": "t1", "name": "Bash",
                                        "input": {"command": "git checkout -b tmp-release"}}]}}),
    ];
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(&transcript, text).unwrap();
    let shown = machine.gdb_ok(&["agent", "s1"]);
    assert_has(&shown, "claude agent on claude-opus-5-5, after event #");
    assert_has(&shown, ": 34 tokens in its context window\n");
    assert_has(&shown, "[0] user\n    release it\n");
    assert_has(
        &shown,
        "-- compacted: the entries above are no longer in the window as themselves\n",
    );
    assert_has(&shown, "[2] system  (the program's)\n");
    assert_has(
        &shown,
        "[3] toolCall Bash\n    git checkout -b tmp-release\n",
    );
    assert_has(&shown, "Keep it short.");
    assert_has(&shown, "Run make test first.");
    let context_only = machine.gdb_ok(&["agent", "s1", "--context-only"]);
    assert!(!context_only.contains("Run make test first."));
    let memory_only = machine.gdb_ok(&["agent", "s1", "--memory-only"]);
    assert!(!memory_only.contains("release it"));
    assert_has(&memory_only, "project ");
    let as_json = machine.gdb_json(&["agent", run.as_str(), "--seq", "1"]);
    assert_eq!(as_json["body"]["seq"], 1);
    assert_eq!(as_json["body"]["entries"].as_array().unwrap().len(), 4);
    assert_eq!(as_json["body"]["entries"][2]["fromProgram"], false);
    let at_end = machine.gdb_json(&["agent", "s1"]);
    assert_eq!(at_end["body"]["entries"][2]["fromProgram"], true);
    assert_eq!(at_end["body"]["entries"][0]["isCompactedAway"], true);
    std::fs::remove_file(&transcript).unwrap();
    let gone = machine.gdb_json(&["agent", "s1"]);
    assert_eq!(gone["body"]["entries"].as_array().unwrap().len(), 0);
}

#[test]
fn the_prompt_is_shown_and_given_while_the_run_waits_at_entry() {
    let machine = Machine::new();
    machine.start_at_entry(
        "task release\n  do \"Plan how to {prompt}.\"\nstart release\n",
        "s1",
    );
    assert_has(
        &machine.gdb_ok(&["info", "prompt", "s1"]),
        "prompt: none yet; the run takes the session's first prompt\n",
    );
    assert_has(
        &machine.gdb_ok(&["prompt", "s1", "ship 2.4"]),
        "The run's prompt is now \"ship 2.4\".\n",
    );
    assert_has(
        &machine.gdb_ok(&["inspect", "s1"]),
        "prompt: \"ship 2.4\" (set from the debugger)\n",
    );
    assert_has(
        &machine.gdb_ok(&["print", "s1", "prompt"]),
        "prompt = \"ship 2.4\"",
    );
    let continued = machine.gdb_ok(&["continue", "s1", "--no-type"]);
    assert_has(&continued, "Plan how to ship 2.4.");
    let late = machine.gdb(&["prompt", "s1", "too late"]);
    assert!(!late.is_ok);
    assert_has(&late.stderr, "its prompt is fixed");
    assert_has(&machine.gdb_ok(&["prompt", "s1"]), "prompt: \"ship 2.4\"");
}
