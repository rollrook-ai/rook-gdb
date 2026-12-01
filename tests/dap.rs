#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_debug::Codec;
use serde_json::{Value as Json, json};
use std::io::BufReader;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

const RELEASE: &str = r#"from runa import Ask, Do, Start
def release():
    version = "2.4"
    Do("Cut tmp-release and build it.")
    if Ask("Do the tests pass?"):
        Do(f"Tag version {version}.")
Start(release)
"#;

/// An editor's end of `runa-gdb dap`.
struct Editor {
    stdin: ChildStdin,
    messages: Receiver<Json>,
    seq: u64,
    list_seen: Vec<Json>,
}

impl Editor {
    fn request(&mut self, command: &str, arguments: Json) -> Json {
        self.seq += 1;
        let seq = self.seq;
        Codec::write(
            &mut self.stdin,
            &json!({"seq": seq, "type": "request", "command": command, "arguments": arguments}),
        )
        .unwrap();
        self.until(|message| message["type"] == "response" && message["request_seq"] == seq)
    }

    fn until(&mut self, is_wanted: impl Fn(&Json) -> bool) -> Json {
        loop {
            let message = self
                .messages
                .recv_timeout(Duration::from_secs(20))
                .expect("the adapter went quiet");
            self.list_seen.push(message.clone());
            if is_wanted(&message) {
                return message;
            }
        }
    }
}

/// `runa-gdb dap` on a machine, and the editor's end of it.
fn open_editor(machine: &Machine) -> (std::process::Child, Editor) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_runa-gdb"));
    command
        .arg("dap")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    machine.isolate(&mut command);
    let mut child = command.spawn().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (sender, messages) = channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        while let Ok(Some(message)) = Codec::read::<Json>(&mut reader) {
            if sender.send(message).is_err() {
                return;
            }
        }
    });
    let editor = Editor {
        stdin: child.stdin.take().unwrap(),
        messages,
        seq: 0,
        list_seen: Vec::new(),
    };
    (child, editor)
}

#[test]
fn the_adapter_speaks_dap_to_an_editor_and_runa_rt_behind_it() {
    let machine = Machine::new();
    machine.start(RELEASE, "s1");
    let (mut child, mut editor) = open_editor(&machine);
    let initialized = editor.request("initialize", json!({"adapterID": "runa"}));
    assert_eq!(initialized["body"]["supportsDataBreakpoints"], true);
    let early = editor.request("threads", Json::Null);
    assert_eq!(early["success"], false);
    let attached = editor.request("attach", json!({"agent": "s1"}));
    assert_eq!(attached["success"], true);
    editor.until(|message| message["event"] == "initialized");
    let set = editor.request(
        "setBreakpoints",
        json!({"source": {"name": "pb.runa"}, "breakpoints": [{"line": 5}, {"line": 1000}]}),
    );
    assert_eq!(set["body"]["breakpoints"][0]["verified"], true);
    assert_eq!(set["body"]["breakpoints"][1]["verified"], false);
    let filters = editor.request(
        "setExceptionBreakpoints",
        json!({"filters": [], "filterOptions": [{"filterId": "event", "condition": "edit *.md"}]}),
    );
    assert_eq!(filters["body"]["breakpoints"][0]["verified"], true);
    let watched = editor.request("dataBreakpointInfo", json!({"name": "version"}));
    assert_eq!(watched["body"]["dataId"], "version");
    editor.request("configurationDone", Json::Null);
    machine.stop("s1");
    machine.stop("s1");
    let stopped = editor.until(|message| message["event"] == "stopped");
    assert_eq!(stopped["body"]["reason"], "breakpoint");
    assert_eq!(stopped["body"]["threadId"], 1);
    let threads = editor.request("threads", Json::Null);
    assert_eq!(
        threads["body"]["threads"],
        json!([{"id": 1, "name": "agent"}])
    );
    let trace = editor.request("stackTrace", json!({"threadId": 1}));
    let frame = trace["body"]["stackFrames"][0].clone();
    assert_eq!(frame["line"], 5);
    assert_eq!(frame["source"]["sourceReference"], 1);
    let source = editor.request("source", json!({"sourceReference": 1}));
    assert!(
        source["body"]["content"]
            .as_str()
            .unwrap()
            .starts_with("from runa import")
    );
    let scopes = editor.request("scopes", json!({"frameId": frame["id"]}));
    let locals = scopes["body"]["scopes"][0]["variablesReference"].clone();
    let variables = editor.request("variables", json!({"variablesReference": locals}));
    assert_eq!(variables["body"]["variables"][0]["name"], "version");
    assert_eq!(variables["body"]["variables"][0]["value"], "'2.4'");
    assert_eq!(variables["body"]["variables"][0]["type"], "str");
    let changed = editor.request(
        "setVariable",
        json!({"variablesReference": locals, "name": "version", "value": "['2.5', 2]"}),
    );
    assert_eq!(changed["body"]["value"], "['2.5', 2]");
    assert_eq!(changed["body"]["type"], "list");
    let evaluated = editor.request(
        "evaluate",
        json!({"expression": "version[0] + \" \" + str(version[1])", "frameId": frame["id"], "context": "watch"}),
    );
    assert_eq!(evaluated["body"]["result"], "'2.5 2'");
    assert_eq!(evaluated["body"]["type"], "str");
    let continued = editor.request("continue", json!({"threadId": 1}));
    assert!(
        continued["body"]["instruction"]["text"]
            .as_str()
            .unwrap()
            .contains("Do the tests pass?")
    );
    editor.until(|message| message["event"] == "continued");
    editor.request("disconnect", Json::Null);
    assert!(child.wait().unwrap().success());
    let list_numbers: Vec<u64> = editor
        .list_seen
        .iter()
        .map(|message| message["seq"].as_u64().unwrap())
        .collect();
    assert!(list_numbers.windows(2).all(|pair| pair[0] < pair[1]));
    let list_stops = editor
        .list_seen
        .iter()
        .filter(|message| message["event"] == "stopped")
        .count();
    assert_eq!(list_stops, 1, "each event is told once");
}

#[test]
fn attach_without_stop_on_entry_moves_a_run_on_from_entry() {
    let machine = Machine::new();
    machine.start_at_entry(RELEASE, "s1");
    assert_eq!(machine.stop("s1"), None);
    let (mut child, mut editor) = open_editor(&machine);
    editor.request("initialize", json!({"adapterID": "runa"}));
    let attached = editor.request("attach", json!({"agent": "s1", "stopOnEntry": false}));
    assert_eq!(attached["success"], true);
    editor.until(|message| message["event"] == "continued");
    let output = editor.until(|message| message["event"] == "output");
    assert!(
        output["body"]["output"]
            .as_str()
            .unwrap()
            .contains("Cut tmp-release")
    );
    editor.request("disconnect", Json::Null);
    assert!(child.wait().unwrap().success());
    assert_eq!(
        machine
            .stop("s1")
            .map(|text| text.contains("Do the tests pass?")),
        Some(true)
    );
}
