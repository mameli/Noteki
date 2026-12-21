//! Which Live preview styles fall on which line, and which lines are
//! Headings: what the editor needs to shape each line on its own.

use std::ops::Range;
use std::rc::Rc;

use crate::core::diagram::Diagram;
use crate::core::editor::properties::{fold_lists, property_lines, PropertyLine};
use crate::core::editor::table::{tables, RowKind, TableRow};
use crate::core::frontmatter::{parse_frontmatter, FrontmatterReading};
use crate::core::markdown::{
    callout_marks, image_embed, is_setext_candidate, lines, list_item, parse_atx_heading,
    quote_prefix, BlockKind, Line, ListKind, MdSpan, MdSpanKind,
};
use crate::core::math::Formula;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineStyle {
    /// The level of the ATX Heading on this line (`#` to `######`), drawn larger.
    pub heading: Option<u8>,
    /// Ranges of the line, relative to its start (so a line keeps an equal
    /// style when an edit above moves it), and the span kinds covering each,
    /// in the order the scanner gave them: a later kind is drawn over an earlier.
    pub segments: Vec<(Range<usize>, Vec<MdSpanKind>)>,
    /// Ranges of the line (relative to its start, sorted, disjoint) that Live
    /// preview hides: the scanner's syntax marks.
    pub hidden: Vec<Range<usize>>,
    /// What the editor paints around the line's text, never changing its height.
    pub decoration: Option<Decoration>,
    /// The line's formulas drawn in its text, each in place of its source
    /// (`$…$`, relative to the line's start, also hidden).
    pub formulas: Vec<(Range<usize>, Rc<Formula>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decoration {
    /// A thematic break, drawn as a rule while its marks are hidden.
    Rule,
    /// A quote's bars on the left, one per level, the text indented after them.
    Quote { depth: u8 },
    /// A list item's bullet, number or checkbox, drawn before its text while
    /// its marks are hidden; the text indented by its level.
    List { level: u8, kind: ListKind },
    /// A line of a fenced code block's box: its opening fence (with the
    /// language it names, shown as a label), its code, its closing fence.
    Code(CodePart),
    /// A line holding only an image Embed: drawn as the image, its source
    /// hidden while the cursor is off the line.
    Image(Image),
    /// A table's row, drawn as its cells in their columns (ADR 0008).
    Table(TableRow),
    /// A line of the Frontmatter drawn as the Properties table.
    Property(PropertyLine),
    /// A callout's line: a quote drawn as a box in its type's colour.
    Callout {
        depth: u8,
        color: CalloutColor,
        header: bool,
    },
    /// The first line of a `$$` block, drawn as its formula; the block's
    /// other lines are `Folded`.
    Formula(Rc<Formula>),
    /// The opening fence of a `mermaid` block, drawn as its diagram.
    Diagram(Rc<Diagram>),
    /// A line of a block drawn as one figure on its first line: not drawn.
    Folded,
}

/// The colours of Obsidian's callout types, as the theme draws them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutColor {
    Blue,
    Green,
    Orange,
    Red,
    Purple,
    Gray,
}

impl CalloutColor {
    /// Obsidian's types and aliases; any other type is a note's (blue).
    pub fn of(ty: &str) -> Self {
        match ty.to_lowercase().as_str() {
            "tip" | "hint" | "important" | "success" | "check" | "done" => Self::Green,
            "question" | "help" | "faq" | "warning" | "caution" | "attention" => Self::Orange,
            "failure" | "fail" | "missing" | "danger" | "error" | "bug" => Self::Red,
            "example" => Self::Purple,
            "quote" | "cite" => Self::Gray,
            _ => Self::Blue,
        }
    }
}

/// An image of the Vault, as the editor draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub path: Rc<std::path::Path>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodePart {
    Open { language: Rc<str> },
    Body,
    Close,
}

/// The colours of a code block's code, offsets in the code.
pub type CodeColours = Rc<[(Range<usize>, MdSpanKind)]>;

/// Colours a code block's code for its language.
pub type Highlight<'a> = dyn FnMut(&str, &str) -> CodeColours + 'a;

/// Finds the image an Embed's target names, in the Vault.
pub type ResolveImage<'a> = dyn FnMut(&str) -> Option<Image> + 'a;

/// What the editor knows that the text does not tell: code colours, images.
pub struct Context<'a> {
    pub highlight: &'a mut Highlight<'a>,
    pub image: &'a mut ResolveImage<'a>,
}

/// The blocks Live preview styles one by one: runs of lines that end at a
/// blank line of text (not one in code, the Frontmatter, `$$` or a Comment,
/// which run on). Only one thing a line's style depends on crosses a blank
/// line: whether the last line with text before is a list item or indented
/// (then indented text is a continuation, not code). So a block is styled as
/// if alone in the Note, at its start only if it is its first, else after a
/// blank line and, when it comes under one, a list item.
fn blocks(lines: &[Line]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut comment = false;
    for (i, line) in lines.iter().enumerate() {
        if line.kind != BlockKind::Text {
            continue;
        }
        if comment_marks_outside_code(line.text).len() % 2 == 1 {
            comment = !comment;
        }
        if !comment && line.text.trim().is_empty() {
            out.push(start..i + 1);
            start = i + 1;
        }
    }
    if start < lines.len() {
        out.push(start..lines.len());
    }
    out
}

/// Line styles kept block by block (`blocks`): at a keystroke only the block
/// typed in is styled again, not the Note. What it is kept by is the text, so
/// it is cleared when what else a style depends on changes (`clear`: the
/// Vault's links and images).
/// What comes before a block, as far as its styles go (`blocks`).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Before {
    Nothing,
    Text,
    ListOrIndented,
}

#[derive(Default)]
pub struct BlockStyles {
    kept: std::collections::HashMap<(Before, String), Rc<[Rc<LineStyle>]>>,
}

impl BlockStyles {
    pub fn clear(&mut self) {
        self.kept.clear();
    }

    /// The styles of `text`'s lines, as [`style_lines`] gives them, its spans
    /// from `spans` (the Markdown scanner, on a block's text).
    pub fn style(
        &mut self,
        text: &str,
        spans: &mut dyn FnMut(&str) -> Vec<MdSpan>,
        cx: Context,
    ) -> Vec<Rc<LineStyle>> {
        let lines = lines(text);
        let mut kept = std::collections::HashMap::new();
        let mut out = Vec::with_capacity(lines.len());
        let mut before = Before::Nothing;
        for block in blocks(&lines) {
            let (first, last) = (&lines[block.start], &lines[block.end - 1]);
            let source = &text[first.start..last.start + last.text.len()];
            let key = (before, source.to_string());
            let styles = match self.kept.remove(&key).or_else(|| kept.get(&key).cloned()) {
                Some(styles) => styles,
                None => {
                    // As it comes in the Note: at its start, or after a blank
                    // line, under a list item when it is under one or under
                    // indented text. Those lines are styled and left out.
                    let (alone, extra) = match key.0 {
                        Before::Nothing => (source.to_string(), 0),
                        Before::Text => (format!("\n{source}"), 1),
                        Before::ListOrIndented => (format!("- x\n\n{source}"), 2),
                    };
                    let block_spans = spans(&alone);
                    let mut styled = style_lines(
                        &alone,
                        &block_spans,
                        Context {
                            highlight: &mut *cx.highlight,
                            image: &mut *cx.image,
                        },
                    );
                    styled.drain(..extra);
                    styled.into_iter().map(Rc::new).collect()
                }
            };
            if let Some((offset, l)) = lines[block.clone()]
                .iter()
                .enumerate()
                .rev()
                .find(|(_, l)| !l.text.trim().is_empty())
            {
                let is_code = styles
                    .get(offset)
                    .is_some_and(|s| matches!(s.decoration, Some(Decoration::Code(_))));
                before = if !is_code
                    && (list_item(l.text).is_some() || l.text.starts_with([' ', '\t']))
                {
                    Before::ListOrIndented
                } else {
                    Before::Text
                };
            } else if before == Before::Nothing {
                before = Before::Text;
            }
            out.extend(styles.iter().cloned());
            kept.insert(key, styles);
        }
        self.kept = kept;
        out
    }
}

/// One [`LineStyle`] per logical line of `text` (as `lines` splits it).
/// A span across lines is cut at each line's end. Fenced code is coloured by
/// `highlight`, which the editor caches per block.
pub fn style_lines(text: &str, spans: &[MdSpan], cx: Context) -> Vec<LineStyle> {
    let lines = lines(text);
    let mut clipped: Vec<Vec<(Range<usize>, MdSpanKind)>> = vec![Vec::new(); lines.len()];
    let mut parts: Vec<Option<CodePart>> = vec![None; lines.len()];
    let code_spans = code_blocks(&lines, text, &mut parts, cx.highlight);
    let indented = indented_code(&lines);
    let mut rows: Vec<Option<TableRow>> = vec![None; lines.len()];
    for (i, row) in tables(&lines) {
        rows[i] = Some(row);
    }
    comment_lines(&lines, &mut clipped);
    let mut props: Vec<Option<PropertyLine>> = vec![None; lines.len()];
    for (i, p) in fold_lists(&lines, property_lines(text, &lines)) {
        props[i] = Some(p);
    }
    let callouts = callouts(&lines);
    let setext = setext_headings(&lines);
    for span in spans.iter().chain(&code_spans) {
        let first = lines
            .partition_point(|l| l.start <= span.range.start)
            .saturating_sub(1);
        for (i, line) in lines.iter().enumerate().skip(first) {
            if line.start >= span.range.end {
                break;
            }
            push_clipped(&mut clipped[i], line, span);
        }
    }
    // YAML Noteki cannot read: a mark on the line where reading stopped.
    if let Some(FrontmatterReading::Unreadable { unreadable }) = parse_frontmatter(text) {
        if let Some(line) = lines.get(unreadable.saturating_sub(1)) {
            let start = line.text.len() - line.text.trim_start().len();
            let end = line.text.trim_end().len();
            if start < end {
                clipped[unreadable - 1].push((start..end, MdSpanKind::FrontmatterError));
            }
        }
    }
    for (i, part) in indented.into_iter().enumerate() {
        if let Some(part) = part {
            // Code: no Markdown inside, the code font.
            clipped[i] = vec![(0..lines[i].text.len(), MdSpanKind::CodeBlock)];
            parts[i] = Some(part);
        }
    }
    for (i, level) in setext.iter().enumerate() {
        if let Some(level) = level {
            // Drawn as a Heading; its underline as written, not as marks
            // (`====` is no highlight).
            clipped[i].push((0..lines[i].text.len(), MdSpanKind::Heading(*level)));
            clipped[i + 1].clear();
        }
    }
    lines
        .iter()
        .zip(clipped)
        .zip(parts)
        .zip(rows)
        .enumerate()
        .map(|(i, (((line, spans), part), row))| {
            let mut style = style_of(line, spans);
            if let Some(level) = setext[i] {
                style.heading = Some(level);
            }
            if let Some(callout) = callouts[i].clone() {
                style.decoration = Some(callout);
            }
            if let Some(PropertyLine::Folded) = props[i] {
                return LineStyle {
                    decoration: Some(Decoration::Folded),
                    hidden: vec![0..line.text.len()],
                    ..LineStyle::default()
                };
            }
            if let Some(p) = props[i].clone() {
                // Only the keys and values show, in their columns; the Tags as chips.
                let len = line.text.len();
                style.hidden = match &p {
                    PropertyLine::Top | PropertyLine::Bottom | PropertyLine::Folded => {
                        vec![0..len]
                    }
                    PropertyLine::List { key, .. } => outside(std::slice::from_ref(key), len, &[]),
                    PropertyLine::Row {
                        key, value, marks, ..
                    } => outside(&[key.clone(), value.clone()], len, marks),
                    PropertyLine::Item { value, .. } => {
                        outside(std::slice::from_ref(value), len, &[])
                    }
                };
                let chips: Vec<Range<usize>> = match &p {
                    PropertyLine::Row { tags, .. } => tags.clone(),
                    PropertyLine::Item { value, tag: true } => vec![value.clone()],
                    _ => Vec::new(),
                };
                style
                    .segments
                    .extend(chips.into_iter().map(|r| (r, vec![MdSpanKind::TagChip])));
                style.segments.sort_by_key(|(r, _)| r.start);
                style.decoration = Some(Decoration::Property(p));
            }
            if let Some(part) = part {
                style.decoration = Some(Decoration::Code(part));
            } else if let Some(row) = row {
                // Only the cells' text shows: the pipes and the spaces around go.
                style.hidden = if row.kind == RowKind::Delimiter {
                    style.segments.clear();
                    vec![0..line.text.len()]
                } else {
                    outside(&row.cells, line.text.len(), &style.hidden)
                };
                style.decoration = Some(Decoration::Table(row));
            } else if line.kind == BlockKind::Text {
                // The cursor is off every line here: an image hides its source.
                if let Some(image) = image_embed(line.text).and_then(&mut *cx.image) {
                    style.decoration = Some(Decoration::Image(image));
                    style.hidden = vec![0..line.text.len()];
                    style.segments.clear();
                }
            }
            style
        })
        .collect()
}

/// A Comment across lines: from a line with an unpaired `%%` to the next.
/// The lines between are Comments; the `%%` that open and close are hidden.
/// Byte offsets of `%%` outside inline backtick code spans on `line`.
fn comment_marks_outside_code(line: &str) -> Vec<usize> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut tick_len = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let len = i - start;
            if tick_len == 0 {
                tick_len = len;
            } else if tick_len == len {
                tick_len = 0;
            }
            continue;
        }
        if tick_len == 0 && i + 1 < bytes.len() && bytes[i] == b'%' && bytes[i + 1] == b'%' {
            out.push(i);
            i += 2;
            continue;
        }
        i += 1;
    }
    out
}

fn comment_lines(lines: &[Line], clipped: &mut [Vec<(Range<usize>, MdSpanKind)>]) {
    let mut open = false;
    for (i, line) in lines.iter().enumerate() {
        if line.kind != BlockKind::Text {
            continue;
        }
        let marks = comment_marks_outside_code(line.text);
        let len = line.text.len();
        let spans = &mut clipped[i];
        match (open, marks.len() % 2 == 1) {
            (false, true) => {
                let p = *marks.last().unwrap_or(&0);
                spans.push((p..p + 2, MdSpanKind::SyntaxMarker));
                spans.push((p + 2..len, MdSpanKind::Comment));
                open = true;
            }
            (true, false) => spans.push((0..len, MdSpanKind::Comment)),
            (true, true) => {
                let q = marks[0];
                spans.push((0..q, MdSpanKind::Comment));
                spans.push((q..q + 2, MdSpanKind::SyntaxMarker));
                open = false;
            }
            (false, false) => {}
        }
        spans.retain(|(r, _)| r.start < r.end);
    }
}

/// The callouts: a quote whose first line starts with `[!type]`, and the
/// quote lines under it.
fn callouts(lines: &[Line]) -> Vec<Option<Decoration>> {
    let mut out = vec![None; lines.len()];
    let mut color = None;
    for (i, line) in lines.iter().enumerate() {
        let quote = (line.kind == BlockKind::Text)
            .then(|| quote_prefix(line.text))
            .flatten();
        let Some((depth, prefix)) = quote else {
            color = None;
            continue;
        };
        let header = callout_marks(&line.text[prefix..])
            .map(|(ty, _)| CalloutColor::of(&line.text[prefix + ty.start..prefix + ty.end]));
        if header.is_some() {
            color = header;
        }
        if let Some(color) = color {
            out[i] = Some(Decoration::Callout {
                depth,
                color,
                header: header.is_some(),
            });
        }
    }
    out
}

/// The indented code blocks: lines indented four spaces (or a tab) after a
/// blank line, not a list item nor under one. Drawn as a code box.
fn indented_code(lines: &[Line]) -> Vec<Option<CodePart>> {
    let mut out = vec![None; lines.len()];
    let indented = |l: &Line| {
        l.kind == BlockKind::Text
            && (l.text.starts_with("    ") || l.text.starts_with('\t'))
            && !l.text.trim().is_empty()
            && list_item(l.text).is_none()
    };
    let mut i = 0;
    while i < lines.len() {
        let after_blank = i == 0 || lines[i - 1].text.trim().is_empty();
        // Under a list item (its continuation), indented text is no code.
        // A preceding indented code block does not count as a list item.
        let under_list = lines[..i]
            .iter()
            .enumerate()
            .rev()
            .find(|(_, l)| !l.text.trim().is_empty())
            .is_some_and(|(j, l)| {
                out[j].is_none() && (list_item(l.text).is_some() || l.text.starts_with([' ', '\t']))
            });
        if indented(&lines[i]) && after_blank && !under_list {
            let start = i;
            while i < lines.len() && indented(&lines[i]) {
                i += 1;
            }
            out[start] = Some(CodePart::Open {
                language: "".into(),
            });
            for part in out.iter_mut().take(i).skip(start + 1) {
                *part = Some(CodePart::Body);
            }
            if i - start > 1 {
                out[i - 1] = Some(CodePart::Close);
            }
        } else {
            i += 1;
        }
    }
    out
}

/// The setext Headings: a paragraph line underlined with `===` (level 1) or
/// `---` (level 2). The underline stays as written (SPEC).
fn setext_headings(lines: &[Line]) -> Vec<Option<u8>> {
    let mut out = vec![None; lines.len()];
    for (i, pair) in lines.windows(2).enumerate() {
        let (text, under) = (&pair[0], &pair[1]);
        if text.kind != BlockKind::Text || under.kind != BlockKind::Text {
            continue;
        }
        let u = under.text.trim();
        let level = if u.len() >= 2 && u.bytes().all(|b| b == b'=') {
            1
        } else if u.len() >= 2 && u.bytes().all(|b| b == b'-') {
            2
        } else {
            continue;
        };
        if is_setext_candidate(text.text.trim_start()) {
            out[i] = Some(level);
        }
    }
    out
}

/// What of a line `len` long is outside `cells`, merged with what `hidden`
/// already hides inside them.
fn outside(cells: &[Range<usize>], len: usize, hidden: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    for c in cells {
        if at < c.start {
            out.push(at..c.start);
        }
        at = c.end;
    }
    if at < len {
        out.push(at..len);
    }
    out.extend(hidden.iter().cloned());
    out.sort_unstable_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(out.len());
    for r in out {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

/// Finds the fenced code blocks: marks each line's part of its box in `parts`,
/// and gives the spans of their colours, in the whole text.
fn code_blocks(
    lines: &[Line],
    text: &str,
    parts: &mut [Option<CodePart>],
    highlight: &mut Highlight,
) -> Vec<MdSpan> {
    let mut spans = Vec::new();
    let mut open: Option<(usize, Rc<str>)> = None;
    let mut finish = |from: usize, language: &str, to: usize, spans: &mut Vec<MdSpan>| {
        // The code between the fences, highlighted as one piece.
        if from + 1 < to {
            let start = lines[from + 1].start;
            let end = lines[to - 1].start + lines[to - 1].text.len();
            for (r, kind) in highlight(language, &text[start..end]).iter() {
                spans.push(MdSpan {
                    range: start + r.start..start + r.end,
                    kind: *kind,
                });
            }
        }
    };
    for (i, line) in lines.iter().enumerate() {
        match (line.kind, &open) {
            (BlockKind::FenceDelimiter, None) => {
                let info = line.text.trim_start().trim_start_matches(['`', '~']).trim();
                let language: Rc<str> = info.split_whitespace().next().unwrap_or("").into();
                parts[i] = Some(CodePart::Open {
                    language: language.clone(),
                });
                open = Some((i, language));
            }
            (BlockKind::FenceDelimiter, Some((from, language))) => {
                parts[i] = Some(CodePart::Close);
                finish(*from, language, i, &mut spans);
                open = None;
            }
            (BlockKind::Code, Some(_)) => parts[i] = Some(CodePart::Body),
            _ => {}
        }
    }
    if let Some((from, language)) = open {
        finish(from, &language, lines.len(), &mut spans);
    }
    spans
}

/// The style of one line from its own spans (offsets in the whole text), as
/// [`style_lines`] gives it: to restyle only the cursor's line when it moves.
pub fn style_line(line: &Line, spans: &[MdSpan]) -> LineStyle {
    let mut clipped = Vec::new();
    for span in spans {
        push_clipped(&mut clipped, line, span);
    }
    style_of(line, clipped)
}

fn push_clipped(out: &mut Vec<(Range<usize>, MdSpanKind)>, line: &Line, span: &MdSpan) {
    let r = line.range();
    let (a, b) = (span.range.start.max(r.start), span.range.end.min(r.end));
    if a < b {
        out.push((a - r.start..b - r.start, span.kind));
    }
}

fn style_of(line: &Line, spans: Vec<(Range<usize>, MdSpanKind)>) -> LineStyle {
    let heading = (line.kind == BlockKind::Text)
        .then(|| parse_atx_heading(line.text.trim_start()).map(|(level, _)| level))
        .flatten();
    let mut hidden: Vec<Range<usize>> = spans
        .iter()
        .filter(|(_, k)| *k == MdSpanKind::SyntaxMarker)
        .map(|(r, _)| r.clone())
        .collect();
    hidden.sort_unstable_by_key(|r| r.start);
    // Marks may touch or nest (an escape inside a link's label): merge them.
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(hidden.len());
    for r in hidden {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    let decoration = match line.kind {
        // A rule shows as a rule only while its marks are hidden.
        BlockKind::Rule if merged.first() == Some(&(0..line.text.len())) => Some(Decoration::Rule),
        BlockKind::Text => match (quote_prefix(line.text), list_item(line.text)) {
            (Some((depth, _)), _) => Some(Decoration::Quote { depth }),
            (None, Some(item)) if merged.first() == Some(&(0..item.text_start)) => {
                Some(Decoration::List {
                    level: item.level,
                    kind: item.kind,
                })
            }
            _ => None,
        },
        _ => None,
    };
    LineStyle {
        heading,
        segments: segments(spans),
        hidden: merged,
        decoration,
        formulas: Vec::new(),
    }
}

/// Cuts overlapping ranges into pieces that each carry every kind over them.
fn segments(spans: Vec<(Range<usize>, MdSpanKind)>) -> Vec<(Range<usize>, Vec<MdSpanKind>)> {
    let mut bounds: Vec<usize> = spans.iter().flat_map(|(r, _)| [r.start, r.end]).collect();
    bounds.sort_unstable();
    bounds.dedup();
    bounds
        .windows(2)
        .filter_map(|w| {
            let kinds: Vec<MdSpanKind> = spans
                .iter()
                .filter(|(r, _)| r.start <= w[0] && w[1] <= r.end)
                .map(|(_, k)| *k)
                .collect();
            (!kinds.is_empty()).then(|| (w[0]..w[1], kinds))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::markdown::compute_markdown_spans;
    use crate::core::wikilink::VaultIndex;

    fn styles(text: &str, cursor: Option<usize>) -> Vec<LineStyle> {
        style_lines(
            text,
            &compute_markdown_spans(text, cursor, None, &VaultIndex::default()),
            Context {
                highlight: &mut |language, code| {
                    crate::core::editor::code::highlight(language, code).into()
                },
                image: &mut |_| None,
            },
        )
    }

    #[test]
    fn unreadable_yaml_is_marked_on_the_line_where_reading_stopped() {
        let s = styles("---\ntitle: x\n  key: {map: 1}\n---\ntesto", None);
        let marked: Vec<_> = s
            .iter()
            .map(|l| {
                l.segments
                    .iter()
                    .filter(|(_, k)| k.contains(&MdSpanKind::FrontmatterError))
                    .map(|(r, _)| r.clone())
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(marked[2], vec![2..15], "{marked:?}");
        assert!(marked
            .iter()
            .enumerate()
            .all(|(i, m)| i == 2 || m.is_empty()));
        assert!(styles("---\ntitle: x\n---\n", None).iter().all(|l| l
            .segments
            .iter()
            .all(|(_, k)| !k.contains(&MdSpanKind::FrontmatterError))));
    }

    #[test]
    fn headings_have_their_level_even_while_empty() {
        let s = styles("# Uno\ntesto\n### Tre\n#\n#tag\n####### sette", None);
        let levels: Vec<_> = s.iter().map(|l| l.heading).collect();
        assert_eq!(levels, vec![Some(1), None, Some(3), Some(1), None, None]);
    }

    #[test]
    fn a_hash_in_code_or_frontmatter_is_no_heading() {
        let s = styles("---\n# no: x\n---\n```\n# no\n```\n# sì", None);
        let levels: Vec<_> = s.iter().map(|l| l.heading).collect();
        assert_eq!(levels, vec![None, None, None, None, None, None, Some(1)]);
    }

    #[test]
    fn overlapping_spans_are_cut_into_segments() {
        // Off the cursor's line: the `## ` is a faded marker, the rest Heading
        // text with a bold part inside.
        let text = "## Titolo **forte**";
        let s = styles(text, None);
        let seg = &s[0].segments;
        assert_eq!(seg[0], (0..3, vec![MdSpanKind::SyntaxMarker]));
        let forte = text.find("forte").unwrap(); // the first line starts at 0
        let bold = seg
            .iter()
            .find(|(r, _)| r.start == forte)
            .expect("a segment for the bold text");
        assert!(bold.1.contains(&MdSpanKind::Heading(2)));
        assert!(bold.1.contains(&MdSpanKind::Bold));
        // Segments never overlap and stay inside the line.
        for w in seg.windows(2) {
            assert!(w[0].0.end <= w[1].0.start);
        }
        assert!(seg.last().unwrap().0.end <= text.len());
    }

    #[test]
    fn a_span_across_lines_is_cut_at_each_line() {
        let text = "ab\ncd";
        let spans = vec![MdSpan {
            range: 1..5,
            kind: MdSpanKind::Comment,
        }];
        let s = style_lines(
            text,
            &spans,
            Context {
                highlight: &mut |_, _| Rc::from([]),
                image: &mut |_| None,
            },
        );
        assert_eq!(s[0].segments, vec![(1..2, vec![MdSpanKind::Comment])]);
        assert_eq!(s[1].segments, vec![(0..2, vec![MdSpanKind::Comment])]);
    }

    #[test]
    fn heading_marks_are_hidden_off_the_cursor_line() {
        let s = styles("# Uno\n  ### Tre\n#\ntesto", None);
        assert_eq!(s[0].hidden, vec![0..2]);
        assert_eq!(s[1].hidden, vec![2..6], "the indent stays");
        assert_eq!(
            s[2].hidden,
            vec![0..1],
            "an empty Heading has no space to hide"
        );
        assert!(s[3].hidden.is_empty());
        let on_cursor = styles("# Uno\ntesto", Some(4));
        assert!(
            on_cursor[0].hidden.is_empty(),
            "shown with the cursor anywhere on the line"
        );
    }

    #[test]
    fn inline_marks_show_only_in_the_element_the_cursor_is_in() {
        let text = "uno **due** e `tre` e [qui](http://x)";
        let hidden = |cursor| styles(text, cursor)[0].hidden.clone();
        let all = hidden(None);
        let starts: Vec<usize> = all.iter().map(|r| r.start).collect();
        assert_eq!(all.len(), 6, "** ** ` ` [ ](http://x): {all:?}");
        assert_eq!(starts[0], 4);
        // In the bold (and at its edges): its marks show, the others stay hidden.
        for c in [4, 7, 11] {
            let h = hidden(Some(c));
            assert_eq!(h.len(), 4, "cursor at {c}: {h:?}");
            assert!(h.iter().all(|r| r.start >= 14), "{h:?}");
        }
        // Off every element: everything hidden, even on the cursor's line.
        assert_eq!(hidden(Some(1)), all);
    }

    #[test]
    fn a_wikilink_hides_its_target_before_an_alias_and_a_comment_its_marks() {
        let s = styles("[[Nota|Alias]] %%nascosto%%", None);
        assert_eq!(s[0].hidden, vec![0..7, 12..14, 15..17, 25..27]);
    }

    #[test]
    fn nested_and_tricky_marks() {
        let hidden = |t: &str| styles(t, None)[0].hidden.clone();
        assert_eq!(hidden("***x***"), vec![0..3, 4..7], "bold italic");
        assert_eq!(
            hidden("`a **b**`"),
            vec![0..1, 8..9],
            "code keeps its stars"
        );
        assert_eq!(
            hidden("[a](u \"t\")"),
            vec![0..1, 2..10],
            "a link with a title"
        );
        assert_eq!(
            hidden("| [[N\\|A]] |"),
            vec![2..7, 8..10],
            "an escaped bar in a table still shows the alias"
        );
    }

    #[test]
    fn rules_and_quotes_are_decorations() {
        let text = "testo\n\n---\nTitolo\n---\n> uno\n> > due\n>\n* * *";
        let s = styles(text, None);
        let deco: Vec<_> = s.iter().map(|l| l.decoration.clone()).collect();
        use Decoration::*;
        assert_eq!(
            deco,
            vec![
                None,
                None,
                Some(Rule),
                None, // a setext Heading's text
                None, // and its underline
                Some(Quote { depth: 1 }),
                Some(Quote { depth: 2 }),
                Some(Quote { depth: 1 }),
                Some(Rule),
            ]
        );
        assert_eq!(s[6].hidden, vec![0..4], "both `> ` hidden");
        // On the cursor's line: the rule's marks show, so no rule is drawn.
        let on = styles(text, Some(text.find("---").unwrap()));
        assert_eq!(on[2].decoration, None);
        assert!(on[2].hidden.is_empty());
    }

    #[test]
    fn list_items_hide_their_marks_until_the_cursor_touches_them() {
        let text = "- uno\n  - sotto\n3. tre\n- [ ] da fare\n- [x] fatto\n1. [ ] numero";
        let s = styles(text, None);
        let deco: Vec<_> = s.iter().map(|l| l.decoration.clone()).collect();
        use ListKind::*;
        let list = |level, kind| Some(Decoration::List { level, kind });
        assert_eq!(
            deco,
            vec![
                list(0, Bullet),
                list(1, Bullet),
                list(0, Number { n: 3, delim: b'.' }),
                list(
                    0,
                    Task {
                        checked: false,
                        bracket: 2
                    }
                ),
                list(
                    0,
                    Task {
                        checked: true,
                        bracket: 2
                    }
                ),
                list(0, Number { n: 1, delim: b'.' }),
            ]
        );
        assert_eq!(s[1].hidden, vec![0..4]);
        assert_eq!(s[3].hidden, vec![0..6], "`- [ ] ` hidden");
        assert!(s[4]
            .segments
            .iter()
            .any(|(_, k)| k.contains(&MdSpanKind::TaskDone)));
        // The cursor touching the marks shows them; further in the text, not.
        let at = |c| styles(text, Some(c))[0].clone();
        assert!(at(1).hidden.is_empty() && at(1).decoration.is_none());
        assert_eq!(at(4).hidden, vec![0..2]);
    }

    #[test]
    fn a_code_block_is_a_box_with_hidden_fences_and_colours() {
        let text = "testo\n```swift\nlet a = \"x\"\n```\nfine";
        let s = styles(text, None);
        let deco: Vec<_> = s.iter().map(|l| l.decoration.clone()).collect();
        assert_eq!(
            deco,
            vec![
                None,
                Some(Decoration::Code(CodePart::Open {
                    language: "swift".into()
                })),
                Some(Decoration::Code(CodePart::Body)),
                Some(Decoration::Code(CodePart::Close)),
                None,
            ]
        );
        assert_eq!(s[1].hidden, vec![0..8], "the opening fence hidden");
        assert_eq!(s[3].hidden, vec![0..3]);
        assert!(s[2]
            .segments
            .iter()
            .any(|(_, k)| k.contains(&MdSpanKind::CodeKeyword)));
        assert!(s[2]
            .segments
            .iter()
            .any(|(_, k)| k.contains(&MdSpanKind::CodeString)));
    }

    #[test]
    fn an_image_line_hides_its_source_and_is_drawn_as_the_image() {
        let text = "testo\n![[noteki.png]]\n![[manca.png]]";
        let spans = compute_markdown_spans(text, None, None, &VaultIndex::default());
        let image = Image {
            path: std::path::Path::new("/v/noteki.png").into(),
            width: 10,
            height: 5,
        };
        let s = style_lines(
            text,
            &spans,
            Context {
                highlight: &mut |_, _| Rc::from([]),
                image: &mut |t| (t == "noteki.png").then(|| image.clone()),
            },
        );
        assert_eq!(s[1].decoration, Some(Decoration::Image(image.clone())));
        assert_eq!(s[1].hidden, vec![0..15]);
        assert_eq!(s[2].decoration, None, "a missing image stays as its source");
    }

    #[test]
    fn a_table_shows_only_its_cells() {
        let text = "| Nome | **Tipo** |\n| --- | ---: |\n| a | b |";
        let s = styles(text, None);
        assert!(matches!(s[0].decoration, Some(Decoration::Table(_))));
        // `| `, ` | **`, `** |`: the pipes, spaces and the bold's marks.
        assert_eq!(s[0].hidden, vec![0..2, 6..11, 15..19]);
        assert_eq!(s[1].hidden, vec![0..text.lines().nth(1).unwrap().len()]);
        assert_eq!(s[2].hidden, vec![0..2, 3..6, 7..9]);
    }

    #[test]
    fn callouts_setext_headings_and_comments_across_lines() {
        let text =
            "> [!warning] Attento\n> sotto\n\nTitolo\n===\n%% inizio\nnascosto\nfine %% dopo";
        let s = styles(text, None);
        let color = |i: usize| match s[i].decoration {
            Some(Decoration::Callout { color, header, .. }) => Some((color, header)),
            _ => None,
        };
        assert_eq!(color(0), Some((CalloutColor::Orange, true)));
        assert_eq!(color(1), Some((CalloutColor::Orange, false)));
        assert_eq!(
            s[0].hidden,
            vec![0..13],
            "`> [!warning] ` hidden, the title shown"
        );
        assert_eq!(s[3].heading, Some(1), "a setext Heading");
        assert!(s[4].heading.is_none(), "its underline stays as written");
        assert_eq!(s[5].hidden, vec![0..2]);
        assert!(s[6]
            .segments
            .iter()
            .all(|(_, k)| k.contains(&MdSpanKind::Comment)));
        assert_eq!(s[7].hidden, vec![5..7]);
        let under = styles("x\n\nTitolo\n========\n", None);
        assert!(
            under[3].segments.is_empty() && under[3].hidden.is_empty(),
            "{:?}",
            under[3]
        );
        // Without a title, the type shows.
        let untitled = styles("> [!tip]\n> x", None);
        assert_eq!(untitled[0].hidden, vec![0..4, 7..8]);
    }

    #[test]
    fn indented_code_but_not_a_list_continuation() {
        let s = styles(
            "testo\n\n    let a = 1;\n    let b = **2**;\n\n- voce\n\n    continua",
            None,
        );
        assert!(matches!(
            s[2].decoration,
            Some(Decoration::Code(CodePart::Open { .. }))
        ));
        assert!(matches!(
            s[3].decoration,
            Some(Decoration::Code(CodePart::Close))
        ));
        assert!(
            s[3].hidden.is_empty(),
            "no Markdown in code: the stars stay"
        );
        assert!(
            !matches!(s[7].decoration, Some(Decoration::Code(_))),
            "under a list item"
        );
    }

    #[test]
    fn a_line_moved_by_an_edit_above_keeps_an_equal_style() {
        let before = styles(
            "uno
**due**",
            None,
        );
        let after = styles(
            "uno più lungo
**due**",
            None,
        );
        assert_eq!(before[1], after[1]);
    }

    /// What `BlockStyles` gives is what styling the whole Note gives, on
    /// every kind of block, edited or not.
    fn styled_whole(text: &str) -> Vec<LineStyle> {
        let spans =
            crate::core::markdown::compute_markdown_spans(text, None, None, &Default::default());
        let mut highlight =
            |l: &str, c: &str| -> CodeColours { crate::core::editor::code::highlight(l, c).into() };
        let mut image = |_: &str| -> Option<Image> { None };
        style_lines(
            text,
            &spans,
            Context {
                highlight: &mut highlight,
                image: &mut image,
            },
        )
    }

    fn styled_by_block(kept: &mut BlockStyles, text: &str) -> Vec<LineStyle> {
        let mut highlight =
            |l: &str, c: &str| -> CodeColours { crate::core::editor::code::highlight(l, c).into() };
        let mut image = |_: &str| -> Option<Image> { None };
        let mut spans = |t: &str| {
            crate::core::markdown::compute_markdown_spans(t, None, None, &Default::default())
        };
        kept.style(
            text,
            &mut spans,
            Context {
                highlight: &mut highlight,
                image: &mut image,
            },
        )
        .into_iter()
        .map(|s| (*s).clone())
        .collect()
    }

    fn same_by_block(kept: &mut BlockStyles, text: &str) {
        let whole = styled_whole(text);
        let by_block = styled_by_block(kept, text);
        assert_eq!(whole.len(), by_block.len(), "lines of {text:?}");
        for (i, (w, b)) in whole.iter().zip(&by_block).enumerate() {
            assert_eq!(w, b, "line {i} of {text:?}");
        }
    }

    const PIECES: &[&str] = &[
        "---\ntags: [a, b]\n\ntitle: x\n---",
        "---",
        "***",
        "# Titolo",
        "Titolo\n===",
        "Testo\n---",
        "testo con **grassetto**, *corsivo*, `codice`, [[link]] e #tag",
        "- uno\n- due\n  - tre",
        "1. primo\n2. secondo",
        "- [ ] da fare\n- [x] fatto",
        "> citazione\n> ancora",
        "> [!note] Titolo\n> corpo",
        "| a | b |\n| --- | :-: |\n| 1 | 2 |",
        "```rust\nfn main() {}\n\nlet x = 1;\n```",
        "```\nsenza lingua\n```",
        "    indentato\n\n    ancora",
        "$$\nx^2\n\ny\n$$",
        "%% commento\n\nancora commento %%",
        "testo %% in riga %% fine",
        "Nota[^1] qui\n\n[^1]: la nota",
        "![[img.png]]",
        "<!-- html -->",
        "",
        "   ",
    ];

    #[test]
    fn block_styles_are_the_whole_notes() {
        let mut kept = BlockStyles::default();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = vec![root.join("tests/fixtures/rendering-test.md")];
        let mut stack = vec![root.join("docs/demo-vault")];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "md") {
                    files.push(p);
                }
            }
        }
        for f in files {
            same_by_block(&mut kept, &std::fs::read_to_string(f).unwrap());
        }
        // Notes made of the pieces, in every order a small generator gives,
        // joined by one or two line breaks; then edited, as typing does.
        let mut seed = 0x2545_f491_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..1500 {
            let n = 2 + next() % 7;
            let mut text = String::new();
            for _ in 0..n {
                text.push_str(PIECES[(next() % PIECES.len() as u64) as usize]);
                text.push_str(if next() % 3 == 0 { "\n" } else { "\n\n" });
            }
            same_by_block(&mut kept, &text);
            let at = (next() as usize) % (text.len() + 1);
            if text.is_char_boundary(at) {
                text.insert(
                    at,
                    ['x', '\n', '`', '%', '-', '|', '$'][(next() % 7) as usize],
                );
                same_by_block(&mut kept, &text);
            }
        }
    }
}
