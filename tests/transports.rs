#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::Mutex;

const RELEASE: &str = r#"from runa import Ask, Do, Start
def release():
    version = "2.4"
    Do("Cut tmp-release and build it.")
    if Ask("Do the tests pass?"):
        Do(f"Tag version {version}.")
Start(release)
"#;

const TOKEN: &str = "secret-token-7f3a";

#[test]
fn commands_go_over_the_debug_socket_when_a_server_listens() {
    let machine = Machine::new();
    machine.start(RELEASE, "s1");
    let mut command = Command::new(runa_rt());
    command
        .arg("--state-dir")
        .arg(machine.state())
        .args(["debug-serve", "--session", "s1", "--once"])
        .stdout(Stdio::piped());
    machine.isolate(&mut command);
    let mut server = command.spawn().unwrap();
    let mut listening = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut listening)
        .unwrap();
    let listening: Json = serde_json::from_str(&listening).unwrap();
    let socket = listening["socket"].as_str().unwrap().to_string();
    assert!(socket.starts_with(machine.state().join("debug").to_str().unwrap()));
    assert_eq!(
        machine.gdb_ok(&["break", "s1", "5"]),
        "Breakpoint 1 at line 5:\n     5      if Ask(\"Do the tests pass?\"):\n"
    );
    assert!(server.wait().unwrap().success(), "the server served once");
    assert!(!std::path::Path::new(&socket).exists());
    assert_eq!(
        machine.gdb_ok(&["break", "s1", "ask"]),
        "Breakpoint 2 at every ask.\n"
    );
}

/// What the fake roost keeps: the deliveries by id, the bodies posted, and how often each delivery
/// was looked at.
#[derive(Default)]
struct Roost {
    map_deliveries: BTreeMap<String, Json>,
    list_posted: Vec<Json>,
    map_looks: BTreeMap<String, usize>,
}

/// Serve roost's routes runa-gdb uses until `/stop`, carrying `caw` requests out as a rook would.
fn serve_roost(listener: &TcpListener, machine: &Machine, roost: &Mutex<Roost>) {
    for stream in listener.incoming() {
        let mut stream = stream.unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request_line = String::new();
        reader.read_line(&mut request_line).unwrap();
        let mut map_headers = BTreeMap::new();
        loop {
            let mut header = String::new();
            reader.read_line(&mut header).unwrap();
            let header = header.trim_end();
            if header.is_empty() {
                break;
            }
            let (name, value) = header.split_once(':').unwrap();
            map_headers.insert(name.trim().to_lowercase(), value.trim().to_string());
        }
        let length: usize = map_headers
            .get("content-length")
            .map_or(0, |length| length.parse().unwrap());
        let mut list_body = vec![0; length];
        reader.read_exact(&mut list_body).unwrap();
        let mut words = request_line.split_whitespace();
        let method = words.next().unwrap().to_string();
        let path = words.next().unwrap().to_string();
        if path == "/stop" {
            respond(&mut stream, 200, &json!({}));
            return;
        }
        if map_headers.get("authorization") != Some(&format!("Bearer {TOKEN}")) {
            respond(&mut stream, 401, &json!({"error": "unauthorized"}));
            continue;
        }
        let (status, answer) = route(&method, &path, &list_body, machine, roost);
        respond(&mut stream, status, &answer);
    }
}

fn route(
    method: &str,
    path: &str,
    list_body: &[u8],
    machine: &Machine,
    roost: &Mutex<Roost>,
) -> (u16, Json) {
    let mut roost = roost.lock().unwrap();
    if method == "GET" && path.starts_with("/v1/resources?kind=agent&q=") {
        let name = path.rsplit('=').next().unwrap();
        let list_resources = if name == "ship" {
            vec![
                json!({"kind": "agent", "id": "s0", "name": "shipyard"}),
                json!({"kind": "agent", "id": "s1", "name": "ship"}),
            ]
        } else {
            Vec::new()
        };
        return (200, json!({ "resources": list_resources }));
    }
    if method == "POST" && path == "/v1/messages" {
        let body: Json = serde_json::from_slice(list_body).unwrap();
        roost.list_posted.push(body.clone());
        let id = format!("d-{}", roost.list_posted.len());
        let delivery = match body["kind"].as_str().unwrap() {
            "caw" if body["options"]["command"] == "request" => {
                let session = body["to"].as_str().unwrap();
                let request = body["options"]["request"].to_string();
                let ran = machine.runa_rt(
                    &["debug-request", "--session", session, "--json", &request],
                    "",
                );
                if ran.is_ok {
                    json!({"id": id, "status": "delivered",
                           "detail": {"result": serde_json::from_str::<Json>(&ran.stdout).unwrap()}})
                } else {
                    json!({"id": id, "status": "failed", "detail": {"reason": ran.stderr.trim()}})
                }
            }
            "spawn" => json!({"id": id, "status": "delivered", "detail": {"reason": "started"}}),
            _ => return (400, json!({"error": "not a delivery this roost takes"})),
        };
        roost.map_deliveries.insert(id.clone(), delivery);
        return (201, json!({"id": id, "status": "pending"}));
    }
    if method == "GET"
        && let Some(id) = path.strip_prefix("/v1/messages/")
    {
        let looks = roost.map_looks.entry(id.to_string()).or_insert(0);
        *looks += 1;
        if *looks == 1 {
            return (200, json!({"id": id, "status": "sent"}));
        }
        return match roost.map_deliveries.get(id) {
            Some(delivery) => (200, delivery.clone()),
            None => (404, json!({"error": "no such delivery"})),
        };
    }
    (404, json!({"error": "no such route"}))
}

fn respond(stream: &mut TcpStream, status: u16, body: &Json) {
    let text = body.to_string();
    write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    )
    .unwrap();
}

fn connect(machine: &Machine, address: &str) {
    std::fs::write(
        machine.root.path.join("config/rook/connect.json"),
        json!({"base_url": format!("http://{address}/"), "token": TOKEN}).to_string(),
    )
    .unwrap();
}

fn stop_roost(address: &str) {
    let mut stream = TcpStream::connect(address).unwrap();
    write!(stream, "GET /stop HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);
}

#[test]
fn commands_reach_a_run_on_another_machine_through_roost() {
    let machine = Machine::new();
    let elsewhere = Machine::new();
    elsewhere.start(RELEASE, "s1");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    connect(&machine, &address);
    let roost = Mutex::new(Roost::default());
    std::thread::scope(|scope| {
        scope.spawn(|| serve_roost(&listener, &elsewhere, &roost));
        let set = machine.gdb_ok(&["break", "ship", "5"]);
        assert_eq!(
            set,
            "Breakpoint 1 at line 5:\n     5      if Ask(\"Do the tests pass?\"):\n"
        );
        elsewhere.stop("s1");
        elsewhere.stop("s1");
        let inspected = machine.gdb_ok(&["inspect", "ship"]);
        assert_has(&inspected, "stopped at line 5 (breakpoint 1)");
        let continued = machine.gdb_json(&["continue", "ship"]);
        assert!(
            continued["body"]["instruction"]["text"]
                .as_str()
                .unwrap()
                .contains("Do the tests pass?")
        );
        assert_eq!(continued["typed_into"], Json::Null);
        assert_eq!(
            machine.gdb_ok(&[
                "--as-agent",
                "raven-1",
                "answer",
                "ship",
                "no",
                "--why",
                "red"
            ]),
            "Answered Do the tests pass?: no. The run takes it as the agent ends its turn.\n\
             answered Do the tests pass?: no, by debugger: red\n"
        );
        let refused = machine.gdb(&["next", "nobody"]);
        assert_eq!(
            refused.stderr,
            "runa-gdb: roost knows no agent nobody, and no run of that name or session is kept here\n"
        );
        let started = machine.gdb_ok(&[
            "start",
            "release",
            "--name",
            "ship",
            "--rook",
            "studio",
            "--cwd",
            "/src/app",
            "--harness",
            "codex",
            "Ship",
            "2.4.",
        ]);
        assert_has(
            &started,
            "Started codex on studio under the debugger, in /src/app, as ship (d-",
        );
        assert_has(
            &started,
            "Its program is paused at entry, before its first statement, once the session starts.\nSet breakpoints with runa-gdb break ship ..., then runa-gdb continue ship (or step ship).\n",
        );
        let straight = machine.gdb_ok(&[
            "start",
            "release",
            "--name",
            "ship",
            "--rook",
            "studio",
            "--cwd",
            "/src/app",
            "--no-stop-on-entry",
            "--arg",
            "version=2.4",
            "--arg",
            "notes=a=b",
            "--args",
            r#"{"files": ["a", "b"], "signed": true, "count": 3, "version": "2.3"}"#,
            "--prompt",
            "Ship 2.4 tonight.",
        ]);
        assert_has(&straight, "Its program runs straight on;");
        let wrong = machine.gdb(&[
            "start", "release", "--name", "ship", "--rook", "studio", "--cwd", "/src/app", "--arg",
            "version",
        ]);
        assert_eq!(
            wrong.stderr,
            "runa-gdb: --arg takes NAME=VALUE, not \"version\"\n"
        );
        let wrong = machine.gdb(&[
            "start",
            "release",
            "--name",
            "ship",
            "--rook",
            "studio",
            "--cwd",
            "/src/app",
            "--args",
            r#"["2.4"]"#,
        ]);
        assert_eq!(
            wrong.stderr,
            "runa-gdb: --args is a JSON object mapping each parameter to its value\n"
        );
        let bad = machine.gdb(&["break", "ship", "99"]);
        assert_eq!(bad.stderr, "runa-gdb: no statement is on line 99\n");
        for ran in [&set, &inspected, &started] {
            assert!(!ran.contains(TOKEN));
        }
        stop_roost(&address);
    });
    let roost = roost.into_inner().unwrap();
    let first = &roost.list_posted[0];
    assert_eq!(first["kind"], "caw");
    assert_eq!(first["to"], "s1");
    assert_eq!(first["options"]["request"]["command"], "addBreakpoint");
    assert_eq!(first["options"]["request"]["type"], "request");
    let answered = roost
        .list_posted
        .iter()
        .find(|body| body["options"]["request"]["command"] == "answer")
        .unwrap();
    assert_eq!(answered["actor"], json!({"kind": "agent", "id": "raven-1"}));
    let list_spawned: Vec<&Json> = roost
        .list_posted
        .iter()
        .filter(|body| body["kind"] == "spawn")
        .collect();
    assert_eq!(
        list_spawned,
        [
            &json!({"kind": "spawn", "rook": "studio", "text": "Ship 2.4.",
                    "options": {"cwd": "/src/app", "harness": "codex", "cookbook": "release",
                                "debug": true, "name": "ship"}}),
            &json!({"kind": "spawn", "rook": "studio", "text": "",
                    "options": {"cwd": "/src/app", "harness": "claude", "cookbook": "release",
                                "debug": true, "name": "ship", "stop_on_entry": false,
                                "args": {"version": "2.4", "notes": "a=b",
                                         "files": ["a", "b"], "signed": true, "count": 3},
                                "prompt": "Ship 2.4 tonight."}}),
        ]
    );
}

#[test]
fn a_wrong_token_or_a_rook_that_fails_says_so_without_the_token() {
    let machine = Machine::new();
    let elsewhere = Machine::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    connect(&machine, &address);
    let roost = Mutex::new(Roost::default());
    std::thread::scope(|scope| {
        scope.spawn(|| serve_roost(&listener, &elsewhere, &roost));
        let failed = machine.gdb(&["inspect", "ship"]);
        assert_eq!(
            failed.stderr,
            "runa-gdb: the agent's rook did not carry it out (failed): runa-rt: session s1 runs no cookbook program here\n"
        );
        std::fs::write(
            machine.root.path.join("config/rook/connect.json"),
            json!({"base_url": format!("http://{address}"), "token": "wrong"}).to_string(),
        )
        .unwrap();
        let unauthorized = machine.gdb(&["inspect", "ship"]);
        assert_has(&unauthorized.stderr, "roost answered 401");
        assert!(!unauthorized.stderr.contains("wrong"));
        stop_roost(&address);
    });
}
