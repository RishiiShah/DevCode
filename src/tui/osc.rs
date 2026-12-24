//! Terminal OSC protocol helpers: OSC 11 background detection, OSC 8 links, OSC 9/777 alerts.
use crossterm::{
    cursor,
    event::{Event, KeyCode, KeyEvent, KeyModifiers},
    queue,
    style::{Attribute, Color as CtColor, SetAttribute, SetBackgroundColor, SetForegroundColor},
};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier},
};
use std::io::{self, IsTerminal, Write};
use std::path::{Component, Path};
#[cfg(unix)]
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalBackground {
    Dark,
    Light,
}

pub(super) fn is_light_rgb(r: u8, g: u8, b: u8) -> bool {
    // Relative luminance >= 0.5 in sRGB space (2126*R + 7152*G + 722*B >= 1275000).
    let weighted = 2126u32 * u32::from(r) + 7152u32 * u32::from(g) + 722u32 * u32::from(b);
    weighted >= 1_275_000
}

#[cfg_attr(not(unix), allow(dead_code))]
fn parse_hex_channel(hex: &str) -> Option<u8> {
    if hex.is_empty() || hex.len() > 4 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let val = u32::from_str_radix(hex, 16).ok()?;
    let max = (1u32 << (4 * hex.len())) - 1;
    Some(((val * 255 + max / 2) / max) as u8)
}

#[cfg_attr(not(unix), allow(dead_code))]
fn find_osc11_span(bytes: &[u8]) -> Option<(usize, usize, Option<TerminalBackground>)> {
    let start = bytes.windows(5).position(|w| w == b"\x1b]11;")?;
    let rest = &bytes[start + 5..];
    let (end_rel, term_len) = rest
        .iter()
        .position(|&b| b == 0x07)
        .map(|pos| (pos, 1))
        .or_else(|| {
            rest.windows(2)
                .position(|w| w == b"\x1b\\")
                .map(|pos| (pos, 2))
        })?;
    let payload = std::str::from_utf8(&rest[..end_rel]).ok()?.trim();
    let bg = payload
        .strip_prefix("rgb:")
        .or_else(|| payload.strip_prefix("RGB:"))
        .and_then(|rgb| {
            let mut parts = rgb.split('/');
            let r = parse_hex_channel(parts.next()?)?;
            let g = parse_hex_channel(parts.next()?)?;
            let b = parse_hex_channel(parts.next()?)?;
            if parts.next().is_some() {
                return None;
            }
            Some(if is_light_rgb(r, g, b) {
                TerminalBackground::Light
            } else {
                TerminalBackground::Dark
            })
        });
    Some((start, start + 5 + end_rel + term_len, bg))
}

#[cfg_attr(not(unix), allow(dead_code))]
pub fn strip_osc11_reply(bytes: &[u8]) -> (Option<TerminalBackground>, Vec<u8>) {
    let Some((start, end, bg)) = find_osc11_span(bytes) else {
        return (None, bytes.to_vec());
    };
    let mut rest = Vec::with_capacity(bytes.len().saturating_sub(end - start));
    rest.extend_from_slice(&bytes[..start]);
    rest.extend_from_slice(&bytes[end..]);
    (bg, rest)
}

pub fn decode_early_events(bytes: &[u8]) -> Vec<Event> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == 0x1b {
            if bytes.get(i + 1) == Some(&b'[') {
                if let Some(&code) = bytes.get(i + 2) {
                    let key = match code {
                        b'A' => Some(KeyCode::Up),
                        b'B' => Some(KeyCode::Down),
                        b'C' => Some(KeyCode::Right),
                        b'D' => Some(KeyCode::Left),
                        b'H' => Some(KeyCode::Home),
                        b'F' => Some(KeyCode::End),
                        _ => None,
                    };
                    if let Some(kc) = key {
                        out.push(Event::Key(KeyEvent::new(kc, KeyModifiers::NONE)));
                        i += 3;
                        continue;
                    }
                    if bytes.get(i + 3) == Some(&b'~') {
                        let kc = match code {
                            b'1' => Some(KeyCode::Home),
                            b'3' => Some(KeyCode::Delete),
                            b'4' => Some(KeyCode::End),
                            b'5' => Some(KeyCode::PageUp),
                            b'6' => Some(KeyCode::PageDown),
                            _ => None,
                        };
                        if let Some(kc) = kc {
                            out.push(Event::Key(KeyEvent::new(kc, KeyModifiers::NONE)));
                            i += 4;
                            continue;
                        }
                    }
                }
            } else if bytes.get(i + 1) == Some(&b'O') {
                if let Some(&code) = bytes.get(i + 2) {
                    let kc = match code {
                        b'A' => Some(KeyCode::Up),
                        b'B' => Some(KeyCode::Down),
                        b'C' => Some(KeyCode::Right),
                        b'D' => Some(KeyCode::Left),
                        b'H' => Some(KeyCode::Home),
                        b'F' => Some(KeyCode::End),
                        _ => None,
                    };
                    if let Some(kc) = kc {
                        out.push(Event::Key(KeyEvent::new(kc, KeyModifiers::NONE)));
                        i += 3;
                        continue;
                    }
                }
            } else if let Some(&next) = bytes.get(i + 1) {
                if next.is_ascii_graphic() || next == b' ' {
                    out.push(Event::Key(KeyEvent::new(
                        KeyCode::Char(char::from(next)),
                        KeyModifiers::ALT,
                    )));
                    i += 2;
                    continue;
                }
            }
            out.push(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
            i += 1;
            continue;
        }
        match b {
            b'\r' | b'\n' => {
                out.push(Event::Key(KeyEvent::new(
                    KeyCode::Enter,
                    KeyModifiers::NONE,
                )));
                i += 1;
            }
            b'\t' => {
                out.push(Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)));
                i += 1;
            }
            0x7f | 0x08 => {
                out.push(Event::Key(KeyEvent::new(
                    KeyCode::Backspace,
                    KeyModifiers::NONE,
                )));
                i += 1;
            }
            1..=26 => {
                let ch = char::from(b'a' + (b - 1));
                out.push(Event::Key(KeyEvent::new(
                    KeyCode::Char(ch),
                    KeyModifiers::CONTROL,
                )));
                i += 1;
            }
            _ => {
                let end = (i + 4).min(bytes.len());
                let slice = &bytes[i..end];
                let valid = match std::str::from_utf8(slice) {
                    Ok(s) => s,
                    Err(err) if err.valid_up_to() > 0 => {
                        // SAFETY-free: valid_up_to() is guaranteed valid UTF-8 by std.
                        std::str::from_utf8(&slice[..err.valid_up_to()]).unwrap_or("")
                    }
                    Err(err) => {
                        i += err.error_len().unwrap_or(1);
                        continue;
                    }
                };
                if let Some(ch) = valid.chars().next() {
                    if !ch.is_control() {
                        out.push(Event::Key(KeyEvent::new(
                            KeyCode::Char(ch),
                            KeyModifiers::NONE,
                        )));
                    }
                    i += ch.len_utf8();
                } else {
                    i += 1;
                }
            }
        }
    }
    out
}

/// Parses `COLORFGBG` (e.g. `15;0` or `0;15` or `15;default;0`) into Light or Dark.
pub fn parse_colorfgbg(value: &str) -> Option<TerminalBackground> {
    let bg_token = value.rsplit(';').next()?.trim();
    let idx: u8 = bg_token.parse().ok()?;
    let light = match idx {
        0..=6 | 8 => false,
        7 | 9..=15 => true,
        16..=231 => {
            let c = idx - 16;
            let r = (c / 36) * 51;
            let g = ((c % 36) / 6) * 51;
            let b = (c % 6) * 51;
            is_light_rgb(r, g, b)
        }
        232..=255 => idx >= 244,
    };
    Some(if light {
        TerminalBackground::Light
    } else {
        TerminalBackground::Dark
    })
}

pub fn detect_terminal_background_with(
    probe_osc11: impl FnOnce() -> Option<TerminalBackground>,
    colorfgbg: Option<&str>,
) -> Option<TerminalBackground> {
    probe_osc11().or_else(|| colorfgbg.and_then(parse_colorfgbg))
}

/// Requires raw mode. Returns the background plus early input events read while probing.
pub fn detect_terminal_background() -> (Option<TerminalBackground>, Vec<Event>) {
    let colorfgbg = std::env::var("COLORFGBG").ok();
    let (osc_bg, raw_rest) = probe_osc11_tty();
    let bg = detect_terminal_background_with(|| osc_bg, colorfgbg.as_deref());
    (bg, decode_early_events(&raw_rest))
}

fn probe_osc11_tty() -> (Option<TerminalBackground>, Vec<u8>) {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    if !stdin.is_terminal() || !stdout.is_terminal() {
        return (None, Vec::new());
    }
    if std::env::var("TERM").ok().as_deref() == Some("dumb") {
        return (None, Vec::new());
    }
    if cfg!(not(unix)) {
        return (None, Vec::new());
    }
    if stdout.write_all(b"\x1b]11;?\x07").is_err() || stdout.flush().is_err() {
        return (None, Vec::new());
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        read_osc11_reply(stdin.as_raw_fd(), Duration::from_millis(60))
    }
    #[cfg(not(unix))]
    {
        // No poll(2) on a Windows console handle: skip the probe and rely on COLORFGBG.
        (None, Vec::new())
    }
}

#[cfg(unix)]
fn read_osc11_reply(fd: i32, timeout: Duration) -> (Option<TerminalBackground>, Vec<u8>) {
    let deadline = Instant::now() + timeout;
    let mut buf = Vec::with_capacity(64);
    while buf.len() < 256 {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let wait_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: pfd points to one valid pollfd struct for the active stdin fd.
        let ready = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
        if ready < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return strip_osc11_reply(&buf);
        }
        if ready == 0 || (pfd.revents & libc::POLLIN) == 0 {
            break;
        }
        let mut chunk = [0u8; 64];
        // SAFETY: fd is readable per poll and chunk is writable 64-byte stack storage.
        let n = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
        if n <= 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n as usize]);
        if find_osc11_span(&buf).is_some() {
            return strip_osc11_reply(&buf);
        }
    }
    strip_osc11_reply(&buf)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hyperlink {
    pub id: u32,
    pub y: u16,
    pub x_start: u16,
    pub x_end: u16,
    pub url: String,
}

const MAX_OSC8_URL_BYTES: usize = 2048;

pub fn sanitize_osc8_url(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > MAX_OSC8_URL_BYTES || raw.chars().any(char::is_control) {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .or_else(|| lower.strip_prefix("file://"))?;
    if rest.is_empty() {
        return None;
    }
    Some(raw.to_owned())
}

fn encode_file_url(path: &Path) -> String {
    let raw = path.to_string_lossy();
    // file URLs use forward slashes and a leading slash before the drive letter.
    #[cfg(windows)]
    let raw: std::borrow::Cow<str> =
        std::borrow::Cow::Owned(raw.trim_start_matches(r"\\?\").replace('\\', "/"));
    let mut out = String::from("file://");
    #[cfg(windows)]
    if !raw.starts_with('/') {
        out.push('/');
    }
    for byte in raw.as_bytes() {
        match *byte {
            b' ' | b'%' | b'#' | b'?' => {
                out.push_str(&format!("%{:02X}", byte));
            }
            _ => out.push(char::from(*byte)),
        }
    }
    out
}

pub fn resolve_link_url(target: &str, workspace_root: Option<&Path>) -> Option<String> {
    if let Some(url) = sanitize_osc8_url(target) {
        return Some(url);
    }
    if target.is_empty()
        || target.contains("://")
        || target.starts_with('/')
        || target.chars().any(char::is_control)
    {
        return None;
    }
    let root = workspace_root?;
    let rel = Path::new(target);
    if rel.components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return None;
    }
    sanitize_osc8_url(&encode_file_url(&root.join(rel)))
}

struct RowText {
    y: u16,
    text: String,
    glyphs: Vec<(usize, usize, u16, u16, bool)>,
}

fn extract_row_text(buffer: &Buffer, area: Rect, y: u16, accent: Color) -> RowText {
    let mut text = String::new();
    let mut glyphs = Vec::new();
    let mut x = area.x;
    while x < area.right() {
        let cell = &buffer[(x, y)];
        let sym = cell.symbol();
        let w = UnicodeWidthStr::width(sym).max(1) as u16;
        let x_end = (x + w).min(area.right());
        let byte_start = text.len();
        text.push_str(sym);
        let byte_end = text.len();
        let linked_style = cell.modifier.contains(Modifier::UNDERLINED) && cell.fg == accent;
        glyphs.push((byte_start, byte_end, x, x_end, linked_style));
        x += w;
    }
    RowText { y, text, glyphs }
}

fn cols_for_bytes(row: &RowText, start: usize, end: usize) -> Option<(u16, u16)> {
    let mut x_start = None;
    let mut x_end = None;
    for &(bs, be, xs, xe, _) in &row.glyphs {
        if be > start && bs < end {
            if x_start.is_none() {
                x_start = Some(xs);
            }
            x_end = Some(xe);
        }
    }
    Some((x_start?, x_end?))
}

fn trim_bare_url_end(raw: &str) -> &str {
    let mut end = raw.len();
    while end > 0 {
        let slice = &raw[..end];
        let Some(last) = slice.chars().next_back() else {
            break;
        };
        let drop = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | ']' | '>' => true,
            ')' => slice.matches('(').count() < slice.matches(')').count(),
            _ => false,
        };
        if drop {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    &raw[..end]
}

fn target_after_label(rest: &str) -> Option<(usize, usize, &str)> {
    let after_paren = rest.strip_prefix(" (")?;
    let close = after_paren.find(')')?;
    let target = &after_paren[..close];
    if target.is_empty() || target.chars().any(char::is_whitespace) {
        return None;
    }
    Some((2, 2 + close, target))
}

pub fn collect_transcript_links(
    buffer: &Buffer,
    area: Rect,
    accent: Color,
    workspace_root: Option<&Path>,
    token_wraps: &[bool],
) -> Vec<Hyperlink> {
    if area.is_empty() {
        return Vec::new();
    }
    let rows: Vec<RowText> = (area.y..area.bottom())
        .map(|y| extract_row_text(buffer, area, y, accent))
        .collect();
    let mut links = Vec::new();
    let mut covered_bytes: Vec<Vec<(usize, usize)>> = vec![Vec::new(); rows.len()];
    let mut next_id = 1u32;

    // Pass 1: markdown `[label](target)` rendered as UNDERLINED+accent `label` followed by ` (target)`.
    for (row_idx, row) in rows.iter().enumerate() {
        let mut g = 0;
        while g < row.glyphs.len() {
            if !row.glyphs[g].4 {
                g += 1;
                continue;
            }
            let start_g = g;
            while g < row.glyphs.len() && row.glyphs[g].4 {
                g += 1;
            }
            let label_b_start = row.glyphs[start_g].0;
            let label_b_end = row.glyphs[g - 1].1;
            let label_x_start = row.glyphs[start_g].2;
            let label_x_end = row.glyphs[g - 1].3;

            let same_row = target_after_label(&row.text[label_b_end..])
                .map(|(s, e, t)| (row_idx, label_b_end + s, label_b_end + e, t));
            let next_row = if same_row.is_none()
                && row.text[label_b_end..].trim().is_empty()
                && row_idx + 1 < rows.len()
            {
                let next = &rows[row_idx + 1];
                let indent = if next.text.starts_with("    ") { 4 } else { 0 };
                let trimmed = next.text[indent..].strip_prefix('(').and_then(|s| {
                    let close = s.find(')')?;
                    let t = &s[..close];
                    (!t.is_empty() && !t.chars().any(char::is_whitespace)).then_some((
                        row_idx + 1,
                        indent + 1,
                        indent + 1 + close,
                        t,
                    ))
                });
                trimmed
            } else {
                None
            };
            if let Some((t_row_idx, t_b_start, t_b_end, target)) = same_row.or(next_row) {
                if let Some(url) = resolve_link_url(target, workspace_root) {
                    let id = next_id;
                    next_id = next_id.wrapping_add(1).max(1);
                    links.push(Hyperlink {
                        id,
                        y: row.y,
                        x_start: label_x_start,
                        x_end: label_x_end,
                        url: url.clone(),
                    });
                    if let Some((txs, txe)) = cols_for_bytes(&rows[t_row_idx], t_b_start, t_b_end) {
                        links.push(Hyperlink {
                            id,
                            y: rows[t_row_idx].y,
                            x_start: txs,
                            x_end: txe,
                            url,
                        });
                        covered_bytes[t_row_idx].push((t_b_start, t_b_end));
                    }
                    covered_bytes[row_idx].push((label_b_start, label_b_end));
                }
            }
        }
    }

    // Pass 2: bare `https://`, `http://`, `file://` URLs (including wrapped continuations).
    for row_idx in 0..rows.len() {
        let mut search_from = 0usize;
        while search_from < rows[row_idx].text.len() {
            let tail = &rows[row_idx].text[search_from..];
            let found = ["https://", "http://", "file://"]
                .iter()
                .filter_map(|scheme| tail.find(scheme).map(|pos| search_from + pos))
                .min();
            let Some(start) = found else {
                break;
            };
            let rest = &rows[row_idx].text[start..];
            let first_raw_len = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
            let mut segments = vec![(row_idx, start, start + first_raw_len)];
            search_from = (start + first_raw_len).max(start + 1);

            // Follow hard-wrapped URL segments onto subsequent rows.
            loop {
                let &(cur_r, _cur_s, cur_e) = segments.last().unwrap();
                let cur_row = &rows[cur_r];
                if cur_r + 1 >= rows.len()
                    || !token_wraps.get(cur_r + 1).copied().unwrap_or(false)
                    || cur_e != cur_row.text.trim_end().len()
                {
                    break;
                }
                let next_row = &rows[cur_r + 1];
                let ws = next_row.text.len() - next_row.text.trim_start_matches(' ').len();
                let cont_tail = &next_row.text[ws..];
                let cont_len = cont_tail
                    .find(|c: char| c.is_whitespace())
                    .unwrap_or(cont_tail.len());
                let cont = &cont_tail[..cont_len];
                if cont.is_empty()
                    || cont.starts_with("https://")
                    || cont.starts_with("http://")
                    || cont.starts_with("file://")
                {
                    break;
                }
                segments.push((cur_r + 1, ws, ws + cont_len));
            }

            let mut joined = String::new();
            for &(seg_r, seg_s, seg_e) in &segments {
                joined.push_str(&rows[seg_r].text[seg_s..seg_e]);
            }
            let trimmed = trim_bare_url_end(&joined);
            let drop_bytes = joined.len().saturating_sub(trimmed.len());
            if let Some(last) = segments.last_mut() {
                last.2 = last.2.saturating_sub(drop_bytes);
                if last.2 <= last.1 {
                    segments.pop();
                }
            }
            if segments.is_empty() {
                continue;
            }
            let overlaps = segments.iter().any(|&(seg_r, seg_s, seg_e)| {
                covered_bytes[seg_r]
                    .iter()
                    .any(|&(cs, ce)| seg_s < ce && seg_e > cs)
            });
            if overlaps {
                continue;
            }
            if let Some(url) = sanitize_osc8_url(trimmed) {
                let id = next_id;
                next_id = next_id.wrapping_add(1).max(1);
                for (seg_r, seg_s, seg_e) in segments {
                    if let Some((xs, xe)) = cols_for_bytes(&rows[seg_r], seg_s, seg_e) {
                        links.push(Hyperlink {
                            id,
                            y: rows[seg_r].y,
                            x_start: xs,
                            x_end: xe,
                            url: url.clone(),
                        });
                        covered_bytes[seg_r].push((seg_s, seg_e));
                    }
                }
            }
        }
    }

    links
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkPaintState {
    area: Rect,
    links: Vec<Hyperlink>,
    cells: Vec<(String, Color, Color, Modifier)>,
}

/// Captures visible link coordinates and underlying cell styles to skip redundant redraws.
pub fn capture_link_state(buffer: &Buffer, links: &[Hyperlink]) -> LinkPaintState {
    let mut cells = Vec::new();
    for link in links {
        if link.y < buffer.area.y
            || link.y >= buffer.area.bottom()
            || link.x_start >= link.x_end
            || link.x_start < buffer.area.x
            || link.x_end > buffer.area.right()
        {
            continue;
        }
        let mut x = link.x_start;
        while x < link.x_end {
            let cell = &buffer[(x, link.y)];
            cells.push((cell.symbol().to_owned(), cell.fg, cell.bg, cell.modifier));
            let w = UnicodeWidthStr::width(cell.symbol()).max(1) as u16;
            x = x.saturating_add(w);
        }
    }
    LinkPaintState {
        area: buffer.area,
        links: links.to_vec(),
        cells,
    }
}

fn to_ct_color(color: Color) -> CtColor {
    match color {
        Color::Reset => CtColor::Reset,
        Color::Black => CtColor::Black,
        Color::Red => CtColor::DarkRed,
        Color::Green => CtColor::DarkGreen,
        Color::Yellow => CtColor::DarkYellow,
        Color::Blue => CtColor::DarkBlue,
        Color::Magenta => CtColor::DarkMagenta,
        Color::Cyan => CtColor::DarkCyan,
        Color::Gray => CtColor::Grey,
        Color::DarkGray => CtColor::DarkGrey,
        Color::LightRed => CtColor::Red,
        Color::LightGreen => CtColor::Green,
        Color::LightYellow => CtColor::Yellow,
        Color::LightBlue => CtColor::Blue,
        Color::LightMagenta => CtColor::Magenta,
        Color::LightCyan => CtColor::Cyan,
        Color::White => CtColor::White,
        Color::Indexed(i) => CtColor::AnsiValue(i),
        Color::Rgb(r, g, b) => CtColor::Rgb { r, g, b },
    }
}

pub fn sync_osc8_links(
    out: &mut impl Write,
    buffer: &Buffer,
    links: &[Hyperlink],
    modal_open: bool,
    prev: &mut Option<LinkPaintState>,
) -> io::Result<bool> {
    if modal_open || links.is_empty() {
        *prev = None;
        return Ok(false);
    }
    let next = capture_link_state(buffer, links);
    if prev.as_ref() == Some(&next) {
        return Ok(false);
    }
    write_osc8_links(out, buffer, links)?;
    *prev = Some(next);
    Ok(true)
}

pub fn write_osc8_links(
    out: &mut impl Write,
    buffer: &Buffer,
    links: &[Hyperlink],
) -> io::Result<()> {
    if links.is_empty() {
        return Ok(());
    }
    queue!(out, cursor::SavePosition)?;
    for link in links {
        if link.y < buffer.area.y
            || link.y >= buffer.area.bottom()
            || link.x_start >= link.x_end
            || link.x_start < buffer.area.x
            || link.x_end > buffer.area.right()
        {
            continue;
        }
        queue!(out, cursor::MoveTo(link.x_start, link.y))?;
        write!(out, "\x1b]8;id=dc{};{}\x07", link.id, link.url)?;
        let mut x = link.x_start;
        while x < link.x_end {
            let cell = &buffer[(x, link.y)];
            queue!(
                out,
                SetAttribute(Attribute::Reset),
                SetForegroundColor(to_ct_color(cell.fg)),
                SetBackgroundColor(to_ct_color(cell.bg))
            )?;
            for (flag, attr) in [
                (Modifier::BOLD, Attribute::Bold),
                (Modifier::DIM, Attribute::Dim),
                (Modifier::ITALIC, Attribute::Italic),
                (Modifier::UNDERLINED, Attribute::Underlined),
                (Modifier::REVERSED, Attribute::Reverse),
            ] {
                if cell.modifier.contains(flag) {
                    queue!(out, SetAttribute(attr))?;
                }
            }
            out.write_all(cell.symbol().as_bytes())?;
            let w = UnicodeWidthStr::width(cell.symbol()).max(1) as u16;
            x = x.saturating_add(w);
        }
        write!(out, "\x1b]8;;\x07")?;
        queue!(out, SetAttribute(Attribute::Reset))?;
    }
    queue!(out, cursor::RestorePosition)?;
    out.flush()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotifyMode {
    Off,
    Bell,
    Osc9,
    Osc777,
}

impl NotifyMode {
    pub fn from_env() -> Self {
        let notify = std::env::var("DEVCODE_NOTIFY").ok();
        let term_program = std::env::var("TERM_PROGRAM").ok();
        let kitty = std::env::var("KITTY_WINDOW_ID").ok();
        let wezterm = std::env::var("WEZTERM_EXECUTABLE").ok();
        let vte = std::env::var("VTE_VERSION").ok();
        let wt = std::env::var("WT_SESSION").ok();
        Self::from_env_with(
            notify.as_deref(),
            term_program.as_deref(),
            kitty.as_deref(),
            wezterm.as_deref(),
            vte.as_deref(),
            wt.as_deref(),
        )
    }

    pub fn from_env_with(
        notify: Option<&str>,
        term_program: Option<&str>,
        kitty_id: Option<&str>,
        wezterm: Option<&str>,
        vte: Option<&str>,
        wt_session: Option<&str>,
    ) -> Self {
        let Some(raw) = notify else {
            return Self::Off;
        };
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "off" | "0" | "false" => Self::Off,
            "bell" => Self::Bell,
            "osc9" => Self::Osc9,
            "osc777" => Self::Osc777,
            "auto" | "1" | "true" => {
                if wt_session.is_some()
                    || matches!(term_program, Some("iTerm.app" | "ghostty" | "WarpTerminal"))
                {
                    Self::Osc9
                } else if kitty_id.is_some()
                    || wezterm.is_some()
                    || vte.is_some()
                    || matches!(term_program, Some("WezTerm"))
                {
                    Self::Osc777
                } else {
                    Self::Bell
                }
            }
            _ => Self::Off,
        }
    }
}

fn sanitize_notify_field(text: &str, replace_semicolon: bool) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    for ch in text.chars() {
        let mapped = if ch.is_control() {
            ' '
        } else if replace_semicolon && ch == ';' {
            ','
        } else {
            ch
        };
        if mapped == ' ' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(mapped);
            prev_space = false;
        }
        if out.chars().count() >= 160 {
            break;
        }
    }
    out.trim_end().to_owned()
}

pub fn format_notification(mode: NotifyMode, title: &str, body: &str) -> Option<Vec<u8>> {
    match mode {
        NotifyMode::Off => None,
        NotifyMode::Bell => Some(b"\x07".to_vec()),
        NotifyMode::Osc9 => {
            let t = sanitize_notify_field(title, false);
            let b = sanitize_notify_field(body, false);
            let msg = if t.is_empty() {
                b
            } else if b.is_empty() {
                t
            } else {
                format!("{t}: {b}")
            };
            Some(format!("\x1b]9;{msg}\x07").into_bytes())
        }
        NotifyMode::Osc777 => {
            let t = sanitize_notify_field(title, true);
            let b = sanitize_notify_field(body, true);
            Some(format!("\x1b]777;notify;{t};{b}\x07").into_bytes())
        }
    }
}

pub fn notification_for_event(ev: &super::worker::Ev) -> Option<(&'static str, &'static str)> {
    use super::worker::Ev;
    use crate::agent::ExitReason;
    match ev {
        Ev::Done(result) => match result.exit_reason {
            ExitReason::Completed => Some(("DevCode", "Task complete")),
            ExitReason::Cancelled => None,
            ExitReason::BudgetExceeded => Some(("DevCode", "Budget exceeded")),
            ExitReason::StepLimitExceeded => Some(("DevCode", "Step limit reached")),
            ExitReason::TimeLimitExceeded => Some(("DevCode", "Time limit reached")),
            ExitReason::FormatErrorLimitExceeded
            | ExitReason::RateLimited
            | ExitReason::NoProgress
            | ExitReason::Incomplete
            | ExitReason::VerificationFailed => Some(("DevCode", "Run stopped")),
        },
        Ev::Shell(_) => Some(("DevCode", "Shell command finished")),
        Ev::Failed(_) => Some(("DevCode", "Run failed")),
        Ev::NeedInput => Some(("DevCode", "Approval needed")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc11_parser_detects_light_and_dark_across_widths_and_terminators() {
        let parse = |b: &[u8]| strip_osc11_reply(b).0;
        assert_eq!(
            parse(b"\x1b]11;rgb:ffff/ffff/ffff\x07"),
            Some(TerminalBackground::Light)
        );
        assert_eq!(
            parse(b"\x1b]11;rgb:faf0/f900/f700\x1b\\"),
            Some(TerminalBackground::Light)
        );
        assert_eq!(
            parse(b"\x1b]11;rgb:1e/1e/2e\x07"),
            Some(TerminalBackground::Dark)
        );
        assert_eq!(
            parse(b"noise\x1b]11;RGB:0/0/0\x1b\\"),
            Some(TerminalBackground::Dark)
        );
        assert_eq!(
            parse(b"\x1b]11;rgb:f/f/f\x07"),
            Some(TerminalBackground::Light)
        );
        assert_eq!(parse(b"\x1b]11;rgb:zzzz/0000/0000\x07"), None);
        assert_eq!(parse(b"\x1b]11;rgb:ffff/ffff\x07"), None);
        assert_eq!(parse(b"not-osc"), None);
    }

    #[test]
    fn colorfgbg_parser_detects_light_and_dark_and_ignores_invalid() {
        assert_eq!(parse_colorfgbg("15;0"), Some(TerminalBackground::Dark));
        assert_eq!(
            parse_colorfgbg("15;default;8"),
            Some(TerminalBackground::Dark)
        );
        assert_eq!(parse_colorfgbg("0;15"), Some(TerminalBackground::Light));
        assert_eq!(parse_colorfgbg("0;7"), Some(TerminalBackground::Light));
        assert_eq!(parse_colorfgbg("15;231"), Some(TerminalBackground::Light));
        assert_eq!(parse_colorfgbg("15;232"), Some(TerminalBackground::Dark));
        assert_eq!(parse_colorfgbg(""), None);
        assert_eq!(parse_colorfgbg("bad"), None);
    }

    #[test]
    fn detect_background_prefers_osc11_over_colorfgbg_and_falls_back() {
        assert_eq!(
            detect_terminal_background_with(|| Some(TerminalBackground::Light), Some("15;0")),
            Some(TerminalBackground::Light)
        );
        assert_eq!(
            detect_terminal_background_with(|| None, Some("0;15")),
            Some(TerminalBackground::Light)
        );
        assert_eq!(detect_terminal_background_with(|| None, None), None);
    }

    #[test]
    fn osc8_url_sanitization_and_resolution_rejects_injection_and_traversal() {
        assert_eq!(
            sanitize_osc8_url("https://example.org/a(b)"),
            Some("https://example.org/a(b)".to_owned())
        );
        assert_eq!(sanitize_osc8_url("javascript:alert(1)"), None);
        assert_eq!(sanitize_osc8_url("https://evil\x07]8;;"), None);
        assert_eq!(sanitize_osc8_url("https://"), None);
        let root = Path::new("/tmp/ws");
        assert_eq!(
            resolve_link_url("src/my file.rs", Some(root)),
            Some("file:///tmp/ws/src/my%20file.rs".to_owned())
        );
        assert_eq!(resolve_link_url("../etc/passwd", Some(root)), None);
        assert_eq!(
            trim_bare_url_end("https://en.wikipedia.org/wiki/Rust_(lang))."),
            "https://en.wikipedia.org/wiki/Rust_(lang)"
        );
    }

    #[test]
    fn notifications_support_bell_osc9_osc777_auto_and_sanitize_payloads() {
        assert_eq!(
            NotifyMode::from_env_with(None, Some("iTerm.app"), None, None, None, None),
            NotifyMode::Off
        );
        assert_eq!(
            NotifyMode::from_env_with(Some("bell"), None, None, None, None, None),
            NotifyMode::Bell
        );
        assert_eq!(
            NotifyMode::from_env_with(Some("osc9"), None, None, None, None, None),
            NotifyMode::Osc9
        );
        assert_eq!(
            NotifyMode::from_env_with(Some("osc777"), None, None, None, None, None),
            NotifyMode::Osc777
        );
        assert_eq!(
            NotifyMode::from_env_with(Some("auto"), Some("ghostty"), None, None, None, None),
            NotifyMode::Osc9
        );
        assert_eq!(
            NotifyMode::from_env_with(Some("auto"), None, Some("1"), None, None, None),
            NotifyMode::Osc777
        );
        assert_eq!(
            NotifyMode::from_env_with(Some("auto"), None, None, None, None, None),
            NotifyMode::Bell
        );

        assert_eq!(
            format_notification(NotifyMode::Off, "DevCode", "Done"),
            None
        );
        assert_eq!(
            format_notification(NotifyMode::Bell, "DevCode", "Done"),
            Some(b"\x07".to_vec())
        );
        assert_eq!(
            format_notification(NotifyMode::Osc9, "DevCode", "Task\x1bcomplete\x07!"),
            Some(b"\x1b]9;DevCode: Task complete !\x07".to_vec())
        );
        assert_eq!(
            format_notification(NotifyMode::Osc777, "Dev;Code", "Approval;needed\nnow"),
            Some(b"\x1b]777;notify;Dev,Code;Approval,needed now\x07".to_vec())
        );
        assert_eq!(
            notification_for_event(&crate::tui::worker::Ev::NeedInput),
            Some(("DevCode", "Approval needed"))
        );
        assert_eq!(
            notification_for_event(&crate::tui::worker::Ev::Failed("err".into())),
            Some(("DevCode", "Run failed"))
        );
        assert_eq!(
            notification_for_event(&crate::tui::worker::Ev::Shell(Ok("ok".into()))),
            Some(("DevCode", "Shell command finished"))
        );
    }

    #[test]
    fn osc11_strip_preserves_early_keystrokes_and_decodes_events() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (bg, rest) = strip_osc11_reply(b"ab\x1b]11;rgb:ffff/ffff/ffff\x07c\r");
        assert_eq!(bg, Some(TerminalBackground::Light));
        assert_eq!(rest, b"abc\r");

        let events = decode_early_events(b"a\x1b[A\x03\r");
        assert_eq!(
            events,
            vec![
                Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
                Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            ]
        );

        let (none_bg, raw_rest) = strip_osc11_reply(b"\x1b[Bhi");
        assert_eq!(none_bg, None);
        assert_eq!(raw_rest, b"\x1b[Bhi");
    }

    #[test]
    fn notifications_distinguish_cancelled_budget_and_limit_done_reasons() {
        use crate::agent::{ExitReason, LoopResult, VerificationOutcome};
        use crate::tui::worker::Ev;
        let done = |reason| {
            Ev::Done(Box::new(LoopResult {
                exit_reason: reason,
                steps: 1,
                total_input_tokens: 0,
                total_output_tokens: 0,
                usage: Default::default(),
                last_request_usage: None,
                compactions: 0,
                messages: Vec::new(),
                full_messages: None,
                summary: None,
                verification: None,
                verification_outcome: VerificationOutcome::NotApplicable,
                policy_rejected: false,
                no_progress: None,
                fallback_models: Vec::new(),
            }))
        };
        assert_eq!(
            notification_for_event(&done(ExitReason::Completed)),
            Some(("DevCode", "Task complete"))
        );
        assert_eq!(notification_for_event(&done(ExitReason::Cancelled)), None);
        assert_eq!(
            notification_for_event(&done(ExitReason::BudgetExceeded)),
            Some(("DevCode", "Budget exceeded"))
        );
        assert_eq!(
            notification_for_event(&done(ExitReason::StepLimitExceeded)),
            Some(("DevCode", "Step limit reached"))
        );
        assert_eq!(
            notification_for_event(&done(ExitReason::TimeLimitExceeded)),
            Some(("DevCode", "Time limit reached"))
        );
        assert_eq!(
            notification_for_event(&done(ExitReason::NoProgress)),
            Some(("DevCode", "Run stopped"))
        );
    }

    #[test]
    fn link_paint_state_skips_unchanged_frames_and_detects_cell_changes() {
        use ratatui::style::Style;
        let area = Rect::new(0, 0, 30, 3);
        let mut buf = Buffer::empty(area);
        buf.set_string(2, 1, "https://example.org", Style::default());
        let links = vec![Hyperlink {
            id: 1,
            y: 1,
            x_start: 2,
            x_end: 21,
            url: "https://example.org".into(),
        }];
        let s1 = capture_link_state(&buf, &links);
        let s2 = capture_link_state(&buf, &links);
        assert_eq!(s1, s2);
        buf[(5, 1)].set_style(Style::new().add_modifier(Modifier::REVERSED));
        let s3 = capture_link_state(&buf, &links);
        assert_ne!(s1, s3);
    }

    #[test]
    fn decode_early_events_preserves_valid_prefix_before_incomplete_utf8() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        assert_eq!(
            decode_early_events(b"hi\xE2\x82"),
            vec![
                Event::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE)),
            ]
        );
        assert_eq!(
            decode_early_events(
                "a😀b"
                    .as_bytes()
                    .iter()
                    .copied()
                    .chain([0xE2])
                    .collect::<Vec<_>>()
                    .as_slice()
            ),
            vec![
                Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(KeyCode::Char('😀'), KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE)),
            ]
        );
    }

    #[test]
    fn sync_osc8_links_skips_unchanged_and_redraws_after_invalidation() {
        use ratatui::style::Style;
        let area = Rect::new(0, 0, 30, 3);
        let mut buf = Buffer::empty(area);
        buf.set_string(2, 1, "https://example.org", Style::default());
        let links = vec![Hyperlink {
            id: 1,
            y: 1,
            x_start: 2,
            x_end: 21,
            url: "https://example.org".into(),
        }];
        let mut prev = None;
        let mut out = Vec::new();
        assert!(sync_osc8_links(&mut out, &buf, &links, false, &mut prev).unwrap());
        assert!(!out.is_empty());

        out.clear();
        assert!(!sync_osc8_links(&mut out, &buf, &links, false, &mut prev).unwrap());
        assert!(out.is_empty());

        // Simulating external editor restore clearing the terminal.
        prev = None;
        assert!(sync_osc8_links(&mut out, &buf, &links, false, &mut prev).unwrap());
        assert!(!out.is_empty());
    }
}
