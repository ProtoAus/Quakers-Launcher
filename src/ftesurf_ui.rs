//! One black, logo-only terminal session across consent, transfers and launch.
use crate::ui::{Header, Progress};
use anyhow::{ensure, Context, Result};
use ratatui::{
    backend::{CrosstermBackend, TestBackend},
    buffer::Buffer,
    crossterm::{
        cursor,
        event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
        execute,
        terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
    },
    layout::Rect,
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, LineGauge, Paragraph, Wrap},
    Frame, Terminal,
};
use std::{
    io::{self, IsTerminal},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// P2558: true black. Color::Black is the terminal palette's "black", which many themes draw grey.
const BLACK: Color = Color::Rgb(0, 0, 0);
const CYAN: Color = Color::Rgb(77, 235, 239);
const PURPLE: Color = Color::Rgb(174, 123, 255);
const WHITE: Color = Color::Rgb(228, 239, 255);
const DIM: Color = Color::Rgb(131, 153, 182);
const LOGO: [&str; 6] = [
    "███████╗██╗   ██╗██████╗ ███████╗",
    "██╔════╝██║   ██║██╔══██╗██╔════╝",
    "███████╗██║   ██║██████╔╝█████╗  ",
    "╚════██║██║   ██║██╔══██╗██╔══╝  ",
    "███████║╚██████╔╝██║  ██║██║     ",
    "╚══════╝ ╚═════╝ ╚═╝  ╚═╝╚═╝     ",
];

/// P2558: where the game is and which releases are in play, under every screen.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Info {
    pub folder: String,
    /// "none" for a fresh install, empty while unknown.
    pub installed: String,
    /// "checking…", a version, or "unavailable".
    pub latest: String,
}

/// Shortens the middle of a long path so its drive and last folders stay readable.
fn fit(text: &str, width: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= width {
        return text.into();
    }
    if width < 2 {
        return chars[..width].iter().collect();
    }
    let tail = (width - 1) * 2 / 3;
    let head = width - 1 - tail;
    chars[..head]
        .iter()
        .chain(std::iter::once(&'\u{2026}'))
        .chain(chars[chars.len() - tail..].iter())
        .collect()
}

/// P2558: the install folder stands out wherever it is shown.
fn path_style() -> Style {
    Style::new().fg(CYAN).add_modifier(Modifier::UNDERLINED)
}

fn info_lines(info: &Info, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if !info.folder.is_empty() {
        let label = "Folder: ";
        lines.push(Line::from(vec![
            Span::styled(label, Style::new().fg(DIM)),
            Span::styled(
                fit(&info.folder, width.saturating_sub(label.len())),
                path_style(),
            ),
        ]));
    }
    let mut parts = Vec::new();
    if !info.installed.is_empty() {
        parts.push(format!("Installed: {}", info.installed));
    }
    if !info.latest.is_empty() {
        parts.push(format!("Latest: {}", info.latest));
    }
    if !parts.is_empty() {
        parts.push(format!("Launcher: {}", env!("CARGO_PKG_VERSION")));
        let mut line = parts.join("  \u{b7}  ");
        if line.chars().count() > width {
            parts.pop();
            line = parts.join("  \u{b7}  ");
        }
        lines.push(Line::from(fit(&line, width)).fg(DIM));
    }
    lines
}

/// Rows a centered, word-wrapped paragraph takes (ratatui's greedy wrap, estimated).
fn wrap_rows(text: &str, width: u16) -> u16 {
    if width == 0 || text.is_empty() {
        return 0;
    }
    let w = width as usize;
    let rows: usize = text
        .split('\n')
        .map(|line| {
            let (mut rows, mut col) = (1usize, 0usize);
            for (i, word) in line.split(' ').enumerate() {
                let len = word.chars().count();
                if i == 0 || col == 0 {
                    col = len;
                } else if col + 1 + len <= w {
                    col += 1 + len;
                } else {
                    rows += 1;
                    col = len;
                }
                while col > w {
                    rows += 1;
                    col -= w;
                }
            }
            rows
        })
        .sum();
    rows.min(u16::MAX as usize) as u16
}

pub fn interactive(assume_yes: bool) -> bool {
    !assume_yes && io::stdin().is_terminal() && io::stdout().is_terminal()
}

pub fn human(bytes: u64) -> String {
    let mut value = bytes as f64;
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", units[unit])
}

fn logo_line(line: &str, row: usize, tick: usize) -> Line<'static> {
    let base = if row < 3 { CYAN } else { PURPLE };
    let phase = tick % 46;
    Line::from(
        line.chars()
            .enumerate()
            .map(|(column, ch)| {
                let distance = (column + row * 2 + 46 - phase) % 46;
                let color = if distance < 3 { WHITE } else { base };
                Span::styled(ch.to_string(), Style::new().fg(color))
            })
            .collect::<Vec<_>>(),
    )
}

fn full_logo(area: Rect) -> bool {
    // The wordmark is 32 cells, not the old 78-column dashboard width.
    area.width >= 34 && area.height >= 18
}

fn hero(f: &mut Frame, area: Rect, compact: bool, tick: usize) {
    let mut lines = if compact {
        vec![
            logo_line("WORLD OF SURF", 0, tick).bold(),
            Line::from("LAUNCHER").fg(PURPLE),
        ]
    } else {
        let mut lines = vec![
            Line::from("W O R L D   O F").fg(WHITE).bold(),
            Line::default(),
        ];
        lines.extend(
            LOGO.iter()
                .enumerate()
                .map(|(i, line)| logo_line(line, i, tick)),
        );
        lines.push(Line::default());
        lines.push(Line::from("WORLD OF SURF  /  LAUNCHER").fg(DIM));
        lines
    };
    for line in &mut lines {
        line.style = line.style.bg(BLACK);
    }
    f.render_widget(Paragraph::new(lines).centered(), area);
}

fn row(body: Rect, offset: u16, height: u16) -> Rect {
    Rect::new(body.x, body.y.saturating_add(offset), body.width, height).intersection(body)
}

fn base(f: &mut Frame, tick: usize, hint: &str, info: &Info) -> Rect {
    let area = f.area();
    f.render_widget(
        Block::default().style(Style::new().bg(BLACK).fg(WHITE)),
        area,
    );
    let compact = !full_logo(area);
    let top = u16::from(area.height >= 30);
    let header = if compact { 2 } else { 10 };
    hero(
        f,
        Rect::new(area.x, area.y + top, area.width, header).intersection(area),
        compact,
        tick,
    );
    let y = (top + header + 1).min(area.height);
    let footer = u16::from(area.height >= 18);
    let width = area.width.saturating_sub(4).min(68);
    // P2558: folder and versions sit just above the key hint, with a blank row above them.
    let lines = if area.height >= 20 {
        info_lines(info, area.width.saturating_sub(4) as usize)
    } else {
        Vec::new()
    };
    let info_rows = lines.len() as u16;
    let reserved = footer + info_rows + u16::from(info_rows > 0);
    let body = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + y,
        width,
        area.height.saturating_sub(y + reserved),
    );
    if footer != 0 {
        f.render_widget(
            Paragraph::new(hint).fg(DIM).centered(),
            Rect::new(area.x, area.bottom() - 1, area.width, 1),
        );
    }
    for (i, line) in lines.iter().enumerate() {
        f.render_widget(
            Paragraph::new(line.clone()).centered(),
            Rect::new(
                area.x,
                area.bottom() - footer - info_rows + i as u16,
                area.width,
                1,
            ),
        );
    }
    body
}

#[derive(Default)]
struct Rate {
    previous: u64,
    bps: f64,
}
impl Rate {
    fn sample(&mut self, received: u64, seconds: f64) {
        if seconds > 0.0 {
            let instant = received.saturating_sub(self.previous) as f64 / seconds;
            self.bps = 0.7 * self.bps + 0.3 * instant;
            self.previous = received;
        }
    }
}
fn percent(done: u64, total: u64) -> u64 {
    if total == 0 {
        0
    } else {
        (u128::from(done.min(total)) * 100 / u128::from(total)) as u64
    }
}
fn ratio(done: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (done as f64 / total as f64).clamp(0.0, 1.0)
    }
}
fn meter(f: &mut Frame, area: Rect, value: f64, label: String, color: Color) {
    f.render_widget(
        LineGauge::default()
            .ratio(value)
            .label(label)
            .line_set(ratatui::symbols::line::THICK)
            .filled_style(Style::new().fg(color).bg(BLACK))
            .unfilled_style(Style::new().fg(DIM).bg(BLACK))
            .style(Style::new().fg(WHITE).bg(BLACK)),
        area,
    );
}
/// P1208: the release coming and the one it replaces, when the line has room for them.
fn download_title(h: &Header, width: u16) -> String {
    let plain = "Downloading World of Surf".to_string();
    let full = if !h.from.is_empty() && !h.release.is_empty() && h.from != h.release {
        format!("Updating World of Surf {} \u{2192} {}", h.from, h.release)
    } else if !h.release.is_empty() {
        format!("Downloading World of Surf {}", h.release)
    } else {
        return plain;
    };
    if full.chars().count() <= width as usize { full } else { plain }
}

fn draw_download(
    f: &mut Frame,
    p: &Progress,
    rate: &Rate,
    tick: usize,
    preview: bool,
    info: &Info,
) {
    let body = base(
        f,
        tick,
        if preview {
            if f.area().width < 32 {
                "PREVIEW"
            } else {
                "PREVIEW ONLY · SAMPLE DATA"
            }
        } else if f.area().width < 56 {
            "[ Esc ] Cancel"
        } else {
            "[ Esc ] Cancel · Downloaded = this session"
        },
        info,
    );
    f.render_widget(
        Paragraph::new(download_title(&p.header, body.width))
            .fg(WHITE)
            .centered(),
        row(body, 0, 1),
    );
    // Network bytes this session are exact, including retries, not an optimistic
    // sum of live slots and verified bytes (which can double-count a finishing slot).
    let total = format!("Downloaded {}", human(p.done_bytes.load(Ordering::Relaxed)));
    let total = if body.width >= 48 {
        format!("{total}  ·  {} /s", human(rate.bps as u64))
    } else {
        total
    };
    f.render_widget(Paragraph::new(total).fg(DIM).centered(), row(body, 1, 1));
    let done = p.files_done.load(Ordering::Relaxed).min(p.files_total);
    meter(
        f,
        row(body, 2, 1),
        ratio(done as u64, p.files_total as u64),
        format!("{}% verified", percent(done as u64, p.files_total as u64)),
        CYAN,
    );
    let verified = format!("{done}/{} files verified", p.files_total);
    let verified = if body.width >= 56 {
        format!("{verified}  ·  {} total", human(p.total_bytes))
    } else {
        verified
    };
    f.render_widget(Paragraph::new(verified).fg(DIM).centered(), row(body, 3, 1));
    let start = 4 + u16::from(body.height >= 14);
    let available = body.height.saturating_sub(start);
    let two_rows = available >= p.workers.len() as u16 * 2;
    for (i, slot) in p.workers.iter().enumerate() {
        let y = start + i as u16 * if two_rows { 2 } else { 1 };
        if y >= body.height {
            break;
        }
        let active = slot.active.load(Ordering::Relaxed);
        let name = slot.name.lock().unwrap().clone();
        let cur = slot.cur.load(Ordering::Relaxed);
        let total = slot.total.load(Ordering::Relaxed);
        let label = if active {
            format!(
                "{} / {}{}",
                human(cur.min(total)),
                human(total),
                if cur >= total { " · checking" } else { "" }
            )
        } else {
            "waiting".into()
        };
        let filename = if active { name.as_str() } else { "waiting" };
        if two_rows {
            f.render_widget(
                Paragraph::new(format!("{:02}  {filename}", i + 1)).fg(if active {
                    WHITE
                } else {
                    DIM
                }),
                row(body, y, 1),
            );
            meter(
                f,
                row(body, y + 1, 1),
                if active { ratio(cur, total) } else { 0.0 },
                label,
                PURPLE,
            );
        } else {
            f.render_widget(
                Paragraph::new(format!("{:02}  {filename}  {label}", i + 1)).fg(if active {
                    WHITE
                } else {
                    DIM
                }),
                row(body, y, 1),
            );
        }
    }
}

fn draw_status(f: &mut Frame, title: &str, detail: &str, tick: usize, info: &Info) {
    draw_notice(f, title, detail, tick, "", info);
}
fn draw_notice(f: &mut Frame, title: &str, detail: &str, tick: usize, hint: &str, info: &Info) {
    let body = base(f, tick, hint, info);
    f.render_widget(
        Paragraph::new(title).centered().wrap(Wrap { trim: false }),
        row(body, 0, 2),
    );
    f.render_widget(
        Paragraph::new(detail)
            .fg(DIM)
            .centered()
            .wrap(Wrap { trim: false }),
        row(body, 3, body.height.saturating_sub(3).min(8)),
    );
}
fn draw_choice(f: &mut Frame, question: &str, detail: &str, yes: bool, tick: usize, info: &Info) {
    let hint = if f.area().width < 50 {
        "[ ↑↓ ] Choose  [ Enter ] Confirm"
    } else {
        "[ ↑ / ↓ ] Choose   [ Enter ] Confirm   [ Esc ] No"
    };
    let body = base(f, tick, hint, info);
    let question_rows = if body.width == 0 {
        1
    } else {
        (question.chars().count().div_ceil(body.width as usize) as u16).clamp(1, 2)
    };
    let needed = if detail.is_empty() || body.width == 0 {
        0
    } else {
        detail
            .lines()
            .map(|line| line.chars().count().div_ceil(body.width as usize) as u16)
            .sum()
    };
    let detail_rows = needed.min(body.height.saturating_sub(question_rows + 3));
    f.render_widget(
        Paragraph::new(question)
            .centered()
            .wrap(Wrap { trim: false }),
        row(body, 0, question_rows),
    );
    if detail_rows > 0 {
        f.render_widget(
            Paragraph::new(detail)
                .fg(DIM)
                .centered()
                .wrap(Wrap { trim: false }),
            row(body, question_rows, detail_rows),
        );
    }
    let y = question_rows + detail_rows + u16::from(body.height > question_rows + detail_rows + 2);
    for (offset, selected, label) in [(0, yes, "Yes"), (1, !yes, "No")] {
        f.render_widget(
            Paragraph::new(format!("{} {label}", if selected { "›" } else { " " }))
                .fg(if selected { CYAN } else { DIM })
                .centered(),
            row(body, y + offset, 1),
        );
    }
}

/// P2558: more than Yes/No (the install folder question).
#[allow(clippy::too_many_arguments)]
fn draw_menu(
    f: &mut Frame,
    title: &str,
    path: &str,
    detail: &str,
    options: &[String],
    selected: usize,
    tick: usize,
    info: &Info,
) {
    let hint = if f.area().width < 50 {
        "[ ↑↓ ] Choose  [ Enter ] Confirm"
    } else {
        "[ ↑ / ↓ ] Choose   [ Enter ] Confirm   [ Esc ] Cancel"
    };
    let body = base(f, tick, hint, info);
    let n = options.len() as u16;
    let title_rows = wrap_rows(title, body.width).clamp(1, 2);
    let path_rows = wrap_rows(path, body.width).min(body.height.saturating_sub(title_rows + n + 1));
    let top = title_rows + path_rows;
    let detail_rows = wrap_rows(detail, body.width).min(body.height.saturating_sub(top + n + 1));
    f.render_widget(
        Paragraph::new(title).centered().wrap(Wrap { trim: false }),
        row(body, 0, title_rows),
    );
    if path_rows > 0 {
        f.render_widget(
            Paragraph::new(Line::styled(path.to_string(), path_style()))
                .centered()
                .wrap(Wrap { trim: false }),
            row(body, title_rows, path_rows),
        );
    }
    if detail_rows > 0 {
        f.render_widget(
            Paragraph::new(detail)
                .fg(DIM)
                .centered()
                .wrap(Wrap { trim: false }),
            row(body, top, detail_rows),
        );
    }
    let y = top + detail_rows + u16::from(body.height > top + detail_rows + n);
    for (i, label) in options.iter().enumerate() {
        let on = i == selected;
        f.render_widget(
            Paragraph::new(format!("{} {label}", if on { "›" } else { " " }))
                .fg(if on { CYAN } else { DIM })
                .centered(),
            row(body, y + i as u16, 1),
        );
    }
}

/// P2558: one editable line (the install folder). The cursor cell is drawn inverted; a long
/// value scrolls so the cursor stays in view.
fn draw_input(
    f: &mut Frame,
    title: &str,
    detail: &str,
    value: &[char],
    cursor: usize,
    tick: usize,
    info: &Info,
) {
    let hint = if f.area().width < 60 {
        "[ Enter ] OK  [ Esc ] Back"
    } else {
        "[ Enter ] Use this folder   [ Esc ] Back   [ Ctrl+U ] Clear"
    };
    let body = base(f, tick, hint, info);
    let title_rows = wrap_rows(title, body.width).clamp(1, 2);
    let detail_rows = wrap_rows(detail, body.width).min(body.height.saturating_sub(title_rows + 3));
    f.render_widget(
        Paragraph::new(title).centered().wrap(Wrap { trim: false }),
        row(body, 0, title_rows),
    );
    if detail_rows > 0 {
        f.render_widget(
            Paragraph::new(detail)
                .fg(DIM)
                .centered()
                .wrap(Wrap { trim: false }),
            row(body, title_rows, detail_rows),
        );
    }
    let y = title_rows + detail_rows + u16::from(body.height > title_rows + detail_rows + 2);
    let inner = (body.width as usize).saturating_sub(2);
    if inner == 0 {
        return;
    }
    let cursor = cursor.min(value.len());
    let start = (cursor + 1).saturating_sub(inner);
    let end = value.len().min(start + inner);
    let before: String = value[start..cursor].iter().collect();
    let at: String = value.get(cursor).map_or(" ".into(), |c| c.to_string());
    let after: String = value[(cursor + 1).min(end)..end].iter().collect();
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("› ", Style::new().fg(CYAN)),
            Span::styled(before, Style::new().fg(CYAN)),
            Span::styled(at, Style::new().fg(BLACK).bg(CYAN)),
            Span::styled(after, Style::new().fg(CYAN)),
        ])),
        row(body, y, 1),
    );
    f.render_widget(
        Paragraph::new("\u{2500}".repeat(body.width as usize)).fg(DIM),
        row(body, y + 1, 1),
    );
}

fn decision(key: KeyEvent) -> Option<bool> {
    if key.kind != KeyEventKind::Press {
        return None;
    }
    match key.code {
        KeyCode::Enter | KeyCode::Char('y' | 'Y') => Some(true),
        KeyCode::Esc | KeyCode::Char('n' | 'N' | 'q' | 'Q') => Some(false),
        KeyCode::Char('c' | 'C') if key.modifiers.contains(KeyModifiers::CONTROL) => Some(false),
        _ => None,
    }
}
fn choice_key(key: KeyEvent, yes: &mut bool) -> Option<bool> {
    if key.kind != KeyEventKind::Press {
        return None;
    }
    match key.code {
        KeyCode::Up => {
            *yes = true;
            None
        }
        KeyCode::Down => {
            *yes = false;
            None
        }
        KeyCode::Enter => Some(*yes),
        _ => decision(key),
    }
}

/// Some(Some(i)) chooses option i, Some(None) cancels, None keeps the menu open.
fn menu_key(key: KeyEvent, selected: &mut usize, n: usize) -> Option<Option<usize>> {
    if key.kind != KeyEventKind::Press || n == 0 {
        return None;
    }
    match key.code {
        KeyCode::Up => {
            *selected = selected.saturating_sub(1);
            None
        }
        KeyCode::Down => {
            *selected = (*selected + 1).min(n - 1);
            None
        }
        KeyCode::Enter => Some(Some(*selected)),
        KeyCode::Char(d @ '1'..='9') if (d as usize - '0' as usize) <= n => {
            Some(Some(d as usize - '1' as usize))
        }
        KeyCode::Esc | KeyCode::Char('q' | 'Q') => Some(None),
        KeyCode::Char('c' | 'C') if key.modifiers.contains(KeyModifiers::CONTROL) => Some(None),
        _ => None,
    }
}

/// Some(Some(text)) accepts, Some(None) goes back, None keeps editing.
fn input_key(key: KeyEvent, value: &mut Vec<char>, cursor: &mut usize) -> Option<Option<String>> {
    if key.kind != KeyEventKind::Press {
        return None;
    }
    *cursor = (*cursor).min(value.len());
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    // AltGr is Ctrl+Alt on Windows: it types \ and other path characters on many layouts.
    let typed = !ctrl || key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Enter => return Some(Some(value.iter().collect())),
        KeyCode::Esc => return Some(None),
        KeyCode::Char('c' | 'C') if !typed => return Some(None),
        KeyCode::Char('u' | 'U') if !typed => {
            value.clear();
            *cursor = 0;
        }
        KeyCode::Char(c) if typed && !c.is_control() => {
            value.insert(*cursor, c);
            *cursor += 1;
        }
        KeyCode::Backspace if *cursor > 0 => {
            *cursor -= 1;
            value.remove(*cursor);
        }
        KeyCode::Delete if *cursor < value.len() => {
            value.remove(*cursor);
        }
        KeyCode::Left => *cursor = cursor.saturating_sub(1),
        KeyCode::Right => *cursor = (*cursor + 1).min(value.len()),
        KeyCode::Home => *cursor = 0,
        KeyCode::End => *cursor = value.len(),
        _ => (),
    }
    None
}

fn paste(text: &str, value: &mut Vec<char>, cursor: &mut usize) {
    *cursor = (*cursor).min(value.len());
    for c in text.chars().filter(|c| !c.is_control()) {
        value.insert(*cursor, c);
        *cursor += 1;
    }
}

#[derive(Clone, Copy, PartialEq)]
enum MenuKind {
    Normal,
    Play,
    Install,
}

fn menu_answer(
    kind: MenuKind,
    key: KeyEvent,
    selected: &mut usize,
    count: usize,
) -> Option<Option<usize>> {
    if kind == MenuKind::Install && matches!(key.code, KeyCode::Char('1'..='9')) {
        return None; // do not let a held number shortcut approve an install
    }
    if kind == MenuKind::Play && key.kind == KeyEventKind::Press {
        match key.code {
            KeyCode::Char('y' | 'Y') => return Some(Some(0)),
            KeyCode::Char('n' | 'N') => return Some(Some(1)),
            KeyCode::Char('d' | 'D') => return Some(Some(2)),
            _ => (),
        }
    }
    menu_key(key, selected, count)
}

#[derive(Clone)]
enum Page {
    Status(String, String),
    Choice {
        question: String,
        detail: String,
        yes: bool,
        reply: mpsc::Sender<bool>,
    },
    Download(Arc<Progress>, Arc<AtomicBool>),
    Optional(String, String, Arc<AtomicBool>),
    Menu {
        kind: MenuKind,
        title: String,
        path: String,
        detail: String,
        options: Vec<String>,
        selected: usize,
        reply: mpsc::Sender<Option<usize>>,
    },
    Input {
        title: String,
        detail: String,
        value: Vec<char>,
        cursor: usize,
        reply: mpsc::Sender<Option<String>>,
    },
    Dismiss {
        title: String,
        detail: String,
        reply: mpsc::Sender<bool>,
    },
    Preview(Arc<Progress>),
}
struct State {
    page: Mutex<Page>,
    info: Mutex<Info>,
    stop: AtomicBool,
    quit: AtomicBool,
    error: Mutex<Option<String>>,
    render: Mutex<Option<JoinHandle<()>>>,
}
impl State {
    /// Stop drawing and wait until the terminal is back to normal.
    fn close(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.render.lock().unwrap().take() {
            let _ = handle.join();
        }
    }
}
static ACTIVE: Mutex<Option<Arc<State>>> = Mutex::new(None);
fn active() -> Option<Arc<State>> {
    ACTIVE.lock().unwrap().clone()
}
struct Screen;
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), event::DisableBracketedPaste);
        let _ = execute!(
            io::stdout(),
            LeaveAlternateScreen,
            cursor::Show,
            ratatui::crossterm::style::ResetColor
        );
    }
}
struct RawMode;
impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

fn render_loop(state: &State, ready: mpsc::Sender<Result<()>>) {
    let result = (|| -> Result<()> {
        terminal::enable_raw_mode().context("cannot read launcher keys")?;
        let _raw = RawMode;
        let _screen = Screen;
        execute!(io::stdout(), EnterAlternateScreen, cursor::Hide)?;
        // A pasted folder arrives as one Event::Paste where the terminal supports it (its
        // newline is dropped); elsewhere (the legacy Windows console) as key presses.
        let _ = execute!(io::stdout(), event::EnableBracketedPaste);
        let mut term = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        let mut rate = Rate::default();
        let mut last = Instant::now();
        let start = last;
        ready.send(Ok(())).ok();
        while !state.stop.load(Ordering::Relaxed) {
            let page = state.page.lock().unwrap().clone();
            let now = Instant::now();
            if let Page::Download(p, _) = &page {
                rate.sample(
                    p.done_bytes.load(Ordering::Relaxed),
                    now.duration_since(last).as_secs_f64(),
                );
            }
            last = now;
            let tick = (start.elapsed().as_millis() / 160) as usize;
            let info = state.info.lock().unwrap().clone();
            term.draw(|f| match &page {
                Page::Status(title, detail) => draw_status(f, title, detail, tick, &info),
                Page::Choice {
                    question,
                    detail,
                    yes,
                    ..
                } => draw_choice(f, question, detail, *yes, tick, &info),
                Page::Download(p, _) => draw_download(f, p, &rate, tick, false, &info),
                Page::Optional(title, detail, _) => {
                    draw_notice(f, title, detail, tick, "[ Esc ] Cancel setup", &info)
                }
                // The folder question shows its path itself; its rows go to the consent text.
                Page::Menu { kind, title, path, detail, options, selected, .. } => {
                    if *kind == MenuKind::Install && (f.area().width < 60 || f.area().height < 24) {
                        draw_notice(f, "Enlarge window to 60 x 24", "Esc to go back", tick,
                            "[ Esc ] Back", &Info::default());
                    } else if *kind == MenuKind::Play && f.area().height >= 22 {
                        draw_menu(f, title, path, detail, options, *selected, tick, &info);
                    } else {
                        draw_menu(f, title, path, detail, options, *selected, tick, &Info::default());
                    }
                }
                Page::Input {
                    title,
                    detail,
                    value,
                    cursor,
                    ..
                } => draw_input(f, title, detail, value, *cursor, tick, &Info::default()),
                Page::Dismiss { title, detail, .. } => {
                    draw_notice(f, title, detail, tick, "[ Enter / Esc ] Close", &info)
                }
                Page::Preview(p) => draw_download(
                    f,
                    p,
                    &Rate {
                        previous: 0,
                        bps: 6.2 * 1048576.0,
                    },
                    tick,
                    true,
                    &info,
                ),
            })?;
            if !event::poll(Duration::from_millis(160))? {
                continue;
            }
            let event = event::read()?;
            if let Event::Paste(text) = &event {
                if let Page::Input { value, cursor, .. } = &mut *state.page.lock().unwrap() {
                    paste(text, value, cursor);
                }
            }
            if let Event::Key(key) = event {
                let mut page = state.page.lock().unwrap();
                match &mut *page {
                    Page::Menu { kind, selected, options, reply, .. } => {
                        if let Some(answer) = menu_answer(*kind, key, selected, options.len()) {
                            if *kind == MenuKind::Install && answer.is_some() &&
                                !matches!(terminal::size(), Ok((w, h)) if w >= 60 && h >= 24) {
                                continue;
                            }
                            reply.send(answer).ok();
                            *page = Page::Status("One moment…".into(), String::new());
                        }
                    }
                    Page::Input {
                        value,
                        cursor,
                        reply,
                        ..
                    } => {
                        if let Some(answer) = input_key(key, value, cursor) {
                            reply.send(answer).ok();
                            *page = Page::Status("One moment…".into(), String::new());
                        }
                    }
                    Page::Choice { yes, reply, .. } => {
                        if let Some(answer) = choice_key(key, yes) {
                            reply.send(answer).ok();
                            *page = Page::Status(
                                if answer { "Preparing…" } else { "Cancelled" }.into(),
                                String::new(),
                            );
                        }
                    }
                    Page::Dismiss { reply, .. } if decision(key).is_some() => {
                        reply.send(true).ok();
                        *page = Page::Status("Closing…".into(), String::new());
                    }
                    Page::Optional(_, _, cancel) if decision(key) == Some(false) => {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    Page::Download(_, cancel) if decision(key) == Some(false) => {
                        cancel.store(true, Ordering::Relaxed);
                        *page = Page::Status(
                            "Cancelling download…".into(),
                            "Partial files are kept for resuming.".into(),
                        );
                    }
                    Page::Preview(_) if decision(key).is_some() => {
                        state.quit.store(true, Ordering::Relaxed);
                    }
                    Page::Status(_, _) if decision(key) == Some(false) => {
                        state.quit.store(true, Ordering::Relaxed);
                    }
                    _ => (),
                }
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        let text = format!("{error:#}");
        ready.send(Err(anyhow::anyhow!(text.clone()))).ok();
        *state.error.lock().unwrap() = Some(text);
        match &*state.page.lock().unwrap() {
            Page::Choice { reply, .. } | Page::Dismiss { reply, .. } => {
                reply.send(false).ok();
            }
            Page::Menu { reply, .. } => {
                reply.send(None).ok();
            }
            Page::Input { reply, .. } => {
                reply.send(None).ok();
            }
            Page::Download(_, cancel) | Page::Optional(_, _, cancel) => {
                cancel.store(true, Ordering::Relaxed);
            }
            _ => (),
        }
        state.stop.store(true, Ordering::Relaxed);
    }
}

/// Owns the alternate screen for the complete interactive workflow, not a phase.
pub struct Session {
    state: Arc<State>,
}
impl Session {
    pub fn begin() -> Result<Option<Self>> {
        if !interactive(false) {
            return Ok(None);
        }
        let mut current = ACTIVE.lock().unwrap();
        ensure!(current.is_none(), "launcher screen is already active");
        let state = Arc::new(State {
            page: Mutex::new(Page::Status(
                "Preparing World of Surf…".into(),
                String::new(),
            )),
            info: Mutex::new(Info::default()),
            stop: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            error: Mutex::new(None),
            render: Mutex::new(None),
        });
        let (ready, rx) = mpsc::channel();
        let render = state.clone();
        let handle = thread::spawn(move || render_loop(&render, ready));
        if let Err(error) = rx.recv().context("launcher screen did not start")? {
            handle.join().ok();
            return Err(error);
        }
        *state.render.lock().unwrap() = Some(handle);
        *current = Some(state.clone());
        Ok(Some(Self { state }))
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.state.close();
        let mut current = ACTIVE.lock().unwrap();
        if current
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(s, &self.state))
        {
            *current = None;
        }
    }
}

/// Give the terminal to a game that shares it. Drawing on beside the game's own output crashed
/// the launcher as soon as the terminal was full and refused a write.
#[cfg(not(windows))]
pub fn hand_over() {
    if let Some(state) = active() {
        state.close();
    }
}

pub fn message(title: &str, detail: &str) -> Result<()> {
    if let Some(state) = active() {
        ensure!(!state.quit.load(Ordering::Relaxed), "launcher cancelled");
        ensure!(
            state.error.lock().unwrap().is_none(),
            "launcher display failed"
        );
        *state.page.lock().unwrap() = Page::Status(title.into(), detail.into());
    } else if detail.is_empty() {
        println!("{title}");
    } else {
        println!("{title}\n{detail}");
    }
    Ok(())
}
pub fn welcome() -> Result<()> {
    message("World of Surf Launcher", "")
}

/// Up/Down chooses Yes/No; Enter confirms the selection. Automation never waits.
pub fn choose(question: &str, detail: &str, assume_yes: bool) -> Result<bool> {
    if !interactive(assume_yes) {
        return Ok(true);
    }
    let own = if active().is_none() {
        Session::begin()?
    } else {
        None
    };
    let state = active().context("launcher screen is unavailable")?;
    if state.quit.load(Ordering::Relaxed) {
        return Ok(false);
    }
    let (reply, rx) = mpsc::channel();
    {
        let mut page = state.page.lock().unwrap();
        ensure!(
            !state.stop.load(Ordering::Relaxed) && state.error.lock().unwrap().is_none(),
            "confirmation display failed"
        );
        *page = Page::Choice {
            question: question.into(),
            detail: detail.into(),
            yes: true,
            reply,
        };
    }
    let answer = rx.recv().context("confirmation input failed")?;
    drop(own);
    ensure!(
        state.error.lock().unwrap().is_none(),
        "confirmation display failed"
    );
    Ok(answer)
}
pub fn confirm(question: &str, assume_yes: bool) -> Result<bool> {
    choose(question, "", assume_yes)
}

/// P2558: the player pressed Esc on a status page (the update check): waiting work stops.
pub fn cancelled() -> bool {
    active().is_some_and(|s| s.quit.load(Ordering::Relaxed))
}

/// P2558: the folder and versions shown under every screen. Plain-text runs print nothing.
pub fn update_info(change: impl FnOnce(&mut Info)) {
    if let Some(state) = active() {
        change(&mut state.info.lock().unwrap());
    }
}

/// Shows a page that answers once; the render thread replies (or replies None when it fails).
fn ask<T>(page: impl FnOnce(mpsc::Sender<Option<T>>) -> Page) -> Result<Option<T>> {
    ensure!(interactive(false), "this question needs an interactive terminal");
    let own = if active().is_none() {
        Session::begin()?
    } else {
        None
    };
    let state = active().context("launcher screen is unavailable")?;
    ensure!(!state.quit.load(Ordering::Relaxed), "launcher cancelled");
    let (reply, rx) = mpsc::channel();
    {
        let mut current = state.page.lock().unwrap();
        ensure!(
            !state.stop.load(Ordering::Relaxed) && state.error.lock().unwrap().is_none(),
            "launcher display failed"
        );
        *current = page(reply);
    }
    let answer = rx.recv().context("launcher input failed")?;
    drop(own);
    ensure!(
        state.error.lock().unwrap().is_none(),
        "launcher display failed"
    );
    Ok(answer)
}

/// P2558: Up/Down picks one of `options`, Enter confirms; Esc answers None. `path` is drawn
/// under the title in the folder colour.
pub fn menu(
    title: &str,
    path: &str,
    detail: &str,
    options: &[&str],
    selected: usize,
) -> Result<Option<usize>> {
    menu_kind(MenuKind::Normal, title, path, detail, options, selected)
}

fn menu_kind(
    kind: MenuKind,
    title: &str,
    path: &str,
    detail: &str,
    options: &[&str],
    selected: usize,
) -> Result<Option<usize>> {
    ask(|reply| Page::Menu {
        kind,
        title: title.into(),
        path: path.into(),
        detail: detail.into(),
        options: options.iter().map(|o| o.to_string()).collect(),
        selected: selected.min(options.len().saturating_sub(1)),
        reply,
    })
}

const PLAY_OPTIONS: &[&str] = &["Yes", "No", "Get NVIDIA DLSS (D)"];

/// Keep Play the default, and keep the existing Y/N keyboard shortcuts.
pub fn play_menu() -> Result<Option<usize>> {
    menu_kind(MenuKind::Play, "Play World of Surf?", "", "", PLAY_OPTIONS, 0)
}

/// Never inherit automatic Yes, and don't accept consent with the disclosure clipped.
pub(crate) fn optional_consent(title: &str, detail: &str) -> Result<bool> {
    Ok(menu_kind(MenuKind::Install, title, "", detail, &["Back", "Download"], 0)? == Some(1))
}

pub(crate) fn optional_progress(title: &str, detail: &str, cancel: &Arc<AtomicBool>) -> Result<()> {
    if let Some(state) = active() {
        let mut page = state.page.lock().unwrap();
        ensure!(!state.stop.load(Ordering::Relaxed) && state.error.lock().unwrap().is_none(), "Setup display stopped");
        *page = Page::Optional(title.into(), detail.into(), cancel.clone());
    }
    Ok(())
}

/// P2558: one line of text, starting as `initial`; Esc answers None.
pub fn input(title: &str, detail: &str, initial: &str) -> Result<Option<String>> {
    let value: Vec<char> = initial.chars().collect();
    let cursor = value.len();
    ask(|reply| Page::Input {
        title: title.into(),
        detail: detail.into(),
        value,
        cursor,
        reply,
    })
}

pub fn dismiss(title: &str, detail: &str) -> Result<()> {
    let state = active().context("launcher screen is unavailable")?;
    let (reply, rx) = mpsc::channel();
    {
        let mut page = state.page.lock().unwrap();
        if state.quit.load(Ordering::Relaxed)
            || state.stop.load(Ordering::Relaxed)
            || state.error.lock().unwrap().is_some()
        {
            return Ok(());
        }
        *page = Page::Dismiss {
            title: title.into(),
            detail: detail.into(),
            reply,
        };
    }
    rx.recv().context("close input failed")?;
    Ok(())
}

/// The transport's stop/join contract stays unchanged; it borrows the main screen.
pub fn start(
    progress: Arc<Progress>,
) -> Option<(Arc<AtomicBool>, Arc<AtomicBool>, JoinHandle<()>)> {
    if !interactive(false) {
        return None;
    }
    let own = if active().is_none() {
        Session::begin().ok()?
    } else {
        None
    };
    let state = active()?;
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancel = cancelled.clone();
    *state.page.lock().unwrap() = Page::Download(progress, cancel.clone());
    let handle = thread::spawn(move || {
        while !stopped.load(Ordering::Relaxed) {
            if state.stop.load(Ordering::Relaxed) || state.quit.load(Ordering::Relaxed) {
                cancel.store(true, Ordering::Relaxed);
            }
            // The caller stops us only after its workers have drained.
            thread::sleep(Duration::from_millis(20));
        }
        drop(own);
    });
    Some((stop, cancelled, handle))
}

pub fn demo() -> Result<()> {
    ensure!(
        interactive(false),
        "--ui-demo needs an interactive terminal; use --ui-preview for plain text"
    );
    let session = Session::begin()?.context("interactive terminal required")?;
    *session.state.page.lock().unwrap() = Page::Preview(sample());
    while !session.state.quit.load(Ordering::Relaxed) && !session.state.stop.load(Ordering::Relaxed)
    {
        thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        session.state.error.lock().unwrap().is_none(),
        "preview display failed"
    );
    Ok(())
}

fn sample() -> Arc<Progress> {
    let mib = 1024 * 1024;
    let p = Progress::new(
        60 * mib,
        120,
        4,
        vec![("Game data", 60 * mib)],
        Header { from: "0.1.35".into(), release: "0.1.36".into(), ..Header::default() },
    );
    p.files_done.store(60, Ordering::Relaxed);
    p.verified_bytes.store(30 * mib, Ordering::Relaxed);
    p.done_bytes.store(36 * mib, Ordering::Relaxed);
    for (i, name) in [
        "surf_horizon.bsp",
        "coast_materials.pk3",
        "csprogs.dat",
        "menu.dat",
    ]
    .iter()
    .enumerate()
    {
        p.worker_start(i, name, 2 * mib);
        p.worker_set_cur(i, (i as u64 + 1) * mib / 3);
    }
    p
}
fn render_sample(width: u16, height: u16) -> Buffer {
    let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
    term.draw(|f| {
        draw_download(
            f,
            &sample(),
            &Rate {
                bps: 6.2 * 1048576.0,
                previous: 0,
            },
            0,
            true,
            &Info::default(),
        )
    })
    .unwrap();
    term.backend().buffer().clone()
}
fn text(buffer: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            out.push_str(buffer[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}
pub fn preview() -> String {
    text(&render_sample(80, 30))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_title_names_the_installed_and_target_release() {
        let up = Header { from: "0.1.35".into(), release: "0.1.36".into(), ..Header::default() };
        assert_eq!(download_title(&up, 80), "Updating World of Surf 0.1.35 \u{2192} 0.1.36");
        assert_eq!(download_title(&up, 20), "Downloading World of Surf");
        let fresh = Header { release: "0.1.36".into(), ..Header::default() };
        assert_eq!(download_title(&fresh, 80), "Downloading World of Surf 0.1.36");
        assert_eq!(download_title(&Header::default(), 80), "Downloading World of Surf");
    }
    fn save_snapshot(name: &str, buffer: &Buffer) {
        if let Some(root) = std::env::var_os("FTESURF_UI_SNAPSHOT_ROOT") {
            let cells: Vec<_> = buffer
                .content
                .iter()
                .map(|c| {
                    let rgb = |color| match color {
                        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
                        Color::Black => "#000000".into(),
                        _ => "#000000".into(),
                    };
                    serde_json::json!({"text":c.symbol(),"fg":rgb(c.fg),"bg":rgb(c.bg)})
                })
                .collect();
            std::fs::write(std::path::Path::new(&root).join(name), serde_json::to_vec(&serde_json::json!({"width":buffer.area.width,"height":buffer.area.height,"cells":cells})).unwrap()).unwrap();
        }
    }
    #[test]
    fn slim_download_has_four_workers_and_no_category_panels() {
        let b = render_sample(80, 30);
        let s = text(&b);
        for want in [
            "WORLD OF SURF",
            "Downloaded",
            "50% verified",
            "60/120 files verified",
            "surf_horizon.bsp",
            "coast_materials.pk3",
            "csprogs.dat",
            "04  menu.dat",
            "PREVIEW ONLY",
        ] {
            assert!(s.contains(want), "missing {want}\n{s}");
        }
        for absent in [
            "LIVE TRANSFERS",
            "CONTENT /",
            "MIRROR",
            "RELEASE",
            "╭",
            "╰",
            "~",
        ] {
            assert!(!s.contains(absent));
        }
        assert!(b.content.iter().all(|c| c.bg == BLACK));
        save_snapshot("slim-80x30.json", &b);
    }
    #[test]
    fn full_logo_survives_normal_resizes_and_is_centered() {
        for (w, h) in [(100, 32), (80, 24), (60, 24), (40, 20), (34, 18)] {
            let b = render_sample(w, h);
            let s = text(&b);
            assert!(s.contains(LOGO[0]), "premature compact at{w}x{h}\n{s}");
            assert!(s.contains("WORLD OF SURF"));
            let logo_y = 2 + u16::from(h >= 30);
            let ink: Vec<_> = (0..w).filter(|x| b[(*x, logo_y)].symbol() != " ").collect();
            assert!(ink.first().unwrap().abs_diff(w - ink.last().unwrap() - 1) <= 1);
            save_snapshot(&format!("slim-{w}x{h}.json"), &b);
        }
        assert!(!full_logo(Rect::new(0, 0, 33, 24)));
        assert!(!full_logo(Rect::new(0, 0, 80, 17)));
    }
    #[test]
    fn all_phases_share_black_palette_and_identical_header_geometry() {
        for (w, h) in [(80, 30), (60, 24), (40, 20), (20, 8), (1, 1), (0, 0)] {
            let reference = render_sample(w, h);
            for (name, choice) in [("check", false), ("choice", true), ("install", false)] {
                let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
                t.draw(|f| {
                    if choice {
                        draw_choice(f, "Download World of Surf?", "58.1 MiB", true, 0, &Info::default())
                    } else {
                        draw_status(f, "Checking…", "", 0, &Info::default())
                    }
                })
                .unwrap();
                let b = t.backend().buffer();
                assert!(b.content.iter().all(|c| c.bg == BLACK));
                let header = (if full_logo(b.area) { 10 } else { 2 }) * w as usize;
                assert_eq!(
                    &reference.content[..header.min(reference.content.len())],
                    &b.content[..header.min(b.content.len())]
                );
                if choice && w >= 40 && h >= 20 {
                    let s = text(b);
                    assert!(s.contains("› Yes") && s.contains("  No"));
                    assert!(!s.contains('╭'));
                    save_snapshot(&format!("{name}-{w}x{h}.json"), b);
                }
            }
        }
    }
    #[test]
    fn up_down_and_enter_act_on_selected_answer() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut yes = true;
        assert_eq!(choice_key(key(KeyCode::Down), &mut yes), None);
        assert!(!yes);
        assert_eq!(choice_key(key(KeyCode::Enter), &mut yes), Some(false));
        assert_eq!(choice_key(key(KeyCode::Up), &mut yes), None);
        assert!(yes);
        assert_eq!(choice_key(key(KeyCode::Enter), &mut yes), Some(true));
        for code in [KeyCode::Esc, KeyCode::Char('n'), KeyCode::Char('Q')] {
            assert_eq!(choice_key(key(code), &mut yes), Some(false));
        }
        assert_eq!(
            decision(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(false)
        );
        for kind in [KeyEventKind::Release, KeyEventKind::Repeat] {
            assert_eq!(
                choice_key(
                    KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, kind),
                    &mut yes
                ),
                None
            );
        }
        assert!(confirm("must not block", true).unwrap());
    }
    #[test]
    fn compact_and_tiny_terminals_do_not_panic() {
        for (w, h) in [(60, 24), (40, 12), (20, 8), (1, 1), (0, 0)] {
            let b = render_sample(w, h);
            if w >= 40 {
                assert!(text(&b).contains("WORLD OF SURF"));
            }
        }
    }
    #[test]
    fn retransmits_never_manufacture_verified_completion() {
        let p = sample();
        p.done_bytes.store(p.total_bytes * 4, Ordering::Relaxed);
        let mut t = Terminal::new(TestBackend::new(80, 30)).unwrap();
        t.draw(|f| draw_download(f, &p, &Rate::default(), 1, false, &Info::default()))
            .unwrap();
        let s = text(t.backend().buffer());
        assert!(s.contains("50% verified"));
        assert!(!s.contains("100%"));
        assert!(s.contains("Downloaded 240.0 MiB"));
    }
    #[test]
    fn downloaded_full_worker_still_says_checking_not_verified() {
        let p = Progress::new(100, 1, 1, vec![], Header::default());
        p.worker_start(0, "pending.dat", 100);
        p.worker_set_cur(0, 100);
        let mut t = Terminal::new(TestBackend::new(80, 30)).unwrap();
        t.draw(|f| draw_download(f, &p, &Rate::default(), 0, false, &Info::default()))
            .unwrap();
        let s = text(t.backend().buffer());
        assert!(s.contains("Downloaded 0.0 B"));
        assert!(s.contains("checking"));
        assert!(s.contains("0% verified"));
        assert!(s.contains("0/1 files verified"));
    }
    #[test]
    fn zero_half_and_complete_are_distinct_cells() {
        let p = sample();
        let mut frames = Vec::new();
        for n in [0, 60, 120] {
            p.files_done.store(n, Ordering::Relaxed);
            p.verified_bytes
                .store(p.total_bytes * n as u64 / 120, Ordering::Relaxed);
            let mut t = Terminal::new(TestBackend::new(80, 30)).unwrap();
            t.draw(|f| draw_download(f, &p, &Rate::default(), 0, false, &Info::default()))
                .unwrap();
            let b = t.backend().buffer().clone();
            assert!(text(&b).contains(&format!("{n}/120 files verified")));
            frames.push(b);
        }
        assert_ne!(frames[0], frames[1]);
        assert_ne!(frames[1], frames[2]);
        assert!(text(&frames[2]).contains("100% verified"));
    }
    #[test]
    fn animated_logo_does_not_invent_download_work() {
        let p = sample();
        let mut previous = None;
        let mut previous_progress = None;
        for tick in 0..46 {
            let mut t = Terminal::new(TestBackend::new(80, 30)).unwrap();
            t.draw(|f| draw_download(f, &p, &Rate::default(), tick, true, &Info::default()))
                .unwrap();
            let b = t.backend().buffer();
            let art = &b.content[..880];
            if let Some(old) = &previous {
                assert_ne!(art, old);
            }
            previous = Some(art.to_vec());
            let progress = &b.content[880..];
            if let Some(old) = &previous_progress {
                assert_eq!(progress, old);
            }
            previous_progress = Some(progress.to_vec());
            assert_eq!(p.files_done.load(Ordering::Relaxed), 60);
            assert_eq!(p.verified_bytes.load(Ordering::Relaxed), 30 * 1048576);
        }
    }
    #[test]
    fn incomplete_verification_never_rounds_up_to_100() {
        let p = Progress::new(1000, 300, 4, vec![], Header::default());
        p.files_done.store(299, Ordering::Relaxed);
        p.verified_bytes.store(999, Ordering::Relaxed);
        let mut t = Terminal::new(TestBackend::new(80, 30)).unwrap();
        t.draw(|f| draw_download(f, &p, &Rate::default(), 0, false, &Info::default()))
            .unwrap();
        let s = text(t.backend().buffer());
        assert!(s.contains("299/300 files verified"));
        assert!(s.contains("99%"));
        assert!(!s.contains("100%"));
        assert_eq!(percent(300, 300), 100);
        assert_eq!(percent(u64::MAX - 1, u64::MAX), 99);
        assert_eq!(percent(u64::MAX, u64::MAX), 100);
    }
    fn info() -> Info {
        Info {
            folder: r"C:\Users\jthor\Desktop\WoS".into(),
            installed: "0.2.2".into(),
            latest: "0.2.3".into(),
        }
    }
    #[test]
    fn folder_and_versions_sit_above_the_hint_on_every_page() {
        for (w, h) in [(120, 30), (80, 24), (60, 20)] {
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            t.draw(|f| draw_status(f, "Checking for updates…", "", 0, &info()))
                .unwrap();
            let s = text(t.backend().buffer());
            let rows: Vec<&str> = s.lines().collect();
            assert!(rows[h as usize - 3].contains(r"Folder: C:\Users\jthor\Desktop\WoS"), "{w}x{h}\n{s}");
            let b = t.backend().buffer();
            let marked: String = b
                .content
                .iter()
                .filter(|c| c.modifier.contains(Modifier::UNDERLINED) && c.fg == CYAN)
                .map(|c| c.symbol())
                .collect();
            assert_eq!(marked, r"C:\Users\jthor\Desktop\WoS", "{w}x{h}");
            let versions = rows[h as usize - 2];
            assert!(versions.contains("Installed: 0.2.2"), "{w}x{h}\n{s}");
            assert!(versions.contains("Latest: 0.2.3"), "{w}x{h}\n{s}");
            if w >= 80 {
                assert!(versions.contains(&format!("Launcher: {}", env!("CARGO_PKG_VERSION"))));
            }
            // the download page keeps its rows clear of them
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            t.draw(|f| draw_download(f, &sample(), &Rate::default(), 0, false, &info()))
                .unwrap();
            let s = text(t.backend().buffer());
            assert!(s.contains("Folder: ") && s.contains("60/120 files verified"), "{w}x{h}\n{s}");
        }
        // too short for them: nothing drawn, nothing broken
        let mut t = Terminal::new(TestBackend::new(80, 19)).unwrap();
        t.draw(|f| draw_status(f, "Checking…", "", 0, &info())).unwrap();
        assert!(!text(t.backend().buffer()).contains("Folder:"));
        for (w, h) in [(20, 8), (1, 1), (0, 0)] {
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            t.draw(|f| draw_status(f, "Checking…", "", 0, &info())).unwrap();
        }
        assert!(info_lines(&Info::default(), 80).is_empty());
    }
    #[test]
    fn long_paths_keep_their_ends() {
        let p = r"C:\Users\someone with a long name\Documents\My Games\World of Surf";
        let f = fit(p, 30);
        assert_eq!(f.chars().count(), 30);
        assert!(f.starts_with(r"C:\Users"), "{f}");
        assert!(f.ends_with("World of Surf"), "{f}");
        assert!(f.contains('…'));
        assert_eq!(fit("short", 30), "short");
        assert_eq!(fit("abc", 1), "a");
        assert_eq!(fit("abc", 0), "");
    }
    #[test]
    fn wrap_rows_counts_like_the_paragraph() {
        assert_eq!(wrap_rows("", 10), 0);
        assert_eq!(wrap_rows("one two", 10), 1);
        assert_eq!(wrap_rows("one two three", 10), 2);
        assert_eq!(wrap_rows("a\n\nb", 10), 3);
        assert_eq!(wrap_rows(&"x".repeat(25), 10), 3);
        assert_eq!(wrap_rows("anything", 0), 0);
    }
    #[test]
    fn the_folder_menu_draws_every_option_and_the_path() {
        let options: Vec<String> = ["Install here", "Choose another folder…", "Cancel"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        // The order the launcher sends: privacy (the consent), then the folder's note.
        let path = r"C:\Users\jthor\Downloads";
        let detail = "Automatic updates; services see your IP.\nproto.bar / dl.proto.bar · no files uploaded.\nThis folder already holds other files; the game's files go beside them. Choose an empty folder to keep them apart.";
        for (w, h) in [(120, 30), (80, 24), (80, 20), (60, 24)] {
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            // The render loop draws the folder question without the info lines.
            t.draw(|f| draw_menu(f, "Install World of Surf here?", path, detail, &options, 1, 0, &Info::default()))
                .unwrap();
            let b = t.backend().buffer();
            let s = text(b);
            assert!(s.contains("Install World of Surf here?"), "{w}x{h}\n{s}");
            assert!(s.contains("  Install here"), "{w}x{h}\n{s}");
            assert!(s.contains("› Choose another folder…"), "{w}x{h}\n{s}");
            assert!(s.contains("  Cancel"), "{w}x{h}\n{s}");
            assert!(b.content.iter().all(|c| c.bg == BLACK));
            if w >= 80 {
                assert!(s.contains("Downloads"), "{w}x{h}\n{s}");
                // the folder is cyan and underlined, nothing else on the page is underlined
                let marked: String = b
                    .content
                    .iter()
                    .filter(|c| c.modifier.contains(Modifier::UNDERLINED))
                    .map(|c| c.symbol())
                    .collect();
                assert_eq!(marked, path, "{w}x{h}");
                assert!(b.content.iter().filter(|c| c.modifier.contains(Modifier::UNDERLINED)).all(|c| c.fg == CYAN));
                assert!(s.contains("services see your IP"), "{w}x{h}\n{s}");
                assert!(s.contains("no files uploaded"), "{w}x{h}\n{s}");
            }
            if h >= 24 {
                assert!(s.contains("Choose an empty folder"), "{w}x{h}\n{s}");
            }
            save_snapshot(&format!("menu-{w}x{h}.json"), b);
        }
    }
    #[test]
    fn nvidia_options_and_consent_fit_the_minimum_window() {
        for (w, h) in [(60, 24), (80, 24), (100, 32)] {
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            let options: Vec<_> = PLAY_OPTIONS.iter().map(|s| s.to_string()).collect();
            let info = Info { folder: "C:\\Games".into(), installed: "0.2.7".into(), ..Info::default() };
            t.draw(|f| draw_menu(f, "Play World of Surf?", "", "", &options, 0, 0, &info)).unwrap();
            let s = text(t.backend().buffer());
            for item in ["Play World of Surf?", "› Yes", "  No", "Get NVIDIA DLSS (D)"] {
                assert!(s.contains(item), "{w}x{h}: {item}\n{s}");
            }
            let detail = "358 MiB from NVIDIA and GitHub, who see your IP.\nNothing is uploaded. Saved in the dlss folder.\nOne small part is built on this PC.\nLicences: dlss/LICENSE-DLSS.txt and LICENSE-NR.txt\nFor personal use only. Close the game first.";
            let options = ["Back".to_string(), "Download".to_string()];
            t.draw(|f| draw_menu(f, "Download experimental Neural Rendering?", "", detail,
                &options, 0, 0, &Info::default())).unwrap();
            let s = text(t.backend().buffer());
            for item in detail.lines().chain(["› Back", "  Download"]) {
                assert!(s.contains(item), "{w}x{h}: {item}\n{s}");
            }
        }
    }

    #[test]
    fn optional_install_is_not_a_play_shortcut_or_implicit_yes() {
        let mut selected = 0;
        let mut key = |kind, code| menu_answer(kind, KeyEvent::new(code, KeyModifiers::NONE), &mut selected, 3);
        assert_eq!(key(MenuKind::Play, KeyCode::Char('d')), Some(Some(2)));
        assert_eq!(key(MenuKind::Play, KeyCode::Char('n')), Some(Some(1)));
        assert_eq!(key(MenuKind::Play, KeyCode::Char('Y')), Some(Some(0)));
        assert_eq!(key(MenuKind::Install, KeyCode::Char('y')), None);
        assert_eq!(key(MenuKind::Install, KeyCode::Char('2')), None);
        assert_eq!(key(MenuKind::Install, KeyCode::Enter), Some(Some(0)));
        assert_eq!(key(MenuKind::Install, KeyCode::Esc), Some(None));
    }

    #[test]
    fn menu_keys_move_pick_and_cancel() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut sel = 0;
        assert_eq!(menu_key(key(KeyCode::Up), &mut sel, 3), None);
        assert_eq!(sel, 0);
        for _ in 0..5 {
            menu_key(key(KeyCode::Down), &mut sel, 3);
        }
        assert_eq!(sel, 2);
        assert_eq!(menu_key(key(KeyCode::Enter), &mut sel, 3), Some(Some(2)));
        assert_eq!(menu_key(key(KeyCode::Char('2')), &mut sel, 3), Some(Some(1)));
        assert_eq!(menu_key(key(KeyCode::Char('4')), &mut sel, 3), None);
        assert_eq!(menu_key(key(KeyCode::Esc), &mut sel, 3), Some(None));
        assert_eq!(
            menu_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL), &mut sel, 3),
            Some(None)
        );
        let release = KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Release);
        assert_eq!(menu_key(release, &mut sel, 3), None);
        assert_eq!(menu_key(key(KeyCode::Enter), &mut sel, 0), None);
    }
    #[test]
    fn the_folder_field_edits_like_a_text_box() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut v: Vec<char> = r"C:\Games".chars().collect();
        let mut c = v.len();
        for ch in r"\WoS".chars() {
            assert_eq!(input_key(key(KeyCode::Char(ch)), &mut v, &mut c), None);
        }
        assert_eq!(v.iter().collect::<String>(), r"C:\Games\WoS");
        // AltGr (Ctrl+Alt on Windows) types path characters
        let altgr = KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::CONTROL | KeyModifiers::ALT);
        input_key(altgr, &mut v, &mut c);
        assert_eq!(v.last(), Some(&'\\'));
        input_key(key(KeyCode::Backspace), &mut v, &mut c);
        input_key(key(KeyCode::Home), &mut v, &mut c);
        input_key(key(KeyCode::Delete), &mut v, &mut c);
        input_key(key(KeyCode::Char('D')), &mut v, &mut c);
        input_key(key(KeyCode::End), &mut v, &mut c);
        input_key(key(KeyCode::Left), &mut v, &mut c);
        input_key(key(KeyCode::Right), &mut v, &mut c);
        input_key(key(KeyCode::Right), &mut v, &mut c);
        assert_eq!(c, v.len());
        assert_eq!(
            input_key(key(KeyCode::Enter), &mut v, &mut c),
            Some(Some(r"D:\Games\WoS".into()))
        );
        let ctrl = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL);
        assert_eq!(input_key(ctrl('u'), &mut v, &mut c), None);
        assert!(v.is_empty() && c == 0);
        input_key(key(KeyCode::Backspace), &mut v, &mut c);
        input_key(key(KeyCode::Delete), &mut v, &mut c);
        assert!(v.is_empty());
        input_key(ctrl('x'), &mut v, &mut c);
        assert!(v.is_empty(), "a control chord types nothing");
        paste("\"E:\\WoS\"\r\n", &mut v, &mut c);
        assert_eq!(v.iter().collect::<String>(), "\"E:\\WoS\"");
        assert_eq!(input_key(ctrl('c'), &mut v, &mut c), Some(None));
        assert_eq!(input_key(key(KeyCode::Esc), &mut v, &mut c), Some(None));
        let release = KeyEvent::new_with_kind(KeyCode::Char('z'), KeyModifiers::NONE, KeyEventKind::Release);
        assert_eq!(input_key(release, &mut v, &mut c), None);
        assert!(!v.contains(&'z'));
    }
    #[test]
    fn the_folder_field_scrolls_to_its_cursor() {
        let long: Vec<char> = format!(r"C:\{}\End", "Deep\\".repeat(30)).chars().collect();
        for (w, cursor) in [(80u16, long.len()), (40, long.len()), (40, 0), (40, 20)] {
            let mut t = Terminal::new(TestBackend::new(w, 24)).unwrap();
            t.draw(|f| draw_input(f, "Where should World of Surf go?", "Type or paste a full folder path.", &long, cursor, 0, &info()))
                .unwrap();
            let b = t.backend().buffer();
            let s = text(b);
            assert!(s.contains("Where should World of Surf go?"), "{s}");
            let inverted: Vec<_> = b.content.iter().filter(|c| c.bg == CYAN).collect();
            assert_eq!(inverted.len(), 1, "one cursor cell at {w} / {cursor}\n{s}");
            if cursor == long.len() {
                assert!(s.contains(r"\End"), "{s}");
            }
            if cursor == 0 {
                assert!(s.contains(r"› C:\Deep"), "{s}");
            }
        }
        for (w, h) in [(20, 8), (3, 20), (1, 1), (0, 0)] {
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            t.draw(|f| draw_input(f, "Where?", "", &long, 5, 0, &info())).unwrap();
        }
    }
    #[test]
    fn received_rate_is_not_verified_rate() {
        let mut r = Rate::default();
        r.sample(1000, 1.0);
        assert_eq!(r.bps, 300.0);
        r.sample(1000, 1.0);
        assert!(r.bps < 300.0);
        assert_eq!(ratio(2, 1), 1.0);
        assert_eq!(ratio(0, 0), 0.0);
    }
}
