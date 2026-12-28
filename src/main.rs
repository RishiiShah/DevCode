use clap::Parser;
use devcode::{
    agent::{ExitReason, LoopResult, ProgressEvent, Role, VerificationOutcome},
    cli::{Cli, OutputFormat},
    RunOutput,
};
use serde_json::{json, Value};
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct PlainStream {
    text: String,
    reasoning: String,
    line_open: bool,
    reasoning_open: bool,
    emitted_text: bool,
    preparing: String,
}

impl PlainStream {
    fn finish(&mut self) {
        if self.line_open {
            println!();
            self.line_open = false;
        }
        if self.reasoning_open {
            eprintln!();
            self.reasoning_open = false;
        }
    }

    fn on_event(&mut self, event: ProgressEvent) {
        match event {
            ProgressEvent::Thinking { .. } => {
                self.finish();
                self.text.clear();
                self.reasoning.clear();
                self.preparing.clear();
                self.emitted_text = false;
            }
            ProgressEvent::Assistant { text } => {
                if self.reasoning_open {
                    eprintln!();
                    self.reasoning_open = false;
                }
                let delta = text.strip_prefix(&self.text).unwrap_or(&text);
                if !delta.is_empty() {
                    print!("{delta}");
                    let _ = io::stdout().flush();
                    self.line_open = !delta.ends_with('\n');
                    self.emitted_text = true;
                }
                self.text = text;
            }
            ProgressEvent::Reasoning { text } => {
                let delta = text.strip_prefix(&self.reasoning).unwrap_or(&text);
                if !delta.is_empty() {
                    if self.line_open {
                        println!();
                        self.line_open = false;
                    }
                    if !self.reasoning_open {
                        eprint!("[reasoning] ");
                    }
                    eprint!("{delta}");
                    self.reasoning_open = !delta.ends_with('\n');
                    let _ = io::stderr().flush();
                }
                self.reasoning = text;
            }
            ProgressEvent::ToolCall { name, summary } => {
                self.finish();
                eprintln!("[tool {name}: {summary}]");
            }
            ProgressEvent::ToolArguments { name, .. } if name != self.preparing => {
                self.finish();
                eprintln!("[preparing {name}]");
                self.preparing = name;
            }
            ProgressEvent::ModelFallback { model } => {
                self.finish();
                eprintln!("using configured fallback model {model}");
            }
            _ => {}
        }
    }
}

fn print_switch(session: &devcode::Session, result: Result<Option<String>, devcode::DevCodeError>) {
    match result {
        Ok(Some(warning)) => eprintln!("{warning}"),
        Ok(None) => println!("{}", session.provider_label()),
        Err(e) => eprintln!("{e}"),
    }
}

/// Plain REPL slash commands (same Session API as the TUI). Returns false for a model prompt.
fn handle_plain_slash(line: &str, session: &mut devcode::Session) -> bool {
    let mut words = line.split_whitespace();
    let Some(cmd) = words.next() else {
        return false;
    };
    const COMMANDS: &str = "/ask /plan /build /connect /connections /provider /model /effort /tasks /tools /compact /export /fork /diff /usage /help /exit";
    match cmd {
        "/help" if words.next().is_none() => {
            eprintln!("commands: {COMMANDS}");
            true
        }
        "/connections" if words.next().is_none() => {
            match session.connections() {
                Ok(lines) => {
                    for line in lines {
                        println!("{}", line);
                    }
                }
                Err(e) => eprintln!("{}", e),
            }
            true
        }
        "/connect" => {
            let name = words.next();
            if words.next().is_some() {
                eprintln!("usage: /connect [NAME]");
            } else {
                match session.connect(name) {
                    Ok(()) => eprintln!("connected {}", session.provider_label()),
                    Err(e) => eprintln!("{e}"),
                }
            }
            true
        }
        "/provider" => {
            match words.next() {
                None => {
                    let names = devcode::config::PRESETS
                        .iter()
                        .map(|p| p.name)
                        .collect::<Vec<_>>()
                        .join(", ");
                    println!("providers: {names}");
                    println!("current: {}", session.provider_label());
                }
                Some(name) if words.next().is_none() => {
                    let result = session.set_provider(name);
                    print_switch(session, result);
                }
                _ => eprintln!("usage: /provider [NAME]"),
            }
            true
        }
        "/model" => {
            match words.next() {
                None => match session.list_models() {
                    Ok(models) if models.is_empty() => {
                        println!("current: {}", session.provider_label());
                    }
                    Ok(models) => {
                        for id in models {
                            println!("{id}");
                        }
                        println!("current: {}", session.provider_label());
                    }
                    Err(e) => eprintln!("{e}"),
                },
                Some(id) if words.next().is_none() => {
                    let result = session.set_model(id);
                    print_switch(session, result);
                }
                _ => eprintln!("usage: /model [ID]"),
            }
            true
        }
        "/effort" => {
            match words.next() {
                None => {
                    let levels = session.effort_levels();
                    if levels.is_empty() {
                        println!("reasoning effort is not available for this provider/model");
                    } else {
                        println!("effort levels: {} (or default)", levels.join(", "));
                        println!("current: {}", session.provider_label());
                    }
                }
                Some(level) if words.next().is_none() => {
                    let result = session.set_effort((level != "default").then_some(level));
                    print_switch(session, result);
                }
                _ => eprintln!("usage: /effort [LEVEL|default]"),
            }
            true
        }
        "/tasks" => {
            let rest = words.collect::<Vec<_>>().join(" ");
            let rest = rest.trim();
            if rest.is_empty() {
                let list = session.tasks();
                if list.is_empty() {
                    println!("no active tasks");
                } else {
                    println!("{}", list.format_summary());
                }
            } else if let Some(title) = rest
                .strip_prefix("add ")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let id = session.tasks().next_id();
                match session.add_task(devcode::discipline::TaskItem::new(id.clone(), title)) {
                    Ok(()) => println!("added task {id}: {title}"),
                    Err(e) => eprintln!("{e}"),
                }
            } else if let Some(id) = rest
                .strip_prefix("rm ")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                match session.remove_task(id) {
                    Ok(()) => println!("removed task {id}"),
                    Err(e) => eprintln!("{e}"),
                }
            } else if let Some((verb, id)) = rest.split_once(char::is_whitespace) {
                match devcode::discipline::TaskStatus::parse(verb) {
                    Some(status) => match session.set_task_status(id.trim(), status, None) {
                        Ok(()) => println!("task {} -> {}", id.trim(), status.as_str()),
                        Err(e) => eprintln!("{e}"),
                    },
                    None => {
                        eprintln!("usage: /tasks [add TITLE | done|fail|block|pending ID | rm ID]")
                    }
                }
            } else {
                eprintln!("usage: /tasks [add TITLE | done|fail|block|pending ID | rm ID]");
            }
            true
        }
        "/compact" if words.next().is_none() => {
            match session.compact() {
                Ok(report) if !report.compacted => println!("nothing to compact yet"),
                Ok(report) => println!(
                    "compacted: {} -> {} messages (~{} -> ~{} tokens)",
                    report.before_messages,
                    report.after_messages,
                    report.before_tokens,
                    report.after_tokens
                ),
                Err(e) => eprintln!("{e}"),
            }
            true
        }
        "/export" => {
            let path = line.trim().strip_prefix("/export").unwrap_or("").trim();
            if path.is_empty() {
                eprintln!("usage: /export PATH");
            } else {
                match session.export(std::path::Path::new(path)) {
                    Ok(()) => println!("exported {path}"),
                    Err(e) => eprintln!("{e}"),
                }
            }
            true
        }
        "/fork" => {
            let id = words.next().unwrap_or("");
            if words.next().is_some() {
                eprintln!("usage: /fork [ID]");
            } else {
                match session.fork(id) {
                    Ok(id) => println!("forked conversation {id}"),
                    Err(e) => eprintln!("{e}"),
                }
            }
            true
        }
        "/diff" if words.next().is_none() => {
            match session.diff() {
                Ok(diff) if diff.is_empty() => println!("no session changes"),
                Ok(diff) => print!("{diff}"),
                Err(e) => eprintln!("{e}"),
            }
            true
        }
        "/usage" if words.next().is_none() => {
            println!("{}", session.format_usage());
            true
        }
        // `/tools` is a local inventory prompt. A second slash makes the word a path, not a command.
        _ if cmd.starts_with('/') && !cmd[1..].contains('/') && line.trim() != "/tools" => {
            eprintln!("unknown command {}; use {COMMANDS}", line.trim());
            true
        }
        _ => false,
    }
}

fn print_result(result: &LoopResult, emitted_text: bool) {
    if result.exit_reason == ExitReason::Completed && !emitted_text {
        if let Some(message) = result
            .messages
            .iter()
            .rev()
            .find(|m| m.role == Role::Assistant && m.tool_calls.is_empty())
        {
            if !message.content.is_empty() {
                println!("{}", message.content);
            }
        }
    }
    if let Some(verification) = &result.verification {
        print!("{}", verification);
    }
    if let Some(summary) = &result.summary {
        println!("{}", summary.format_line());
    }
    if let Some((path, count)) = &result.no_progress {
        eprintln!("no progress: {} repeated {} times", path, count);
    }
    if let Some(message) = stop_message(result) {
        eprintln!("{message}");
    }
}

/// Why the turn ended early. Completed turns and the separate no-progress line need nothing.
fn stop_message(result: &LoopResult) -> Option<String> {
    let reason = match result.exit_reason {
        ExitReason::RateLimited => "rate limited",
        ExitReason::BudgetExceeded => "budget exceeded",
        ExitReason::Cancelled => "cancelled",
        ExitReason::StepLimitExceeded => "step limit reached",
        ExitReason::TimeLimitExceeded => "time limit reached",
        ExitReason::FormatErrorLimitExceeded => "stopped on too many malformed tool calls",
        ExitReason::Incomplete => "stopped with the task unfinished",
        ExitReason::VerificationFailed => "stopped because verification failed",
        ExitReason::Completed | ExitReason::NoProgress => return None,
    };
    Some(format!("{reason} after {} steps", result.steps))
}

fn jsonl_progress(event: ProgressEvent) {
    let record = match event {
        ProgressEvent::Thinking { step } => json!({"event":"thinking", "step":step}),
        ProgressEvent::Reasoning { text } => json!({"event":"reasoning", "text":text}),
        ProgressEvent::Assistant { text } => json!({"event":"assistant", "text":text}),
        ProgressEvent::ToolCall { name, summary } => {
            json!({"event":"tool_call", "name":name, "summary":summary})
        }
        ProgressEvent::ToolArguments {
            name,
            argument_bytes,
        } => json!({"event":"tool_arguments", "name":name, "argument_bytes":argument_bytes}),
        ProgressEvent::ToolResult {
            name,
            ok,
            preview,
            diff,
        } => json!({"event":"tool_result", "name":name, "ok":ok, "preview":preview, "diff":diff}),
        ProgressEvent::Usage { input, output } => {
            json!({"event":"usage", "input_tokens":input, "output_tokens":output})
        }
        ProgressEvent::UsageDetail(usage) => json!({"event":"usage_detail", "usage":usage}),
        ProgressEvent::ContextEstimate { tokens } => {
            json!({"event":"context_estimate", "tokens":tokens})
        }
        ProgressEvent::Compacted {
            before_tokens,
            after_tokens,
        } => {
            json!({"event":"compacted", "before_tokens":before_tokens, "after_tokens":after_tokens})
        }
        ProgressEvent::Retry {
            attempt,
            max,
            reason,
        } => json!({"event":"retry", "attempt":attempt, "max":max, "reason":reason}),
        ProgressEvent::ModelFallback { model } => json!({"event":"model_fallback", "model":model}),
        ProgressEvent::Steered { text } => json!({"event":"steered", "text":text}),
    };
    emit_jsonl(record, "progress");
}

fn emit_jsonl(fields: Value, kind: &str) {
    let mut record = json!({"version":1, "type":kind});
    if let (Some(dst), Some(src)) = (record.as_object_mut(), fields.as_object()) {
        dst.extend(src.iter().map(|(key, value)| (key.clone(), value.clone())));
    }
    println!("{record}");
    let _ = io::stdout().flush();
}

/// Status and exit code of a direct prompt, the same for plain and JSONL output (ARCH §7.7).
fn run_status(result: &LoopResult) -> (&'static str, i32) {
    if result.exit_reason == ExitReason::Cancelled {
        return ("cancelled", 130);
    }
    if matches!(
        result.exit_reason,
        ExitReason::BudgetExceeded | ExitReason::StepLimitExceeded | ExitReason::TimeLimitExceeded
    ) {
        return ("limit_exceeded", 124);
    }
    if result.policy_rejected {
        return ("policy_rejected", 4);
    }
    if result.exit_reason != ExitReason::Completed {
        return ("failed", 1);
    }
    match result.verification_outcome {
        VerificationOutcome::Verified => ("verified", 0),
        VerificationOutcome::NotApplicable => ("readonly", 0),
        VerificationOutcome::Unverified => ("unverified", 3),
    }
}

fn exit_reason_name(reason: ExitReason) -> &'static str {
    match reason {
        ExitReason::Completed => "completed",
        ExitReason::StepLimitExceeded => "step_limit_exceeded",
        ExitReason::TimeLimitExceeded => "time_limit_exceeded",
        ExitReason::FormatErrorLimitExceeded => "format_error_limit_exceeded",
        ExitReason::RateLimited => "rate_limited",
        ExitReason::NoProgress => "no_progress",
        ExitReason::BudgetExceeded => "budget_exceeded",
        ExitReason::Cancelled => "cancelled",
        ExitReason::Incomplete => "incomplete",
        ExitReason::VerificationFailed => "verification_failed",
    }
}

fn emit_jsonl_final_error(error: &dyn std::fmt::Display) {
    emit_jsonl(
        json!({"status":"failed", "exit_reason":"error", "steps":Value::Null, "usage":Value::Null, "last_request_usage":Value::Null, "verification":{"outcome":"unverified","summary":Value::Null}, "error":error.to_string()}),
        "final",
    );
}

fn emit_jsonl_final(result: &LoopResult) -> i32 {
    let (status, code) = run_status(result);
    let verification = match result.verification_outcome {
        VerificationOutcome::Verified => "verified",
        VerificationOutcome::Unverified => "unverified",
        VerificationOutcome::NotApplicable => "not_applicable",
    };
    emit_jsonl(
        json!({
            "status":status,
            "exit_reason":exit_reason_name(result.exit_reason),
            "steps":result.steps,
            "usage":result.usage,
            "last_request_usage":result.last_request_usage,
            "verification":{"outcome":verification,"summary":result.verification},
            "summary":result.summary.as_ref().map(|s| s.format_line()),
            "policy_rejected":result.policy_rejected
        }),
        "final",
    );
    code
}

fn main() {
    let mut cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            if matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) {
                error.exit();
            }
            let args: Vec<_> = std::env::args_os().collect();
            if args.iter().any(|a| a == "auth") && args.iter().any(|a| a == "login") {
                eprintln!("invalid auth login arguments; pass the key via stdin or a TTY");
                std::process::exit(2);
            }
            error.exit();
        }
    };
    let jsonl = cli.output == Some(OutputFormat::Jsonl);
    let usage_error = |error: String| -> ! {
        eprintln!("{error}");
        if jsonl {
            emit_jsonl_final_error(&error);
        }
        std::process::exit(2);
    };
    if let Some(dir) = &cli.directory {
        if let Err(error) = std::env::set_current_dir(dir) {
            usage_error(format!("cannot enter {}: {error}", dir.display()));
        }
    }
    if cli.command.is_none() && cli.prompt.as_deref() == Some("-") {
        use std::io::Read;
        const LIMIT: u64 = 1024 * 1024;
        let mut prompt = String::new();
        let error = match io::stdin().take(LIMIT + 1).read_to_string(&mut prompt) {
            Err(error) => Some(format!("cannot read stdin prompt: {error}")),
            Ok(n) if n as u64 > LIMIT => Some("stdin prompt exceeds 1 MiB".into()),
            Ok(_) if prompt.trim().is_empty() => Some("empty stdin prompt".into()),
            Ok(_) => None,
        };
        if let Some(error) = error {
            usage_error(error);
        }
        cli.prompt = Some(prompt);
    }
    if cli.prompt.is_none() && cli.command.is_none() && !cli.plain && devcode::tui::available() {
        if let Err(e) = devcode::tui::run(cli) {
            eprintln!("{}", e);
            std::process::exit(1);
        }
        return;
    }
    let output = Arc::new(Mutex::new(PlainStream::default()));
    let progress = if jsonl {
        devcode::agent::ProgressSink(Arc::new(jsonl_progress))
    } else {
        let sink_output = output.clone();
        devcode::agent::ProgressSink(Arc::new(move |event| {
            sink_output
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .on_event(event);
        }))
    };
    let cancel = devcode::agent::CancelToken::new();
    let interrupt = if cli.prompt.is_some() {
        match devcode::guard::interrupt::InterruptGuard::install(cancel.clone()) {
            Ok(guard) => Some(guard),
            Err(e) => {
                if jsonl {
                    emit_jsonl_final_error(&e);
                } else {
                    eprintln!("cannot install cancellation handler: {e}");
                }
                std::process::exit(1);
            }
        }
    } else {
        None
    };
    let result = devcode::run_with_runtime(cli, Some(progress), Some(cancel));
    drop(interrupt);
    if jsonl {
        let code = match result {
            Ok(RunOutput::Prompt(result)) => emit_jsonl_final(&result),
            Ok(_) => {
                emit_jsonl_final_error(&"JSONL output requires a direct prompt");
                1
            }
            Err(error) => {
                emit_jsonl_final_error(&error);
                1
            }
        };
        if code != 0 {
            std::process::exit(code);
        }
        return;
    }
    output.lock().unwrap_or_else(|e| e.into_inner()).finish();
    match result {
        Ok(RunOutput::Rollback(report)) => {
            for path in &report.restored_paths {
                println!("Restored {}", path.display());
            }
            for path in &report.removed_paths {
                println!("Removed {}", path.display());
            }
            for path in &report.unprotected_paths {
                println!("Not protected, left as is: {}", path.display());
            }
        }
        Ok(RunOutput::Auth(lines)) => {
            for line in lines {
                println!("{}", line);
            }
        }
        Ok(RunOutput::Prompt(result)) => {
            print_result(
                &result,
                output
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .emitted_text,
            );
            let (_, code) = run_status(&result);
            if code != 0 {
                std::process::exit(code);
            }
        }
        Ok(RunOutput::Repl(mut session)) => loop {
            let mut line = String::new();
            match io::stdin().read_line(&mut line) {
                Ok(0) => break,
                Ok(_) if line.trim() == "/exit" => break,
                Ok(_) => {
                    if devcode::handle_slash_command(&line, &mut session.profile)
                        || line.trim().is_empty()
                    {
                        continue;
                    }
                    if handle_plain_slash(&line, &mut session) {
                        continue;
                    }
                    session.cancel.reset();
                    let interrupt = match devcode::guard::interrupt::InterruptGuard::install(
                        session.cancel.clone(),
                    ) {
                        Ok(guard) => guard,
                        Err(e) => {
                            eprintln!("cannot install cancellation handler: {e}");
                            continue;
                        }
                    };
                    let result = session.prompt(&line);
                    drop(interrupt);
                    match result {
                        Ok(result) => {
                            let mut out = output.lock().unwrap_or_else(|e| e.into_inner());
                            out.finish();
                            print_result(&result, out.emitted_text);
                        }
                        Err(e) => {
                            output.lock().unwrap_or_else(|e| e.into_inner()).finish();
                            eprintln!("{}", e);
                        }
                    }
                }
                Err(e) => {
                    eprintln!("{}", e);
                    break;
                }
            }
        },
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod exit_reason_tests {
    use super::{run_status, stop_message, ExitReason, LoopResult, VerificationOutcome};

    fn result(exit_reason: ExitReason) -> LoopResult {
        LoopResult {
            exit_reason,
            steps: 0,
            total_input_tokens: 0,
            total_output_tokens: 0,
            usage: Default::default(),
            last_request_usage: None,
            compactions: 0,
            messages: Vec::new(),
            full_messages: None,
            summary: None,
            verification: None,
            verification_outcome: VerificationOutcome::Unverified,
            policy_rejected: false,
            no_progress: None,
            fallback_models: Vec::new(),
        }
    }

    #[test]
    fn plain_mode_names_every_early_stop() {
        for (reason, text) in [
            (ExitReason::StepLimitExceeded, "step limit reached"),
            (ExitReason::TimeLimitExceeded, "time limit reached"),
            (ExitReason::FormatErrorLimitExceeded, "too many malformed"),
            (ExitReason::Incomplete, "unfinished"),
            (ExitReason::VerificationFailed, "verification failed"),
            (ExitReason::RateLimited, "rate limited after 0 steps"),
            (ExitReason::BudgetExceeded, "budget exceeded after 0 steps"),
            (ExitReason::Cancelled, "cancelled after 0 steps"),
        ] {
            let message = stop_message(&result(reason)).unwrap_or_default();
            assert!(message.contains(text), "{reason:?}: {message:?}");
        }
        assert_eq!(stop_message(&result(ExitReason::Completed)), None);
        assert_eq!(stop_message(&result(ExitReason::NoProgress)), None);
    }

    #[test]
    fn cancellation_and_limits_keep_their_exit_codes() {
        assert_eq!(
            run_status(&result(ExitReason::Cancelled)),
            ("cancelled", 130)
        );
        assert_eq!(
            run_status(&result(ExitReason::BudgetExceeded)),
            ("limit_exceeded", 124)
        );
        assert_eq!(
            run_status(&result(ExitReason::TimeLimitExceeded)),
            ("limit_exceeded", 124)
        );
    }
}
