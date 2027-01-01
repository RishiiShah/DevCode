//! Terminal UI: transcript, input line, and modal approvals on top of the existing agent loop.
//!
//! The UI thread owns the terminal. A worker thread owns the `Session`. Approval questions
//! flow worker -> UI as text, answers flow UI -> worker as lines (see `worker`).
pub mod app;
mod clipboard;
mod editor;
mod fuzzy;
pub mod markdown;
mod osc;
mod syntax;
pub mod theme;
pub mod theme_config;
pub mod view;
pub mod worker;

use crate::approval::ApprovalPrompt;
use crate::{Cli, DevCodeError};
use app::{Action, App};
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyEventKind, KeyboardEnhancementFlags, MouseEventKind, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::{cursor, execute, SynchronizedUpdate};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use worker::{ChannelReader, ChannelWriter, Cmd, Ev};

pub fn available() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

pub fn run(cli: Cli) -> Result<(), DevCodeError> {
    let (ev_tx, ev_rx) = mpsc::channel::<Ev>();
    let (ans_tx, ans_rx) = mpsc::channel::<String>();
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();

    let prompt = ApprovalPrompt::new(
        ChannelReader::new(ans_rx, ev_tx.clone()),
        ChannelWriter(ev_tx.clone()),
        true,
        cli.yes,
    );
    let session = crate::open_session(&cli, prompt)?;
    let shared = Shared {
        inline: cli.no_alt_screen,
        cancel: session.cancel.clone(),
        steer: session.steer.clone(),
        processes: session.process_control(),
        events: ev_tx.clone(),
    };
    let startup_note = session.startup_note();
    let theme_load = theme_config::load_user_themes();
    let custom_themes = theme_load
        .themes
        .into_iter()
        .map(|theme| (theme.name, theme.colors.into()))
        .collect::<Vec<_>>();
    let theme_registration = theme::register_custom_themes(custom_themes);
    let mut app = App::new(session.profile, session.provider_label(), startup_note);
    for diagnostic in theme_load.diagnostics {
        app.items.push(crate::tui::app::Item::Info(format!(
            "theme {}: {}",
            diagnostic.path.display(),
            diagnostic.message
        )));
    }
    if let Err(error) = theme_registration {
        app.items
            .push(crate::tui::app::Item::Error(format!("theme: {error}")));
    }
    if let Some(note) = session.legacy_state_note() {
        app.items.push(crate::tui::app::Item::Info(note));
    }
    if let Some(error) = session.cleanup_error() {
        app.items
            .push(crate::tui::app::Item::Error(error.to_string()));
    }
    app.context_window = session.context_window();
    app.context_source = session.context_window_source();
    if let Some(items) = session.statusline() {
        app.statusline = items;
    }
    app.vim_mode = session.vim_mode();
    app.models = session.cached_models();
    let _worker = worker::spawn(session, cli.clone(), cmd_rx, ev_tx);
    // `--continue` takes the latest conversation, `--resume ID` that one, bare `--resume` a picker.
    match cli.resume.as_deref() {
        Some("") => {
            for action in app.open_resume() {
                if let Action::Send(cmd) = action {
                    let _ = cmd_tx.send(cmd);
                }
            }
        }
        Some(id) => {
            let _ = cmd_tx.send(Cmd::Resume(id.to_string()));
        }
        None if cli.continue_last => {
            let _ = cmd_tx.send(Cmd::Resume(String::new()));
        }
        None => {}
    }

    let mut terminal = if shared.inline {
        ratatui::try_init_with_options(ratatui::TerminalOptions {
            viewport: ratatui::Viewport::Inline(24),
        })
    } else {
        ratatui::try_init()
    }
    .map_err(|err| {
        let _ = disable_raw_mode();
        DevCodeError::Config(err.to_string())
    })?;
    let (bg, early_events) = osc::detect_terminal_background();
    if let Some(bg) = bg {
        app.theme = theme::initial_theme_for(Some(bg)).into();
    }
    let _ = execute!(
        std::io::stdout(),
        EnableBracketedPaste,
        EnableMouseCapture,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    );
    let result = event_loop(
        &mut terminal,
        &mut app,
        &cmd_tx,
        &ans_tx,
        &ev_rx,
        &shared,
        early_events,
    );
    let _ = execute!(
        std::io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        PopKeyboardEnhancementFlags
    );
    if shared.inline {
        let _ = terminal.show_cursor();
        let _ = disable_raw_mode();
        let _ = execute!(std::io::stdout(), cursor::MoveToNextLine(1));
    } else {
        ratatui::restore();
    }
    result.map_err(|e| DevCodeError::Config(e.to_string()))
}

fn event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App,
    cmds: &mpsc::Sender<Cmd>,
    answers: &mpsc::Sender<String>,
    events: &mpsc::Receiver<Ev>,
    shared: &Shared,
    early_events: Vec<Event>,
) -> std::io::Result<()> {
    let Shared { cancel, steer, .. } = shared;
    let mut pending: VecDeque<Event> = VecDeque::from(early_events);
    let notify_mode = osc::NotifyMode::from_env();
    let mut prev_link_state: Option<osc::LinkPaintState> = None;
    loop {
        while let Ok(ev) = events.try_recv() {
            if let Some((title, body)) = osc::notification_for_event(&ev) {
                if let Some(bytes) = osc::format_notification(notify_mode, title, body) {
                    let _ = terminal.backend_mut().write_all(&bytes);
                    let _ = terminal.backend_mut().flush();
                }
            }
            app.on_event(ev);
        }
        if let Some(cmd) = app.next_queued() {
            // The run ended before reading them; they go out as the next prompt instead.
            if let Ok(mut inbox) = steer.lock() {
                inbox.clear();
            }
            cancel.reset();
            let _ = cmds.send(cmd);
        }
        app.tick = app.tick.wrapping_add(1);
        app.on_tick();
        std::io::stdout().sync_update(|out| {
            let completed = terminal.draw(|f| view::draw(f, app))?;
            osc::sync_osc8_links(
                out,
                completed.buffer,
                &app.visible_links,
                app.modal.is_some(),
                &mut prev_link_state,
            )?;
            Ok::<(), std::io::Error>(())
        })??;
        if let Some(text) = app.copied.take() {
            let chars = text.chars().count();
            let notice = if clipboard::copy(&text) {
                format!("copied {chars} chars")
            } else {
                format!("sent {chars} chars to the terminal clipboard")
            };
            app.flash = Some((notice, std::time::Instant::now()));
        }
        let input = match pending.pop_front() {
            Some(event) => event,
            None if event::poll(Duration::from_millis(100))? => event::read()?,
            None => continue,
        };
        let actions = match input {
            Event::Key(key) if key.kind == KeyEventKind::Press => app.on_key(key),
            Event::Paste(text) => {
                if text.is_empty() && app.modal.is_none() {
                    vec![Action::PasteImage]
                } else {
                    app.on_paste(&text);
                    Vec::new()
                }
            }
            Event::Mouse(mouse) => {
                app.on_mouse(mouse);
                // Terminals can deliver many wheel reports for one trackpad motion.
                // Render one row per frame and preserve reversals and other input.
                if matches!(
                    mouse.kind,
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                ) {
                    let deadline = Instant::now() + Duration::from_millis(12);
                    while let Some(wait) = deadline.checked_duration_since(Instant::now()) {
                        if !event::poll(wait)? {
                            break;
                        }
                        let next = event::read()?;
                        if !matches!(&next, Event::Mouse(m) if m.kind == mouse.kind) {
                            pending.push_back(next);
                            break;
                        }
                    }
                }
                Vec::new()
            }
            _ => Vec::new(),
        };
        for action in actions {
            match action {
                Action::EditDraft => {
                    let edited = edit_draft(terminal, &app.input, shared.inline);
                    // Editor restore clears the screen/switches alt-screen, wiping OSC 8 cells.
                    prev_link_state = None;
                    match edited {
                        Ok(input) => app.set_input(input),
                        Err(EditDraftError::Editor(error)) => {
                            app.items.push(app::Item::Error(format!("editor: {error}")));
                        }
                        Err(EditDraftError::Terminal(error)) => return Err(error),
                    }
                }
                Action::PasteImage => match clipboard::read_image() {
                    Ok(Some(img)) => {
                        let attachment =
                            clipboard::to_attachment(&img, app.pending_images.len() + 1);
                        if let Err(err) = app.attach_image(attachment) {
                            app.items.push(app::Item::Info(err));
                        }
                    }
                    Ok(None) => {
                        app.flash =
                            Some(("no image on clipboard".into(), std::time::Instant::now()));
                    }
                    Err(err) => {
                        app.items
                            .push(app::Item::Error(format!("clipboard: {err}")));
                    }
                },
                Action::Send(cmd) => {
                    if matches!(cmd, Cmd::Prompt { .. } | Cmd::Shell(_)) {
                        cancel.reset();
                    }
                    let _ = cmds.send(cmd);
                }
                Action::Answer(line) => {
                    let _ = answers.send(line);
                }
                Action::Init(provider) => init(app, cmds, &provider),
                Action::Steer(text) => {
                    if let Ok(mut inbox) = steer.lock() {
                        inbox.push(text);
                    }
                }
                Action::Unsteer(text) => {
                    if let Ok(mut inbox) = steer.lock() {
                        if let Some(at) = inbox.iter().rposition(|t| *t == text) {
                            inbox.remove(at);
                        }
                    }
                }
                Action::Processes => shared.on_processes(None),
                Action::StopProcess(id) => shared.on_processes(Some(id)),
                Action::Cancel => cancel.cancel(),
                Action::Quit => {
                    cancel.cancel();
                    return Ok(());
                }
            }
        }
    }
}

enum EditDraftError {
    Editor(std::io::Error),
    Terminal(std::io::Error),
}

fn edit_draft(
    terminal: &mut ratatui::DefaultTerminal,
    draft: &str,
    inline: bool,
) -> Result<String, EditDraftError> {
    let mut mode = EditorTerminal::suspend(terminal, inline).map_err(EditDraftError::Terminal)?;
    let result = editor::edit(draft);
    mode.restore().map_err(EditDraftError::Terminal)?;
    result.map_err(EditDraftError::Editor)
}

struct EditorTerminal<'a> {
    terminal: &'a mut ratatui::DefaultTerminal,
    suspended: bool,
    inline: bool,
}

impl<'a> EditorTerminal<'a> {
    fn suspend(terminal: &'a mut ratatui::DefaultTerminal, inline: bool) -> std::io::Result<Self> {
        let mode = Self {
            terminal,
            suspended: true,
            inline,
        };
        execute!(
            mode.terminal.backend_mut(),
            DisableBracketedPaste,
            DisableMouseCapture,
            PopKeyboardEnhancementFlags,
            cursor::Show
        )?;
        if !inline {
            execute!(mode.terminal.backend_mut(), LeaveAlternateScreen)?;
        }
        mode.terminal.backend_mut().flush()?;
        disable_raw_mode()?;
        Ok(mode)
    }

    fn restore(&mut self) -> std::io::Result<()> {
        let mut first_error = enable_raw_mode().err();
        if !self.inline {
            if let Err(error) = execute!(self.terminal.backend_mut(), EnterAlternateScreen) {
                first_error.get_or_insert(error);
            }
        }
        if let Err(error) = execute!(
            self.terminal.backend_mut(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        ) {
            first_error.get_or_insert(error);
        }
        if let Err(error) = execute!(self.terminal.backend_mut(), EnableBracketedPaste) {
            first_error.get_or_insert(error);
        }
        if let Err(error) = execute!(self.terminal.backend_mut(), EnableMouseCapture) {
            first_error.get_or_insert(error);
        }
        if let Err(error) = execute!(self.terminal.backend_mut(), cursor::Hide) {
            first_error.get_or_insert(error);
        }
        if let Err(error) = self.terminal.clear() {
            first_error.get_or_insert(error);
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        self.suspended = false;
        Ok(())
    }
}

impl Drop for EditorTerminal<'_> {
    fn drop(&mut self) {
        if self.suspended {
            let _ = self.restore();
        }
    }
}

struct Shared {
    inline: bool,
    cancel: crate::agent::CancelToken,
    steer: crate::agent::SteerInbox,
    processes: Option<crate::tools::managed::ProcessControl>,
    events: mpsc::Sender<Ev>,
}

impl Shared {
    /// /ps and /stop run beside the agent; a helper thread reports back so the UI never blocks.
    fn on_processes(&self, stop: Option<String>) {
        let Some(control) = self.processes.clone() else {
            let _ = self
                .events
                .send(Ev::Info(vec!["no background processes".into()]));
            return;
        };
        let events = self.events.clone();
        std::thread::spawn(move || {
            let lines = match stop {
                Some(id) => vec![control.stop(&id).unwrap_or_else(|e| format!("✗ {e}"))],
                None => {
                    let lines = control.list();
                    if lines.is_empty() {
                        vec!["no background processes".into()]
                    } else {
                        lines
                    }
                }
            };
            let _ = events.send(Ev::Info(lines));
            let _ = events.send(Ev::Processes(control.running()));
        });
    }
}

/// Writes `.devcode.json` (never overwrites) and asks the worker to reload it.
fn init(app: &mut App, cmds: &mpsc::Sender<Cmd>, provider: &str) {
    use app::Item;
    let root = match std::env::current_dir() {
        Ok(r) => r,
        Err(e) => {
            app.items.push(Item::Error(e.to_string()));
            return;
        }
    };
    let path = root.join(".devcode.json");
    let test_command = app::detect_test_command(&root);
    let Some(text) = app::init_template(provider, test_command) else {
        app.items.push(Item::Error(format!(
            "unknown provider '{provider}'; choose one of: {}",
            crate::config::PRESETS.map(|p| p.name).join(", ")
        )));
        return;
    };
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            app.items.push(Item::Error(
                ".devcode.json already exists; edit it directly".into(),
            ));
            return;
        }
        Err(e) => {
            app.items
                .push(Item::Error(format!("cannot write .devcode.json: {e}")));
            return;
        }
    };
    if let Err(e) = std::io::Write::write_all(&mut file, text.as_bytes()) {
        app.items
            .push(Item::Error(format!("cannot write .devcode.json: {e}")));
        return;
    }
    app.items.push(Item::Info(format!(
        "wrote .devcode.json for {provider}{}",
        match test_command {
            Some(cmd) => format!(" (test command: {cmd})"),
            None =>
                ". No test command detected; set verification.test_command for build runs".into(),
        }
    )));
    app.items
        .push(Item::Info("next: /connect to store your API key".into()));
    let _ = cmds.send(Cmd::Reload);
}
