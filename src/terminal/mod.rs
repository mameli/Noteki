//! Embedded GPUI terminal backed by `alacritty_terminal` and `portable-pty`.
//!
//! Spawns the user's login shell lazily in the Vault root, coalesces PTY output
//! frames at ~120 Hz, and renders directly in GPUI's scene graph.

use std::cell::Cell;
use std::io::{Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alacritty_terminal::term::TermMode;
use gpui_kit::{
    actions, div, prelude::*, px, size, App, Bounds, ClipboardItem, Context, CursorStyle,
    EntityInputHandler, FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent, Pixels,
    Point, ScrollEvent, Task, TestSupportExt as _, UTF16Selection, Window,
};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

use crate::core::terminal::{
    default_shell, encode_key, encode_paste, encode_sgr_mouse, AnsiPalette, KeyMods, SelectKind,
    TerminalEngine, TerminalSnapshot,
};

mod element;

use element::TerminalElement;

actions!(terminal, [TerminalCopy, TerminalPaste, TerminalClear]);

/// Default monospace font for the embedded terminal when `Settings.code_font` is empty.
const DEFAULT_MONO_FONT: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else {
    "DejaVu Sans Mono"
};

/// Registers terminal-scoped keybindings (`"Terminal"` context).
pub fn bind_keys(cx: &mut App) {
    let ctx = Some("Terminal");
    cx.bind_keys([
        crate::keys::binding_os("cmd-c", "ctrl-shift-c", TerminalCopy, ctx),
        crate::keys::binding_os("cmd-v", "ctrl-shift-v", TerminalPaste, ctx),
        crate::keys::binding_os("cmd-k", "ctrl-shift-k", TerminalClear, ctx),
    ]);
}

/// Shared layout geometry updated by [`TerminalElement`] during paint so mouse
/// events map accurately to `(col, row)` grid coordinates.
#[derive(Clone, Default)]
pub(super) struct GridMetrics {
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    pub cell_width: Rc<Cell<Pixels>>,
    pub line_height: Rc<Cell<Pixels>>,
}

impl GridMetrics {
    pub(super) fn point_to_cell(&self, pos: Point<Pixels>) -> (usize, usize) {
        let b = self.bounds.get();
        let cw = f32::from(self.cell_width.get()).max(1.0);
        let lh = f32::from(self.line_height.get()).max(1.0);
        let col = ((f32::from(pos.x - b.origin.x)) / cw).max(0.0) as usize;
        let row = ((f32::from(pos.y - b.origin.y)) / lh).max(0.0) as usize;
        (col, row)
    }
}

struct PtyHandle {
    master: Box<dyn MasterPty + Send>,
    writer_tx: std::sync::mpsc::Sender<Vec<u8>>,
    child: Box<dyn Child + Send + Sync>,
}

impl Drop for PtyHandle {
    fn drop(&mut self) {
        let _ = self.child.kill();
        // Reap the child process so closed/restarted terminals leave no zombies.
        let _ = self.child.wait();
    }
}

pub struct TerminalView {
    pub(super) engine: Arc<Mutex<TerminalEngine>>,
    pty: Option<PtyHandle>,
    cwd: PathBuf,
    spawn_pty: bool,
    exited: Arc<AtomicBool>,
    error: Option<String>,
    pub(super) palette: AnsiPalette,
    pub(super) font_family: String,
    pub(super) font_size: f32,
    pub(super) focus_handle: FocusHandle,
    pub(super) metrics: GridMetrics,
    pub(super) selecting: bool,
    pub(super) sgr_mouse_down: Option<u8>,
    pub(super) marked: Option<String>,
    scroll_accum_px: f32,
    _reader_task: Option<Task<()>>,
}

impl TerminalView {
    pub fn new(
        cwd: PathBuf,
        palette: AnsiPalette,
        font_family: String,
        font_size: f32,
        spawn_pty: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            engine: Arc::new(Mutex::new(TerminalEngine::new(80, 24))),
            pty: None,
            cwd,
            spawn_pty,
            exited: Arc::new(AtomicBool::new(false)),
            error: None,
            palette,
            font_family,
            font_size,
            focus_handle: cx.focus_handle(),
            metrics: GridMetrics::default(),
            selecting: false,
            sgr_mouse_down: None,
            marked: None,
            scroll_accum_px: 0.0,
            _reader_task: None,
        };
        if spawn_pty {
            view.spawn_shell(cx);
        }
        view
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn is_exited(&self) -> bool {
        self.exited.load(Ordering::Relaxed)
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn set_palette(&mut self, palette: AnsiPalette, cx: &mut Context<Self>) {
        if self.palette != palette {
            self.palette = palette;
            cx.notify();
        }
    }

    pub fn set_font(&mut self, font_family: String, font_size: f32, cx: &mut Context<Self>) {
        if self.font_family != font_family || (self.font_size - font_size).abs() > 0.01 {
            self.font_family = font_family;
            self.font_size = font_size;
            cx.notify();
        }
    }

    pub fn restart(&mut self, cwd: Option<PathBuf>, cx: &mut Context<Self>) {
        if let Some(dir) = cwd {
            self.cwd = dir;
        }
        // Drop old PTY cleanly before spawning the new one.
        self.pty = None;
        self._reader_task = None;
        let (cols, rows) = self
            .engine
            .lock()
            .map(|e| (e.cols(), e.rows()))
            .unwrap_or((80, 24));
        self.engine = Arc::new(Mutex::new(TerminalEngine::new(cols, rows)));
        self.exited.store(false, Ordering::Relaxed);
        self.error = None;
        if self.spawn_pty {
            self.spawn_shell(cx);
        }
        cx.notify();
    }

    /// Writes raw bytes to the running PTY and scrolls back to the live prompt.
    pub fn write_bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if let Ok(mut engine) = self.engine.lock() {
            engine.scroll_to_bottom();
        }
        if let Some(pty) = &self.pty {
            let _ = pty.writer_tx.send(bytes.to_vec());
        }
    }

    /// Pastes text into the terminal, respecting bracketed paste mode.
    pub fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        let bracketed = self
            .engine
            .lock()
            .map(|e| e.mode().contains(TermMode::BRACKETED_PASTE))
            .unwrap_or(false);
        let encoded = encode_paste(text, bracketed);
        self.write_bytes(&encoded);
        cx.notify();
    }

    pub(super) fn resize_grid(&mut self, cols: usize, rows: usize) {
        let changed = self
            .engine
            .lock()
            .map(|mut e| e.resize(cols, rows))
            .unwrap_or(false);
        if changed {
            if let Some(pty) = &self.pty {
                let _ = pty.master.resize(PtySize {
                    rows: rows as u16,
                    cols: cols as u16,
                    pixel_width: 0,
                    pixel_height: 0,
                });
            }
        }
    }

    pub(super) fn snapshot(&self, focused: bool) -> TerminalSnapshot {
        self.engine
            .lock()
            .map(|e| e.snapshot(&self.palette, focused))
            .unwrap_or_else(|_| {
                TerminalEngine::new(80, 24).snapshot(&self.palette, focused)
            })
    }

    pub(super) fn resolved_font_family(&self) -> String {
        if self.font_family.trim().is_empty() {
            DEFAULT_MONO_FONT.to_string()
        } else {
            self.font_family.clone()
        }
    }

    fn spawn_shell(&mut self, cx: &mut Context<Self>) {
        let (cols, rows) = self
            .engine
            .lock()
            .map(|e| (e.cols(), e.rows()))
            .unwrap_or((80, 24));

        let pty_system = native_pty_system();
        let pair = match pty_system.openpty(PtySize {
            rows: rows as u16,
            cols: cols as u16,
            pixel_width: 0,
            pixel_height: 0,
        }) {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(format!("Could not open terminal: {e}"));
                return;
            }
        };

        let (shell, args) = default_shell();
        let mut cmd = CommandBuilder::new(&shell);
        for arg in args {
            cmd.arg(arg);
        }
        if self.cwd.is_dir() {
            cmd.cwd(&self.cwd);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        if std::env::var_os("LANG").is_none() {
            cmd.env("LANG", "en_US.UTF-8");
        }

        let mut child = match pair.slave.spawn_command(cmd) {
            Ok(c) => c,
            Err(e) => {
                self.error = Some(format!("Could not start {shell}: {e}"));
                return;
            }
        };

        let reader = match pair.master.try_clone_reader() {
            Ok(r) => r,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                self.error = Some(format!("Could not read terminal: {e}"));
                return;
            }
        };
        let mut writer = match pair.master.take_writer() {
            Ok(w) => w,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                self.error = Some(format!("Could not write to terminal: {e}"));
                return;
            }
        };

        let (writer_tx, writer_rx) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new()
            .name("noteki-pty-writer".into())
            .spawn(move || {
                while let Ok(bytes) = writer_rx.recv() {
                    if writer.write_all(&bytes).is_err() || writer.flush().is_err() {
                        break;
                    }
                }
            })
            .ok();

        self.pty = Some(PtyHandle {
            master: pair.master,
            writer_tx: writer_tx.clone(),
            child,
        });

        let (tx, rx) = async_channel::bounded::<()>(1);
        let engine = self.engine.clone();
        let exited = self.exited.clone();

        std::thread::Builder::new()
            .name("noteki-pty-reader".into())
            .spawn(move || {
                let mut reader = reader;
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let replies = match engine.lock() {
                                Ok(mut eng) => eng.feed(&buf[..n]),
                                Err(_) => break,
                            };
                            for r in replies {
                                let _ = writer_tx.send(r.into_bytes());
                            }
                            let _ = tx.try_send(());
                        }
                        Err(_) => break,
                    }
                }
                exited.store(true, Ordering::Relaxed);
                let _ = tx.try_send(());
            })
            .ok();

        let task = cx.spawn(async move |weak, cx| {
            while rx.recv().await.is_ok() {
                // Coalesce high-throughput bursts (e.g. streaming agent output)
                // to ~120 Hz so the UI never stalls.
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
                while rx.try_recv().is_ok() {}
                if weak.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        self._reader_task = Some(task);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let mods = KeyMods {
            ctrl: ks.modifiers.control,
            alt: ks.modifiers.alt,
            shift: ks.modifiers.shift,
            cmd: ks.modifiers.platform,
        };
        let mode = self
            .engine
            .lock()
            .map(|e| e.mode())
            .unwrap_or(TermMode::NONE);
        if let Some(bytes) = encode_key(
            ks.key.as_str(),
            ks.key_char.as_deref(),
            mods,
            mode,
        ) {
            if let Ok(mut e) = self.engine.lock() {
                e.clear_selection();
            }
            self.write_bytes(&bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        let (col, row) = self.metrics.point_to_cell(event.position);
        let mode = self
            .engine
            .lock()
            .map(|e| e.mode())
            .unwrap_or(TermMode::NONE);

        if mode.intersects(TermMode::MOUSE_MODE)
            && mode.contains(TermMode::SGR_MOUSE)
            && !event.modifiers.shift
        {
            let btn = match event.button {
                MouseButton::Left => 0,
                MouseButton::Middle => 1,
                MouseButton::Right => 2,
                _ => return,
            };
            self.sgr_mouse_down = Some(btn);
            self.write_bytes(&encode_sgr_mouse(btn, col, row, true));
            return;
        }

        if event.button != MouseButton::Left {
            return;
        }
        let kind = match event.click_count {
            2 => SelectKind::Word,
            3 => SelectKind::Line,
            _ => SelectKind::Simple,
        };
        if let Ok(mut eng) = self.engine.lock() {
            eng.start_selection(col, row, kind);
        }
        self.selecting = true;
        cx.notify();
    }

    pub(super) fn update_drag_selection(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        let (col, row) = self.metrics.point_to_cell(pos);
        if let Ok(mut eng) = self.engine.lock() {
            eng.update_selection(col, row);
        }
        cx.notify();
    }

    pub(super) fn end_drag_selection(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if self.selecting {
            let (col, row) = self.metrics.point_to_cell(pos);
            if let Ok(mut eng) = self.engine.lock() {
                eng.update_selection(col, row);
            }
            self.selecting = false;
            cx.notify();
            return;
        }
        if let Some(btn) = self.sgr_mouse_down.take() {
            let mode = self
                .engine
                .lock()
                .map(|e| e.mode())
                .unwrap_or(TermMode::NONE);
            if mode.contains(TermMode::SGR_MOUSE) && mode.intersects(TermMode::MOUSE_MODE) {
                let (col, row) = self.metrics.point_to_cell(pos);
                self.write_bytes(&encode_sgr_mouse(btn, col, row, false));
            }
        }
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lh = self.metrics.line_height.get().max(px(12.));
        let delta_px = f32::from(event.delta.pixel_delta(lh).y);
        self.scroll_accum_px += delta_px;
        let line_px = f32::from(lh);
        let lines = (self.scroll_accum_px / line_px) as i32;
        if lines == 0 {
            return;
        }
        self.scroll_accum_px -= lines as f32 * line_px;

        let mode = self
            .engine
            .lock()
            .map(|e| e.mode())
            .unwrap_or(TermMode::NONE);
        if mode.intersects(TermMode::MOUSE_MODE) && mode.contains(TermMode::SGR_MOUSE) {
            let (col, row) = self.metrics.point_to_cell(event.position);
            let btn = if lines > 0 { 64 } else { 65 };
            for _ in 0..lines.unsigned_abs().min(5) {
                self.write_bytes(&encode_sgr_mouse(btn, col, row, true));
            }
        } else if let Ok(mut eng) = self.engine.lock() {
            eng.scroll_display(lines);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_copy(&mut self, _: &TerminalCopy, _: &mut Window, cx: &mut Context<Self>) {
        if let Ok(eng) = self.engine.lock() {
            if let Some(text) = eng.selection_text() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        }
    }

    fn on_paste(&mut self, _: &TerminalPaste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = cx.read_from_clipboard() {
            if let Some(text) = item.text() {
                self.paste_text(&text, cx);
            }
        }
    }

    fn on_clear(&mut self, _: &TerminalClear, _: &mut Window, cx: &mut Context<Self>) {
        // Send Ctrl+L so the running shell/TUI redraws its prompt cleanly.
        self.write_bytes(&[0x0c]);
        cx.notify();
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        None
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked.take().is_some() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if text.is_empty() {
            cx.notify();
            return;
        }
        if let Ok(mut eng) = self.engine.lock() {
            eng.clear_selection();
        }
        self.write_bytes(text.as_bytes());
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let cw = self.metrics.cell_width.get().max(px(8.));
        let lh = self.metrics.line_height.get().max(px(14.));
        let (col, row) = self
            .engine
            .lock()
            .ok()
            .and_then(|e| e.snapshot(&self.palette, true).cursor)
            .map(|c| (c.col, c.row))
            .unwrap_or((0, 0));
        let origin = gpui_kit::point(
            bounds.origin.x + cw * col as f32,
            bounds.origin.y + lh * row as f32,
        );
        Some(Bounds::new(origin, size(cw, lh)))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = rgb_to_hsla(self.palette.background);
        let fg = rgb_to_hsla(self.palette.foreground);
        if let Some(msg) = &self.error {
            return div()
                .id("terminal-view")
                .test_support()
                .size_full()
                .bg(bg)
                .text_color(fg)
                .p_2()
                .text_sm()
                .child(msg.clone());
        }
        div()
            .id("terminal-view")
            .test_support()
            .key_context("Terminal")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(bg)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_clear))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_scroll(cx.listener(Self::on_scroll_wheel))
            .p_2()
            .child(TerminalElement::new(cx.entity()))
    }
}

pub(super) fn rgb_to_hsla(c: crate::core::terminal::TermRgb) -> gpui_kit::Hsla {
    let hex = ((c.r as u32) << 16) | ((c.g as u32) << 8) | (c.b as u32);
    gpui_kit::rgb(hex).into()
}
