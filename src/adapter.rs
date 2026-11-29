use crate::app::App;
use crate::link::Link;
use runa_rt_debug::{
    Capabilities, Codec, CodecError, Command, EventMessage, EventName, EventsBody, Message,
    Request, Response,
};
use serde_json::{Value as Json, json};
use std::io::{BufRead, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// `runa-gdb dap`: the Debug Adapter Protocol on stdin and stdout, for an editor. It answers
/// `initialize` itself; `attach` names the agent (`{"agent": "ship"}`), as runa-gdb's commands
/// do, and from then every request is carried to the run over the same link a command would take,
/// on this machine or through roost, and every event the run writes comes back, looked for once a
/// second. Messages to the editor are numbered by the adapter.
pub struct DapAdapter<'a> {
    app: &'a App,
}

/// The editor's side of the adapter: where messages go, numbered in order.
struct Editor {
    writer: Box<dyn Write + Send>,
    seq: u64,
}

/// The run's side of the adapter, once attached: the link, and the last event of the run's log
/// the editor has been told.
struct Attached {
    link: Box<dyn Link + Send>,
    told_seq: u64,
}

impl<'a> DapAdapter<'a> {
    /// How often the run is asked for events it wrote.
    pub const ADAPTER_POLL_INTERVAL: Duration = Duration::from_secs(1);

    /// The adapter over the app's links.
    pub fn new(app: &'a App) -> DapAdapter<'a> {
        DapAdapter { app }
    }

    /// Serve the editor until it disconnects or its stream ends.
    ///
    /// # Errors
    ///
    /// [`CodecError`] when the editor's stream fails.
    pub fn serve(
        &self,
        reader: &mut dyn BufRead,
        writer: Box<dyn Write + Send>,
    ) -> Result<(), CodecError> {
        let editor = Mutex::new(Editor { writer, seq: 0 });
        let attached: Mutex<Option<Attached>> = Mutex::new(None);
        let is_closed = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| DapAdapter::poll(&editor, &attached, &is_closed));
            let served = self.read_requests(reader, &editor, &attached);
            is_closed.store(true, Ordering::SeqCst);
            served
        })
    }

    fn read_requests(
        &self,
        reader: &mut dyn BufRead,
        editor: &Mutex<Editor>,
        attached: &Mutex<Option<Attached>>,
    ) -> Result<(), CodecError> {
        while let Some(message) = Codec::read::<Json>(reader)? {
            let Ok(Message::Request(request)) = serde_json::from_value::<Message>(message) else {
                continue;
            };
            let command = Command::named(&request.command);
            match command {
                Some(Command::Initialize) => {
                    let body = serde_json::to_value(Capabilities::runa_rt()).unwrap_or(Json::Null);
                    DapAdapter::respond(editor, &request, Ok(body))?;
                }
                Some(Command::Attach) => {
                    let result = self.attach(&request, attached);
                    let list_resumed = result.as_ref().ok().cloned();
                    DapAdapter::respond(editor, &request, result.map(|_| Json::Null))?;
                    if let Some(list_resumed) = list_resumed {
                        let mut list_events = vec![EventMessage {
                            seq: 0,
                            event: EventName::EVENT_INITIALIZED.to_string(),
                            body: Json::Null,
                        }];
                        list_events.extend(list_resumed);
                        DapAdapter::tell(editor, list_events)?;
                    }
                }
                Some(Command::Disconnect) => {
                    DapAdapter::respond(editor, &request, Ok(Json::Null))?;
                    return Ok(());
                }
                _ => DapAdapter::forward(editor, attached, &request)?,
            }
        }
        Ok(())
    }

    /// Find the run the editor names and attach to it; with `stopOnEntry: false`, a run stopped at
    /// entry goes on, and the events that caused are handed back for the editor.
    fn attach(
        &self,
        request: &Request,
        attached: &Mutex<Option<Attached>>,
    ) -> Result<Vec<EventMessage>, String> {
        let agent = request.arguments["agent"]
            .as_str()
            .ok_or("attach names the agent: {\"agent\": \"<name>\"}")?;
        let mut link = self.app.link(agent).map_err(|error| error.to_string())?;
        let arguments = match request.arguments.get("stopOnEntry") {
            Some(stop_on_entry) => json!({ "stopOnEntry": stop_on_entry }),
            None => Json::Null,
        };
        let attached_exchange = App::exchange(link.as_mut(), Command::Attach, arguments)
            .map_err(|error| error.to_string())?;
        let list_resumed = attached_exchange.list_events;
        let last = App::exchange(link.as_mut(), Command::Events, json!({}))
            .map_err(|error| error.to_string())?;
        let told_seq = serde_json::from_value::<EventsBody>(last.response.body)
            .map_or(0, |body| body.last_seq);
        if let Ok(mut slot) = attached.lock() {
            *slot = Some(Attached { link, told_seq });
        }
        Ok(list_resumed)
    }

    /// Carry an editor's request to the run and bring back its response and events.
    fn forward(
        editor: &Mutex<Editor>,
        attached: &Mutex<Option<Attached>>,
        request: &Request,
    ) -> Result<(), CodecError> {
        let Ok(mut slot) = attached.lock() else {
            return Ok(());
        };
        let Some(run) = slot.as_mut() else {
            return DapAdapter::respond(
                editor,
                request,
                Err("attach to an agent's run first".to_string()),
            );
        };
        match run.link.exchange(request) {
            Ok(exchange) => {
                DapAdapter::send(editor, Message::Response(exchange.response))?;
                let list_new = run.unseen(exchange.list_events);
                DapAdapter::tell(editor, list_new)
            }
            Err(error) => DapAdapter::respond(editor, request, Err(error.to_string())),
        }
    }

    /// While the adapter serves, ask the run for the events it wrote, and tell the editor.
    fn poll(editor: &Mutex<Editor>, attached: &Mutex<Option<Attached>>, is_closed: &AtomicBool) {
        while !is_closed.load(Ordering::SeqCst) {
            std::thread::sleep(DapAdapter::ADAPTER_POLL_INTERVAL);
            let Ok(mut slot) = attached.lock() else {
                return;
            };
            let Some(run) = slot.as_mut() else {
                continue;
            };
            let asked = App::exchange(
                run.link.as_mut(),
                Command::Events,
                json!({ "afterSeq": run.told_seq }),
            );
            let Ok(Ok(body)) =
                asked.map(|exchange| serde_json::from_value::<EventsBody>(exchange.response.body))
            else {
                continue;
            };
            let list_new = run.unseen(body.list_events);
            if DapAdapter::tell(editor, list_new).is_err() {
                return;
            }
        }
    }

    fn respond(
        editor: &Mutex<Editor>,
        request: &Request,
        result: Result<Json, String>,
    ) -> Result<(), CodecError> {
        let (success, message, body) = match result {
            Ok(body) => (true, None, body),
            Err(message) => (false, Some(message), Json::Null),
        };
        DapAdapter::send(
            editor,
            Message::Response(Response {
                seq: 0,
                request_seq: request.seq,
                success,
                command: request.command.clone(),
                message,
                body,
            }),
        )
    }

    fn tell(editor: &Mutex<Editor>, list_events: Vec<EventMessage>) -> Result<(), CodecError> {
        for event in list_events {
            DapAdapter::send(editor, Message::Event(event))?;
        }
        Ok(())
    }

    fn send(editor: &Mutex<Editor>, message: Message) -> Result<(), CodecError> {
        let Ok(mut editor) = editor.lock() else {
            return Ok(());
        };
        editor.seq += 1;
        let seq = editor.seq;
        let message = match message {
            Message::Response(response) => Message::Response(Response { seq, ..response }),
            Message::Event(event) => Message::Event(EventMessage { seq, ..event }),
            Message::Request(request) => Message::Request(Request { seq, ..request }),
        };
        Codec::write(&mut editor.writer, &message)
    }
}

impl Attached {
    /// The events of the run's log the editor has not been told, which it now has.
    fn unseen(&mut self, list_events: Vec<EventMessage>) -> Vec<EventMessage> {
        let told_before = self.told_seq;
        let list_new: Vec<EventMessage> = list_events
            .into_iter()
            .filter(|event| event.log_seq().is_none_or(|log_seq| log_seq > told_before))
            .collect();
        self.told_seq = list_new
            .iter()
            .filter_map(EventMessage::log_seq)
            .fold(told_before, u64::max);
        list_new
    }
}
