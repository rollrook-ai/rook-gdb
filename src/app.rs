use crate::cli::{
    AgentArgs, Command as CliCommand, ForkArgs, InfoWhat, Options, ResumeArgs, StartArgs,
};
use crate::link::{Link, LinkError};
use crate::local::LocalLink;
use crate::pane::PaneTyper;
use crate::render::{Renderer, SourceView};
use crate::roost::{RelayLink, Roost};
use runa_rt_core::{AgentContext, BreakTarget, Context, ForkChange, RunDiff};
use runa_rt_debug::{
    AnswerBody, BreakpointListBody, Command, EvaluateBody, EventMessage, EventName, EventsBody,
    Exchange, ForkBody, InspectBody, Request, ResumeBody, SetPromptBody, SetVariableBody,
    SourceBody,
};
use serde::de::DeserializeOwned;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::time::{Duration, Instant};

/// runa-gdb's commands, carried out on a run through whichever link reaches it.
pub struct App {
    options: Options,
}

/// Why a command failed.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// The request did not get to the run.
    #[error("{0}")]
    Link(#[from] LinkError),
    /// The run refused the request.
    #[error("{0}")]
    Refused(String),
    /// The command's arguments do not fit.
    #[error("{0}")]
    Usage(String),
}

impl App {
    /// How often `--wait` looks for the run's next stop.
    pub const APP_WAIT_INTERVAL: Duration = Duration::from_millis(500);
    /// What names standard input where a file is read.
    pub const APP_STDIN_PATH: &'static str = "-";

    /// The app with the command line's options.
    pub fn new(options: Options) -> App {
        App { options }
    }

    /// Carry out a command.
    ///
    /// # Returns
    ///
    /// What to print.
    ///
    /// # Errors
    ///
    /// [`AppError`] for the command to report.
    pub fn run(&self, command: CliCommand) -> Result<String, AppError> {
        match command {
            CliCommand::Start(args) => self.start(&args),
            CliCommand::Break { agent, list_words } => {
                let target = App::break_target(&list_words)?;
                self.add_breakpoint(&agent, target)
            }
            CliCommand::Watch { agent, name } => {
                self.add_breakpoint(&agent, BreakTarget::Watch { name })
            }
            CliCommand::Info {
                what: InfoWhat::Breakpoints,
                agent,
            } => self.show(&agent, Command::Breakpoints, Json::Null, |body| {
                Ok(Renderer::breakpoint_list(&App::body::<BreakpointListBody>(
                    body,
                )?))
            }),
            CliCommand::Info {
                what: InfoWhat::Prompt,
                agent,
            } => self.show_prompt(&agent),
            CliCommand::Prompt {
                agent,
                prompt,
                file,
            } => match App::given_prompt(prompt, file.as_deref())? {
                Some(prompt) => self.show(
                    &agent,
                    Command::SetPrompt,
                    json!({ "prompt": prompt }),
                    |body| {
                        let set: SetPromptBody = App::body(body)?;
                        Ok(format!("The run's prompt is now {:?}.\n", set.prompt))
                    },
                ),
                None => self.show_prompt(&agent),
            },
            CliCommand::Delete { agent, id } => self.show(
                &agent,
                Command::RemoveBreakpoint,
                json!({ "id": id }),
                |_| Ok(format!("Deleted breakpoint {id}.\n")),
            ),
            CliCommand::Clear { agent, place } => {
                let (file, line) = App::line_place(&place)?;
                let shown = match &file {
                    Some(file) => format!("{file} line {line}"),
                    None => format!("line {line}"),
                };
                self.show(
                    &agent,
                    Command::RemoveBreakpoint,
                    json!({ "line": line, "file": file }),
                    |_| Ok(format!("Cleared the breakpoints on {shown}.\n")),
                )
            }
            CliCommand::List { agent, place } => self.list(&agent, place.as_deref()),
            CliCommand::Step(args) => self.resume(&args, Command::StepIn),
            CliCommand::Next(args) => self.resume(&args, Command::Next),
            CliCommand::Finish(args) => self.resume(&args, Command::StepOut),
            CliCommand::Continue(args) => self.resume(&args, Command::Continue),
            CliCommand::Pause { agent } => {
                self.show(&agent, Command::Pause, json!({ "threadId": 1 }), |_| {
                    Ok("The run stops before its next statement.\n".to_string())
                })
            }
            CliCommand::Print { agent, name, job } => self.show(
                &agent,
                Command::Evaluate,
                json!({ "expression": name, "job": job }),
                |body| {
                    let evaluated: EvaluateBody = App::body(body)?;
                    Ok(format!("{name} = {}\n", evaluated.result))
                },
            ),
            CliCommand::Backtrace { agent, job } => {
                self.show(&agent, Command::Inspect, Json::Null, |body| {
                    let inspected: InspectBody = App::body(body)?;
                    let thread = inspected
                        .run
                        .list_threads
                        .iter()
                        .find(|thread| thread.job == job)
                        .ok_or_else(|| {
                            AppError::Refused(format!(
                                "no subagent runs job {}",
                                job.clone().unwrap_or_default()
                            ))
                        })?;
                    if thread.list_frames.is_empty() {
                        return Ok("Nothing is running.\n".to_string());
                    }
                    let source = SourceView::new(
                        inspected.run.entry.as_deref(),
                        &inspected.map_lines,
                        &inspected.map_files,
                    );
                    Ok(Renderer::frames(&thread.list_frames, &source, ""))
                })
            }
            CliCommand::Inspect { agent } => {
                self.show(&agent, Command::Inspect, Json::Null, |body| {
                    Ok(Renderer::inspection(&App::body::<InspectBody>(body)?))
                })
            }
            CliCommand::Set {
                agent,
                name,
                value,
                job,
            } => self.show(
                &agent,
                Command::SetVariable,
                json!({ "variablesReference": 0, "name": name, "value": value, "job": job }),
                |body| {
                    let set: SetVariableBody = App::body(body)?;
                    Ok(format!("{name} = {}\n", set.value))
                },
            ),
            CliCommand::Answer {
                agent,
                value,
                why,
                job,
            } => self.show(
                &agent,
                Command::Answer,
                json!({ "value": App::answer_value(&value), "why": why, "job": job }),
                |body| Ok(Renderer::answered(&App::body::<AnswerBody>(body)?)),
            ),
            CliCommand::Context { agent, seq, at } => self.show(
                &agent,
                Command::Context,
                json!({ "seq": seq, "at": at }),
                |body| Ok(Renderer::context(&App::body::<Context>(body)?)),
            ),
            CliCommand::Agent(args) => self.agent(&args),
            CliCommand::Fork(args) => self.fork(&args),
            CliCommand::Diff { agent, other, base } => self.show(
                &agent,
                Command::Diff,
                json!({ "other": other, "base": base }),
                |body| Ok(Renderer::diff(&App::body::<RunDiff>(body)?)),
            ),
            CliCommand::Events { agent, after } => self.show(
                &agent,
                Command::Events,
                json!({ "afterSeq": after }),
                |body| {
                    let events: EventsBody = App::body(body)?;
                    let mut text = String::new();
                    for event in &events.list_events {
                        let _ = writeln!(text, "{}", App::event_line(event));
                    }
                    Ok(text)
                },
            ),
            CliCommand::Dap => Err(AppError::Usage(
                "dap speaks on stdin and stdout; it is not run as a command".to_string(),
            )),
        }
    }

    /// The link to the run an agent names: a session or run kept on this machine, else the agent
    /// on roost.
    ///
    /// # Errors
    ///
    /// [`AppError::Usage`] when `--local` finds nothing here, and the errors of reaching roost.
    pub fn link(&self, agent: &str) -> Result<Box<dyn Link + Send>, AppError> {
        let state_dir = LocalLink::state_dir(self.options.state_dir.as_deref());
        if !self.options.remote
            && let Some(link) = LocalLink::find(&self.options.runa_rt, &state_dir, agent)
        {
            return Ok(Box::new(link));
        }
        if self.options.local {
            return Err(AppError::Usage(format!(
                "no session or run {agent} is kept in {}",
                state_dir.display()
            )));
        }
        let relay = RelayLink::new(Roost::load()?, agent)?
            .with_actor(self.options.as_agent.clone())
            .with_timeout(Duration::from_secs(self.options.timeout));
        Ok(Box::new(relay))
    }

    /// Carry out one request and print its body, through `render`, or as JSON with `--json`.
    fn show(
        &self,
        agent: &str,
        command: Command,
        arguments: Json,
        render: impl FnOnce(&Json) -> Result<String, AppError>,
    ) -> Result<String, AppError> {
        let mut link = self.link(agent)?;
        let exchange = App::exchange(link.as_mut(), command, arguments)?;
        if self.options.json {
            return Ok(App::pretty(&json!({
                "body": exchange.response.body,
                "events": exchange.list_events,
            })));
        }
        let mut text = render(&exchange.response.body)?;
        let shown = Renderer::events(&exchange.list_events);
        if command != Command::Breakpoints {
            text.push_str(&shown);
        }
        Ok(text)
    }

    fn add_breakpoint(&self, agent: &str, target: BreakTarget) -> Result<String, AppError> {
        self.show(
            agent,
            Command::AddBreakpoint,
            json!({ "target": target }),
            |body| Ok(Renderer::added(&App::body::<BreakpointListBody>(body)?)),
        )
    }

    /// Move the run on, type what it hands the agent into the agent's pane when the run is on this
    /// machine, and with `--wait` wait for it to stop again.
    fn resume(&self, args: &ResumeArgs, command: Command) -> Result<String, AppError> {
        let mut link = self.link(&args.agent)?;
        let exchange = App::exchange(link.as_mut(), command, json!({ "threadId": 1 }))?;
        let resumed: ResumeBody = App::body(&exchange.response.body)?;
        let mut list_events = exchange.list_events;
        let mut typed = Json::Null;
        let mut text = String::new();
        if let Some(instruction) = resumed
            .instruction
            .as_ref()
            .filter(|instruction| instruction.thread_id == 1)
        {
            match link.local_session() {
                Some(_) if args.no_type => {
                    let _ = writeln!(text, "Hand the agent this:\n{}", instruction.text);
                }
                Some(session) => {
                    let typer = PaneTyper::from_env();
                    let state_dir = LocalLink::state_dir(self.options.state_dir.as_deref());
                    match typer.pane_of(&session, &state_dir) {
                        Some(pane) => match typer.type_into(&pane, &instruction.text) {
                            Ok(()) => {
                                typed = json!(pane);
                                let _ = writeln!(text, "Typed it into the agent's pane {pane}.");
                            }
                            Err(error) => {
                                let _ = writeln!(
                                    text,
                                    "Could not type it into pane {pane} ({error}); hand the agent this:\n{}",
                                    instruction.text
                                );
                            }
                        },
                        None => {
                            let _ = writeln!(
                                text,
                                "No tmux pane runs session {session}; hand the agent this:\n{}",
                                instruction.text
                            );
                        }
                    }
                }
                None => {}
            }
        }
        if let Some(seconds) = args.wait {
            let is_ended = |list_events: &[EventMessage]| {
                list_events.iter().any(|event| {
                    event.event == EventName::EVENT_STOPPED
                        || event.event == EventName::EVENT_TERMINATED
                })
            };
            let deadline = Instant::now() + Duration::from_secs(seconds);
            let mut after_seq = list_events
                .iter()
                .filter_map(EventMessage::log_seq)
                .max()
                .unwrap_or(0);
            if after_seq == 0 {
                let last: EventsBody = App::body(
                    &App::exchange(link.as_mut(), Command::Events, json!({}))?
                        .response
                        .body,
                )?;
                after_seq = last.last_seq;
            }
            while !is_ended(&list_events) && Instant::now() < deadline {
                std::thread::sleep(App::APP_WAIT_INTERVAL);
                let caught_up: EventsBody = App::body(
                    &App::exchange(
                        link.as_mut(),
                        Command::Events,
                        json!({ "afterSeq": after_seq }),
                    )?
                    .response
                    .body,
                )?;
                after_seq = caught_up.last_seq.max(after_seq);
                list_events.extend(caught_up.list_events);
            }
            if !is_ended(&list_events) {
                text.push_str("Still running; it has not stopped again yet.\n");
            }
        }
        if self.options.json {
            return Ok(App::pretty(&json!({
                "body": resumed,
                "events": list_events,
                "typed_into": typed,
            })));
        }
        let mut shown = Renderer::events(&list_events);
        if shown.is_empty() && resumed.instruction.is_none() {
            shown = "Nothing to go on from: the run is not stopped.\n".to_string();
        }
        Ok(shown + &text)
    }

    fn agent(&self, args: &AgentArgs) -> Result<String, AppError> {
        let is_styled = Renderer::is_styled();
        self.show(
            &args.agent,
            Command::AgentContext,
            json!({ "seq": args.seq, "at": args.at, "job": args.job, "limit": args.limit }),
            |body| {
                Ok(Renderer::agent_context(
                    &App::body::<AgentContext>(body)?,
                    !args.memory_only,
                    !args.context_only,
                    is_styled,
                ))
            },
        )
    }

    fn fork(&self, args: &ForkArgs) -> Result<String, AppError> {
        let change = match (&args.answer, &args.set) {
            (Some(answer), _) => ForkChange::Answer {
                value: App::answer_value(answer),
                why: args.why.clone(),
            },
            (None, Some(set)) => {
                let (name, value) = set
                    .split_once('=')
                    .ok_or_else(|| AppError::Usage("--set takes NAME=VALUE".to_string()))?;
                ForkChange::Variable {
                    name: name.to_string(),
                    value: App::json_or_text(value),
                    job: args.job.clone(),
                }
            }
            (None, None) => ForkChange::Nothing,
        };
        let seq = args.seq;
        self.show(
            &args.agent,
            Command::Fork,
            json!({
                "seq": seq,
                "change": change,
                "session": args.session,
                "runId": args.run_id,
            }),
            |body| Ok(Renderer::forked(&App::body::<ForkBody>(body)?, seq)),
        )
    }

    /// Show the run's prompt and where it came from.
    fn show_prompt(&self, agent: &str) -> Result<String, AppError> {
        self.show(agent, Command::Inspect, Json::Null, |body| {
            let inspected: InspectBody = App::body(body)?;
            Ok(Renderer::prompt_line(&inspected.run))
        })
    }

    /// A prompt given as text, or in a file (`-` for standard input); `None` for neither.
    fn given_prompt(
        prompt: Option<String>,
        file: Option<&std::path::Path>,
    ) -> Result<Option<String>, AppError> {
        if prompt.is_some() {
            return Ok(prompt);
        }
        let Some(file) = file else {
            return Ok(None);
        };
        let read = if file == std::path::Path::new(App::APP_STDIN_PATH) {
            std::io::read_to_string(std::io::stdin())
        } else {
            std::fs::read_to_string(file)
        };
        read.map(Some).map_err(|error| {
            AppError::Usage(format!(
                "cannot read the prompt from {}: {error}",
                file.display()
            ))
        })
    }

    /// Ask a rook, through roost, to start a session under the debugger as a named agent.
    fn start(&self, args: &StartArgs) -> Result<String, AppError> {
        let roost = Roost::load()?;
        let mut body = json!({
            "kind": "spawn",
            "rook": args.rook,
            "text": args.list_prompt.join(" "),
            "options": {
                "cwd": args.cwd,
                "harness": args.harness.name(),
                "cookbook": args.cookbook,
                "debug": true,
                "name": args.name,
            },
        });
        if args.no_stop_on_entry {
            body["options"]["stop_on_entry"] = json!(false);
        }
        let map_args = App::run_arguments(args)?;
        if !map_args.is_empty() {
            body["options"]["args"] = json!(map_args);
        }
        if let Some(prompt) = App::given_prompt(args.prompt.clone(), args.prompt_file.as_deref())? {
            body["options"]["prompt"] = json!(prompt);
        }
        if let Some(actor) = &self.options.as_agent {
            body["actor"] = json!({"kind": "agent", "id": actor});
        }
        let sent = roost.request("POST", "/v1/messages", Some(&body))?;
        let delivery_id = sent["id"].as_str().unwrap_or_default().to_string();
        let done = roost.wait_delivery(&delivery_id, Duration::from_secs(self.options.timeout))?;
        let status = done["status"].as_str().unwrap_or_default();
        if status != "delivered" {
            return Err(AppError::Link(LinkError::Undelivered {
                status: status.to_string(),
                reason: done["detail"]["reason"]
                    .as_str()
                    .unwrap_or("no reason given")
                    .to_string(),
            }));
        }
        if self.options.json {
            return Ok(App::pretty(&done));
        }
        let started = format!(
            "Started {} on {} under the debugger, in {}, as {} ({delivery_id}).\n",
            args.harness.name(),
            args.rook,
            args.cwd,
            args.name,
        );
        let next = if args.no_stop_on_entry {
            format!(
                "Its program runs straight on; stop it with runa-gdb break {} ... or runa-gdb pause {}.\n",
                args.name, args.name
            )
        } else {
            format!(
                "Its program is paused at entry, before its first statement, once the session starts.\nSet breakpoints with runa-gdb break {} ..., then runa-gdb continue {} (or step {}).\n",
                args.name, args.name, args.name
            )
        };
        Ok(started + &next)
    }

    /// The run's arguments from `--args`, a JSON object, then `--arg NAME=VALUE`, whose value is
    /// text and wins over the object's for its name.
    fn run_arguments(args: &StartArgs) -> Result<BTreeMap<String, Json>, AppError> {
        let mut map_args = BTreeMap::new();
        if let Some(text) = &args.args_json {
            let value: Json = serde_json::from_str(text)
                .map_err(|error| AppError::Usage(format!("--args is not JSON: {error}")))?;
            let Json::Object(map_json) = value else {
                return Err(AppError::Usage(
                    "--args is a JSON object mapping each parameter to its value".to_string(),
                ));
            };
            for (name, value) in map_json {
                let is_list_of_text = value
                    .as_array()
                    .is_some_and(|list_items| list_items.iter().all(Json::is_string));
                if !(value.is_string() || value.is_boolean() || is_list_of_text) {
                    return Err(AppError::Usage(format!(
                        "--args gives {name} a value that is not a string, an array of strings or a boolean"
                    )));
                }
                map_args.insert(name, value);
            }
        }
        for spec in &args.list_args {
            let Some((name, value)) = spec
                .split_once('=')
                .filter(|(name, _)| !name.trim().is_empty())
            else {
                return Err(AppError::Usage(format!(
                    "--arg takes NAME=VALUE, not {spec:?}"
                )));
            };
            map_args.insert(name.trim().to_string(), json!(value));
        }
        Ok(map_args)
    }

    /// Carry one request through a link, failing when the run refuses it.
    pub fn exchange(
        link: &mut dyn Link,
        command: Command,
        arguments: Json,
    ) -> Result<Exchange, AppError> {
        let exchange = link.exchange(&Request::new(1, command, arguments))?;
        if !exchange.response.success {
            return Err(AppError::Refused(
                exchange
                    .response
                    .message
                    .clone()
                    .unwrap_or_else(|| format!("{} was refused", command.name())),
            ));
        }
        Ok(exchange)
    }

    fn break_target(list_words: &[String]) -> Result<BreakTarget, AppError> {
        let words: Vec<&str> = list_words.iter().map(String::as_str).collect();
        match words.as_slice() {
            ["ask"] => Ok(BreakTarget::Ask),
            ["on", event, rest @ ..] => serde_json::from_value(json!({
                "type": "event",
                "event": event,
                "pattern": rest.first(),
            }))
            .map_err(|_| {
                AppError::Usage(format!(
                    "no event {event}: start, edit, command, prompt or idle"
                ))
            }),
            [place] => App::line_place(place)
                .map(|(file, line)| BreakTarget::Line { line, file })
                .map_err(|_| {
                    AppError::Usage(format!("not a line, FILE:LINE, ask or on EVENT: {place}"))
                }),
            _ => Err(AppError::Usage(
                "break takes LINE, FILE:LINE, ask, or on EVENT [PATTERN]".to_string(),
            )),
        }
    }

    /// A line as a breakpoint names it: `LINE` in the entry, or `FILE:LINE` in a file of the
    /// program, by its path, the end of its path or its module.
    fn line_place(place: &str) -> Result<(Option<String>, usize), AppError> {
        let bad = || AppError::Usage(format!("not a line or FILE:LINE: {place}"));
        match place.rsplit_once(':') {
            Some((file, line)) if !file.is_empty() => line
                .parse::<usize>()
                .map(|line| (Some(file.to_string()), line))
                .map_err(|_| bad()),
            _ => place
                .parse::<usize>()
                .map(|line| (None, line))
                .map_err(|_| bad()),
        }
    }

    /// The source around a place: `LINE` of the entry, `FILE:LINE`, `FILE` from its top, or where
    /// the run is stopped (else the entry's top) when none is named.
    fn list(&self, agent: &str, place: Option<&str>) -> Result<String, AppError> {
        let mut link = self.link(agent)?;
        let inspected: InspectBody = App::body(
            &App::exchange(link.as_mut(), Command::Inspect, Json::Null)?
                .response
                .body,
        )?;
        let entry = inspected.run.entry.clone();
        let (file, line) = match place {
            Some(place) => match App::line_place(place) {
                Ok(named) => named,
                Err(_) => (Some(place.to_string()), 1),
            },
            None => match &inspected.run.paused {
                Some(paused) if paused.line > 0 => (paused.file.clone(), paused.line),
                _ => (None, 1),
            },
        };
        let source = json!({ "name": file.clone().or_else(|| entry.clone()) });
        let body: SourceBody = App::body(
            &App::exchange(link.as_mut(), Command::Source, json!({ "source": source }))?
                .response
                .body,
        )?;
        if self.options.json {
            return Ok(App::pretty(&json!({ "body": body, "events": [] })));
        }
        let at = inspected
            .run
            .paused
            .as_ref()
            .map(|paused| (paused.file.clone().or_else(|| entry.clone()), paused.line));
        let shown = file.or_else(|| entry.clone());
        Ok(Renderer::listing(
            &body.content,
            shown.as_deref(),
            line,
            at.as_ref()
                .filter(|(at_file, _)| *at_file == shown)
                .map(|(_, at_line)| *at_line),
        ))
    }

    fn answer_value(text: &str) -> Json {
        match text {
            "yes" => json!(true),
            "no" => json!(false),
            _ => App::json_or_text(text),
        }
    }

    fn json_or_text(text: &str) -> Json {
        serde_json::from_str(text).unwrap_or_else(|_| json!(text))
    }

    fn event_line(event: &EventMessage) -> String {
        let shown = Renderer::events(std::slice::from_ref(event));
        let seq = event
            .log_seq()
            .map(|seq| format!("#{seq:<5}"))
            .unwrap_or_default();
        let shown = shown.trim_end();
        if shown.is_empty() {
            format!("{seq}{}", event.event)
        } else {
            format!("{seq}{shown}")
        }
    }

    fn body<T: DeserializeOwned>(body: &Json) -> Result<T, AppError> {
        serde_json::from_value(body.clone())
            .map_err(|error| AppError::Link(LinkError::Unreadable(error)))
    }

    /// JSON as printed, ending in a newline.
    pub fn pretty(value: &Json) -> String {
        format!(
            "{}\n",
            serde_json::to_string_pretty(value).unwrap_or_default()
        )
    }
}
