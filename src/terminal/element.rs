//! GPUI `Element` that measures the terminal grid, resizes the PTY to fit its
//! bounds, and paints cell backgrounds, text runs and cursor directly in GPUI.

use gpui_kit::{
    fill, point, px, size, App, Bounds, ContentMask, DispatchPhase, Element, ElementId,
    ElementInputHandler, Entity, Font, FontStyle, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, MouseMoveEvent, MouseUpEvent, Pixels, SharedString,
    StrikethroughStyle, Style, TextAlign, TextRun, UnderlineStyle, Window,
};

use crate::core::terminal::{CursorKind, TermRgb};

use super::{rgb_to_hsla, TerminalView};

const LINE_HEIGHT_RATIO: f32 = 1.35;

pub(super) struct TerminalElement {
    view: Entity<TerminalView>,
}

impl TerminalElement {
    pub(super) fn new(view: Entity<TerminalView>) -> Self {
        Self { view }
    }
}

pub(super) struct TerminalPrepaint {
    cell_width: Pixels,
    line_height: Pixels,
    font_size: Pixels,
    font_family: SharedString,
}

impl IntoElement for TerminalElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = TerminalPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = gpui_kit::relative(1.).into();
        style.size.height = gpui_kit::relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let (font_family, font_size) = {
            let v = self.view.read(cx);
            (
                SharedString::from(v.resolved_font_family()),
                px(v.font_size.clamp(10.0, 28.0)),
            )
        };

        let sample_font = Font {
            family: font_family.clone(),
            ..Default::default()
        };
        let run = TextRun {
            len: 1,
            font: sample_font,
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window
            .text_system()
            .shape_line(SharedString::from("M"), font_size, &[run], None);
        let cell_width = shaped.width.max(px(6.));
        let line_height = px((f32::from(font_size) * LINE_HEIGHT_RATIO).round().max(12.));

        let avail_w = f32::from(bounds.size.width);
        let avail_h = f32::from(bounds.size.height);
        if avail_w > 16.0 && avail_h > 16.0 {
            let cols = ((avail_w / f32::from(cell_width)).floor() as usize).max(2);
            let rows = ((avail_h / f32::from(line_height)).floor() as usize).max(1);
            self.view.update(cx, |view, _| {
                view.metrics.bounds.set(bounds);
                view.metrics.cell_width.set(cell_width);
                view.metrics.line_height.set(line_height);
                view.resize_grid(cols, rows);
            });
        }

        TerminalPrepaint {
            cell_width,
            line_height,
            font_size,
            font_family,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (focus_handle, palette, snap) = {
            let v = self.view.read(cx);
            let focused = v.focus_handle.is_focused(window);
            (v.focus_handle.clone(), v.palette, v.snapshot(focused))
        };

        // Register IME / dead-key / accented character input handler.
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        // Track mouse drag & release across the window for text selection.
        let view_for_move = self.view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && view_for_move.read(cx).selecting {
                view_for_move.update(cx, |v, cx| v.update_drag_selection(event.position, cx));
            }
        });
        let view_for_up = self.view.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            let active = {
                let v = view_for_up.read(cx);
                v.selecting || v.sgr_mouse_down.is_some()
            };
            if phase == DispatchPhase::Bubble && active {
                view_for_up.update(cx, |v, cx| v.end_drag_selection(event.position, cx));
            }
        });

        let cw = prepaint.cell_width;
        let lh = prepaint.line_height;
        let default_bg = palette.background;
        let origin = bounds.origin;

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            // 1. Paint non-default cell backgrounds (merged horizontally per row).
            for r in 0..snap.rows {
                let row = snap.row(r);
                let y = origin.y + lh * r as f32;
                let mut c = 0;
                while c < row.len() {
                    let bg = row[c].bg;
                    let start = c;
                    c += 1;
                    while c < row.len() && row[c].bg == bg {
                        c += 1;
                    }
                    if bg != default_bg {
                        let x = origin.x + cw * start as f32;
                        let w = cw * (c - start) as f32;
                        window.paint_quad(fill(
                            Bounds::new(point(x, y), size(w, lh)),
                            rgb_to_hsla(bg),
                        ));
                    }
                }
            }

            // 2. Paint text rows (coalesced into styled TextRuns per row).
            let mut text_buf = String::with_capacity(snap.cols * 2);
            let mut runs: Vec<TextRun> = Vec::with_capacity(16);

            for r in 0..snap.rows {
                let row = snap.row(r);
                // Trim trailing blank default-styled spaces to avoid shaping empty lines.
                let last_non_empty = row
                    .iter()
                    .rposition(|cell| {
                        cell.ch != ' ' && cell.ch != '\0' || cell.underline || cell.strikeout
                    })
                    .map(|i| i + 1)
                    .unwrap_or(0);
                if last_non_empty == 0 {
                    continue;
                }

                text_buf.clear();
                runs.clear();

                #[derive(PartialEq, Eq, Clone, Copy)]
                struct RunStyle {
                    fg: TermRgb,
                    bold: bool,
                    italic: bool,
                    underline: bool,
                    strikeout: bool,
                }

                let mut current_style: Option<RunStyle> = None;
                let mut current_len = 0usize;

                let flush_run = |runs: &mut Vec<TextRun>,
                                 style: RunStyle,
                                 len: usize,
                                 family: &SharedString| {
                    if len == 0 {
                        return;
                    }
                    let fg = rgb_to_hsla(style.fg);
                    let font = Font {
                        family: family.clone(),
                        weight: if style.bold {
                            FontWeight::BOLD
                        } else {
                            FontWeight::NORMAL
                        },
                        style: if style.italic {
                            FontStyle::Italic
                        } else {
                            FontStyle::Normal
                        },
                        ..Default::default()
                    };
                    runs.push(TextRun {
                        len,
                        font,
                        color: fg,
                        background_color: None,
                        underline: style.underline.then_some(UnderlineStyle {
                            thickness: px(1.),
                            color: Some(fg),
                            wavy: false,
                        }),
                        strikethrough: style.strikeout.then_some(StrikethroughStyle {
                            thickness: px(1.),
                            color: Some(fg),
                        }),
                    });
                };

                let y = origin.y + lh * r as f32;
                let mut seg_start = 0usize;
                let mut c = 0usize;
                while c < last_non_empty {
                    let cell = &row[c];
                    if cell.wide_spacer {
                        c += 1;
                        continue;
                    }
                    let is_wide = row.get(c + 1).is_some_and(|n| n.wide_spacer);
                    let ch = if cell.ch == '\0' { ' ' } else { cell.ch };
                    let st = RunStyle {
                        fg: cell.fg,
                        bold: cell.bold,
                        italic: cell.italic,
                        underline: cell.underline,
                        strikeout: cell.strikeout,
                    };
                    if is_wide {
                        if let Some(prev) = current_style.take() {
                            flush_run(&mut runs, prev, current_len, &prepaint.font_family);
                            current_len = 0;
                        }
                        if !text_buf.is_empty() && !runs.is_empty() {
                            let shaped = window.text_system().shape_line(
                                SharedString::from(std::mem::take(&mut text_buf)),
                                prepaint.font_size,
                                &runs,
                                Some(cw),
                            );
                            runs.clear();
                            let x = origin.x + cw * seg_start as f32;
                            let _ = shaped.paint(point(x, y), lh, TextAlign::Left, None, window, cx);
                        }
                        let mut wide_runs = Vec::with_capacity(1);
                        flush_run(&mut wide_runs, st, ch.len_utf8(), &prepaint.font_family);
                        let shaped = window.text_system().shape_line(
                            SharedString::from(ch.to_string()),
                            prepaint.font_size,
                            &wide_runs,
                            None,
                        );
                        let x = origin.x + cw * c as f32;
                        let _ = shaped.paint(point(x, y), lh, TextAlign::Left, None, window, cx);
                        c += 2;
                        seg_start = c;
                        continue;
                    }
                    if current_style != Some(st) {
                        if let Some(prev) = current_style {
                            flush_run(&mut runs, prev, current_len, &prepaint.font_family);
                        }
                        current_style = Some(st);
                        current_len = 0;
                    }
                    text_buf.push(ch);
                    current_len += ch.len_utf8();
                    c += 1;
                }
                if let Some(prev) = current_style {
                    flush_run(&mut runs, prev, current_len, &prepaint.font_family);
                }

                if !text_buf.is_empty() && !runs.is_empty() {
                    let shaped = window.text_system().shape_line(
                        SharedString::from(text_buf.clone()),
                        prepaint.font_size,
                        &runs,
                        Some(cw),
                    );
                    let x = origin.x + cw * seg_start as f32;
                    let _ = shaped.paint(point(x, y), lh, TextAlign::Left, None, window, cx);
                }
            }

            // 3. Paint cursor.
            if let Some(cur) = snap.cursor {
                let x = origin.x + cw * cur.col as f32;
                let y = origin.y + lh * cur.row as f32;
                let cur_color = rgb_to_hsla(palette.cursor);
                if let Some(preedit) = self.view.read(cx).marked.clone() {
                    if !preedit.is_empty() {
                        let fg = rgb_to_hsla(palette.foreground);
                        let bg = rgb_to_hsla(palette.background);
                        let run = TextRun {
                            len: preedit.len(),
                            font: Font {
                                family: prepaint.font_family.clone(),
                                ..Default::default()
                            },
                            color: fg,
                            background_color: Some(bg),
                            underline: Some(UnderlineStyle {
                                thickness: px(1.),
                                color: Some(fg),
                                wavy: false,
                            }),
                            strikethrough: None,
                        };
                        let shaped = window.text_system().shape_line(
                            SharedString::from(preedit),
                            prepaint.font_size,
                            &[run],
                            None,
                        );
                        let _ = shaped.paint(point(x, y), lh, TextAlign::Left, None, window, cx);
                    }
                }
                match cur.kind {
                    CursorKind::Block => {
                        let mut semi = cur_color;
                        semi.a = 0.65;
                        window.paint_quad(fill(Bounds::new(point(x, y), size(cw, lh)), semi));
                    }
                    CursorKind::HollowBlock => {
                        let mut clear = cur_color;
                        clear.a = 0.0;
                        window.paint_quad(
                            fill(Bounds::new(point(x, y), size(cw, lh)), clear)
                                .border_widths(px(1.))
                                .border_color(cur_color),
                        );
                    }
                    CursorKind::Beam => {
                        window.paint_quad(fill(
                            Bounds::new(point(x, y), size(px(2.), lh)),
                            cur_color,
                        ));
                    }
                    CursorKind::Underline => {
                        window.paint_quad(fill(
                            Bounds::new(point(x, y + lh - px(2.)), size(cw, px(2.))),
                            cur_color,
                        ));
                    }
                }
            }
        });
    }
}
