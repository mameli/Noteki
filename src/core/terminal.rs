//! GPUI-free terminal engine: VT emulation (`alacritty_terminal`), color
//! resolution, selection, key/paste encoding and shell path quoting.

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb};

/// A 24-bit RGB colour, independent of GPUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl TermRgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xff) as u8,
            g: ((hex >> 8) & 0xff) as u8,
            b: (hex & 0xff) as u8,
        }
    }

    pub fn dimmed(self) -> Self {
        Self {
            r: ((self.r as u16 * 2) / 3) as u8,
            g: ((self.g as u16 * 2) / 3) as u8,
            b: ((self.b as u16 * 2) / 3) as u8,
        }
    }
}

/// The 16 ANSI colours plus default foreground, background, cursor and selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnsiPalette {
    pub foreground: TermRgb,
    pub background: TermRgb,
    pub cursor: TermRgb,
    pub selection: TermRgb,
    /// Standard 8 + bright 8 ANSI colours (indices 0..16).
    pub ansi: [TermRgb; 16],
}

impl AnsiPalette {
    /// Resolves an `alacritty_terminal` colour to RGB.
    pub fn resolve(&self, color: Color) -> TermRgb {
        match color {
            Color::Spec(Rgb { r, g, b }) => TermRgb::new(r, g, b),
            Color::Named(named) => self.resolve_named(named),
            Color::Indexed(idx) => self.resolve_indexed(idx),
        }
    }

    fn resolve_named(&self, named: NamedColor) -> TermRgb {
        match named {
            NamedColor::Black => self.ansi[0],
            NamedColor::Red => self.ansi[1],
            NamedColor::Green => self.ansi[2],
            NamedColor::Yellow => self.ansi[3],
            NamedColor::Blue => self.ansi[4],
            NamedColor::Magenta => self.ansi[5],
            NamedColor::Cyan => self.ansi[6],
            NamedColor::White => self.ansi[7],
            NamedColor::BrightBlack => self.ansi[8],
            NamedColor::BrightRed => self.ansi[9],
            NamedColor::BrightGreen => self.ansi[10],
            NamedColor::BrightYellow => self.ansi[11],
            NamedColor::BrightBlue => self.ansi[12],
            NamedColor::BrightMagenta => self.ansi[13],
            NamedColor::BrightCyan => self.ansi[14],
            NamedColor::BrightWhite => self.ansi[15],
            NamedColor::Foreground | NamedColor::BrightForeground => self.foreground,
            NamedColor::DimForeground => self.foreground.dimmed(),
            NamedColor::Background => self.background,
            NamedColor::Cursor => self.cursor,
            NamedColor::DimBlack => self.ansi[0].dimmed(),
            NamedColor::DimRed => self.ansi[1].dimmed(),
            NamedColor::DimGreen => self.ansi[2].dimmed(),
            NamedColor::DimYellow => self.ansi[3].dimmed(),
            NamedColor::DimBlue => self.ansi[4].dimmed(),
            NamedColor::DimMagenta => self.ansi[5].dimmed(),
            NamedColor::DimCyan => self.ansi[6].dimmed(),
            NamedColor::DimWhite => self.ansi[7].dimmed(),
        }
    }

    fn resolve_indexed(&self, idx: u8) -> TermRgb {
        match idx {
            0..=15 => self.ansi[idx as usize],
            16..=231 => {
                let i = idx - 16;
                let r = i / 36;
                let g = (i % 36) / 6;
                let b = i % 6;
                let c = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                TermRgb::new(c(r), c(g), c(b))
            }
            232..=255 => {
                let v = 8 + (idx - 232) * 10;
                TermRgb::new(v, v, v)
            }
        }
    }
}

/// Terminal grid dimensions for `alacritty_terminal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermGridSize {
    pub cols: usize,
    pub rows: usize,
}

impl TermGridSize {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols: cols.max(2),
            rows: rows.max(1),
        }
    }
}

impl Dimensions for TermGridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

/// Captures events emitted by `alacritty_terminal` (PTY responses, title changes).
#[derive(Clone, Default)]
pub struct TermEventProxy {
    inner: Arc<Mutex<TermEvents>>,
}

#[derive(Default)]
struct TermEvents {
    pty_writes: Vec<String>,
    title: Option<String>,
    exited: bool,
}

impl EventListener for TermEventProxy {
    fn send_event(&self, event: Event) {
        let Ok(mut state) = self.inner.lock() else {
            return;
        };
        match event {
            Event::PtyWrite(text) => state.pty_writes.push(text),
            Event::Title(t) => state.title = Some(t),
            Event::ResetTitle => state.title = None,
            Event::Exit => state.exited = true,
            _ => {}
        }
    }
}

impl TermEventProxy {
    fn take_pty_writes(&self) -> Vec<String> {
        let Ok(mut state) = self.inner.lock() else {
            return Vec::new();
        };
        std::mem::take(&mut state.pty_writes)
    }

    pub fn title(&self) -> Option<String> {
        self.inner.lock().ok().and_then(|s| s.title.clone())
    }
}

/// One rendered cell in a terminal snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderedCell {
    pub ch: char,
    pub fg: TermRgb,
    pub bg: TermRgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    pub selected: bool,
    pub wide_spacer: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorKind {
    Block,
    HollowBlock,
    Beam,
    Underline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorSnapshot {
    pub col: usize,
    pub row: usize,
    pub kind: CursorKind,
}

/// Immutable snapshot of the visible terminal viewport, ready to paint.
#[derive(Debug, Clone)]
pub struct TerminalSnapshot {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<RenderedCell>,
    pub cursor: Option<CursorSnapshot>,
    pub display_offset: usize,
    pub history_size: usize,
    pub title: Option<String>,
}

impl TerminalSnapshot {
    pub fn row(&self, r: usize) -> &[RenderedCell] {
        let start = r * self.cols;
        let end = (start + self.cols).min(self.cells.len());
        &self.cells[start..end]
    }
}

/// Selection granularity matching mouse clicks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectKind {
    Simple,
    Word,
    Line,
}

/// Owns the `alacritty_terminal::Term` and its VT byte processor.
pub struct TerminalEngine {
    term: Term<TermEventProxy>,
    processor: Processor,
    proxy: TermEventProxy,
    cols: usize,
    rows: usize,
}

impl TerminalEngine {
    pub fn new(cols: usize, rows: usize) -> Self {
        let size = TermGridSize::new(cols, rows);
        let config = TermConfig {
            scrolling_history: 10_000,
            ..TermConfig::default()
        };
        let proxy = TermEventProxy::default();
        let term = Term::new(config, &size, proxy.clone());
        Self {
            term,
            processor: Processor::new(),
            proxy,
            cols: size.cols,
            rows: size.rows,
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// Feeds raw PTY output bytes into the VT parser and returns any replies
    /// the emulator needs written back to the PTY (e.g. cursor position queries).
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        self.processor.advance(&mut self.term, bytes);
        self.proxy.take_pty_writes()
    }

    pub fn resize(&mut self, cols: usize, rows: usize) -> bool {
        let size = TermGridSize::new(cols, rows);
        if size.cols == self.cols && size.rows == self.rows {
            return false;
        }
        self.cols = size.cols;
        self.rows = size.rows;
        self.term.resize(size);
        true
    }

    pub fn scroll_display(&mut self, delta_lines: i32) {
        if delta_lines != 0 {
            self.term.scroll_display(Scroll::Delta(delta_lines));
        }
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    pub fn start_selection(&mut self, col: usize, row: usize, kind: SelectKind) {
        let point = self.viewport_to_point(col, row);
        let ty = match kind {
            SelectKind::Simple => SelectionType::Simple,
            SelectKind::Word => SelectionType::Semantic,
            SelectKind::Line => SelectionType::Lines,
        };
        self.term.selection = Some(Selection::new(ty, point, Side::Left));
    }

    pub fn update_selection(&mut self, col: usize, row: usize) {
        let point = self.viewport_to_point(col, row);
        if let Some(sel) = self.term.selection.as_mut() {
            sel.update(point, Side::Right);
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn has_selection(&self) -> bool {
        self.term
            .selection_to_string()
            .is_some_and(|s| !s.is_empty())
    }

    pub fn selection_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|s| !s.is_empty())
    }

    fn viewport_to_point(&self, col: usize, row: usize) -> Point {
        let display_offset = self.term.grid().display_offset() as i32;
        let line = Line(row.min(self.rows.saturating_sub(1)) as i32 - display_offset);
        let column = Column(col.min(self.cols.saturating_sub(1)));
        Point::new(line, column)
    }

    /// Produces a flat snapshot of the visible cells for rendering.
    pub fn snapshot(&self, palette: &AnsiPalette, focused: bool) -> TerminalSnapshot {
        let content = self.term.renderable_content();
        let display_offset = content.display_offset;
        let selection = content.selection;
        let total = self.cols * self.rows;
        let default_cell = RenderedCell {
            ch: ' ',
            fg: palette.foreground,
            bg: palette.background,
            bold: false,
            italic: false,
            underline: false,
            strikeout: false,
            selected: false,
            wide_spacer: false,
        };
        let mut cells = vec![default_cell; total];

        for indexed in content.display_iter {
            let row_i32 = indexed.point.line.0 + display_offset as i32;
            if row_i32 < 0 || row_i32 as usize >= self.rows {
                continue;
            }
            let row = row_i32 as usize;
            let col = indexed.point.column.0;
            if col >= self.cols {
                continue;
            }
            let cell = indexed.cell;
            let flags = cell.flags;

            let mut fg = palette.resolve(cell.fg);
            let mut bg = palette.resolve(cell.bg);

            if flags.contains(Flags::DIM) {
                fg = fg.dimmed();
            }
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            let selected = selection.is_some_and(|range| range.contains(indexed.point));
            if selected {
                bg = palette.selection;
            }
            let ch = if flags.contains(Flags::HIDDEN) {
                ' '
            } else {
                cell.c
            };

            cells[row * self.cols + col] = RenderedCell {
                ch,
                fg,
                bg,
                bold: flags.contains(Flags::BOLD),
                italic: flags.contains(Flags::ITALIC),
                underline: flags.intersects(
                    Flags::UNDERLINE
                        | Flags::DOUBLE_UNDERLINE
                        | Flags::UNDERCURL
                        | Flags::DOTTED_UNDERLINE
                        | Flags::DASHED_UNDERLINE,
                ),
                strikeout: flags.contains(Flags::STRIKEOUT),
                selected,
                wide_spacer: flags.contains(Flags::WIDE_CHAR_SPACER),
            };
        }

        let cursor_point = content.cursor.point;
        let cursor_row = cursor_point.line.0 + display_offset as i32;
        let cursor = if content.cursor.shape != CursorShape::Hidden
            && cursor_row >= 0
            && (cursor_row as usize) < self.rows
            && cursor_point.column.0 < self.cols
        {
            let kind = if !focused {
                CursorKind::HollowBlock
            } else {
                match content.cursor.shape {
                    CursorShape::Block => CursorKind::Block,
                    CursorShape::Beam => CursorKind::Beam,
                    CursorShape::Underline => CursorKind::Underline,
                    CursorShape::HollowBlock => CursorKind::HollowBlock,
                    CursorShape::Hidden => CursorKind::HollowBlock,
                }
            };
            Some(CursorSnapshot {
                col: cursor_point.column.0,
                row: cursor_row as usize,
                kind,
            })
        } else {
            None
        };

        TerminalSnapshot {
            cols: self.cols,
            rows: self.rows,
            cells,
            cursor,
            display_offset,
            history_size: self.term.grid().history_size(),
            title: self.proxy.title(),
        }
    }
}

/// Modifier state for terminal key encoding.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyMods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub cmd: bool,
}

impl KeyMods {
    fn xterm_param(self) -> u8 {
        let mut p = 1u8;
        if self.shift {
            p += 1;
        }
        if self.alt {
            p += 2;
        }
        if self.ctrl {
            p += 4;
        }
        p
    }
}

/// Encodes a keystroke into the VT byte sequence to write to the PTY.
///
/// Returns `None` when the key should not be sent (for instance, `⌘` shortcuts
/// that belong to the host application, or printable text handled via IME).
pub fn encode_key(
    key: &str,
    key_char: Option<&str>,
    mods: KeyMods,
    mode: TermMode,
) -> Option<Vec<u8>> {
    // Never swallow Command/Super shortcuts on macOS (⌘C, ⌘V, ⌘O, ⌘W, ⇧⌘P…).
    if mods.cmd {
        return None;
    }

    let app_cursor = mode.contains(TermMode::APP_CURSOR);

    // Special named keys first.
    match key {
        "enter" => {
            // Shift+Enter or Alt+Enter sends ESC+CR, which inserts a newline in
            // Claude Code, Codex and readline without submitting the prompt.
            if mods.shift || mods.alt {
                return Some(b"\x1b\r".to_vec());
            }
            return Some(b"\r".to_vec());
        }
        "backspace" => {
            if mods.alt {
                return Some(b"\x1b\x7f".to_vec());
            }
            if mods.ctrl {
                return Some(vec![0x08]);
            }
            return Some(vec![0x7f]);
        }
        "tab" => {
            if mods.shift {
                return Some(b"\x1b[Z".to_vec());
            }
            return Some(b"\t".to_vec());
        }
        "escape" => return Some(vec![0x1b]),
        "up" => return Some(encode_cursor_key('A', mods, app_cursor)),
        "down" => return Some(encode_cursor_key('B', mods, app_cursor)),
        "right" => return Some(encode_cursor_key('C', mods, app_cursor)),
        "left" => return Some(encode_cursor_key('D', mods, app_cursor)),
        "home" => return Some(encode_cursor_key('H', mods, app_cursor)),
        "end" => return Some(encode_cursor_key('F', mods, app_cursor)),
        "insert" => return Some(encode_tilde_key(2, mods)),
        "delete" => return Some(encode_tilde_key(3, mods)),
        "pageup" => return Some(encode_tilde_key(5, mods)),
        "pagedown" => return Some(encode_tilde_key(6, mods)),
        "f1" => return Some(encode_ss3_or_csi('P', mods)),
        "f2" => return Some(encode_ss3_or_csi('Q', mods)),
        "f3" => return Some(encode_ss3_or_csi('R', mods)),
        "f4" => return Some(encode_ss3_or_csi('S', mods)),
        "f5" => return Some(encode_tilde_key(15, mods)),
        "f6" => return Some(encode_tilde_key(17, mods)),
        "f7" => return Some(encode_tilde_key(18, mods)),
        "f8" => return Some(encode_tilde_key(19, mods)),
        "f9" => return Some(encode_tilde_key(20, mods)),
        "f10" => return Some(encode_tilde_key(21, mods)),
        "f11" => return Some(encode_tilde_key(23, mods)),
        "f12" => return Some(encode_tilde_key(24, mods)),
        "space" if mods.ctrl => return Some(vec![0x00]),
        _ => {}
    }

    // Control combinations (Ctrl+A..Ctrl+Z and standard control punctuation).
    if mods.ctrl {
        if let Some(byte) = ctrl_byte(key) {
            let mut out = Vec::with_capacity(2);
            if mods.alt {
                out.push(0x1b);
            }
            out.push(byte);
            return Some(out);
        }
    }

    // Alt+<char> (Meta): send ESC + ASCII letter for readline shortcuts even
    // when macOS maps Option+letter to a non-ASCII symbol (e.g. Option+f -> ƒ),
    // while letting EU/Italian Option-typed ASCII punctuation (`@`, `#`, `[`,
    // `]`, `{`, `}`, `~`, `|`, `\`) and symbols pass through to text input.
    if mods.alt && key.len() == 1 {
        if let Some(ch) = key_char {
            if ch == key {
                return Some(format!("\x1b{key}").into_bytes());
            }
            if ch.is_ascii() {
                return None;
            }
            if key.as_bytes()[0].is_ascii_alphabetic() {
                return Some(format!("\x1b{key}").into_bytes());
            }
            return None;
        }
        return Some(format!("\x1b{key}").into_bytes());
    }

    None
}

fn ctrl_byte(key: &str) -> Option<u8> {
    if key.len() == 1 {
        let b = key.as_bytes()[0];
        return match b {
            b'a'..=b'z' => Some(b - b'a' + 1),
            b'A'..=b'Z' => Some(b - b'A' + 1),
            b'@' | b'2' => Some(0x00),
            b'[' | b'3' => Some(0x1b),
            b'\\' | b'4' => Some(0x1c),
            b']' | b'5' => Some(0x1d),
            b'^' | b'6' => Some(0x1e),
            b'_' | b'-' | b'/' | b'7' => Some(0x1f),
            b'?' | b'8' => Some(0x7f),
            _ => None,
        };
    }
    None
}

fn encode_cursor_key(code: char, mods: KeyMods, app_cursor: bool) -> Vec<u8> {
    let p = mods.xterm_param();
    if p > 1 {
        format!("\x1b[1;{p}{code}").into_bytes()
    } else if app_cursor {
        format!("\x1bO{code}").into_bytes()
    } else {
        format!("\x1b[{code}").into_bytes()
    }
}

fn encode_ss3_or_csi(code: char, mods: KeyMods) -> Vec<u8> {
    let p = mods.xterm_param();
    if p > 1 {
        format!("\x1b[1;{p}{code}").into_bytes()
    } else {
        format!("\x1bO{code}").into_bytes()
    }
}

fn encode_tilde_key(num: u8, mods: KeyMods) -> Vec<u8> {
    let p = mods.xterm_param();
    if p > 1 {
        format!("\x1b[{num};{p}~").into_bytes()
    } else {
        format!("\x1b[{num}~").into_bytes()
    }
}

/// Encodes pasted text for the PTY, respecting bracketed paste mode.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if !bracketed {
        return normalized.into_bytes();
    }
    // Strip any embedded paste-end sequence so untrusted clipboard text cannot
    // break out of bracketed paste.
    let safe = normalized.replace("\x1b[201~", "");
    let mut out = Vec::with_capacity(safe.len() + 12);
    out.extend_from_slice(b"\x1b[200~");
    out.extend_from_slice(safe.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

/// Encodes an SGR mouse event (`\x1b[<btn;col;rowM` or `m`).
pub fn encode_sgr_mouse(button: u8, col: usize, row: usize, pressed: bool) -> Vec<u8> {
    let suffix = if pressed { 'M' } else { 'm' };
    format!("\x1b[<{};{};{}{suffix}", button, col + 1, row + 1).into_bytes()
}

/// Quotes a path for pasting into a POSIX shell (with a trailing space), only
/// wrapping in single quotes when needed.
pub fn shell_quote_path(path: &str) -> String {
    let needs_quotes = path.is_empty()
        || path.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '\'' | '"'
                        | '\\'
                        | '$'
                        | '`'
                        | '!'
                        | '&'
                        | ';'
                        | '|'
                        | '('
                        | ')'
                        | '<'
                        | '>'
                        | '*'
                        | '?'
                        | '['
                        | ']'
                        | '#'
                        | '~'
                )
        });
    if !needs_quotes {
        format!("{path} ")
    } else {
        let escaped = path.replace('\'', "'\\''");
        format!("'{escaped}' ")
    }
}

/// Returns the user's shell program and arguments (login shell so PATH includes
/// Homebrew, mise, nvm, cargo, claude, codex, etc. even when launched from Finder).
pub fn default_shell() -> (String, Vec<String>) {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "/bin/zsh".to_string()
            } else {
                "/bin/sh".to_string()
            }
        });
    let args = if cfg!(target_os = "macos") || shell.ends_with("zsh") || shell.ends_with("bash") {
        vec!["-l".to_string()]
    } else {
        Vec::new()
    };
    (shell, args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_palette() -> AnsiPalette {
        AnsiPalette {
            foreground: TermRgb::from_hex(0xbfbdb6),
            background: TermRgb::from_hex(0x0b0e14),
            cursor: TermRgb::from_hex(0xe6b450),
            selection: TermRgb::from_hex(0x1b3a5b),
            ansi: [
                TermRgb::from_hex(0x11151c),
                TermRgb::from_hex(0xf07178),
                TermRgb::from_hex(0xaad94c),
                TermRgb::from_hex(0xffb454),
                TermRgb::from_hex(0x59c2ff),
                TermRgb::from_hex(0xd2a6ff),
                TermRgb::from_hex(0x95e6cb),
                TermRgb::from_hex(0xc7c7c7),
                TermRgb::from_hex(0x686868),
                TermRgb::from_hex(0xf28779),
                TermRgb::from_hex(0xc2d94c),
                TermRgb::from_hex(0xffd580),
                TermRgb::from_hex(0x73d0ff),
                TermRgb::from_hex(0xdfbfff),
                TermRgb::from_hex(0x95e6cb),
                TermRgb::from_hex(0xffffff),
            ],
        }
    }

    #[test]
    fn feeds_text_and_colors_into_snapshot() {
        let mut engine = TerminalEngine::new(20, 5);
        engine.feed(b"\x1b[32mhello\x1b[0m world");
        let snap = engine.snapshot(&test_palette(), true);
        let line: String = snap.row(0).iter().take(11).map(|c| c.ch).collect();
        assert_eq!(line, "hello world");
        assert_eq!(snap.row(0)[0].fg, test_palette().ansi[2]);
        assert_eq!(snap.row(0)[6].fg, test_palette().foreground);
        assert_eq!(snap.cursor.map(|c| (c.col, c.row)), Some((11, 0)));
    }

    #[test]
    fn responds_to_dsr_cursor_position_query() {
        let mut engine = TerminalEngine::new(40, 10);
        engine.feed(b"abc");
        let writes = engine.feed(b"\x1b[6n");
        assert_eq!(writes, vec!["\x1b[1;4R".to_string()]);
    }

    #[test]
    fn selection_extracts_text() {
        let mut engine = TerminalEngine::new(20, 4);
        engine.feed(b"hello world");
        engine.start_selection(0, 0, SelectKind::Simple);
        engine.update_selection(4, 0);
        assert_eq!(engine.selection_text().as_deref(), Some("hello"));
        engine.clear_selection();
        assert_eq!(engine.selection_text(), None);
    }

    #[test]
    fn encodes_control_and_navigation_keys() {
        let none = KeyMods::default();
        let ctrl = KeyMods {
            ctrl: true,
            ..Default::default()
        };
        let shift = KeyMods {
            shift: true,
            ..Default::default()
        };
        let cmd = KeyMods {
            cmd: true,
            ..Default::default()
        };

        assert_eq!(encode_key("c", None, ctrl, TermMode::NONE), Some(vec![0x03]));
        assert_eq!(encode_key("d", None, ctrl, TermMode::NONE), Some(vec![0x04]));
        assert_eq!(encode_key("/", None, ctrl, TermMode::NONE), Some(vec![0x1f]));
        let alt = KeyMods {
            alt: true,
            ..Default::default()
        };
        assert_eq!(
            encode_key("f", Some("ƒ"), alt, TermMode::NONE),
            Some(b"\x1bf".to_vec())
        );
        assert_eq!(encode_key("è", Some("["), alt, TermMode::NONE), None);
        assert_eq!(encode_key("+", Some("]"), alt, TermMode::NONE), None);
        assert_eq!(
            encode_key("enter", None, none, TermMode::NONE),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            encode_key("enter", None, shift, TermMode::NONE),
            Some(b"\x1b\r".to_vec())
        );
        assert_eq!(
            encode_key("up", None, none, TermMode::NONE),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            encode_key("up", None, none, TermMode::APP_CURSOR),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            encode_key("tab", None, shift, TermMode::NONE),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(encode_key("c", None, cmd, TermMode::NONE), None);
    }

    #[test]
    fn encodes_bracketed_paste_safely() {
        assert_eq!(encode_paste("a\nb\r\nc", false), b"a\rb\rc".to_vec());
        assert_eq!(
            encode_paste("hi\x1b[201~evil", true),
            b"\x1b[200~hievil\x1b[201~".to_vec()
        );
    }

    #[test]
    fn quotes_shell_paths_only_when_needed() {
        assert_eq!(shell_quote_path("Notes/daily.md"), "Notes/daily.md ");
        assert_eq!(
            shell_quote_path("Meetings/My Meeting (1).md"),
            "'Meetings/My Meeting (1).md' "
        );
        assert_eq!(shell_quote_path("a'b.md"), "'a'\\''b.md' ");
    }
}
