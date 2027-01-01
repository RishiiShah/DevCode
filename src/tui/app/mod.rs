//! TUI state and input handling. Pure: no terminal and no threads, so it is unit-tested.
mod composer;
mod events;
mod modal_keys;
mod slash;
mod statusline;
mod vim;

pub use events::classify_prompt;
pub use slash::{command_about, init_template, slash_command_items};
pub use statusline::{git_branch, STATUSLINE_ITEMS};

use super::worker::Cmd;
use crate::Profile;
use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Welcome,
    /// A slash command the user ran; its output (Info lines) nests under it.
    Command(String),
    User(String),
    Reasoning(String),
    Assistant(String),
    Tool {
        name: String,
        summary: String,
    },
    ToolResult {
        ok: bool,
        preview: String,
        diff: Option<String>,
    },
    Info(String),
    Error(String),
    Note(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Modal {
    Approve {
        text: String,
        scroll: u16,
    },
    Confirm {
        text: String,
        scroll: u16,
    },
    Text {
        text: String,
        input: String,
    },
    Secret {
        name: Option<String>,
        input: String,
    },
    ConfirmRollback {
        step: Option<usize>,
    },
    Diff {
        text: String,
        scroll: u16,
    },
    Picker {
        kind: PickKind,
        items: Vec<String>,
        filter: String,
        selected: usize,
        loading: bool,
    },
    Help {
        scroll: u16,
    },
}

impl Modal {
    pub(super) fn scroll_mut(&mut self) -> Option<&mut u16> {
        match self {
            Self::Help { scroll }
            | Self::Diff { scroll, .. }
            | Self::Approve { scroll, .. }
            | Self::Confirm { scroll, .. } => Some(scroll),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    Model,
    Provider,
    Connection,
    Effort,
    Theme,
    Command,
    Conversation,
    Tree,
    Rewind,
    RewindMode,
    PromptHistory,
    FileMention,
    Statusline,
}

impl Modal {
    fn picker(kind: PickKind, items: Vec<String>, loading: bool) -> Self {
        Self::Picker {
            kind,
            items,
            filter: String::new(),
            selected: 0,
            loading,
        }
    }

    /// Original item indices matching the filter via fuzzy subsequence rank. Empty for non-pickers.
    pub fn visible_indices(&self) -> Vec<usize> {
        match self {
            Modal::Picker { items, filter, .. } => {
                super::fuzzy::filter_ranked_indices(items, filter)
            }
            _ => Vec::new(),
        }
    }

    pub fn visible(&self) -> Vec<&str> {
        match self {
            Modal::Picker { items, filter, .. } => super::fuzzy::filter_ranked(items, filter),
            _ => Vec::new(),
        }
    }
}

pub enum Action {
    EditDraft,
    PasteImage,
    Send(Cmd),
    Answer(String),
    Init(String),
    /// Hand a message typed during a run to the loop's next step.
    Steer(String),
    /// Take back a steering message that the loop has not read yet.
    Unsteer(String),
    Processes,
    StopProcess(String),
    Cancel,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Working { step: usize },
}

// The draft always contains the original text. Only the composer folds it.
struct Paste {
    bytes: std::ops::Range<usize>,
    chars: std::ops::Range<usize>,
    lines: usize,
}

pub struct App {
    pub theme: String,
    pub items: Vec<Item>,
    pub input: String,
    pastes: Vec<Paste>,
    pub pending_images: Vec<crate::agent::ImageAttachment>,
    /// Cursor position in chars.
    pub cursor: usize,
    /// Lines scrolled up from the bottom; 0 follows new output.
    pub scroll: usize,
    /// Last rendered scroll range, in wrapped rows.
    pub(super) scroll_limit: usize,
    pub profile: Profile,
    pub provider: String,
    pub status: Status,
    pub started: Option<Instant>,
    pub run_in: u64,
    pub run_out: u64,
    pub total_in: u64,
    pub total_out: u64,
    pub usage: crate::agent::UsageTotals,
    pub last_request_usage: Option<crate::agent::RequestUsage>,
    pub modal: Option<Modal>,
    /// Credential slot to open after the provider picker/switch completes.
    pending_connect: Option<String>,
    pub history: Vec<String>,
    history_pos: Option<usize>,
    pending_prompt: String,
    quit_armed: bool,
    /// Indices of this call's answer and reasoning items; streamed text replaces them in place.
    step_text: Option<usize>,
    step_reasoning: Option<usize>,
    pub tick: usize,
    /// Index in `items` of an `Item::Tool` row shown expanded; `None` = all tool cards collapsed.
    pub expanded_tool: Option<usize>,
    pub models: Vec<String>,
    /// Show model reasoning in the transcript (`/thinking`). Hidden by default, as in Codex.
    pub show_thinking: bool,
    pub thinking_since: Option<Instant>,
    pub transcript_area: Rect,
    /// Mouse selection as (anchor, head) of (screen column, wrapped transcript row).
    pub selection: Option<((u16, usize), (u16, usize))>,
    /// A left-button drag is in progress; at the top or bottom edge it scrolls (-1 / 1).
    pub dragging: bool,
    last_click: Option<(Instant, (u16, usize))>,
    pub(super) clicks: u8,
    pub context_window: Option<u64>,
    pub context_source: Option<&'static str>,
    pub context_used: u64,
    pub context_estimated: bool,
    pub branch: Option<String>,
    pub statusline: Vec<String>,
    pub show_statusline_details: bool,
    pub vim_mode: bool,
    /// When `vim_mode` is enabled: `true` = Insert, `false` = Normal.
    pub vim_insert: bool,
    vim_pending: Option<char>,
    pub conversations: Vec<(String, String)>,
    pub tree_items: Vec<(String, String)>,
    pub rewind_points: Vec<crate::RewindPoint>,
    /// Selected 1-based turn awaiting `PickKind::RewindMode` confirmation.
    pending_rewind_turn: Option<usize>,
    esc_armed: Option<Instant>,
    pub conversation_diagnostics: Vec<String>,
    pub drag_edge: i8,
    /// First transcript row on screen, set by each draw.
    pub transcript_top: usize,
    /// Set on mouse release; the next draw reads the selected cells into `copied`.
    pub copy_requested: bool,
    pub copied: Option<String>,
    pub(super) visible_links: Vec<super::osc::Hyperlink>,
    /// Per-visible-row flag indicating a mid-token soft wrap from the preceding row.
    pub(super) transcript_token_wraps: Vec<bool>,
    pub flash: Option<(String, Instant)>,
    pub queued: Vec<String>,
    pub tool_since: Option<(String, Instant)>,
    pub bg_processes: usize,
    pub approval_choice: usize,
    pub suggest: usize,
    /// Last prompt submitted to the worker, restored on preflight/unsupported rejection.
    last_submitted: Option<(String, Vec<crate::agent::ImageAttachment>, usize)>,
}

pub struct ApprovalChoice {
    pub label: &'static str,
    pub key: &'static str,
    pub answer: &'static str,
    pub note: &'static str,
}

pub const EDIT_CHOICES: &[ApprovalChoice] = &[
    ApprovalChoice {
        label: "Yes, apply this edit",
        key: "y",
        answer: "y",
        note: "edit approved",
    },
    ApprovalChoice {
        label: "Yes, and approve every edit this session",
        key: "a",
        answer: "a",
        note: "edit approved; later edits this session are approved too",
    },
    ApprovalChoice {
        label: "Yes, and approve edits to this file",
        key: "f",
        answer: "file\n",
        note: "edit approved; later edits to this file are approved",
    },
    ApprovalChoice {
        label: "No, and tell DevCode what to do instead",
        key: "esc",
        answer: "n",
        note: "edit rejected; type what to do instead",
    },
];

pub const CONFIRM_CHOICES: &[ApprovalChoice] = &[
    ApprovalChoice {
        label: "Yes, run it",
        key: "y",
        answer: "y",
        note: "approved",
    },
    ApprovalChoice {
        label: "No, and tell DevCode what to do instead",
        key: "esc",
        answer: "n",
        note: "rejected; type what to do instead",
    },
];

impl App {
    pub fn new(profile: Profile, provider: String, startup_note: Option<String>) -> Self {
        let mut app = Self {
            theme: "default".into(),
            items: Vec::new(),
            conversations: Vec::new(),
            tree_items: Vec::new(),
            rewind_points: Vec::new(),
            pending_rewind_turn: None,
            esc_armed: None,
            conversation_diagnostics: Vec::new(),
            input: String::new(),
            pastes: Vec::new(),
            pending_images: Vec::new(),
            cursor: 0,
            scroll: 0,
            scroll_limit: 0,
            profile,
            provider,
            status: Status::Idle,
            started: None,
            run_in: 0,
            run_out: 0,
            total_in: 0,
            total_out: 0,
            usage: Default::default(),
            last_request_usage: None,
            modal: None,
            pending_connect: None,
            history: Vec::new(),
            history_pos: None,
            pending_prompt: String::new(),
            quit_armed: false,
            step_text: None,
            step_reasoning: None,
            tick: 0,
            expanded_tool: None,
            models: Vec::new(),
            show_thinking: false,
            thinking_since: None,
            transcript_area: Rect::default(),
            selection: None,
            dragging: false,
            last_click: None,
            clicks: 0,
            context_window: None,
            context_source: None,
            context_used: 0,
            context_estimated: false,
            branch: git_branch(),
            statusline: STATUSLINE_ITEMS
                .iter()
                .map(|(n, _)| n.to_string())
                .collect(),
            show_statusline_details: true,
            vim_mode: false,
            vim_insert: true,
            vim_pending: None,
            drag_edge: 0,
            transcript_top: 0,
            copy_requested: false,
            copied: None,
            visible_links: Vec::new(),
            transcript_token_wraps: Vec::new(),
            flash: None,
            queued: Vec::new(),
            tool_since: None,
            bg_processes: 0,
            approval_choice: 0,
            suggest: 0,
            last_submitted: None,
        };
        app.items.push(Item::Welcome);
        if let Some(note) = startup_note {
            app.items.push(Item::Info(note));
        } else if app.provider == "no provider" {
            app.items.push(Item::Info(
                "Run /connect to choose a provider and add its API key.".into(),
            ));
        }
        app
    }

    pub fn is_working(&self) -> bool {
        matches!(self.status, Status::Working { .. })
    }

    /// Wheel scrolls; a left-drag inside the transcript selects text, copied on release.
    pub fn on_mouse(&mut self, event: MouseEvent) {
        if matches!(
            event.kind,
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
        ) {
            self.on_mouse_scroll(event.kind == MouseEventKind::ScrollUp);
            return;
        }
        if self.modal.is_some() {
            return;
        }
        let area = self.transcript_area;
        if area.is_empty() {
            return;
        }
        let (col, row) = (event.column, event.row);
        let inside = area.contains(Position::new(col, row));
        let x = col.clamp(area.x, area.right() - 1);
        let y = row.clamp(area.y, area.bottom() - 1);
        let at = (x, self.transcript_top + (y - area.y) as usize);
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.clicks = if self
                    .last_click
                    .is_some_and(|(time, point)| point == at && time.elapsed().as_millis() <= 400)
                {
                    self.clicks % 3 + 1
                } else {
                    1
                };
                self.last_click = inside.then(|| (Instant::now(), at));
                self.selection = inside.then_some((at, at));
                self.dragging = inside;
                self.drag_edge = 0;
            }
            MouseEventKind::Drag(MouseButton::Left) if self.dragging => {
                self.last_click = None;
                self.clicks = 0;
                self.drag_edge = if row <= area.y {
                    -1
                } else if row >= area.bottom() - 1 {
                    1
                } else {
                    0
                };
                if let Some((_, head)) = &mut self.selection {
                    *head = at;
                }
                self.drag_scroll();
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.dragging = false;
                self.drag_edge = 0;
                match self.selection {
                    Some((anchor, head)) if anchor != head || self.clicks > 1 => {
                        self.copy_requested = true
                    }
                    _ => self.selection = None,
                }
            }
            _ => {}
        }
    }

    /// Called every frame: keeps scrolling while a drag rests on the top or bottom edge.
    pub fn on_tick(&mut self) {
        if self.dragging && self.drag_edge != 0 {
            self.drag_scroll();
        }
    }

    fn drag_scroll(&mut self) {
        let Some((_, head)) = &mut self.selection else {
            return;
        };
        match self.drag_edge {
            -1 if self.transcript_top > 0 => {
                head.1 = head.1.saturating_sub(1);
                self.transcript_top -= 1;
                self.scroll_transcript(1);
            }
            1 if self.scroll > 0 => {
                head.1 += 1;
                self.transcript_top += 1;
                self.scroll_transcript(-1);
            }
            _ => {}
        }
    }

    /// Scroll the transcript away from the bottom (`delta` > 0 = older).
    pub fn scroll_transcript(&mut self, delta: i32) {
        if delta > 0 {
            self.scroll = self.scroll.saturating_add(delta as usize);
        } else if delta < 0 {
            self.scroll = self.scroll.saturating_sub((-delta) as usize);
        }
    }

    pub fn on_mouse_scroll(&mut self, lines_up: bool) {
        if let Some(modal) = &mut self.modal {
            if let Some(scroll) = modal.scroll_mut() {
                *scroll = scrolled(*scroll, if lines_up { KeyCode::Up } else { KeyCode::Down });
            }
            return;
        }
        self.scroll_transcript(if lines_up { 1 } else { -1 });
    }

    fn toggle_expanded_tool(&mut self) {
        let tools: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| matches!(item, Item::Tool { .. }).then_some(i))
            .collect();
        let Some(last) = tools.last().copied() else {
            return;
        };
        self.expanded_tool = match self.expanded_tool {
            None => Some(last),
            Some(current) => tools
                .iter()
                .position(|&i| i == current)
                .and_then(|position| position.checked_sub(1).map(|p| tools[p])),
        };
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub(crate) fn tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1_000.0),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

fn scrolled(scroll: u16, code: KeyCode) -> u16 {
    match code {
        KeyCode::Up => scroll.saturating_sub(1),
        KeyCode::Down => scroll.saturating_add(1),
        KeyCode::PageUp => scroll.saturating_sub(10),
        KeyCode::PageDown => scroll.saturating_add(10),
        _ => scroll,
    }
}

pub use crate::config::detect_test_command;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::worker::Ev;
    use crossterm::event::{KeyEvent, KeyEventKind, KeyModifiers};

    pub(super) fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Press)
    }

    pub(super) fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new_with_kind(KeyCode::Char(c), KeyModifiers::CONTROL, KeyEventKind::Press)
    }

    pub(super) fn ctrl_key(code: KeyCode) -> KeyEvent {
        KeyEvent::new_with_kind(code, KeyModifiers::CONTROL, KeyEventKind::Press)
    }

    pub(super) fn shift_key(code: KeyCode) -> KeyEvent {
        KeyEvent::new_with_kind(code, KeyModifiers::SHIFT, KeyEventKind::Press)
    }

    pub(super) fn type_str(app: &mut App, s: &str) {
        for c in s.chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
    }

    pub(super) fn app() -> App {
        App::new(Profile::Build, "nim · m".into(), None)
    }

    #[test]
    fn mouse_scroll_helper_moves_transcript() {
        let mut a = app();
        assert_eq!(a.scroll, 0);
        a.on_mouse_scroll(true);
        assert_eq!(a.scroll, 1);
        a.on_mouse_scroll(false);
        assert_eq!(a.scroll, 0);
    }

    pub(super) fn picker(a: &App) -> &Modal {
        a.modal.as_ref().expect("modal open")
    }

    #[test]
    fn worker_progress_keeps_scroll_at_bottom_when_following() {
        use crate::agent::ProgressEvent;
        let mut a = app();
        assert_eq!(a.scroll, 0);
        a.on_event(Ev::Progress(ProgressEvent::Thinking { step: 1 }));
        assert_eq!(a.scroll, 0);
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "hello".into(),
        }));
        assert_eq!(a.scroll, 0);
        a.on_event(Ev::Progress(ProgressEvent::ToolCall {
            name: "read_file".into(),
            summary: "x".into(),
        }));
        assert_eq!(a.scroll, 0);
    }

    #[test]
    fn worker_progress_does_not_reset_pinned_scroll() {
        use crate::agent::ProgressEvent;
        let mut a = app();
        a.scroll = 25;
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "more output".into(),
        }));
        assert_eq!(a.scroll, 25);
        a.on_event(Ev::Progress(ProgressEvent::ToolResult {
            name: "read_file".into(),
            ok: true,
            preview: "…".into(),
            diff: None,
        }));
        assert_eq!(a.scroll, 25);
    }

    #[test]
    fn ctrl_t_toggles_latest_tool_card() {
        let mut a = app();
        assert_eq!(a.expanded_tool, None);
        a.items.push(Item::Tool {
            name: "grep".into(),
            summary: "pattern".into(),
        });
        a.on_key(ctrl_key(KeyCode::Char('t')));
        assert_eq!(a.expanded_tool, Some(a.items.len() - 1));
        a.on_key(ctrl_key(KeyCode::Char('t')));
        assert_eq!(a.expanded_tool, None);
    }

    #[test]
    fn ctrl_t_cycles_through_historical_tool_cards() {
        let mut a = app();
        for name in ["old", "new"] {
            a.items.push(Item::Tool {
                name: name.into(),
                summary: String::new(),
            });
        }
        a.on_key(ctrl_key(KeyCode::Char('t')));
        assert_eq!(a.expanded_tool, Some(a.items.len() - 1));
        a.on_key(ctrl_key(KeyCode::Char('t')));
        assert_eq!(a.expanded_tool, Some(a.items.len() - 2));
        a.on_key(ctrl_key(KeyCode::Char('t')));
        assert_eq!(a.expanded_tool, None);
    }
}
