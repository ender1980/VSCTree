use crate::{HistoryEvent, LogEntry, LogPath, tr};
use egui::{
    Align, Align2, Color32, Key, Layout, Modifiers, RichText, Role, ScrollArea, Sense, TextEdit,
    TextStyle, Ui, WidgetInfo, vec2,
};
use egui_extras::{Column, TableBuilder};

fn label(entry: &LogEntry) -> String {
    entry.commit.as_ref().map_or_else(
        || format!("r{}", entry.revision),
        |id| id.chars().take(10).collect(),
    )
}

/// Retain one view per history query. The caller owns the revision and path
/// lists so an event can reference the exact, unfiltered SVN record.
#[derive(Default, Debug, Clone)]
pub struct HistoryView {
    filter: String,
    selected: Option<u64>,
    reveal: bool,
}

impl HistoryView {
    pub fn selected(&self) -> Option<u64> {
        self.selected
    }

    pub fn select(&mut self, revision: u64) {
        self.selected = Some(revision);
        self.reveal = true;
        self.filter.clear();
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        zh: bool,
        entries: &[LogEntry],
        has_more: bool,
    ) -> Option<HistoryEvent> {
        let mut event = None;
        let size = ui.available_size();
        let narrow = size.x < 440.0;
        let left = if narrow {
            vec2(size.x, (size.y * 0.42).max(120.0))
        } else {
            vec2((size.x * 0.36).clamp(190.0, 345.0), size.y)
        };
        let layout = if narrow {
            Layout::top_down(Align::Min)
        } else {
            Layout::left_to_right(Align::Min)
        };
        ui.allocate_ui_with_layout(size, layout, |ui| {
            ui.allocate_ui_with_layout(left, Layout::top_down(Align::Min), |ui| {
                ui.set_width(left.x);
                let search = ui.label(tr(zh, "提交历史", "History"));
                let filter = ui
                    .add(
                        TextEdit::singleline(&mut self.filter)
                            .hint_text(tr(zh, "版本、作者或说明", "Revision, author or message"))
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(search.id);
                self.reveal |= filter.changed();
                let matches = matching(entries, &self.filter);
                ui.horizontal_wrapped(|ui| {
                    ui.weak(format!("{} / {}", matches.len(), entries.len()));
                    if has_more && ui.button(tr(zh, "加载更多", "Load more")).clicked() {
                        event = Some(HistoryEvent::LoadMore);
                    }
                });
                if matches.is_empty() {
                    if !entries.is_empty() {
                        self.selected = None;
                    }
                    ui.weak(tr(zh, "无匹配版本", "No matching revisions"));
                } else {
                    self.revisions(ui, &matches, zh);
                }
            });
            ui.separator();
            ui.allocate_ui_with_layout(ui.available_size(), Layout::top_down(Align::Min), |ui| {
                if let Some(entry) = entries
                    .iter()
                    .find(|row| Some(row.revision) == self.selected)
                    && let Some(path_index) = details(ui, zh, entry)
                {
                    event = Some(HistoryEvent::Diff {
                        revision: entry.revision,
                        path_index,
                    });
                }
            });
        });
        event
    }

    fn revisions(&mut self, ui: &mut Ui, rows: &[&LogEntry], zh: bool) {
        let mut index = rows
            .iter()
            .position(|row| Some(row.revision) == self.selected)
            .unwrap_or(0);
        let list_id = ui.make_persistent_id("revision");
        let focused = ui.memory(|m| m.has_focus(list_id.with(rows[index].revision)));
        let mut focus = false;
        if focused {
            ui.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    index = (index + 1).min(rows.len() - 1);
                    focus = true;
                } else if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    index = index.saturating_sub(1);
                    focus = true;
                }
            });
        }
        self.selected = Some(rows[index].revision);
        let line = ui.text_style_height(&TextStyle::Body);
        let height = line * 3.0 + 12.0;
        let mut table = TableBuilder::new(ui)
            .id_salt("revisions")
            .striped(false)
            .min_scrolled_height(0.0)
            .cell_margin(0.0)
            .column(Column::remainder().clip(true));
        if std::mem::take(&mut self.reveal) || focus {
            table = table.scroll_to_row(index, None);
        }
        table.body(|body| {
            body.rows(height, rows.len(), |mut row| {
                let i = row.index();
                let item = rows[i];
                row.set_selected(index == i);
                row.col(|ui| {
                    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
                    let response = ui.interact(rect, list_id.with(item.revision), Sense::click());
                    let title = format!("{}    {}", label(item), item.author);
                    let count = format!(
                        "{} · {} {}",
                        item.date.split('T').next().unwrap_or_default(),
                        item.paths.len(),
                        tr(zh, "项变更", "paths")
                    );
                    response.widget_info(|| {
                        WidgetInfo::selected(
                            Role::Button,
                            ui.is_enabled(),
                            i == index,
                            format!("{title}\n{}\n{count}", item.message),
                        )
                    });
                    if focus && i == index {
                        response.request_focus();
                    }
                    if response.clicked() {
                        self.selected = Some(item.revision);
                        response.request_focus();
                    }
                    let painter = ui.painter().with_clip_rect(rect);
                    if response.hovered() || response.has_focus() {
                        painter.rect_filled(rect, 2, ui.visuals().widgets.hovered.weak_bg_fill);
                    }
                    if i == index || response.has_focus() {
                        let edge = rect.left_top();
                        painter.line_segment(
                            [edge, rect.left_bottom()],
                            (5.0, ui.visuals().hyperlink_color),
                        );
                    }
                    let center = rect.left_center() + vec2(9.0, 0.0);
                    for (offset, text, style, color) in [
                        (
                            -line - 2.0,
                            title.as_str(),
                            TextStyle::Body,
                            ui.visuals().hyperlink_color,
                        ),
                        (
                            0.0,
                            item.message.lines().next().unwrap_or("—"),
                            TextStyle::Body,
                            ui.visuals().text_color(),
                        ),
                        (
                            line + 2.0,
                            count.as_str(),
                            TextStyle::Small,
                            ui.visuals().weak_text_color(),
                        ),
                    ] {
                        painter.text(
                            center + vec2(0.0, offset),
                            Align2::LEFT_CENTER,
                            text,
                            style.resolve(ui.style()),
                            color,
                        );
                    }
                });
            })
        });
    }
}

fn matching<'a>(entries: &'a [LogEntry], filter: &str) -> Vec<&'a LogEntry> {
    let term = filter.trim().to_lowercase();
    entries
        .iter()
        .filter(|row| {
            term.is_empty()
                || row
                    .commit
                    .as_ref()
                    .map_or_else(|| label(row).contains(&term), |id| id.contains(&term))
                || row.author.to_lowercase().contains(&term)
                || row.message.to_lowercase().contains(&term)
        })
        .collect()
}

fn details(ui: &mut Ui, zh: bool, row: &LogEntry) -> Option<usize> {
    let mut selected = None;
    ui.heading(label(row));
    if let Some(id) = &row.commit {
        ui.add(egui::Label::new(egui::RichText::new(id).monospace()).truncate())
            .on_hover_text(id);
    }
    ScrollArea::vertical()
        .id_salt(("log-message", row.revision))
        .max_height(ui.available_height() * 0.43)
        .show(ui, |ui| {
            ui.weak(format!("{}  ·  {}", row.author, row.date));
            ui.label(&row.message);
        });
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!(
            "{}  {}",
            tr(zh, "变更路径", "Changed paths"),
            row.paths.len()
        ));
        ui.weak(tr(zh, "选择路径查看差异", "Select a path to compare"));
    });
    if row.paths.is_empty() {
        ui.weak(tr(
            zh,
            "没有可见路径，访问权限可能受限。",
            "No paths visible. Access may be limited.",
        ));
        return None;
    }
    let height = ui.text_style_height(&TextStyle::Body) + 16.0;
    ScrollArea::both()
        .id_salt(("log-paths", row.revision))
        .auto_shrink([false, false])
        .show_rows(ui, height, row.paths.len(), |ui, visible| {
            for i in visible {
                let path = &row.paths[i];
                let label = path_label(zh, path);
                let color = match path.action.as_str() {
                    "A" if !ui.visuals().dark_mode => Color32::from_rgb(8, 121, 76),
                    "D" if !ui.visuals().dark_mode => Color32::from_rgb(191, 54, 68),
                    _ => ui.visuals().text_color(),
                };
                let text = RichText::new(label).color(color);
                if ui
                    .add(
                        egui::Button::new(text)
                            .frame(false)
                            .wrap_mode(egui::TextWrapMode::Extend)
                            .min_size(vec2(0.0, height)),
                    )
                    .clicked()
                {
                    selected = Some(i);
                }
            }
        });
    selected
}

fn path_label(zh: bool, path: &LogPath) -> String {
    let action = match path.action.as_str() {
        "A" => tr(zh, "新增", "Added"),
        "D" => tr(zh, "删除", "Deleted"),
        "M" => tr(zh, "修改", "Modified"),
        "R" if path.copy_from.is_some() && path.copy_revision.is_none() => {
            tr(zh, "重命名", "Renamed")
        }
        "R" => tr(zh, "替换", "Replaced"),
        _ => &path.action,
    };
    let source = if let Some(from) = &path.copy_from {
        let revision = path
            .copy_revision
            .map(|r| format!("@{r}"))
            .unwrap_or_default();
        format!("{from}{revision} → ")
    } else {
        String::new()
    };
    let suffix = if path.is_dir && !path.path.ends_with('/') {
        "/"
    } else {
        ""
    };
    format!("{action}    {source}{}{suffix}", path.path)
        .replace('\n', "⏎")
        .replace('\r', "␍")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_preserve_revision_and_source_identity() {
        let entries = [
            LogEntry {
                revision: 309,
                author: "Jin".into(),
                ..Default::default()
            },
            LogEntry {
                revision: 14,
                message: "修复\nHTTP".into(),
                ..Default::default()
            },
        ];
        for (term, rev) in [("r14", 14), ("jin", 309), (" 修复", 14), ("http", 14)] {
            assert_eq!(matching(&entries, term)[0].revision, rev);
        }
        assert!(matching(&entries, "missing").is_empty());
        let path = LogPath {
            path: "/b".into(),
            action: "A".into(),
            copy_from: Some("/a".into()),
            copy_revision: Some(8),
            is_dir: true,
        };
        assert!(path_label(false, &path).contains("/a@8 → /b/"));
    }
}
