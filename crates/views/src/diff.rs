use crate::tr;
use egui::{
    Align, Button, Color32, Label, Layout, Rect, RichText, ScrollArea, TextStyle, Ui, UiBuilder,
    vec2,
};
use similar::TextDiff;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Meta,
    Hunk,
    Context,
    Removed,
    Added,
}

#[derive(Debug, Clone)]
struct Line {
    kind: Kind,
    old: Option<usize>,
    new: Option<usize>,
    text: String,
    continuation: bool,
}

#[derive(Debug, Clone, Default)]
struct Document {
    raw: String,
    lines: Vec<Line>,
    // The two sides share one vertical viewport. Indices refer to the same
    // immutable text as the unified view. None is alignment padding.
    pairs: Vec<[Option<usize>; 2]>,
    hunks: Vec<[usize; 2]>,
    added: usize,
    removed: usize,
}

#[derive(Debug, Clone, Copy)]
struct Span {
    line: usize,
    left: usize,
}

impl Span {
    fn parse(token: &str, prefix: char) -> Option<Self> {
        let range = token.strip_prefix(prefix)?;
        let (start, count) = range.split_once(',').unwrap_or((range, "1"));
        Some(Self {
            line: start.parse().ok()?,
            left: count.parse().ok()?,
        })
    }

    fn advance(&mut self) -> Option<usize> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        let n = self.line;
        self.line = self.line.saturating_add(1);
        Some(n)
    }
}

fn hunk(header: &str) -> Option<[Span; 2]> {
    let mut words = header.split_whitespace();
    let marker = words.next()?;
    if !matches!(marker, "@@" | "##") {
        return None;
    }
    let old = Span::parse(words.next()?, '-')?;
    let new = Span::parse(words.next()?, '+')?;
    (words.next()? == marker).then_some([old, new])
}

impl Document {
    fn parse(raw: &str) -> Self {
        let mut doc = Self {
            raw: raw.into(),
            ..Self::default()
        };
        let mut active = None;
        for text in raw.lines() {
            let mut old = None;
            let mut new = None;
            let mut body = text;
            let kind = if let Some(ranges) = hunk(text) {
                active = Some(ranges);
                Kind::Hunk
            } else if let Some([before, after]) = active.as_mut()
                && (before.left > 0 || after.left > 0)
            {
                match text.as_bytes().first() {
                    Some(b'-') if before.left > 0 => {
                        old = before.advance();
                        doc.removed += 1;
                        body = &text[1..];
                        Kind::Removed
                    }
                    Some(b'+') if after.left > 0 => {
                        new = after.advance();
                        doc.added += 1;
                        body = &text[1..];
                        Kind::Added
                    }
                    Some(b' ') if before.left > 0 && after.left > 0 => {
                        old = before.advance();
                        new = after.advance();
                        body = &text[1..];
                        Kind::Context
                    }
                    _ => Kind::Meta,
                }
            } else if text.is_empty()
                || text.starts_with("=====")
                || text.starts_with("_____")
                || text.starts_with("--- ")
                || text.starts_with("+++ ")
            {
                continue;
            } else {
                Kind::Meta
            };
            doc.lines.push(Line {
                kind,
                old,
                new,
                text: body.to_owned(),
                continuation: false,
            });
        }
        doc.align();
        doc.wrap_long_lines();
        doc
    }

    // One minified source line can span almost the entire preview budget.
    // Split *after* pairing so wrapping cannot shift the next comparison.
    fn wrap_long_lines(&mut self) {
        const LIMIT: usize = 2048;
        if !self.lines.iter().any(|l| l.text.len() > LIMIT) {
            return;
        }
        let mut spans = Vec::with_capacity(self.lines.len());
        for mut line in std::mem::take(&mut self.lines) {
            let start = self.lines.len();
            let text = std::mem::take(&mut line.text);
            let mut rest = text.as_str();
            while rest.len() > LIMIT {
                let (chunk, tail) = rest.split_at(rest.floor_char_boundary(LIMIT));
                self.lines.push(Line {
                    text: chunk.to_owned(),
                    ..line
                });
                line.continuation = true;
                rest = tail;
            }
            line.text = rest.to_owned();
            self.lines.push(line);
            spans.push(start..self.lines.len());
        }
        self.hunks.clear();
        for pair in std::mem::take(&mut self.pairs) {
            let [a, b] = pair.map(|index| index.map_or(0..0, |i| spans[i].clone()));
            if !a.is_empty() && self.lines[a.start].kind == Kind::Hunk {
                self.hunks.push([a.start, self.pairs.len()]);
            }
            for offset in 0..a.len().max(b.len()) {
                self.pairs.push([
                    (offset < a.len()).then_some(a.start + offset),
                    (offset < b.len()).then_some(b.start + offset),
                ]);
            }
        }
    }

    fn align(&mut self) {
        let mut i = 0;
        while i < self.lines.len() {
            let start = i;
            match self.lines[i].kind {
                Kind::Added | Kind::Removed => {
                    while i < self.lines.len() && self.lines[i].kind == Kind::Removed {
                        i += 1;
                    }
                    let pivot = i;
                    while i < self.lines.len() && self.lines[i].kind == Kind::Added {
                        i += 1;
                    }
                    for offset in 0..(pivot - start).max(i - pivot) {
                        self.pairs.push([
                            (start + offset < pivot).then_some(start + offset),
                            (pivot + offset < i).then_some(pivot + offset),
                        ]);
                    }
                }
                kind => {
                    if kind == Kind::Hunk {
                        self.hunks.push([i, self.pairs.len()]);
                    }
                    self.pairs.push([Some(i); 2]);
                    i += 1;
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
struct Binary {
    path: String,
    kind: String,
    old: Option<u64>,
    new: Option<u64>,
}

/// Parse once when a worker returns a preview. No SVN requests are made here.
#[derive(Debug, Clone)]
pub struct DiffView {
    content: Document,
    empty_note: Option<(&'static str, &'static str)>,
    attributes: Option<Document>,
    binary: Option<Binary>,
    labels: Option<(String, String)>,
    split: bool,
    properties: bool,
    current: usize,
    jump: bool,
    full: Option<String>,
    expanded: bool,
}

impl DiffView {
    pub fn unified(raw: &str) -> Self {
        Self {
            content: Document::parse(raw),
            empty_note: None,
            attributes: None,
            binary: None,
            labels: None,
            split: true,
            properties: false,
            current: 0,
            jump: true,
            full: None,
            expanded: false,
        }
    }

    pub fn empty(cn: &'static str, en: &'static str) -> Self {
        Self {
            empty_note: Some((cn, en)),
            ..Self::unified("")
        }
    }

    pub fn texts(old: &str, new: &str) -> Self {
        let diff = TextDiff::configure()
            .timeout(Duration::from_millis(200))
            .diff_lines(old, new);
        let compact = diff.unified_diff().to_string();
        let mut view = Self::unified(&compact);
        if !compact.is_empty() {
            let full = diff
                .unified_diff()
                .context_radius(old.len().max(new.len()))
                .to_string();
            if full != compact {
                view.full = Some(full);
            }
        }
        view
    }

    pub fn binary(path: &str, kind: &str, old_size: Option<u64>, new_size: Option<u64>) -> Self {
        let mut view = Self::unified("");
        view.binary = Some(Binary {
            path: path.into(),
            kind: kind.into(),
            old: old_size,
            new: new_size,
        });
        view
    }

    pub fn labels(mut self, left: impl Into<String>, right: impl Into<String>) -> Self {
        self.labels = Some((left.into(), right.into()));
        self
    }

    pub fn properties(mut self, raw: &str) -> Self {
        self.attributes = (!raw.trim().is_empty()).then(|| Document::parse(raw));
        self.properties = self.attributes.is_some()
            && self.content.raw.is_empty()
            && self.binary.is_none()
            && self.empty_note.is_none();
        self
    }

    pub fn has_text_hunks(&self) -> bool {
        !self.properties && !self.content.hunks.is_empty()
    }

    pub fn show(&mut self, ui: &mut Ui, zh: bool) {
        self.show_preview(ui, zh, false)
    }

    pub fn show_preview(&mut self, ui: &mut Ui, zh: bool, truncated: bool) {
        if self.attributes.is_some() {
            ui.horizontal_wrapped(|ui| {
                let previous = self.properties;
                ui.selectable_value(&mut self.properties, false, tr(zh, "内容", "Contents"));
                ui.selectable_value(&mut self.properties, true, tr(zh, "属性", "Properties"));
                if self.properties != previous {
                    self.current = 0;
                    self.jump = true;
                }
            });
        }
        let (left, right) = self
            .labels
            .as_ref()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .unwrap_or(("BASE", tr(zh, "工作副本", "Working copy")));
        if !self.properties
            && let Some(binary) = &self.binary
        {
            binary.show(ui, zh, left, right);
            return;
        }
        if !self.properties
            && let Some(alternate) = &mut self.full
            && ui
                .toggle_value(&mut self.expanded, tr(zh, "完整上下文", "Full context"))
                .changed()
        {
            let old = std::mem::replace(&mut self.content, Document::parse(alternate));
            *alternate = old.raw;
            self.current = 0;
            self.jump = true;
        }
        let doc = if self.properties {
            self.attributes.as_ref().unwrap_or(&self.content)
        } else {
            &self.content
        };
        if doc.lines.is_empty() {
            if !truncated {
                let (cn, en) = self
                    .empty_note
                    .unwrap_or(("文件内容未变化", "File contents unchanged"));
                ui.weak(tr(zh, cn, en));
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(colors(Kind::Added, ui).0, format!("+{}", doc.added));
            ui.colored_label(colors(Kind::Removed, ui).0, format!("−{}", doc.removed));
            let before = self.split;
            ui.selectable_value(&mut self.split, true, tr(zh, "左右", "Split"));
            ui.selectable_value(&mut self.split, false, tr(zh, "统一", "Unified"));
            self.jump |= before != self.split;
            let count = doc.hunks.len();
            if count > 1 {
                if ui
                    .add_enabled(self.current > 0, Button::new(tr(zh, "上一处", "Previous")))
                    .clicked()
                {
                    self.current -= 1;
                    self.jump = true;
                }
                ui.monospace(format!("{} / {count}", self.current + 1));
                if ui
                    .add_enabled(
                        self.current + 1 < count,
                        Button::new(tr(zh, "下一处", "Next")),
                    )
                    .clicked()
                {
                    self.current += 1;
                    self.jump = true;
                }
            }
            if ui.button(tr(zh, "复制差异", "Copy diff")).clicked() {
                ui.ctx().copy_text(doc.raw.clone());
            }
        });
        ui.separator();
        if self.split {
            ui.columns(2, |cols| {
                cols[0].add(Label::new(RichText::new(left).strong()).truncate());
                cols[1].add(Label::new(RichText::new(right).strong()).truncate());
            });
        } else {
            ui.add(Label::new(RichText::new(format!("{left}  →  {right}")).strong()).truncate());
        }
        let height = ui.text_style_height(&TextStyle::Monospace) + 7.0;
        let count = if self.split {
            doc.pairs.len()
        } else {
            doc.lines.len()
        };
        let mut area = ScrollArea::vertical()
            .id_salt("diff-rows")
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.jump) {
            let row = if self.current == 0 {
                0
            } else {
                doc.hunks[self.current][self.split as usize]
            };
            area = area.vertical_scroll_offset(row as f32 * height);
        }
        area.show_viewport(ui, |ui, view| {
            ui.set_height(height * count as f32);
            let top = view.top().max(0.0);
            let first = (top / height).floor() as usize;
            let end = ((view.bottom() / height).ceil() as usize).min(count);
            // The horizontal scrollbars stay within the viewport while the outer
            // vertical scroll area supplies the same row range for both sides.
            let visible =
                Rect::from_min_size(ui.max_rect().min + vec2(0.0, view.top()), view.size());
            let mut viewport = ui.new_child(
                UiBuilder::new()
                    .max_rect(visible)
                    .layout(Layout::top_down(Align::Min)),
            );
            let columns = if self.split { 2 } else { 1 };
            viewport.columns(columns, |cols| {
                for (side, col) in cols.iter_mut().enumerate() {
                    ScrollArea::horizontal()
                        .id_salt(("line-scroll", side))
                        .min_scrolled_width(0.0)
                        .auto_shrink([false, false])
                        .show(col, |ui| {
                            let origin = ui.max_rect().min;
                            for row in first..end {
                                let pos = origin + vec2(0.0, row as f32 * height - view.top());
                                let rect =
                                    Rect::from_min_size(pos, vec2(ui.available_width(), height));
                                let index = if self.split {
                                    doc.pairs[row][side]
                                } else {
                                    Some(row)
                                };
                                let Some(index) = index else {
                                    ui.painter()
                                        .rect_filled(rect, 0, ui.visuals().faint_bg_color);
                                    continue;
                                };
                                let line = &doc.lines[index];
                                let label = line.label(self.split.then_some(side));
                                let (color, fill) = colors(line.kind, ui);
                                let mut background = rect;
                                background.max.x = background.max.x.max(ui.clip_rect().right());
                                ui.painter().rect_filled(background, 0, fill);
                                let mut cell = ui.new_child(
                                    UiBuilder::new()
                                        .id_salt(("line", index))
                                        .max_rect(rect)
                                        .layout(Layout::left_to_right(Align::Center)),
                                );
                                let response = cell.add(
                                    Label::new(RichText::new(label).monospace().color(color))
                                        .extend()
                                        .selectable(true),
                                );
                                ui.set_min_width(response.rect.width() + 8.0);
                            }
                        });
                }
            });
        });
    }
}

impl Line {
    fn label(&self, side: Option<usize>) -> String {
        if matches!(self.kind, Kind::Hunk | Kind::Meta) {
            return format!("  {}", self.text);
        }
        let number = |n: Option<usize>| n.map(|v| v.to_string()).unwrap_or_default();
        let left = number(self.old);
        let right = number(self.new);
        let numbers = match side {
            Some(0) => format!("{left:>5}"),
            Some(_) => format!("{right:>5}"),
            None => format!("{left:>5} {right:>5}"),
        };
        let sign = match self.kind {
            _ if self.continuation => '↳',
            Kind::Added => '+',
            Kind::Removed => '-',
            _ => ' ',
        };
        format!("{numbers} {sign} {}", self.text.replace('\t', "    "))
    }
}

fn colors(kind: Kind, ui: &Ui) -> (Color32, Color32) {
    let rgb = Color32::from_rgb;
    match (kind, ui.visuals().dark_mode) {
        (Kind::Added, false) => (rgb(8, 110, 69), rgb(223, 247, 233)),
        (Kind::Removed, false) => (rgb(157, 39, 57), rgb(255, 234, 237)),
        (Kind::Hunk | Kind::Meta, false) => (rgb(66, 88, 123), rgb(237, 244, 255)),
        (Kind::Added, true) => (rgb(140, 239, 186), rgb(19, 61, 42)),
        (Kind::Removed, true) => (rgb(255, 170, 182), rgb(75, 33, 43)),
        (Kind::Hunk | Kind::Meta, true) => (rgb(165, 197, 246), rgb(34, 47, 68)),
        _ => (ui.visuals().text_color(), Color32::TRANSPARENT),
    }
}

impl Binary {
    fn show(&self, ui: &mut Ui, zh: bool, left: &str, right: &str) {
        ScrollArea::both()
            .id_salt("binary")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.strong(tr(zh, "二进制文件", "Binary file"));
                ui.add(Label::new(RichText::new(&self.path).monospace()).extend());
                ui.label(&self.kind);
                ui.separator();
                for (label, size) in [(left, self.old), (right, self.new)] {
                    let size = size.map_or_else(
                        || tr(zh, "大小未知", "Size unknown").to_owned(),
                        |n| format!("{n} {}", tr(zh, "字节", "bytes")),
                    );
                    ui.add(Label::new(format!("{label}    {size}")).extend());
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiple_hunks_alignment_and_header_lookalikes() {
        let doc = Document::parse(
            "Index: a\n===\n--- a\n+++ a\n@@ -1,3 +1,2 @@\n a\n--- body\n-old\n+++ body\n@@ -20 +19 @@ name\n-end\n+last\n\\ No newline at end of file\n",
        );
        assert_eq!((doc.added, doc.removed), (2, 3));
        let [first, split] = doc.hunks[0];
        assert_eq!(doc.lines[first + 2].text, "-- body");
        assert_eq!(doc.pairs[split + 2], [Some(first + 2), Some(first + 4)]);
        assert_eq!(doc.pairs[split + 3], [Some(first + 3), None]);
        let [second, _] = doc.hunks[1];
        assert_eq!(doc.lines[second + 1].old, Some(20));
        assert_eq!(doc.lines[second + 2].new, Some(19));
    }

    #[test]
    fn one_sided_and_property_changes() {
        let added = DiffView::texts("", "一\n二\n");
        assert_eq!(added.content.added, 2);
        assert_eq!(added.content.pairs[1][0], None);
        let deleted = DiffView::texts("一\n二\n", "");
        assert_eq!(deleted.content.removed, 2);
        assert_eq!(deleted.content.pairs[1][1], None);
        let view =
            DiffView::unified("").properties("Modified: svn:ignore\n## -1 +1 ##\n-out\n+new\n");
        assert!(view.properties);
        let attrs = view.attributes.unwrap();
        assert_eq!((attrs.added, attrs.removed), (1, 1));
    }

    #[test]
    fn compact_and_full_context() {
        let text = "context\n".repeat(100);
        let view = DiffView::texts(&text, &format!("{text}next\n"));
        assert_eq!(view.content.added, 1);
        assert!(view.full.as_ref().unwrap().len() > view.content.raw.len());
    }

    #[test]
    fn long_utf8_lines_wrap_without_changing_hunks_numbers_or_clipboard() {
        let old = "中".repeat(100_000);
        let new = "long\t".repeat(700);
        let raw =
            format!("@@ -1,2 +1,2 @@\n-{old}\n-old\n+{new}\n+new\n@@ -30 +30 @@\n-end\n+last\n");
        let doc = Document::parse(&raw);
        assert_eq!(doc.raw, raw);
        assert_eq!((doc.added, doc.removed), (3, 3));
        assert!(doc.lines.iter().all(|l| l.text.len() <= 2048));
        assert!(doc.lines[2].label(Some(0)).contains("1 ↳"));
        assert_eq!(
            doc.lines
                .iter()
                .filter(|l| l.old == Some(1))
                .map(|l| l.text.as_str())
                .collect::<String>(),
            old
        );
        let [line, row] = doc.hunks[1];
        assert_eq!(doc.pairs[row], [Some(line); 2]);
        let [Some(a), Some(b)] = doc.pairs[row - 1] else {
            panic!()
        };
        assert_eq!((doc.lines[a].old, doc.lines[b].new), (Some(2), Some(2)));
    }
}
