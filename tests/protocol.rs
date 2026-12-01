#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_core::{AgentContext, Context, RunDiff};
use runa_rt_debug::{
    AnswerBody, BreakpointListBody, BreakpointsBody, Capabilities, Command, DataBreakpointInfoBody,
    EvaluateBody, EventsBody, Exchange, ForkBody, InspectBody, Message, Request, ResumeBody,
    ScopesBody, SetVariableBody, SourceBody, StackTraceBody, ThreadsBody, VariablesBody,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value as Json, json};

const RELEASE: &str = r#"from runa import Ask, Do, Sh, Start
owner = "ops"
def release(target):
    version = "2.4"
    check = Sh("echo ok")
    if Ask("Do the tests pass?"):
        Do(f"Tag version {version}.")
def main():
    release("prod")
Start(main)
"#;

fn exchange(machine: &Machine, command: Command, arguments: Json) -> Exchange {
    let request = Message::Request(Request::new(7, command, arguments));
    let ran = machine.runa_rt(
        &[
            "debug-request",
            "--session",
            "s1",
            "--json",
            &serde_json::to_string(&request).unwrap(),
        ],
        "",
    );
    assert!(ran.is_ok, "{command:?}: {}", ran.stderr);
    let exchange: Exchange = serde_json::from_str(&ran.stdout).unwrap();
    assert!(
        exchange.response.success,
        "{command:?} refused: {:?}",
        exchange.response.message
    );
    assert_eq!(exchange.response.request_seq, 7);
    assert_eq!(exchange.response.command, command.name());
    exchange
}

/// A body read as its type and written back gives the same JSON.
fn round_trip<T: Serialize + DeserializeOwned>(exchange: &Exchange) -> T {
    let body: T = serde_json::from_value(exchange.response.body.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&body).unwrap(),
        exchange.response.body,
        "{} does not round-trip",
        exchange.response.command
    );
    body
}

#[test]
fn every_request_reads_and_writes_back_as_its_type() {
    let machine = Machine::new();
    let run = machine.start(RELEASE, "s1");
    let capabilities: Capabilities =
        round_trip(&exchange(&machine, Command::Initialize, json!({})));
    assert_eq!(capabilities, Capabilities::runa_rt());
    let set: BreakpointsBody = round_trip(&exchange(
        &machine,
        Command::SetBreakpoints,
        json!({"breakpoints": [{"line": 6}]}),
    ));
    assert!(set.list_breakpoints[0].verified);
    let _: BreakpointsBody = round_trip(&exchange(
        &machine,
        Command::SetExceptionBreakpoints,
        json!({"filters": ["ask"]}),
    ));
    let _: DataBreakpointInfoBody = round_trip(&exchange(
        &machine,
        Command::DataBreakpointInfo,
        json!({"name": "version"}),
    ));
    let _: BreakpointsBody = round_trip(&exchange(
        &machine,
        Command::SetDataBreakpoints,
        json!({"breakpoints": [{"dataId": "check"}]}),
    ));
    let added: BreakpointListBody = round_trip(&exchange(
        &machine,
        Command::AddBreakpoint,
        json!({"target": {"type": "event", "event": "prompt", "pattern": null}}),
    ));
    assert_eq!(added.added.unwrap().id, 4);
    let _: BreakpointListBody = round_trip(&exchange(
        &machine,
        Command::RemoveBreakpoint,
        json!({"id": 4}),
    ));
    let listed: BreakpointListBody =
        round_trip(&exchange(&machine, Command::Breakpoints, json!({})));
    assert_eq!(listed.list_breakpoints.len(), 3);
    exchange(&machine, Command::ConfigurationDone, Json::Null);
    exchange(&machine, Command::Attach, json!({}));
    machine.stop("s1");
    let threads: ThreadsBody = round_trip(&exchange(&machine, Command::Threads, Json::Null));
    assert_eq!(threads.list_threads.len(), 1);
    let trace: StackTraceBody = round_trip(&exchange(
        &machine,
        Command::StackTrace,
        json!({"threadId": 1}),
    ));
    assert_eq!(
        trace
            .list_stack_frames
            .iter()
            .map(|frame| (frame.name.as_str(), frame.line))
            .collect::<Vec<_>>(),
        [("release", 6), ("main", 9)]
    );
    let scopes: ScopesBody = round_trip(&exchange(
        &machine,
        Command::Scopes,
        json!({"frameId": trace.list_stack_frames[0].id}),
    ));
    let names: Vec<&str> = scopes
        .list_scopes
        .iter()
        .map(|scope| scope.name.as_str())
        .collect();
    assert_eq!(names, ["Locals", "Parameters", "Run", "Agent", "Globals"]);
    let mut map_variables = std::collections::BTreeMap::new();
    for scope in &scopes.list_scopes {
        let variables: VariablesBody = round_trip(&exchange(
            &machine,
            Command::Variables,
            json!({"variablesReference": scope.variables_reference}),
        ));
        for variable in variables.list_variables {
            map_variables.insert(variable.name.clone(), variable);
        }
    }
    assert_eq!(map_variables["target"].value, "'prod'");
    assert_eq!(map_variables["target"].kind, "str");
    assert_eq!(map_variables["owner"].value, "'ops'");
    assert_eq!(map_variables["agent.harness"].value, "'claude'");
    assert_eq!(
        map_variables["check"].value,
        "ShResult(ok=True, out='ok\\n', code=0)"
    );
    assert_eq!(map_variables["check"].kind, "ShResult");
    assert_eq!(map_variables["memory"].kind, "memory");
    let agent: AgentContext = round_trip(&exchange(
        &machine,
        Command::AgentContext,
        json!({"limit": 5}),
    ));
    assert_eq!(agent.harness.as_deref(), Some("claude"));
    assert!(agent.problem.is_some());
    let parts: VariablesBody = round_trip(&exchange(
        &machine,
        Command::Variables,
        json!({"variablesReference": map_variables["check"].variables_reference}),
    ));
    assert_eq!(
        parts
            .list_variables
            .iter()
            .map(|part| (part.evaluate_name.as_str(), part.value.as_str()))
            .collect::<Vec<_>>(),
        [
            ("check.ok", "True"),
            ("check.out", "'ok\\n'"),
            ("check.code", "0")
        ]
    );
    let evaluated: EvaluateBody = round_trip(&exchange(
        &machine,
        Command::Evaluate,
        json!({"expression": "target", "frameId": trace.list_stack_frames[0].id}),
    ));
    assert_eq!(evaluated.value, json!({"type": "str", "value": "prod"}));
    assert_eq!(evaluated.kind, "str");
    let set: SetVariableBody = round_trip(&exchange(
        &machine,
        Command::SetVariable,
        json!({"name": "version", "value": "{'v': 2.5}"}),
    ));
    assert_eq!(
        (set.value.as_str(), set.kind.as_str()),
        ("{'v': 2.5}", "dict")
    );
    let _: SourceBody = round_trip(&exchange(&machine, Command::Source, json!({})));
    let inspected: InspectBody = round_trip(&exchange(&machine, Command::Inspect, Json::Null));
    assert_eq!(inspected.run.run_id, run);
    let resumed: ResumeBody = round_trip(&exchange(
        &machine,
        Command::Continue,
        json!({"threadId": 1}),
    ));
    let instruction = resumed.instruction.unwrap();
    assert!(instruction.text.contains("Do the tests pass?"));
    assert_eq!((instruction.thread_id, instruction.job), (1, None));
    let answered: AnswerBody = round_trip(&exchange(
        &machine,
        Command::Answer,
        json!({"value": true, "why": "green"}),
    ));
    assert!(answered.pending.is_some());
    exchange(&machine, Command::Next, json!({"threadId": 1}));
    exchange(&machine, Command::StepIn, json!({"threadId": 1}));
    exchange(&machine, Command::StepOut, json!({"threadId": 1}));
    exchange(&machine, Command::Pause, json!({"threadId": 1}));
    let events: EventsBody =
        round_trip(&exchange(&machine, Command::Events, json!({"afterSeq": 0})));
    let first_answer = machine
        .runa_rt(&["events", "--run", &run], "")
        .stdout
        .lines()
        .map(|line| serde_json::from_str::<Json>(line).unwrap())
        .find(|event| event["kind"] == "slot_written" && event["name"] == "check")
        .unwrap()["seq"]
        .as_u64()
        .unwrap();
    assert!(events.last_seq > first_answer);
    let context: Context = round_trip(&exchange(
        &machine,
        Command::Context,
        json!({"seq": first_answer}),
    ));
    assert_eq!(context.seq, first_answer);
    let forked: ForkBody = round_trip(&exchange(
        &machine,
        Command::Fork,
        json!({"seq": first_answer, "change": {"type": "variable", "name": "version", "value": "3", "job": null}, "runId": "three"}),
    ));
    assert_eq!(forked.run, "three");
    let diff: RunDiff = round_trip(&exchange(
        &machine,
        Command::Diff,
        json!({"other": "three"}),
    ));
    assert_eq!(diff.run_b, "three");
    let launch = machine.runa_rt(
        &[
            "debug-request",
            "--session",
            "s1",
            "--json",
            &serde_json::to_string(&Message::Request(Request::new(
                1,
                Command::Launch,
                Json::Null,
            )))
            .unwrap(),
        ],
        "",
    );
    let launch: Exchange = serde_json::from_str(&launch.stdout).unwrap();
    assert!(!launch.response.success);
    exchange(&machine, Command::Disconnect, Json::Null);
}
