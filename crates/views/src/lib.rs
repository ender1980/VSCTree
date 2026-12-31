//! Reusable, stateful desktop views. All paths are display data. The owner
//! performs disk operations and validates the working copy before writes.

mod conflict;
mod diff;
mod history;

pub use conflict::ConflictView;
pub use diff::DiffView;
pub use history::HistoryView;

/// egui's disabled tooltips alone do not populate the AccessKit description.
pub fn explain_disabled(response: egui::Response, reason: &str) -> egui::Response {
    if response.enabled() {
        return response;
    }
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_description(reason));
    response.on_disabled_hover_text(reason)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictEvent {
    /// Ask the owner to preview `ConflictView::result()` and confirm separately.
    Review,
    /// Ask the owner to launch the configured merge tool.
    External,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogEntry {
    /// Full Git object ID. The numeric key only identifies a row in this query.
    pub commit: Option<String>,
    pub revision: u64,
    pub author: String,
    pub date: String,
    pub message: String,
    pub paths: Vec<LogPath>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogPath {
    pub path: String,
    pub action: String,
    pub copy_from: Option<String>,
    pub copy_revision: Option<u64>,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryEvent {
    /// Index into the original path list for the specified revision.
    Diff {
        revision: u64,
        path_index: usize,
    },
    LoadMore,
}

fn tr(zh: bool, cn: &'static str, en: &'static str) -> &'static str {
    if zh { cn } else { en }
}

#[cfg(test)]
mod render_tests {
    use super::*;
    use egui::{
        Context, Event, Pos2, RawInput, Rect, Ui,
        accesskit::{Action, ActionRequest, Node, NodeId, TreeId},
        vec2,
    };

    struct Frame(Vec<(NodeId, Node)>);

    impl Frame {
        fn render(ctx: &Context, events: Vec<Event>, draw: impl FnMut(&mut Ui)) -> Self {
            ctx.enable_accesskit();
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(780.0, 540.0))),
                    events,
                    ..Default::default()
                },
                draw,
            );
            output.textures_delta.clear();
            Self(output.platform_output.accesskit_update.unwrap().nodes)
        }

        fn find(&self, text: &str) -> &(NodeId, Node) {
            self.0
                .iter()
                .find(|(_, n)| {
                    n.role() != egui::Role::TextRun
                        && n.label().or(n.value()).is_some_and(|s| s.contains(text))
                })
                .unwrap_or_else(|| {
                    panic!(
                        "missing {text} in {:?}",
                        self.0
                            .iter()
                            .filter_map(|(_, n)| n.label().or(n.value()))
                            .collect::<Vec<_>>()
                    )
                })
        }

        fn click(&self, text: &str) -> Vec<Event> {
            vec![Event::AccessKitActionRequest(ActionRequest {
                target_tree: TreeId::ROOT,
                target_node: self.find(text).0,
                action: Action::Click,
                data: None,
            })]
        }
    }

    #[test]
    fn split_rows_are_aligned_and_virtualized() {
        let mut raw = "@@ -1,10002 +1,10002 @@\n-before\n+after\n".to_owned();
        raw.push_str(&format!(" {}\n", "long line ".repeat(120)));
        raw.push_str(&" context\n".repeat(10_000));
        let mut view = DiffView::unified(&raw);
        let ctx = Context::default();
        let frame = Frame::render(&ctx, vec![], |ui| view.show(ui, false));
        let left = frame.find("before").1.bounds().unwrap();
        let right = frame.find("after").1.bounds().unwrap();
        assert_eq!(left.y0, right.y0);
        assert!(left.x0 < 30.0 && right.x0 > 380.0, "{left:?} {right:?}");
        let long: Vec<_> = frame
            .0
            .iter()
            .filter(|(_, n)| {
                n.role() == egui::Role::Label
                    && n.label()
                        .or(n.value())
                        .is_some_and(|t| t.contains("long line"))
            })
            .filter_map(|(_, n)| n.bounds())
            .collect();
        assert!(long.iter().any(|r| r.x0 == left.x0 && r.width() > 780.0));
        assert!(long.iter().any(|r| r.x0 == right.x0 && r.width() > 780.0));
        assert!(frame.0.len() < 500);
        let unified = Frame::render(&ctx, frame.click("Unified"), |ui| view.show(ui, false));
        assert!(
            unified.find("before").1.bounds().unwrap().y0
                < unified.find("after").1.bounds().unwrap().y0
        );
    }

    #[test]
    fn history_selection_and_diff_event_use_real_revisions() {
        let mut view = HistoryView::default();
        let rows: Vec<_> = (1..=5_000)
            .rev()
            .map(|revision| LogEntry {
                revision: revision * 3,
                message: format!("Commit {revision}"),
                author: "Lin".to_owned(),
                paths: vec![LogPath {
                    path: format!("/file-{revision}"),
                    action: "M".into(),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .collect();
        let ctx = Context::default();
        let frame = Frame::render(&ctx, vec![], |ui| {
            view.show(ui, false, &rows, true);
        });
        assert_eq!(view.selected(), Some(15000));
        assert!(frame.0.len() < 500);
        let next = Frame::render(&ctx, frame.click("r14997"), |ui| {
            view.show(ui, false, &rows, true);
        });
        assert_eq!(view.selected(), Some(14997));
        let mut event = None;
        let frame = Frame::render(&ctx, next.click("/file-4999"), |ui| {
            event = view.show(ui, false, &rows, true);
        });
        assert_eq!(
            event,
            Some(HistoryEvent::Diff {
                revision: 14997,
                path_index: 0
            })
        );
        Frame::render(&ctx, frame.click("Load more"), |ui| {
            event = view.show(ui, false, &rows, true);
        });
        assert_eq!(event, Some(HistoryEvent::LoadMore));
    }

    #[test]
    fn conflict_requires_explicit_review_and_can_request_external_tools() {
        let working =
            "top\n<<<<<<< .mine\nlocal\n||||||| .r1\nbase\n=======\nincoming\n>>>>>>> .r2\n";
        let mut view = ConflictView::new("base", "local", "incoming", working);
        let ctx = Context::default();
        let frame = Frame::render(&ctx, vec![], |ui| {
            view.show(ui, true);
        });
        assert!(!view.ready());
        let after = Frame::render(&ctx, frame.click("采用传入"), |ui| {
            view.show(ui, true);
        });
        assert_eq!(view.result(), "top\nincoming\n");
        assert!(!view.ready());
        let frame = Frame::render(&ctx, after.click("我已检查"), |ui| {
            view.show(ui, true);
        });
        assert!(view.ready());
        let mut event = None;
        let after = Frame::render(&ctx, frame.click("复核并标记"), |ui| {
            event = view.show(ui, true);
        });
        assert_eq!(event, Some(ConflictEvent::Review));
        Frame::render(&ctx, after.click("外部工具"), |ui| {
            event = view.show(ui, true);
        });
        assert_eq!(event, Some(ConflictEvent::External));
    }
}
