use runa_rt_core::{
    AgentContext, AgentEntry, BreakTarget, Breakpoint, Constant, Context, Event, EventBody,
    Failure, FrameView, Input, Inspection, Pending, PromptSource, RunDiff, RunStatus, ThreadView,
    Typed,
};
use runa_rt_debug::{
    AnswerBody, BreakpointListBody, EventMapper, EventMessage, EventName, FileLineTexts, ForkBody,
    InspectBody, LineTexts, OutputBody, StoppedBody, TerminatedBody, Variable,
};
use serde::Serialize;
use serde_json::Value as Json;
use std::fmt::Write;

/// Turns what the run gave into text for a person: compact, one thing a line, each frame with its
/// line of source.
pub struct Renderer;

/// The program's source as a run's reply gives it: which file is the entry, and the text of the
/// lines the reply names, the entry's and each file's. A place in the entry is shown by its line
/// alone, as in a program of one file; a place in another file by the file and the line.
pub struct SourceView<'a> {
    entry: Option<&'a str>,
    map_lines: &'a LineTexts,
    map_files: &'a FileLineTexts,
}

impl<'a> SourceView<'a> {
    /// No lines of either kind, for a reply that names none.
    const SOURCE_NO_LINES: &'static LineTexts = &LineTexts::new();
    /// No files' lines, for a reply that names none.
    const SOURCE_NO_FILES: &'static FileLineTexts = &FileLineTexts::new();

    /// A reply's source: its entry, the entry's lines and each file's.
    pub fn new(
        entry: Option<&'a str>,
        map_lines: &'a LineTexts,
        map_files: &'a FileLineTexts,
    ) -> SourceView<'a> {
        SourceView {
            entry,
            map_lines,
            map_files,
        }
    }

    /// A reply that names an entry and no lines.
    pub fn of_entry(entry: Option<&'a str>) -> SourceView<'a> {
        SourceView::new(
            entry,
            SourceView::SOURCE_NO_LINES,
            SourceView::SOURCE_NO_FILES,
        )
    }

    /// The file of a place when it is not the entry.
    pub fn other_file<'b>(&self, file: Option<&'b str>) -> Option<&'b str> {
        file.filter(|file| Some(*file) != self.entry)
    }

    /// Where a line is: `line 12` in the entry, `optimize/diagnose.runa line 12` in another file.
    pub fn place(&self, file: Option<&str>, line: usize) -> String {
        match self.other_file(file) {
            Some(file) => format!("{file} line {line}"),
            None => format!("line {line}"),
        }
    }

    /// The same as a column, the line padded as a program of one file shows it.
    pub fn place_column(&self, file: Option<&str>, line: Option<usize>) -> String {
        match (self.other_file(file), line) {
            (Some(file), Some(line)) => format!("{file} line {line:<4}"),
            (None, Some(line)) => format!("line {line:<4}"),
            (_, None) => " ".repeat(9),
        }
    }

    /// A line's text, from its file's lines, or the entry's for the entry.
    pub fn text(&self, file: Option<&str>, line: usize) -> Option<&'a str> {
        let from_file = file
            .and_then(|file| self.map_files.get(file))
            .and_then(|map_lines| map_lines.get(&line));
        match self.other_file(file) {
            Some(_) => from_file,
            None => from_file.or_else(|| self.map_lines.get(&line)),
        }
        .map(String::as_str)
    }
}

impl Renderer {
    /// How many of the run's latest events `inspect` shows.
    pub const RENDER_TRACE_SHOWN: usize = 12;
    const MILLIS_PER_SECOND: u64 = 1000;
    const SECONDS_PER_MINUTE: u64 = 60;
    const SECONDS_PER_HOUR: u64 = 3600;
    const SECONDS_PER_DAY: u64 = 86_400;
    /// How much of a long text a line shows.
    pub const RENDER_TEXT_MAX: usize = 160;
    /// How many lines of a tool call or result the agent's conversation shows.
    pub const RENDER_TOOL_LINES: usize = 12;
    /// The escape that dims what follows.
    pub const RENDER_DIM: &'static str = "\x1b[2m";
    /// The escape that ends a dim stretch.
    pub const RENDER_RESET: &'static str = "\x1b[0m";

    /// The events of an exchange, one line each; those a person need not see are left out.
    pub fn events(list_events: &[EventMessage]) -> String {
        let mut text = String::new();
        for event in list_events {
            match event.event.as_str() {
                EventName::EVENT_STOPPED => {
                    if let Ok(stopped) = serde_json::from_value::<StoppedBody>(event.body.clone()) {
                        text.push_str(&Renderer::stopped(&stopped));
                    }
                }
                EventName::EVENT_OUTPUT => {
                    if let Ok(output) = serde_json::from_value::<OutputBody>(event.body.clone()) {
                        let _ = writeln!(text, "{}", Renderer::clipped(output.output.trim_end()));
                    }
                }
                EventName::EVENT_TERMINATED => {
                    let terminated: TerminatedBody =
                        serde_json::from_value(event.body.clone()).unwrap_or_default();
                    text.push_str(if terminated.status == "failed" {
                        "The run gave up.\n"
                    } else {
                        "The run is done, until a handler is set off again.\n"
                    });
                }
                _ => {}
            }
        }
        text
    }

    /// Where the run stopped, and the line it stopped before.
    pub fn stopped(stopped: &StoppedBody) -> String {
        let mut text = format!("Stopped at {}", stopped.description);
        if let Some(function) = &stopped.function {
            let _ = write!(text, " in {function}");
        }
        let source = SourceView::of_entry(stopped.entry.as_deref());
        if let Some(file) = source.other_file(stopped.file.as_deref()) {
            let _ = write!(text, ", {file}");
        }
        match (stopped.line, &stopped.line_text) {
            (Some(line), Some(line_text)) => {
                let _ = write!(text, ":\n{}", Renderer::source_line(line, line_text));
            }
            (Some(line), None) => {
                let _ = writeln!(text, ", line {line}");
            }
            (None, _) => text.push_str(".\n"),
        }
        text
    }

    /// The breakpoints, as `info breakpoints` shows them.
    pub fn breakpoint_list(body: &BreakpointListBody) -> String {
        if body.list_breakpoints.is_empty() {
            return "No breakpoints.\n".to_string();
        }
        let source = SourceView::new(body.entry.as_deref(), &body.map_lines, &body.map_files);
        let mut text = format!("{:<5}{:<28}{}\n", "Num", "What", "Hits");
        for breakpoint in &body.list_breakpoints {
            let mut row = format!(
                "{:<5}{:<28}{}",
                breakpoint.id,
                Renderer::target(&breakpoint.target, &source),
                breakpoint.hits
            );
            if let Some(line_text) = Renderer::line_of_target(&breakpoint.target, &source) {
                let _ = write!(row, "    {}", line_text.trim());
            }
            let _ = writeln!(text, "{row}");
        }
        text
    }

    /// The breakpoint just set.
    pub fn added(body: &BreakpointListBody) -> String {
        let Some(added) = &body.added else {
            return String::new();
        };
        let source = SourceView::new(body.entry.as_deref(), &body.map_lines, &body.map_files);
        Renderer::breakpoint_set(added, &source)
    }

    fn breakpoint_set(breakpoint: &Breakpoint, source: &SourceView) -> String {
        match &breakpoint.target {
            BreakTarget::Line { line, file } => {
                let place = source.place(file.as_deref(), *line);
                match source.text(file.as_deref(), *line) {
                    Some(line_text) => format!(
                        "Breakpoint {} at {place}:\n{}",
                        breakpoint.id,
                        Renderer::source_line(*line, line_text)
                    ),
                    None => format!("Breakpoint {} at {place}.\n", breakpoint.id),
                }
            }
            BreakTarget::Ask => format!("Breakpoint {} at every ask.\n", breakpoint.id),
            BreakTarget::Event { .. } => format!(
                "Breakpoint {} {}.\n",
                breakpoint.id,
                Renderer::target(&breakpoint.target, source)
            ),
            BreakTarget::Watch { name } => format!("Watchpoint {} on {name}.\n", breakpoint.id),
        }
    }

    /// What a breakpoint stops on, in a few words: a line of another file than the entry as
    /// `FILE:LINE`, as `break` takes it.
    pub fn target(target: &BreakTarget, source: &SourceView) -> String {
        match target {
            BreakTarget::Line { line, file } => match source.other_file(file.as_deref()) {
                Some(file) => format!("{file}:{line}"),
                None => format!("line {line}"),
            },
            BreakTarget::Ask => "every ask".to_string(),
            BreakTarget::Event { event, pattern } => {
                let event = Renderer::name_of(event);
                match pattern {
                    Some(pattern) => format!("on {event} {pattern}"),
                    None => format!("on {event}"),
                }
            }
            BreakTarget::Watch { name } => format!("watch {name}"),
        }
    }

    fn line_of_target<'a>(target: &BreakTarget, source: &SourceView<'a>) -> Option<&'a str> {
        match target {
            BreakTarget::Line { line, file } => source.text(file.as_deref(), *line),
            BreakTarget::Ask | BreakTarget::Event { .. } | BreakTarget::Watch { .. } => None,
        }
    }

    /// The run's prompt as `inspect` and `info prompt` show it, with where it came from.
    pub fn prompt_line(run: &Inspection) -> String {
        let by = match run.prompt_by {
            Some(PromptSource::Launch) => " (given at launch)",
            Some(PromptSource::FirstPrompt) => " (the session's first prompt)",
            Some(PromptSource::Debugger) => " (set from the debugger)",
            Some(PromptSource::None) | None => "",
        };
        match run.prompt.as_deref() {
            None => "prompt: none yet; the run takes the session's first prompt\n".to_string(),
            Some("") => "prompt: none\n".to_string(),
            Some(prompt) => format!("prompt: {prompt:?}{by}\n"),
        }
    }

    /// The whole run, as `inspect` shows it.
    pub fn inspection(body: &InspectBody) -> String {
        let run = &body.run;
        let source = SourceView::new(run.entry.as_deref(), &body.map_lines, &body.map_files);
        let mut text = Renderer::run_header(run, &source);
        text.push_str(&Renderer::prompt_line(run));
        for thread in &run.list_threads {
            text.push_str(&Renderer::thread(thread, &source));
        }
        if run.list_breakpoints.is_empty() {
            text.push_str("breakpoints: none\n");
        } else {
            let list_shown: Vec<String> = run
                .list_breakpoints
                .iter()
                .map(|breakpoint| {
                    let hits = match breakpoint.hits {
                        0 => String::new(),
                        1 => " (1 hit)".to_string(),
                        hits => format!(" ({hits} hits)"),
                    };
                    format!(
                        "{} {}{hits}",
                        breakpoint.id,
                        Renderer::target(&breakpoint.target, &source)
                    )
                })
                .collect();
            let _ = writeln!(text, "breakpoints: {}", list_shown.join(", "));
        }
        for job in &run.list_jobs {
            let status = Renderer::name_of(&job.status);
            let _ = writeln!(text, "job {} ({}): {status}", job.id, job.name);
        }
        let skipped = run
            .list_trace
            .len()
            .saturating_sub(Renderer::RENDER_TRACE_SHOWN);
        if run.list_trace.len() > skipped {
            text.push_str("latest:\n");
        }
        for event in &run.list_trace[skipped..] {
            let _ = writeln!(text, "  {}", Renderer::event_line(event, &source));
        }
        text
    }

    fn run_header(run: &Inspection, source: &SourceView) -> String {
        let mode = Renderer::name_of(&run.mode);
        let mut text = format!(
            "run {} of cookbook {}, {mode} mode: {}",
            run.run_id,
            run.cookbook,
            Renderer::status(&run.status)
        );
        if let Some(paused) = &run.paused {
            let reason = serde_json::to_value(&paused.reason).unwrap_or(Json::Null);
            let what = reason["type"]
                .as_str()
                .unwrap_or_default()
                .replace('_', " ");
            let id = reason["id"]
                .as_u64()
                .map(|id| format!(" {id}"))
                .unwrap_or_default();
            if what == "entry" {
                text.push_str(" at entry, before anything has run");
            } else {
                let place = source.place(paused.file.as_deref(), paused.line);
                let _ = write!(text, " at {place} ({what}{id})");
            }
        }
        text.push('\n');
        text
    }

    /// The frames of a thread, innermost first, each with its variables, then what it waits on.
    pub fn thread(thread: &ThreadView, source: &SourceView) -> String {
        let mut text = match &thread.job {
            Some(job) => format!("job {job}:\n"),
            None => "agent:\n".to_string(),
        };
        if thread.list_frames.is_empty() {
            text.push_str("  nothing running\n");
        }
        text.push_str(&Renderer::frames(&thread.list_frames, source, "  "));
        if let Some(pending) = &thread.pending {
            let _ = writeln!(text, "  waiting on {}", Renderer::pending(pending, source));
        }
        text
    }

    /// Frames, innermost first, each with its line of source and its variables.
    pub fn frames(list_frames: &[FrameView], source: &SourceView, indent: &str) -> String {
        let mut text = String::new();
        let width = list_frames
            .iter()
            .map(|frame| frame.name.chars().count())
            .max()
            .unwrap_or(0);
        for (depth, frame) in list_frames.iter().rev().enumerate() {
            let line_text = source
                .text(frame.file.as_deref(), frame.line)
                .map(str::trim)
                .unwrap_or_default();
            let row = format!(
                "{indent}#{depth:<3}{:<width$}  {} {line_text}",
                frame.name,
                source.place_column(frame.file.as_deref(), Some(frame.line))
            );
            let _ = writeln!(text, "{}", row.trim_end());
            for (name, value) in &frame.map_variables {
                let _ = writeln!(text, "{indent}      {}", Renderer::variable(name, value));
            }
            if !frame.error.is_empty() {
                let error = Constant::str(frame.error.as_str());
                let _ = writeln!(
                    text,
                    "{indent}      {}",
                    Renderer::variable("error", &error)
                );
            }
        }
        text
    }

    /// What a thread waits on.
    pub fn pending(pending: &Pending, source: &SourceView) -> String {
        match pending {
            Pending::Step {
                text, line, file, ..
            } => {
                format!(
                    "a step, {}: {}",
                    source.place(file.as_deref(), *line),
                    Renderer::clipped(text)
                )
            }
            Pending::Ask {
                question,
                line,
                file,
                answer,
                ..
            } => {
                let mut text = format!(
                    "an answer, {}: {question}",
                    source.place(file.as_deref(), *line)
                );
                if let Some(answer) = answer {
                    let _ = write!(
                        text,
                        " (answered {} by {})",
                        EventMapper::answer_shown(&answer.value),
                        Renderer::name_of(&answer.by)
                    );
                }
                text
            }
            Pending::Wait {
                list_jobs,
                line,
                file,
            } => {
                format!(
                    "jobs {}, {}",
                    list_jobs.join(", "),
                    source.place(file.as_deref(), *line)
                )
            }
            Pending::Sleep {
                until_ms,
                line,
                file,
            } => {
                format!(
                    "the clock, until {}, {}",
                    Renderer::clock_time(*until_ms),
                    source.place(file.as_deref(), *line)
                )
            }
        }
    }

    /// A time in milliseconds since the Unix epoch, as UTC hours, minutes and seconds.
    fn clock_time(at_ms: u64) -> String {
        let seconds_of_day = (at_ms / Renderer::MILLIS_PER_SECOND) % Renderer::SECONDS_PER_DAY;
        format!(
            "{:02}:{:02}:{:02} UTC",
            seconds_of_day / Renderer::SECONDS_PER_HOUR,
            seconds_of_day % Renderer::SECONDS_PER_HOUR / Renderer::SECONDS_PER_MINUTE,
            seconds_of_day % Renderer::SECONDS_PER_MINUTE
        )
    }

    /// One event of the log, in a few words.
    pub fn event_line(event: &Event, source: &SourceView) -> String {
        let line = source.place_column(event.file(), event.line());
        let summary = match &event.body {
            EventBody::Input { input } => Renderer::input(input),
            EventBody::Told { what, text, .. } => {
                format!(
                    "told {}: {}",
                    Renderer::name_of(what),
                    Renderer::clipped(text)
                )
            }
            EventBody::StepDone { .. } => "step done".to_string(),
            EventBody::Answered { answer, .. } => format!(
                "answered {} by {}: {}",
                EventMapper::answer_shown(&answer.value),
                Renderer::name_of(&answer.by),
                Renderer::clipped(&answer.why)
            ),
            EventBody::Sh { command, result } => {
                format!("$ {} -> exit {}", Renderer::clipped(command), result.code)
            }
            EventBody::SlotWritten {
                name: Some(name),
                value,
                ..
            } => Renderer::variable(name, value),
            EventBody::Branch { holds, .. } => (if *holds {
                "branch taken"
            } else {
                "branch not taken"
            })
            .to_string(),
            EventBody::LoopStarted { value } => format!("loop over {}", Renderer::value(value)),
            EventBody::LoopRound { round: 0, .. } => "loop over".to_string(),
            EventBody::LoopRound { round, item, .. } => match item {
                Some(item) => format!("round {round}: {}", Renderer::value(item)),
                None => format!("round {round}"),
            },
            EventBody::FramePushed { name, .. } => format!("enter {name}"),
            EventBody::Paused { reason } => {
                let reason = serde_json::to_value(reason).unwrap_or(Json::Null);
                format!("stopped ({})", reason["type"].as_str().unwrap_or_default())
            }
            EventBody::Resumed { by } => format!("went on ({by})"),
            EventBody::Warned { text } => format!("warning: {}", Renderer::clipped(text)),
            EventBody::RuntimeError { message } => format!("error: {}", Renderer::clipped(message)),
            EventBody::RunFailed { error } => format!("gave up: {}", Renderer::clipped(error)),
            EventBody::Printed { text } => format!("print: {}", Renderer::clipped(text)),
            EventBody::Raised { failure } => format!("raised {}", Renderer::failure(failure)),
            EventBody::Caught { .. } => "caught".to_string(),
            EventBody::DeferFailed { failure, .. } => {
                format!("a defer failed: {}", Renderer::failure(failure))
            }
            EventBody::JobDone {
                job,
                failure: Some(failure),
                ..
            } => format!("job {job} failed: {}", Renderer::failure(failure)),
            EventBody::JobDone {
                job,
                result: Some(result),
                ..
            } => format!("job {job} done: {}", Renderer::value(result)),
            _ => serde_json::to_value(event)
                .ok()
                .and_then(|json| json["kind"].as_str().map(|kind| kind.replace('_', " ")))
                .unwrap_or_default(),
        };
        format!("#{:<5}{line} {summary}", event.seq)
    }

    fn input(input: &Input) -> String {
        match input {
            Input::Debug { command } => {
                let command = serde_json::to_value(command).unwrap_or(Json::Null);
                format!(
                    "debugger {}",
                    command["command"].as_str().unwrap_or_default()
                )
            }
            Input::Answer { answer, .. } => format!(
                "answer {} by {}: {}",
                EventMapper::answer_shown(&answer.value),
                Renderer::name_of(&answer.by),
                Renderer::clipped(&answer.why)
            ),
            Input::TurnEnded { .. } => "turn ended".to_string(),
            _ => {
                let input = serde_json::to_value(input).unwrap_or(Json::Null);
                format!("input {}", input["type"].as_str().unwrap_or_default())
            }
        }
    }

    /// The answer just given in the agent's place.
    pub fn answered(body: &AnswerBody) -> String {
        match &body.pending {
            Some(Pending::Ask {
                question,
                answer: Some(answer),
                ..
            }) if body.stopped => format!(
                "Answered {question}: {}, in the agent's place. The run is stopped; it goes on with the answer at continue or step.\n",
                EventMapper::answer_shown(&answer.value)
            ),
            Some(Pending::Ask {
                question,
                answer: Some(answer),
                ..
            }) => format!(
                "Answered {question}: {}. The run takes it as the agent ends its turn.\n",
                EventMapper::answer_shown(&answer.value)
            ),
            _ => "Answered.\n".to_string(),
        }
    }

    /// The context at a point, as `context` shows it.
    pub fn context(context: &Context) -> String {
        let source = SourceView::of_entry(context.entry.as_deref());
        let mut text = format!(
            "run {} after event #{}{}: {}\n",
            context.run_id,
            context.seq,
            context
                .line
                .map(|line| format!(", {}", source.place(context.file.as_deref(), line)))
                .unwrap_or_default(),
            Renderer::status(&context.status)
        );
        for thread in &context.list_threads {
            text.push_str(&Renderer::thread(thread, &source));
        }
        for (name, value) in &context.map_globals {
            let _ = writeln!(text, "global {}", Renderer::variable(name, value));
        }
        if !context.list_told.is_empty() {
            text.push_str("told:\n");
        }
        for told in &context.list_told {
            let _ = writeln!(
                text,
                "  #{:<5}{} {}: {}",
                told.seq,
                source.place_column(told.file.as_deref(), told.line),
                Renderer::name_of(&told.what),
                Renderer::clipped(&told.text)
            );
        }
        if !context.list_answers.is_empty() {
            text.push_str("answers:\n");
        }
        for answer in &context.list_answers {
            let _ = writeln!(
                text,
                "  #{:<5}{} {} -> {}, by {}: {}",
                answer.seq,
                source.place_column(answer.file.as_deref(), answer.line),
                answer.question,
                EventMapper::answer_shown(&answer.answer.value),
                Renderer::name_of(&answer.answer.by),
                Renderer::clipped(&answer.answer.why)
            );
        }
        if !context.list_commands.is_empty() {
            text.push_str("commands:\n");
        }
        for command in &context.list_commands {
            let _ = writeln!(
                text,
                "  #{:<5}{} $ {} -> exit {} in {} ms",
                command.seq,
                source.place_column(command.file.as_deref(), command.line),
                Renderer::clipped(&command.command),
                command.result.code,
                command.result.duration_ms
            );
        }
        for (label, list_notes) in [
            ("warning", &context.list_warnings),
            ("error", &context.list_errors),
        ] {
            for note in list_notes {
                let _ = writeln!(
                    text,
                    "{label} #{} {}: {}",
                    note.seq,
                    source
                        .place_column(note.file.as_deref(), note.line)
                        .trim_end(),
                    Renderer::clipped(&note.text)
                );
            }
        }
        text
    }

    /// The agent's context and memory: the conversation, each entry by its place and role with its
    /// text indented, the program's steps marked and compacted-away entries dimmed (or, unstyled,
    /// followed by a line saying so); then each memory file with its text, and the skills.
    ///
    /// # Arguments
    ///
    /// * `body` - what `agentContext` gave
    /// * `shows_context`, `shows_memory` - which of the two parts to show
    /// * `is_styled` - whether to dim with terminal escapes
    pub fn agent_context(
        body: &AgentContext,
        shows_context: bool,
        shows_memory: bool,
        is_styled: bool,
    ) -> String {
        let mut text = format!(
            "{} agent{}, after event #{}",
            body.harness.as_deref().unwrap_or("an unknown"),
            body.model
                .as_deref()
                .map(|model| format!(" on {model}"))
                .unwrap_or_default(),
            body.seq
        );
        if let Some(tokens) = body.context_tokens {
            let _ = write!(text, ": {tokens} tokens in its context window");
        }
        text.push('\n');
        if let Some(problem) = &body.problem {
            let _ = writeln!(text, "{}", Renderer::sentence(problem));
        }
        if shows_context {
            if let Some(transcript) = &body.transcript {
                let _ = writeln!(text, "transcript {transcript}");
            }
            if body.omitted > 0 {
                let _ = writeln!(
                    text,
                    "({} earlier {} left out)",
                    body.omitted,
                    if body.omitted == 1 {
                        "entry"
                    } else {
                        "entries"
                    }
                );
            }
            let last_away = body
                .list_entries
                .iter()
                .rposition(|entry| entry.is_compacted_away);
            for (place, entry) in body.list_entries.iter().enumerate() {
                let shown = Renderer::agent_entry(entry);
                if entry.is_compacted_away && is_styled {
                    let _ = write!(
                        text,
                        "{}{shown}{}",
                        Renderer::RENDER_DIM,
                        Renderer::RENDER_RESET
                    );
                } else {
                    text.push_str(&shown);
                }
                if last_away == Some(place) && !is_styled {
                    text.push_str(
                        "-- compacted: the entries above are no longer in the window as themselves\n",
                    );
                }
            }
        }
        if shows_memory {
            if body.list_memory.is_empty() {
                text.push_str("No memory files.\n");
            }
            for file in &body.list_memory {
                let mut list_notes = vec![format!("{} bytes", file.bytes)];
                if file.is_truncated {
                    list_notes.push("cut".to_string());
                }
                if file.changed_after {
                    list_notes.push("changed since".to_string());
                }
                let _ = writeln!(
                    text,
                    "{:<8} {} ({})",
                    file.scope,
                    file.path,
                    list_notes.join(", ")
                );
                text.push_str(&Renderer::indented(&file.text, usize::MAX));
            }
            if !body.list_skills.is_empty() {
                text.push_str("skills:\n");
            }
            for skill in &body.list_skills {
                let _ = writeln!(
                    text,
                    "  {:<20} {}",
                    skill.name,
                    Renderer::clipped(&skill.description)
                );
            }
        }
        text
    }

    /// Whether stdout is a terminal that takes escapes: not when `NO_COLOR` is set.
    pub fn is_styled() -> bool {
        use std::io::IsTerminal;
        std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
    }

    fn agent_entry(entry: &AgentEntry) -> String {
        let role = Renderer::name_of(&entry.role);
        let mut head = format!("[{}] {role}", entry.index);
        if let Some(tool) = &entry.tool {
            let _ = write!(head, " {tool}");
        }
        if entry.from_program {
            head.push_str("  (the program's)");
        }
        if entry.is_truncated {
            head.push_str("  (cut)");
        }
        let is_tool = matches!(
            entry.role,
            runa_rt_core::EntryRole::ToolCall | runa_rt_core::EntryRole::ToolResult
        );
        let max_lines = if is_tool {
            Renderer::RENDER_TOOL_LINES
        } else {
            usize::MAX
        };
        format!("{head}\n{}", Renderer::indented(&entry.text, max_lines))
    }

    /// A text indented four spaces, at most `max_lines` lines of it, a count of the rest after.
    fn indented(text: &str, max_lines: usize) -> String {
        let mut shown = String::new();
        let line_count = text.lines().count();
        for line in text.lines().take(max_lines) {
            let _ = writeln!(shown, "    {line}");
        }
        if line_count > max_lines {
            let _ = writeln!(shown, "    … {} more lines", line_count - max_lines);
        }
        shown
    }

    /// A text as a sentence: its first letter upper case, a full stop at its end.
    fn sentence(text: &str) -> String {
        let mut list_chars = text.chars();
        let mut shown: String = match list_chars.next() {
            Some(first) => first.to_uppercase().chain(list_chars).collect(),
            None => String::new(),
        };
        if !shown.ends_with('.') {
            shown.push('.');
        }
        shown
    }

    /// A fork made.
    pub fn forked(body: &ForkBody, seq: u64) -> String {
        let mut text = format!(
            "Forked run {} from {} at event #{seq}",
            body.run, body.parent
        );
        match &body.session {
            Some(session) => {
                let _ = writeln!(text, ", in session {session}.");
            }
            None => text.push_str(".\n"),
        }
        if let Some(instruction) = &body.instruction {
            let first = instruction.lines().next().unwrap_or_default();
            let _ = writeln!(text, "It hands the agent: {}", Renderer::clipped(first));
        }
        text
    }

    /// Two runs compared.
    pub fn diff(diff: &RunDiff) -> String {
        let (name_a, name_b) = (&diff.run_a, &diff.run_b);
        let mut text = format!("{name_a} and {name_b} share {} events", diff.common_events);
        let Some(divergence) = &diff.divergence else {
            text.push_str(" and do not part.\n");
            return text;
        };
        text.push_str(", then part:\n");
        let source = SourceView::of_entry(diff.entry.as_deref());
        for (name, event) in [(name_a, &divergence.a), (name_b, &divergence.b)] {
            let shown = event.as_ref().map_or_else(
                || "its log ends".to_string(),
                |event| Renderer::event_line(event, &source),
            );
            let _ = writeln!(text, "  {name}: {shown}");
        }
        for (name, list_told) in [(name_a, &diff.told.a), (name_b, &diff.told.b)] {
            for told in list_told {
                let _ = writeln!(
                    text,
                    "  {name} told {}: {}",
                    Renderer::name_of(&told.what),
                    Renderer::clipped(&told.text)
                );
            }
        }
        for (name, list_answers) in [(name_a, &diff.answers.a), (name_b, &diff.answers.b)] {
            for answer in list_answers {
                let _ = writeln!(
                    text,
                    "  {name} answered {} -> {}",
                    answer.question,
                    EventMapper::answer_shown(&answer.answer.value)
                );
            }
        }
        if !diff.list_variables.is_empty() {
            text.push_str("variables that end up different:\n");
        }
        for variable in &diff.list_variables {
            let shown = |value: &Option<Constant>| {
                value
                    .as_ref()
                    .map_or_else(|| "unset".to_string(), Renderer::value)
            };
            let _ = writeln!(
                text,
                "  {}.{}: {} | {}",
                variable.function,
                variable.name,
                shown(&variable.a),
                shown(&variable.b)
            );
        }
        let _ = writeln!(
            text,
            "status: {} | {}",
            Renderer::status(&diff.status.a),
            Renderer::status(&diff.status.b)
        );
        let _ = writeln!(
            text,
            "time after parting: {} ms | {} ms",
            diff.time_ms.a, diff.time_ms.b
        );
        text
    }

    /// A run's status in a word or two.
    pub fn status(status: &RunStatus) -> String {
        match status {
            RunStatus::Running => "running".to_string(),
            RunStatus::Waiting => "waiting on the agent".to_string(),
            RunStatus::Paused => "stopped".to_string(),
            RunStatus::Sleeping { until_ms } => {
                format!("sleeping until {}", Renderer::clock_time(*until_ms))
            }
            RunStatus::Done => "done".to_string(),
            RunStatus::Stopped => "stopped from outside".to_string(),
            RunStatus::Failed { error } => format!("failed: {error}"),
        }
    }

    /// A value as shown: as Python's `repr()` writes it, cut to a line.
    pub fn value(value: &Constant) -> String {
        Renderer::clipped(&Variable::shown_value(value))
    }

    /// A named value with its Python type, as an annotated assignment writes it:
    /// `files: list = ['a.rs']`.
    pub fn variable(name: &str, value: &Constant) -> String {
        Renderer::typed(name, Typed::type_name(value), &Variable::shown_value(value))
    }

    /// A value the run showed, with the type it named, as `print` and `set` show it.
    pub fn typed(name: &str, kind: &str, shown: &str) -> String {
        if kind.is_empty() {
            format!("{name} = {}", Renderer::clipped(shown))
        } else {
            format!("{name}: {kind} = {}", Renderer::clipped(shown))
        }
    }

    /// A failure as Python names it: its kind, then its message.
    pub fn failure(failure: &Failure) -> String {
        format!(
            "{}: {}",
            Renderer::name_of(&failure.kind),
            Renderer::clipped(&failure.message)
        )
    }

    /// How many lines `list` shows before the line it is about.
    pub const RENDER_LIST_BEFORE: usize = 4;
    /// How many lines `list` shows in all.
    pub const RENDER_LIST_LINES: usize = 10;

    /// A file's text around a line, as `list` shows it: the file's name, then each line numbered,
    /// the line the run is stopped before marked.
    pub fn listing(content: &str, file: Option<&str>, line: usize, at: Option<usize>) -> String {
        let mut text = file.map(|file| format!("{file}:\n")).unwrap_or_default();
        let first = line.saturating_sub(Renderer::RENDER_LIST_BEFORE).max(1);
        for (index, line_text) in content
            .lines()
            .enumerate()
            .skip(first - 1)
            .take(Renderer::RENDER_LIST_LINES)
        {
            let number = index + 1;
            let mark = if Some(number) == at { ">" } else { " " };
            let _ = writeln!(text, "{mark}{number:>5}  {line_text}");
        }
        text
    }

    /// A line of source, numbered.
    pub fn source_line(line: usize, line_text: &str) -> String {
        format!("{line:>6}  {line_text}\n")
    }

    /// The first line of a text, cut to a line's length.
    pub fn clipped(text: &str) -> String {
        let first = text.lines().next().unwrap_or_default();
        let is_cut = first.chars().count() > Renderer::RENDER_TEXT_MAX || text.lines().count() > 1;
        let mut shown: String = first.chars().take(Renderer::RENDER_TEXT_MAX).collect();
        if is_cut {
            shown.push_str(" …");
        }
        shown
    }

    /// The name serde gives a unit variant.
    fn name_of<T: Serialize>(value: &T) -> String {
        match serde_json::to_value(value) {
            Ok(Json::String(name)) => name.replace('_', " "),
            _ => String::new(),
        }
    }
}
