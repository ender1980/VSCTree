use std::ops::Range;

use crate::{ConflictEvent, tr};
use egui::{Button, RichText, ScrollArea, TextEdit, TextStyle, Ui, vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Base,
    Local,
    Incoming,
}

impl Side {
    fn title(self, zh: bool) -> &'static str {
        match self {
            Self::Base => tr(zh, "旧基线", "Base"),
            Self::Local => tr(zh, "本地", "Local"),
            Self::Incoming => tr(zh, "传入", "Incoming"),
        }
    }
}

#[derive(Debug, Clone)]
struct Block {
    span: Range<usize>,
    parts: [String; 3],
    has_base: bool,
    chosen: Option<Side>,
}

/// Edits a copy of the working file. The VCS has already merged the uncontested
/// text. Only replace the exact ranges it bracketed, never the entire source.
#[derive(Debug, Clone)]
pub struct ConflictView {
    sources: [String; 3],
    result: String,
    blocks: Vec<Block>,
    current: usize,
    reviewed: bool,
    has_markers: bool,
    show_sources: bool,
}

impl ConflictView {
    pub fn new(base: &str, local: &str, incoming: &str, working: &str) -> Self {
        Self {
            sources: [base.into(), local.into(), incoming.into()],
            result: working.into(),
            blocks: parse_blocks(working),
            current: 0,
            reviewed: false,
            has_markers: contains_markers(working),
            show_sources: false,
        }
    }

    pub fn result(&self) -> &str {
        &self.result
    }

    pub fn ready(&self) -> bool {
        self.reviewed && !self.has_markers && self.blocks.iter().all(|b| b.chosen.is_some())
    }

    fn choose(&mut self, side: Side) {
        let Some(block) = self.blocks.get_mut(self.current) else {
            return;
        };
        let replacement = &block.parts[side as usize];
        let old_len = block.span.len();
        self.result.replace_range(block.span.clone(), replacement);
        block.span.end = block.span.start + replacement.len();
        block.chosen = Some(side);
        let delta = replacement.len() as isize - old_len as isize;
        for next in &mut self.blocks[self.current + 1..] {
            next.span.start = next.span.start.saturating_add_signed(delta);
            next.span.end = next.span.end.saturating_add_signed(delta);
        }
        self.reviewed = false;
        self.has_markers = contains_markers(&self.result);
        if let Some(i) = self.blocks.iter().position(|b| b.chosen.is_none()) {
            self.current = i;
        }
    }

    fn edited(&mut self) {
        // Never use byte offsets from before a free-form edit. A malformed or
        // half-edited block remains in the result for manual repair.
        self.reviewed = false;
        self.blocks = parse_blocks(&self.result);
        self.current = self.current.min(self.blocks.len().saturating_sub(1));
        self.has_markers = contains_markers(&self.result);
    }

    pub fn show(&mut self, ui: &mut Ui, zh: bool) -> Option<ConflictEvent> {
        let mut action = None;
        let line = ui.text_style_height(&TextStyle::Monospace);
        let height = ui.available_height();
        ScrollArea::vertical()
            .id_salt("merge")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(tr(zh, "文本冲突", "Text conflict"));
                    if !self.blocks.is_empty() {
                        let n = self.blocks.len();
                        if ui
                            .add_enabled(
                                self.current > 0,
                                Button::new(tr(zh, "上一处", "Previous")),
                            )
                            .clicked()
                        {
                            self.current -= 1;
                        }
                        ui.monospace(format!("{} / {n}", self.current + 1));
                        if ui
                            .add_enabled(
                                self.current + 1 < n,
                                Button::new(tr(zh, "下一处", "Next")),
                            )
                            .clicked()
                        {
                            self.current += 1;
                        }
                        ui.toggle_value(&mut self.show_sources, tr(zh, "完整文件", "Full files"));
                    }
                    if ui.button(tr(zh, "外部工具…", "External tool…")).clicked() {
                        action = Some(ConflictEvent::External);
                    }
                });
                ui.weak(tr(
                    zh,
                    "逐块选择或直接编辑下方结果。其他改动会保留。",
                    "Choose per block or edit the result below. Other changes are kept.",
                ));
                let mut picked = None;
                let block = self.blocks.get(self.current).filter(|_| !self.show_sources);
                let parts = block.map_or(&self.sources, |b| &b.parts);
                let pane_height = (height * 0.23).clamp(line * 3.0, line * 11.0);
                ui.columns(3, |cols| {
                    for (i, side) in [Side::Base, Side::Local, Side::Incoming]
                        .into_iter()
                        .enumerate()
                    {
                        let col = &mut cols[i];
                        egui::Frame::group(col.style()).show(col, |ui| {
                            ui.set_width(ui.available_width());
                            // Default Git markers omit the ancestor fragment.
                            // Keep the real stage-1 file available in the base pane.
                            let full_base =
                                side == Side::Base && block.is_some_and(|b| !b.has_base);
                            ui.strong(if full_base {
                                tr(zh, "旧基线（全文）", "Base (full file)")
                            } else {
                                side.title(zh)
                            });
                            let content = if full_base {
                                &self.sources[i]
                            } else {
                                &parts[i]
                            };
                            source_pane(ui, content, pane_height, line, self.current, zh);
                            if let Some(b) = block
                                && side != Side::Base
                            {
                                let caption = if side == Side::Local {
                                    tr(zh, "采用本地", "Use local")
                                } else {
                                    tr(zh, "采用传入", "Use incoming")
                                };
                                if ui
                                    .selectable_label(b.chosen == Some(side), caption)
                                    .clicked()
                                {
                                    picked = Some(side);
                                }
                            }
                        });
                    }
                });
                if let Some(side) = picked {
                    self.choose(side);
                }
                let title = ui.strong(tr(zh, "合并结果", "Merged result"));
                let editor_height = (height - pane_height - 218.0).max(line * 6.0);
                let changed = ScrollArea::vertical()
                    .id_salt("merge-result")
                    .max_height(editor_height)
                    .min_scrolled_height(0.0)
                    .show(ui, |ui| {
                        ui.add_sized(
                            vec2(ui.available_width(), editor_height),
                            TextEdit::multiline(&mut self.result)
                                .id_salt("merge-text")
                                .font(TextStyle::Monospace)
                                .desired_width(f32::INFINITY)
                                .lock_focus(false),
                        )
                        .labelled_by(title.id)
                        .changed()
                    });
                if changed.inner {
                    self.edited();
                }
                let unresolved = tr(
                    zh,
                    "请处理全部冲突并清除残留标记。",
                    "Resolve all blocks and remove remaining conflict markers.",
                );
                if self.has_markers {
                    ui.colored_label(ui.visuals().warn_fg_color, unresolved);
                } else if self.result.is_empty() {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        tr(zh, "合并结果为空文件。", "The result is an empty file."),
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    let check = ui.add_enabled(
                        !self.has_markers,
                        egui::Checkbox::new(
                            &mut self.reviewed,
                            tr(zh, "我已检查完整结果", "I reviewed the entire result"),
                        ),
                    );
                    if self.has_markers {
                        crate::explain_disabled(check, unresolved);
                    }
                    let caption =
                        RichText::new(tr(zh, "复核并标记已解决…", "Review and resolve…")).strong();
                    let button = ui.add_enabled(self.ready(), Button::new(caption));
                    if button.clicked() {
                        action = Some(ConflictEvent::Review);
                    } else if !self.ready() {
                        let reason = if self.has_markers || self.reviewed {
                            unresolved
                        } else {
                            tr(
                                zh,
                                "请确认已检查完整结果。",
                                "Confirm you reviewed the entire result.",
                            )
                        };
                        crate::explain_disabled(button, reason);
                    }
                });
            });
        action
    }
}

fn source_pane(ui: &mut Ui, text: &str, height: f32, line: f32, block: usize, zh: bool) {
    let rows: Vec<_> = text.lines().collect();
    ScrollArea::both()
        .id_salt(("source", block))
        .min_scrolled_width(0.0)
        .min_scrolled_height(0.0)
        .max_height(height)
        .auto_shrink([false, false])
        .show_rows(ui, line, rows.len().max(1), |ui, range| {
            if rows.is_empty() {
                ui.weak(tr(zh, "无内容", "Empty"));
            } else {
                for i in range {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{:>3}  {}", i + 1, rows[i])).monospace(),
                        )
                        .extend(),
                    );
                }
            }
        });
}

fn contains_markers(s: &str) -> bool {
    s.contains('\0')
        || s.contains("<<<<<<<")
        || s.contains(">>>>>>>")
        || s.contains("|||||||")
        || s.lines()
            .any(|line| line.trim_end().ends_with("=======") && !line.ends_with("========"))
}

fn parse_blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut cursor = 0;
    while let Some(start) = text[cursor..].find("<<<<<<<") {
        let start = cursor + start;
        if start != 0 && !text[..start].ends_with(['\n', '\u{feff}']) {
            return vec![];
        }
        let Some(local) = after_label(text, start) else {
            return vec![];
        };
        let Some((separator, incoming)) = find_marker(text, local, "=======") else {
            return vec![];
        };
        let Some((end_marker, end)) = find_marker(text, incoming, ">>>>>>>") else {
            return vec![];
        };
        let base_part = find_marker(&text[..separator], local, "|||||||");
        if base_part.is_none()
            && (!text[..separator].ends_with('\n') || !text[..end_marker].ends_with('\n'))
        {
            return vec![];
        }
        let (base_marker, base) = base_part.unwrap_or((separator, separator));
        let parts = [
            &text[base..separator],
            &text[local..base_marker],
            &text[incoming..end_marker],
        ];
        if parts.iter().any(|s| contains_markers(s)) {
            return vec![];
        }
        blocks.push(Block {
            span: start..end,
            parts: parts.map(str::to_owned),
            has_base: base_part.is_some(),
            chosen: None,
        });
        cursor = end;
    }
    blocks
}

fn after_label(text: &str, pos: usize) -> Option<usize> {
    let end = text[pos..].find('\n').map_or(text.len(), |i| pos + i + 1);
    let label = text[pos + 7..end].trim_end_matches(['\n', '\r']);
    (label.is_empty() || label.starts_with(' ')).then_some(end)
}

// SVN appends each marker directly after the prior file fragment. If that
// fragment has no final EOL the marker shares its last line.
fn find_marker(text: &str, from: usize, token: &str) -> Option<(usize, usize)> {
    let pos = from + text[from..].find(token)?;
    let end = after_label(text, pos)?;
    if token == "=======" && !text[pos + 7..end].trim().is_empty() {
        return None;
    }
    Some((pos, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: &str = "<<<<<<< .mine\n我方\n||||||| .r1\nbase\n=======\ntheirs\n>>>>>>> .r2\n";

    #[test]
    fn git_merge_and_diff3_blocks_preserve_surrounding_edits() {
        let working =
            format!("one\n<<<<<<< HEAD\nours\n=======\ntopic\n>>>>>>> topic\ntwo\n{BLOCK}end");
        let mut view = ConflictView::new("base", "", "", &working);
        assert!(!view.blocks[0].has_base);
        assert!(view.blocks[1].has_base);
        view.choose(Side::Incoming);
        view.choose(Side::Local);
        assert_eq!(view.result(), "one\ntopic\ntwo\n我方\nend");
        assert!(!view.ready());
        view.reviewed = true;
        assert!(view.ready());
    }

    #[test]
    fn choices_replace_only_the_selected_block_and_invalidate_review() {
        let working = format!("before\n{BLOCK}between\n{BLOCK}after");
        let mut view = ConflictView::new("", "", "", &working);
        assert!(!view.ready());
        view.choose(Side::Local);
        assert_eq!(view.current, 1);
        assert!(!view.ready());
        view.choose(Side::Incoming);
        assert_eq!(view.result(), "before\n我方\nbetween\ntheirs\nafter");
        assert!(!view.ready());
        view.reviewed = true;
        assert!(view.ready());
        view.current = 0;
        view.choose(Side::Incoming);
        assert!(!view.ready());
        view.result.insert_str(0, "edited\n");
        view.edited();
        assert!(view.blocks.is_empty());
        assert_eq!(
            view.result(),
            "edited\nbefore\ntheirs\nbetween\ntheirs\nafter"
        );
    }

    #[test]
    fn editing_preserves_new_offsets_and_blocks_residual_markers() {
        let mut view = ConflictView::new("", "", "", BLOCK);
        view.result.insert_str(0, "改动\n");
        view.edited();
        view.choose(Side::Local);
        assert_eq!(view.result(), "改动\n我方\n");
        view.reviewed = true;
        view.result.push_str("<<<<<<< forgotten\n");
        view.edited();
        assert!(!view.ready());
        assert!(view.blocks.is_empty());
        assert!(view.has_markers);
    }

    #[test]
    fn handles_no_final_newline_empty_side_and_crlf() {
        let mut view = ConflictView::new(
            "",
            "",
            "",
            "<<<<<<< .mine\nme||||||| .r1\nold=======\nyou>>>>>>> .r2\n",
        );
        view.choose(Side::Incoming);
        assert_eq!(view.result(), "you");
        let mut view = ConflictView::new(
            "",
            "",
            "",
            &BLOCK.replace("我方\n", "").replace('\n', "\r\n"),
        );
        view.choose(Side::Local);
        assert_eq!(view.result(), "");
        view.choose(Side::Incoming);
        assert_eq!(view.result(), "theirs\r\n");
    }
}
