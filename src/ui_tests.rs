//! Whole-window tests with real egui input, AccessKit and the desktop worker.
//! All commands target the fixture's own local repository.
use crate::{
    jobs::Workspace,
    platform::{Platform, Settings},
    state::{Desktop, Dialog, Tab},
    tests::{command, temp_root, tool},
    ui,
};
use egui::{
    Context, Event, ImeEvent, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Role, Vec2,
    accesskit::{Action, ActionData, ActionRequest, Node, NodeId, TreeId},
    pos2, vec2,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use vsctree_svn::{Entry, Snapshot, Status, WorkingCopy};

#[cfg(target_os = "macos")]
#[path = "ui_tests/keychain.rs"]
mod keychain;

#[path = "ui_tests/git.rs"]
mod git;

#[derive(Debug)]
struct Folder(PathBuf);
impl egui::DroppedFile for Folder {
    fn path(&self) -> &Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        panic!("Expected a path, not file contents")
    }
}

struct Window {
    app: Desktop,
    ctx: Context,
    size: Vec2,
    nodes: Vec<(NodeId, Node)>,
    focus: Option<NodeId>,
    _tmp: tempfile::TempDir,
}

impl Window {
    fn new(real: bool) -> Self {
        Self::with_executable(real.then(|| tool("svn")))
    }

    fn with_executable(exe: Option<PathBuf>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp_root(&temp);
        let ctx = Context::default();
        ui::configure(&ctx, None);
        ctx.enable_accesskit();
        let platform = Platform {
            exe: exe.unwrap_or_else(|| root.join("unused")),
            home: root.clone(),
        };
        let app = Desktop::new(
            platform,
            Settings::default(),
            "1.15.0".into(),
            ctx.clone(),
            None,
        );
        let mut window = Self {
            app,
            ctx,
            size: vec2(1280., 800.),
            nodes: vec![],
            focus: None,
            _tmp: temp,
        };
        window.idle();
        window
    }

    fn seed(&self) -> String {
        let root = &self.app.platform.home;
        command(root, "svnadmin", &["create", "repo"]);
        fs::create_dir_all(root.join("seed/src")).unwrap();
        for file in ["a.txt", "b.txt"] {
            fs::write(root.join("seed/src").join(file), "original\n").unwrap();
        }
        let url = url::Url::from_directory_path(root.join("repo"))
            .unwrap()
            .to_string();
        command(
            root,
            "svn",
            &["import", "--non-interactive", "-m", "Initial", "seed", &url],
        );
        url
    }

    fn open_changes(&mut self) -> PathBuf {
        let url = self.seed();
        let root = &self.app.platform.home;
        command(root, "svn", &["checkout", &url, "working"]);
        let wc = root.join("working");
        fs::write(wc.join("src/a.txt"), "change A\n").unwrap();
        fs::write(wc.join("src/b.txt"), "change B\n").unwrap();
        self.draw(RawInput {
            dropped_files: vec![Arc::new(Folder(wc.join("src")))],
            ..Default::default()
        });
        self.idle();
        assert_eq!(
            self.app
                .ws
                .as_ref()
                .expect("working copy not loaded")
                .wc
                .root,
            wc
        );
        assert!(self.app.session.checked.is_empty());
        wc
    }

    fn draw(&mut self, mut input: RawInput) {
        if let Some(reply) = self.app.worker.poll() {
            self.app.receive(reply);
        }
        input.screen_rect = Some(Rect::from_min_size(
            Pos2::ZERO,
            self.size / self.ctx.zoom_factor(),
        ));
        let mut output = self.ctx.run_ui(input, |ui| self.app.draw(ui));
        output.textures_delta.clear();
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        assert!(!primitives.is_empty());
        let update = output.platform_output.accesskit_update.unwrap();
        self.focus = Some(update.focus);
        self.nodes = update.nodes;
        // The platform excludes a hidden node and its entire subtree.
        if self.nodes.iter().any(|(_, node)| node.is_hidden()) {
            let children: std::collections::HashMap<_, _> = self
                .nodes
                .iter()
                .map(|(id, node)| (*id, node.children()))
                .collect();
            let mut stack: Vec<_> = self
                .nodes
                .iter()
                .filter_map(|(id, node)| node.is_hidden().then_some(*id))
                .collect();
            let mut hidden = std::collections::HashSet::new();
            while let Some(id) = stack.pop() {
                if hidden.insert(id)
                    && let Some(nodes) = children.get(&id)
                {
                    stack.extend_from_slice(nodes);
                }
            }
            self.nodes.retain(|(id, _)| !hidden.contains(id));
        }
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.draw(RawInput {
            events,
            ..Default::default()
        });
    }

    fn idle(&mut self) {
        let start = Instant::now();
        loop {
            self.frame(vec![]);
            if !self.app.worker.busy() {
                // egui sizes popups on the first pass and places them on the next.
                self.frame(vec![]);
                if !self.app.worker.busy() {
                    break;
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(45),
                "Worker timed out: {}",
                self.app.notice
            );
            thread::sleep(Duration::from_millis(8));
        }
    }

    fn element(&self, role: Role, text: &str) -> &(NodeId, Node) {
        self.nodes
            .iter()
            .filter(|(_, n)| {
                n.role() == role
                    && n.label()
                        .or(n.value())
                        .unwrap_or_default()
                        .starts_with(text)
            })
            .min_by_key(|(_, n)| {
                (
                    n.label().or(n.value()).unwrap_or_default().len(),
                    n.bounds().unwrap().x0 as i32,
                )
            })
            .unwrap_or_else(|| {
                panic!(
                    "No {role:?} {text} in {:?}; {}",
                    self.nodes
                        .iter()
                        .filter(|(_, n)| n.role() != Role::TextRun)
                        .map(|(_, n)| (n.role(), n.label().or(n.value())))
                        .filter(|(_, s)| s.is_some())
                        .collect::<Vec<_>>(),
                    self.app.notice
                )
            })
    }

    fn event(&mut self, node: NodeId, action: Action, data: Option<ActionData>) {
        self.frame(vec![Event::AccessKitActionRequest(ActionRequest {
            action,
            data,
            target_node: node,
            target_tree: TreeId::ROOT,
        })]);
        self.idle();
    }

    fn click(&mut self, role: Role, text: &str) {
        let (id, n) = self.element(role, text);
        assert!(!n.is_disabled(), "Disabled {text}");
        self.event(*id, Action::Click, None);
    }

    fn press(&mut self, label: &str) {
        self.click(Role::Button, label);
    }

    fn set_text(&mut self, role: Role, index: usize, text: &str) {
        let mut fields: Vec<_> = self
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == role && !n.is_disabled())
            .collect();
        fields.sort_by_key(|(_, n)| n.bounds().unwrap().y0 as i32);
        self.event(
            fields[index].0,
            Action::SetValue,
            Some(ActionData::Value(text.into())),
        );
    }

    fn point_at(&mut self, label: &str, button: PointerButton) {
        let bounds = self.element(Role::Button, label).1.bounds().unwrap();
        let pos = pos2(
            ((bounds.x0 + bounds.x1) * 0.5) as f32,
            ((bounds.y0 + bounds.y1) * 0.5) as f32,
        );
        self.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.idle();
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.draw(RawInput {
                events: vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            });
        }
        self.idle();
    }
}

#[test]
fn tree_expands_only_visible_branches_and_keeps_explicit_scope() {
    let mut ui = Window::new(true);
    let wc = ui.open_changes();
    let src = PathBuf::from("src");
    let nested = src.join("lib");
    let a = src.join("a.txt");
    fs::create_dir(wc.join(&nested)).unwrap();
    fs::write(wc.join(&nested).join("Extra.cs"), "class Extra {}\n").unwrap();
    fs::create_dir(wc.join("docs")).unwrap();
    fs::write(wc.join("docs/README.md"), "notes\n").unwrap();
    ui.press("刷新");
    ui.press("文件树");
    assert_eq!(ui.app.tree.len(), 2);
    ui.press("展开 src");
    ui.press(&format!("展开 {}", nested.display()));
    ui.press("展开 docs");
    assert_eq!(ui.app.tree.len(), 7);
    let left = |name| ui.element(Role::Button, name).1.bounds().unwrap().x0;
    assert!(left("a.txt") > left("src\n"));
    assert_eq!(left("lib\n"), left("a.txt"));
    assert!(left("Extra.cs") > left("lib\n"));
    ui.element(Role::Button, "Extra.cs");
    ui.element(Role::Button, "README.md");
    ui.click(Role::CheckBox, a.to_str().unwrap());
    ui.press("a.txt");
    assert_eq!(ui.app.session.focus.as_ref(), Some(&a));
    ui.press("折叠 src");
    assert_eq!(ui.app.tree.len(), 3);
    assert_eq!(ui.app.session.focus.as_ref(), Some(&src));
    ui.element(Role::Label, "已选隐藏 1");
    ui.element(Role::Button, "README.md");
    fs::write(wc.join(&nested).join("Later.cs"), "class Later {}\n").unwrap();
    ui.press("展开 src");
    ui.element(Role::Button, "Later.cs");
    ui.element(Role::Button, "Extra.cs");
    assert_eq!(ui.app.tree.len(), 8);
    ui.set_text(Role::TextInput, 0, "Later");
    ui.press("刷新");
    assert_eq!(ui.app.session.filter, "Later");
    ui.element(Role::Button, "Later.cs");
    ui.element(Role::Label, "已选隐藏 1");
    ui.press("提交  ");
    assert!(
        matches!(&ui.app.dialog, Some(Dialog::Choose(paths)) if paths == std::slice::from_ref(&a))
    );
    ui.press("取消");
    ui.press("本地改动");
    assert_eq!(ui.app.session.checked, [a].into());
}

#[test]
fn tree_refresh_does_not_reopen_a_replaced_branch() {
    let mut ui = Window::new(true);
    let wc = ui.open_changes();
    let url = ui.app.ws.as_ref().unwrap().wc.url.clone();
    fs::create_dir_all(wc.join("docs/sub")).unwrap();
    ui.press("文件树");
    ui.press("展开 docs");
    ui.press(&format!("展开 {}", Path::new("docs").join("sub").display()));
    ui.press("展开 src");
    assert_eq!(ui.app.tree.len(), 5);
    fs::rename(wc.join("docs"), wc.join("moved")).unwrap();
    command(&wc, "svn", &["checkout", &url, "docs"]);
    ui.press("刷新");
    assert!(!ui.app.failed, "{}", ui.app.notice);
    ui.element(Role::Button, "折叠 src");
    ui.element(Role::Button, "a.txt");
    assert!(
        ui.app
            .tree
            .iter()
            .any(|e| e.path == Path::new("docs") && e.boundary)
    );
    assert!(!ui.app.tree.iter().any(|e| e.path == Path::new("docs/src")));
    assert!(
        !ui.app
            .session
            .open_dirs
            .iter()
            .any(|p| p.starts_with("docs"))
    );
    fs::rename(wc.join("docs"), wc.join("other")).unwrap();
    fs::rename(wc.join("moved"), wc.join("docs")).unwrap();
    ui.press("刷新");
    ui.element(Role::Button, "展开 docs");
    assert!(!ui.app.tree.iter().any(|e| e.path == Path::new("docs/sub")));
}

#[test]
fn keyboard_disclosure_and_tree_state_are_per_working_copy() {
    let mut ui = Window::new(true);
    let wc = ui.open_changes();
    let home = ui.app.platform.home.clone();
    let url = ui.app.ws.as_ref().unwrap().wc.url.clone();
    command(&home, "svn", &["checkout", &url, "other"]);
    ui.press("文件树");
    ui.key(Key::ArrowDown, Modifiers::NONE);
    ui.key(Key::ArrowRight, Modifiers::NONE);
    ui.element(Role::Button, "折叠 src");
    ui.key(Key::ArrowRight, Modifiers::NONE);
    assert_eq!(
        ui.app.session.focus.as_deref(),
        Some(Path::new("src/a.txt"))
    );
    ui.key(Key::ArrowLeft, Modifiers::NONE);
    assert_eq!(ui.app.session.focus.as_deref(), Some(Path::new("src")));
    ui.key(Key::ArrowLeft, Modifiers::NONE);
    assert_eq!(ui.app.tree.len(), 1);
    ui.press("展开 src");
    ui.app.open(home.join("other"));
    ui.idle();
    ui.press("文件树");
    ui.element(Role::Button, "展开 src");
    assert_eq!(ui.app.tree.len(), 1);
    ui.app.open(wc.clone());
    ui.idle();
    ui.press("文件树");
    ui.element(Role::Button, "折叠 src");
    assert_eq!(ui.app.tree.len(), 3);
    ui.point_at("a.txt", PointerButton::Secondary);
    ui.point_at("仅提交此项", PointerButton::Primary);
    assert!(
        matches!(&ui.app.dialog, Some(Dialog::Choose(paths)) if paths == &[PathBuf::from("src/a.txt")])
    );
    ui.press("取消");
    // A nested checkout must not become expandable on refresh.
    command(&wc, "svn", &["checkout", &url, "nested"]);
    ui.press("刷新");
    assert!(
        ui.app
            .tree
            .iter()
            .any(|e| e.path == Path::new("nested") && e.boundary)
    );
    assert!(
        !ui.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("展开 nested"))
    );
}

#[test]
fn welcome_menu_checkout_and_locale() {
    let mut ui = Window::new(true);
    ui.press("English");
    assert!(ui.app.platform.load().unwrap().english);
    ui.point_at("VSCTree", PointerButton::Primary);
    ui.press("Toggle sidebar");
    assert!(ui.app.hide_sidebar);
    ui.press("Check out from repository");
    ui.key(Key::Escape, Modifiers::NONE);
    assert!(ui.app.dialog.is_none());

    let url = ui.seed().replacen("file:", "FiLe:", 1);
    let dest = ui.app.platform.home.join("new working copy");
    ui.press("Check out from repository");
    ui.set_text(Role::TextInput, 0, &url);
    ui.element(Role::Label, "Only use trusted local repositories");
    ui.set_text(Role::TextInput, 1, dest.to_str().unwrap());
    ui.press("Check out");
    assert_eq!(ui.app.ws.as_ref().unwrap().wc.root, dest);
    assert_eq!(
        fs::read_to_string(dest.join("src/a.txt")).unwrap(),
        "original\n"
    );
    ui.press("Settings");
    ui.press("简体中文");
    ui.press("完成");
    assert!(!ui.app.platform.load().unwrap().english);
    ui.element(Role::Button, "提交  0");
}

#[test]
fn same_named_working_copies_have_distinct_labels_and_selections() {
    let mut ui = Window::new(true);
    let url = ui.seed();
    let root = ui.app.platform.home.clone();
    for team in ["alpha", "beta"] {
        let path = root.join(team).join("project").join("trunk");
        fs::create_dir_all(&path).unwrap();
        command(&root, "svn", &["checkout", &url, path.to_str().unwrap()]);
        fs::write(path.join("src/a.txt"), team).unwrap();
        ui.app.open(path);
        ui.idle();
        if team == "alpha" {
            ui.key(Key::Space, Modifiers::NONE);
            ui.element(Role::Button, "提交  1");
        }
    }
    ui.element(Role::Button, "提交  0");
    let first = Path::new("alpha").join("project").join("trunk");
    let second = Path::new("beta").join("project").join("trunk");
    ui.element(Role::Button, second.to_str().unwrap());
    ui.press(first.to_str().unwrap());
    assert_eq!(ui.app.ws.as_ref().unwrap().wc.root, root.join(&first));
    ui.element(Role::Button, "提交  1");
    ui.app.forget(&root.join(second));
    ui.idle();
    ui.element(Role::Button, "trunk");
}

#[test]
fn checkout_focus_stays_visible_at_double_zoom() {
    for english in [true, false] {
        let mut ui = Window::new(false);
        ui.size = vec2(880., 560.);
        ui.ctx.set_zoom_factor(2.);
        ui.app.prefs.english = english;
        ui.app.checkout_dialog();
        ui.idle();
        ui.set_text(Role::TextInput, 0, "https://example.org/svn");
        ui.set_text(Role::TextInput, 1, "/example");
        let label = if english { "Check out" } else { "检出" };
        let submit = ui.element(Role::Button, label).0;
        ui.event(submit, Action::Focus, None);
        assert_eq!(ui.focus, Some(submit));
        let bounds = ui.element(Role::Button, label).1.bounds().unwrap();
        assert!(
            bounds.y0 >= 0. && bounds.y1 <= 280. && bounds.x0 >= 0. && bounds.x1 <= 440.,
            "Checkout button outside the window at 200%: {bounds:?}"
        );
        ui.key(Key::Tab, Modifiers::NONE);
        let address = ui
            .nodes
            .iter()
            .find(|(id, _)| Some(*id) == ui.focus)
            .unwrap();
        assert_eq!(address.1.role(), Role::TextInput);
        let bounds = address.1.bounds().unwrap();
        assert!(
            bounds.y0 >= 0. && bounds.y1 <= 280.,
            "URL field outside window after Tab: {bounds:?}"
        );
    }
}

#[test]
fn drop_filter_and_selective_commit() {
    let mut ui = Window::new(true);
    ui.press("English");
    let wc = ui.open_changes();
    ui.element(Role::Label, "Working copy r1");
    ui.press("Commit  0");
    ui.set_text(Role::MultilineTextInput, 0, "Must not submit");
    assert!(ui.element(Role::Button, "Review paths").1.is_disabled());
    assert_eq!(
        ui.element(Role::Button, "Review paths").1.description(),
        Some("Select at least one change.")
    );
    ui.set_text(Role::MultilineTextInput, 0, "");
    ui.press("Cancel");
    ui.press("b.txt");
    // macOS maps a Button carrying a toggle value to an AXCheckBox. A
    // preview must never announce the focused file as selected for commit.
    assert_eq!(ui.element(Role::Button, "b.txt").1.toggled(), None);
    assert_eq!(
        ui.app.session.focus.as_deref(),
        Some(Path::new("src/b.txt"))
    );
    assert!(ui.app.session.checked.is_empty());
    ui.click(
        Role::CheckBox,
        Path::new("src").join("a.txt").to_str().unwrap(),
    );
    ui.key(Key::F, Modifiers::COMMAND);
    ui.frame(vec![Event::Text("b.txt".into())]);
    ui.idle();
    assert_eq!(ui.app.session.filter, "b.txt");
    ui.element(Role::Label, "Hidden selected 1");

    ui.press("Commit  1");
    assert!(ui.element(Role::Button, "Review paths").1.is_disabled());
    ui.set_text(Role::MultilineTextInput, 0, "  \n ");
    assert!(ui.element(Role::Button, "Review paths").1.is_disabled());
    assert_eq!(
        ui.element(Role::Button, "Review paths").1.description(),
        Some("Enter a commit message.")
    );
    ui.set_text(Role::MultilineTextInput, 0, "Selective commit");
    ui.press("Review paths");
    assert!(
        matches!(&ui.app.dialog,Some(Dialog::Review{plan,..}) if plan.explicit==[PathBuf::from("src/a.txt")])
    );
    ui.press("Commit");
    assert_eq!(ui.app.last_commit, Some(2), "{}", ui.app.notice);
    ui.element(Role::Label, "Mixed r1–r2");
    assert_eq!(ui.app.ws.as_ref().unwrap().wc.revision, 1);
    assert!(ui.app.session.checked.is_empty());
    assert_eq!(
        command(&ui.app.platform.home, "svnlook", &["changed", "repo"]).trim(),
        "U   src/a.txt"
    );
    assert_eq!(
        command(
            &ui.app.platform.home,
            "svnlook",
            &["cat", "repo", "src/b.txt"]
        ),
        "original\n"
    );
    assert_eq!(fs::read(wc.join("src/b.txt")).unwrap(), b"change B\n");
    ui.press("History");
    assert!(ui.app.tab == Tab::History);
    assert_eq!(ui.app.history.view.selected(), Some(2));
    ui.press("Modified    /src/a.txt");
    assert!(
        matches!(&ui.app.history.diff,Some((title,..)) if title.contains("r2") && title.contains("/src/a.txt"))
    );
    ui.press("Unified");
    ui.press("Back to revisions");
    assert!(ui.app.history.diff.is_none());
}

#[test]
fn revert_context_menu_both_cancellations_and_confirmation() {
    let mut ui = Window::new(true);
    let wc = ui.open_changes();
    for at_final in [false, true] {
        ui.point_at("b.txt", PointerButton::Secondary);
        ui.element(Role::Button, "仅提交此项");
        ui.point_at("还原…", PointerButton::Primary);
        assert!(
            matches!(&ui.app.dialog,Some(Dialog::Review{plan,..}) if plan.explicit==[PathBuf::from("src/b.txt")])
        );
        if at_final {
            ui.press("继续…");
            ui.key(Key::Enter, Modifiers::NONE);
            assert!(
                ui.app.dialog.is_none(),
                "Return should cancel a final revert"
            );
        } else {
            ui.press("取消");
        }
        assert_eq!(fs::read(wc.join("src/b.txt")).unwrap(), b"change B\n");
    }
    ui.point_at("b.txt", PointerButton::Secondary);
    ui.point_at("还原…", PointerButton::Primary);
    ui.press("继续…");
    ui.press("确认还原");
    assert_eq!(fs::read(wc.join("src/b.txt")).unwrap(), b"original\n");
    assert_eq!(fs::read(wc.join("src/a.txt")).unwrap(), b"change A\n");
    assert_eq!(
        command(&ui.app.platform.home, "svnlook", &["youngest", "repo"]).trim(),
        "1"
    );
}

#[test]
fn csharp_binary_mime_renders_source_in_both_views() {
    let mut ui = Window::new(true);
    let wc = ui.open_changes();
    let path = wc.join("Player.cs");
    fs::write(&path, "class Player { int speed = 1; }\n").unwrap();
    command(&wc, "svn", &["add", "Player.cs"]);
    command(
        &wc,
        "svn",
        &[
            "propset",
            "svn:mime-type",
            "application/x-csharp",
            "Player.cs",
        ],
    );
    command(&wc, "svn", &["commit", "-m", "add C#", "Player.cs"]);
    fs::write(&path, "class Player { int speed = 2; }\n").unwrap();
    ui.press("刷新");
    ui.press("Player.cs");
    for view in ["统一", "左右"] {
        ui.press(view);
        for text in [
            "- class Player { int speed = 1; }",
            "+ class Player { int speed = 2; }",
        ] {
            assert!(
                ui.nodes
                    .iter()
                    .any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(text))),
                "missing {text}"
            );
        }
    }
    assert!(ui.app.session.checked.is_empty());
    assert_eq!(
        command(&wc, "svn", &["propget", "svn:mime-type", "Player.cs"]).trim(),
        "application/x-csharp"
    );
    fs::write(path, "class C {}\n".repeat(20_001)).unwrap();
    ui.press("刷新");
    ui.element(Role::Label, "文件超过预览上限");
    assert!(
        !ui.nodes
            .iter()
            .any(|(_, n)| n.label().or(n.value()) == Some("文件内容未变化"))
    );
}

#[test]
fn mixed_revisions_survive_reopen_and_refresh_until_update() {
    let mut ui = Window::new(true);
    let wc = ui.open_changes();
    ui.element(Role::Label, "工作副本 r1");
    command(&wc, "svn", &["commit", "-m", "only a", "src/a.txt"]);
    ui.press("刷新");
    ui.element(Role::Label, "混合版本 r1–r2");
    ui.app.open(wc.clone());
    ui.idle();
    ui.size = vec2(880., 560.);
    ui.ctx.set_zoom_factor(2.);
    ui.idle();
    let label = ui
        .element(Role::Label, "混合版本 r1–r2")
        .1
        .bounds()
        .unwrap();
    let notice = ui.element(Role::Label, "本地扫描完成").1.bounds().unwrap();
    assert!(
        notice.x1 <= label.x0 && label.x1 <= 440.,
        "{notice:?} {label:?}"
    );
    ui.ctx.set_zoom_factor(1.);
    ui.idle();
    ui.press("更新");
    ui.press("更新");
    ui.element(Role::Label, "工作副本 r2");
    ui.element(Role::Label, "已更新至 r2");
    assert_eq!(fs::read(wc.join("src/b.txt")).unwrap(), b"change B\n");
}

#[test]
fn compact_tree_keeps_the_first_row_clear_of_the_footer() {
    let mut ui = Window::new(true);
    ui.open_changes();
    ui.press("文件树");
    ui.size = vec2(880., 560.);
    ui.ctx.set_zoom_factor(2.);
    for english in [true, false] {
        ui.app.prefs.english = english;
        ui.idle();
        let label = if english { "Expand src" } else { "展开 src" };
        let toggle = ui.element(Role::Button, label).1.bounds().unwrap();
        let row = ui.element(Role::Button, "src\n").1.bounds().unwrap();
        let footer = ui
            .element(
                Role::Label,
                if english {
                    "Working copy r"
                } else {
                    "工作副本 r"
                },
            )
            .1
            .bounds()
            .unwrap();
        assert!(
            toggle.x1 <= row.x0 && row.y1 <= footer.y0 - 5.,
            "{toggle:?} {row:?} {footer:?}"
        );
    }
    ui.press("展开 src");
    ui.key(Key::ArrowDown, Modifiers::NONE);
    ui.key(Key::ArrowRight, Modifiers::NONE);
    let child = ui.element(Role::Button, "a.txt").1.bounds().unwrap();
    assert!(child.y1 <= 249., "{child:?}");
}

#[test]
fn compact_layout_switches_between_paths_and_diff() {
    let mut ui = Window::new(true);
    ui.open_changes();
    ui.size = vec2(880., 560.);
    ui.ctx.set_zoom_factor(2.);
    ui.idle();
    ui.press("b.txt");
    assert!(ui.app.compact_detail);
    ui.press("统一");
    ui.press("文件列表");
    assert!(!ui.app.compact_detail);
    ui.element(Role::Button, "b.txt");
}

#[test]
fn keyboard_navigation_and_ime_filter() {
    let mut ui = Window::new(true);
    ui.open_changes();
    ui.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(
        ui.app.session.focus.as_deref(),
        Some(Path::new("src/b.txt"))
    );
    ui.key(Key::Space, Modifiers::NONE);
    assert!(ui.app.session.checked.contains(Path::new("src/b.txt")));
    ui.key(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(
        ui.app.session.focus.as_deref(),
        Some(Path::new("src/a.txt"))
    );
    ui.key(Key::Enter, Modifiers::COMMAND);
    assert!(
        matches!(&ui.app.dialog,Some(Dialog::Choose(paths)) if paths==&[PathBuf::from("src/b.txt")])
    );
    ui.key(Key::Escape, Modifiers::NONE);
    assert!(ui.app.dialog.is_none());
    ui.key(Key::F, Modifiers::COMMAND);
    ui.frame(vec![Event::Ime(ImeEvent::Preedit {
        text: "zhong".into(),
        active_range_chars: None,
    })]);
    ui.frame(vec![Event::Ime(ImeEvent::Commit("中".into()))]);
    ui.key(Key::Enter, Modifiers::COMMAND);
    assert!(ui.app.dialog.is_none());
    assert_eq!(ui.app.session.filter, "中");
    ui.element(Role::Label, "没有匹配项");
    assert!(ui.app.tab == Tab::Changes);
}

#[test]
fn keyboard_context_menu_is_anchored_to_focused_row() {
    let mut ui = Window::new(true);
    ui.open_changes();
    ui.key(Key::ArrowDown, Modifiers::NONE);
    ui.key(Key::F10, Modifiers::SHIFT);
    ui.press("仅提交此项…");
    assert!(
        matches!(&ui.app.dialog,Some(Dialog::Choose(paths)) if paths==&[PathBuf::from("src/b.txt")])
    );
    ui.press("取消");
    assert!(ui.app.session.checked.is_empty());
}

#[test]
fn status_badges_keep_text_and_selection_separate() {
    let mut ui = many_changes();
    ui.app.ws.as_mut().unwrap().snapshot.entries.truncate(1);
    let mut entry = ui.app.ws.as_ref().unwrap().snapshot.entries[0].clone();
    for (status, code, cn, en) in [
        (Status::Modified, "M", "修改", "Modified"),
        (Status::Added, "A", "新增", "Added"),
        (Status::Deleted, "D", "删除", "Deleted"),
        (Status::Unversioned, "?", "未纳管", "Untracked"),
        (Status::Missing, "!", "缺失", "Missing"),
        (Status::Incomplete, "!", "未完成", "Incomplete"),
        (Status::Normal, "✓", "正常", "Normal"),
    ] {
        entry.status = status;
        ui.app.ws.as_mut().unwrap().snapshot.entries[0] = entry.clone();
        for zh in [false, true] {
            ui.app.prefs.english = !zh;
            ui.idle();
            let name = if zh { cn } else { en };
            let row = ui
                .element(Role::Button, "file-0000.txt")
                .1
                .bounds()
                .unwrap();
            let label = ui.element(Role::Label, name).1.bounds().unwrap();
            assert!(
                label.x0 >= row.x1 && label.y0 >= row.y0 + 18. && label.y1 <= row.y1 + 1.,
                "{row:?} {label:?}"
            );
            ui.element(
                Role::CheckBox,
                &format!("{} · {name}", entry.path.display()),
            );
            assert_eq!(ui::status_badge(&entry, zh).2, code);
        }
    }
    entry.props_modified = true;
    assert_eq!(ui::status_badge(&entry, true).2, "P");
    entry.moved_from = Some("from.txt".into());
    assert_eq!(ui::status_badge(&entry, false).2, "→");
    entry.moved_from = None;
    entry.moved_to = Some("to.txt".into());
    assert_eq!(ui::status_badge(&entry, false).2, "←");
    entry.boundary = true;
    assert_eq!(ui::status_badge(&entry, true).2, "X");
    entry.tree_conflicted = true;
    assert_eq!(ui::status_badge(&entry, false).2, "C");
    assert!(ui.app.session.checked.is_empty());
}

// Isolate UI cost from scanning and diff workers. This synthetic workspace
// never submits a write or accesses the network.
fn many_changes() -> Window {
    let mut ui = Window::new(false);
    ui.press("English");
    let entries: Vec<Entry> = (0..5000)
        .map(|i| Entry {
            stage: None,
            path: format!("folder-{:03}/file-{i:04}.txt", i / 100).into(),
            status: Status::Modified,
            revision: Some(1),
            is_dir: false,
            props_modified: false,
            props_conflicted: false,
            tree_conflicted: false,
            moved_from: None,
            moved_to: None,
            copied: false,
            locked: false,
            wc_locked: false,
            switched: false,
            boundary: false,
        })
        .collect();
    ui.app.session.focus = Some(entries.last().unwrap().path.clone());
    ui.app.ws = Some(Workspace {
        revisions: None,
        wc: WorkingCopy {
            git: None,
            root: ui.app.platform.home.join("example"),
            uuid: "fixture".into(),
            url: "file:///fixture".into(),
            repository_root: "file:///fixture".into(),
            relative_url: "^/".into(),
            revision: 1,
            format: 31,
            store_pristine: true,
        },
        snapshot: Snapshot {
            entries,
            conflicts: vec![],
            wc_locked: false,
            incomplete: false,
        },
        recovery: false,
    });
    ui.idle();
    ui
}

fn profile(ui: &mut Window, what: &str, input: impl Fn(usize) -> Vec<Event>) {
    const N: usize = 32;
    let mut times = [Duration::ZERO; N];
    for (i, elapsed) in times.iter_mut().enumerate() {
        let events = input(i);
        let start = Instant::now();
        ui.frame(events);
        *elapsed = start.elapsed();
    }
    times.sort_unstable();
    let median = (times[N / 2 - 1] + times[N / 2]) / 2;
    let p95 = times[(95 * N).div_ceil(100) - 1];
    println!("{what}, {N} frames, median {median:.3?}, p95 {p95:.3?}");
}

#[test]
fn virtualized_5000_changes_scroll_filter_and_review() {
    let mut ui = many_changes();
    let first = "folder-000/file-0000.txt";
    let first_node = &ui.element(Role::CheckBox, first).1;
    let first_bounds = first_node.bounds().unwrap();
    let pos = pos2(first_bounds.x0 as f32 + 5., first_bounds.y0 as f32 + 5.);
    let visible = ui
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::CheckBox)
        .count();
    println!("5000 changes produced {visible} checkboxes in the first viewport");
    assert!((1..30).contains(&visible));
    profile(&mut ui, "unselected", |_| vec![]);
    ui.press("Select eligible");
    assert_eq!(ui.app.session.checked.len(), 5000);
    let selected = &ui.element(Role::CheckBox, first).1;
    assert_eq!(selected.toggled(), Some(egui::accesskit::Toggled::True));
    profile(&mut ui, "scroll all selected", |_| {
        vec![
            Event::PointerMoved(pos),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., -98.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ]
    });
    assert!(!ui.nodes.iter().any(
        |(_, n)| n.role() == Role::CheckBox && n.label().is_some_and(|s| s.starts_with(first))
    ));
    ui.key(Key::F, Modifiers::COMMAND);
    ui.frame(vec![Event::Text("4999.txt".into())]);
    ui.idle();
    let last = "folder-049/file-4999.txt";
    ui.element(Role::Label, "Hidden selected 4999");
    ui.click(Role::CheckBox, last);
    assert!(!ui.app.session.checked.contains(Path::new(last)));
    assert_eq!(ui.app.session.checked.len(), 4999);
    profile(&mut ui, "filtered", |_| vec![]);
    ui.press("Commit  4999");
    assert!(
        matches!(&ui.app.dialog,Some(Dialog::Choose(paths)) if paths.len()==4999 && !paths.contains(&PathBuf::from(last)))
    );
    ui.element(Role::Label, "4999 / 5000");
    profile(&mut ui, "choose 4999", |_| vec![]);
    ui.press("Cancel");
    assert_eq!(ui.app.session.checked.len(), 4999);
}

#[test]
fn resize_and_zoom_keep_toolbar_and_workspace_state() {
    let mut ui = many_changes();
    ui.press("Select eligible");
    for (size, zoom) in [
        (vec2(880., 560.), 1.),
        (vec2(1280., 800.), 2.),
        (vec2(880., 560.), 2.),
        (vec2(1920., 1080.), 1.),
    ] {
        ui.size = size;
        ui.ctx.set_zoom_factor(zoom);
        ui.idle();
        assert_eq!(ui.app.last_size, Some([size.x, size.y]));
        ui.element(Role::Button, "VSCTree");
        ui.element(Role::Button, "Commit  5000");
        let mut buttons: Vec<_> = ui
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::Button)
            .filter_map(|(_, n)| Some((n.label()?, n.bounds()?)))
            .filter(|(_, rect)| rect.y0 < 36.)
            .collect();
        buttons.sort_by(|a, b| a.1.x0.total_cmp(&b.1.x0));
        assert!(
            buttons.len() >= 5,
            "Missing toolbar controls at {size:?} × {zoom}: {buttons:?}"
        );
        assert!(
            buttons
                .iter()
                .all(|(_, r)| r.x0 >= 0. && r.x1 <= f64::from(size.x / zoom) + 1.)
        );
        assert!(
            buttons.windows(2).all(|pair| pair[0].1.x1 <= pair[1].1.x0),
            "Overlapping toolbar controls at {size:?} × {zoom}: {buttons:?}"
        );
        assert_eq!(ui.app.session.checked.len(), 5000);
    }
    ui.press("Clear");
    assert!(ui.app.session.checked.is_empty());
}

#[test]
fn update_and_review_real_conflict_before_saving() {
    let mut ui = Window::new(true);
    ui.press("English");
    let wc = ui.open_changes();
    let root = ui.app.platform.home.clone();
    let url = ui.app.ws.as_ref().unwrap().wc.url.clone();
    command(&root, "svn", &["checkout", &url, "other"]);
    fs::write(root.join("other/src/a.txt"), "incoming\n").unwrap();
    command(
        &root,
        "svn",
        &["commit", "-m", "Edit in second copy", "other"],
    );
    ui.press("Update");
    ui.press("Update");
    assert_eq!(ui.app.ws.as_ref().unwrap().snapshot.conflicts.len(), 1);
    ui.element(Role::Label, "Working copy r2");
    assert!(
        ui.app
            .notice
            .starts_with("Updated to r2 · 1 unresolved conflict"),
        "{}",
        ui.app.notice
    );
    let file = wc.join("src/a.txt");
    let conflicted = fs::read(&file).unwrap();
    assert!(
        ui.element(Role::Button, "Review and resolve")
            .1
            .is_disabled()
    );
    assert_eq!(
        ui.element(Role::Button, "Review and resolve")
            .1
            .description(),
        Some("Resolve all blocks and remove remaining conflict markers.")
    );
    ui.press("Use local");
    assert_eq!(
        ui.element(Role::Button, "Review and resolve")
            .1
            .description(),
        Some("Confirm you reviewed the entire result.")
    );
    ui.click(Role::CheckBox, "I reviewed");
    ui.press("Review and resolve");
    ui.press("Cancel");
    assert_eq!(fs::read(&file).unwrap(), conflicted);
    ui.press("Review and resolve");
    ui.press("Save and resolve");
    assert_eq!(fs::read(&file).unwrap(), b"change A\n");
    assert!(ui.app.ws.as_ref().unwrap().snapshot.conflicts.is_empty());
    assert_eq!(command(&root, "svnlook", &["youngest", "repo"]).trim(), "2");
    assert_eq!(
        command(&root, "svnlook", &["cat", "repo", "src/a.txt"]),
        "incoming\n"
    );
}

#[test]
fn lab_failed_checkout_inspect_destination_closes_modal() {
    let mut ui = Window::new(true);
    ui.press("English");
    let url = ui.seed();
    let root = ui.app.platform.home.clone();
    command(&root, "svn", &["checkout", &url, "existing"]);
    let dest = root.join("existing");
    ui.press("Check out from repository");
    ui.set_text(Role::TextInput, 0, &url);
    ui.set_text(Role::TextInput, 1, dest.to_str().unwrap());
    ui.press("Check out");
    ui.press("Inspect destination");
    assert_eq!(ui.app.ws.as_ref().unwrap().wc.root, dest);
    assert!(
        ui.app.dialog.is_none(),
        "checkout modal still covers the opened working copy"
    );
}

#[test]
fn lab_commit_dialog_selection_and_message_survive_failed_submission() {
    let mut ui = Window::new(true);
    ui.press("English");
    let wc = ui.open_changes();
    ui.press("Commit  0");
    ui.click(
        Role::CheckBox,
        Path::new("src").join("b.txt").to_str().unwrap(),
    );
    ui.set_text(Role::MultilineTextInput, 0, "reviewed");
    ui.press("Review paths");
    fs::write(wc.join("src/b.txt"), "changed during review\n").unwrap();
    ui.press("Commit");
    assert!(matches!(ui.app.dialog, Some(Dialog::Notice(..))));
    assert_eq!(ui.app.session.draft, "reviewed");
    assert!(
        ui.app.session.checked.contains(Path::new("src/b.txt")),
        "selection lost"
    );
    assert!(!ui.app.session.checked.contains(Path::new("src/a.txt")));
    assert_eq!(
        command(&ui.app.platform.home, "svnlook", &["youngest", "repo"]).trim(),
        "1"
    );
}

#[test]
fn lab_history_uses_the_actual_copy_source_revision_and_text() {
    let mut ui = Window::new(true);
    let wc = ui.open_changes();
    command(&wc, "svn", &["commit", "-m", "newer source", "src/a.txt"]);
    command(
        &wc,
        "svn",
        &["copy", "-r", "1", "^/src/a.txt@1", "copy.txt"],
    );
    fs::write(wc.join("copy.txt"), "new contents\n").unwrap();
    command(&wc, "svn", &["commit", "-m", "copy from r1", "copy.txt"]);
    ui.app.history(".".into());
    ui.idle();
    let log = &ui.app.history.rows[0];
    let copy = &log.paths[0];
    assert_eq!((log.revision, copy.copy_revision), (3, Some(1)));
    ui.app.start(crate::jobs::Op::Revision(
        log.revision,
        vsctree_svn::LogPath {
            path: copy.path.clone(),
            action: copy.action.clone(),
            is_dir: copy.is_dir,
            copy_revision: copy.copy_revision,
            copy_from: copy.copy_from.clone(),
        },
    ));
    ui.idle();
    ui.element(Role::Label, "r1");
    for expected in ["- original", "+ new contents"] {
        assert!(
            ui.nodes.iter().any(|(_, n)| n
                .label()
                .or(n.value())
                .is_some_and(|text| text.contains(expected))),
            "missing {expected}"
        );
    }
}

#[test]
fn empty_files_show_direction_instead_of_no_change() {
    let mut ui = Window::new(true);
    let wc = ui.open_changes();
    for file in ["Gone.cs", "New.cs", "Blank.cs"] {
        fs::write(wc.join(file), b"").unwrap();
    }
    command(&wc, "svn", &["add", "Gone.cs", "New.cs"]);
    command(&wc, "svn", &["commit", "-m", "empty", "Gone.cs"]);
    command(&wc, "svn", &["delete", "Gone.cs"]);
    ui.press("刷新");
    for (file, label) in [
        ("Gone.cs", "删除空文件"),
        ("New.cs", "新增空文件"),
        ("Blank.cs", "空文件（未纳管）"),
    ] {
        ui.press(file);
        ui.element(Role::Label, label);
        assert!(
            !ui.nodes
                .iter()
                .any(|(_, node)| node.label() == Some("展开上下文"))
        );
        assert!(ui.app.session.checked.is_empty());
    }
}

#[test]
fn space_requires_a_visible_focused_path() {
    let mut ui = Window::new(true);
    ui.open_changes();
    // A refresh can restore a focus hidden by the current filter.
    ui.app.session.filter = "b.txt".into();
    ui.idle();
    ui.key(Key::Space, Modifiers::NONE);
    assert!(ui.app.session.checked.is_empty());
    ui.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(
        ui.app.session.focus.as_deref(),
        Some(Path::new("src/b.txt"))
    );
    ui.key(Key::Space, Modifiers::NONE);
    assert!(ui.app.session.checked.contains(Path::new("src/b.txt")));
}

#[test]
fn long_similar_paths_fit_selection_and_review_dialogs() {
    let mut ui = Window::new(true);
    let wc = ui.open_changes();
    let prefix = "SamePrefix".repeat(12);
    let suffixes = ["甲", "乙"];
    #[cfg(windows)]
    let suffixes = {
        // The Windows CLI may reject CJK paths on a non-CJK ANSI code page.
        // Keep the long common prefix and test both distinct suffixes there.
        let out = std::process::Command::new(tool("svn"))
            .current_dir(&wc)
            .args(["status", "--config-dir"])
            .arg(ui.app.platform.home.join("private-config"))
            .args(["--xml", "--", "甲乙.cs"])
            .output()
            .unwrap();
        if out.status.success() {
            suffixes
        } else {
            assert!(String::from_utf8_lossy(&out.stderr).contains("E721113"));
            ["A", "B"]
        }
    };
    let [file, other] = suffixes.map(|suffix| format!("{prefix}-{suffix}.cs"));
    for f in [&file, &other] {
        fs::write(wc.join("src").join(f), "class C {}\n").unwrap();
    }
    // Human-readable progress is in the console code page on Windows.
    // The application reads the actual paths back through XML.
    command(&wc, "svn", &["add", "--quiet", "--force", "src"]);
    ui.press("刷新");
    ui.press(&file);
    let path = Path::new("src").join(&file).display().to_string();
    ui.press("完整路径");
    ui.element(Role::Label, &path);
    ui.press("关闭");
    ui.key(Key::Space, Modifiers::NONE);
    ui.key(Key::Enter, Modifiers::COMMAND);
    let row = ui.element(Role::CheckBox, &path).1.bounds().unwrap();
    assert!(
        row.x0 >= 0. && row.x1 <= 1280. && row.y1 - row.y0 <= 30.,
        "{row:?}"
    );
    ui.set_text(Role::MultilineTextInput, 0, "Only first");
    ui.press("复核路径");
    ui.element(Role::Label, &path);
    assert!(matches!(&ui.app.dialog, Some(Dialog::Review { plan, .. })
        if plan.explicit == [PathBuf::from(path)]));
}

#[test]
fn commit_modal_rejects_background_accessibility_actions() {
    let mut ui = many_changes();
    let name = "folder-000/file-0000.txt";
    let background = ui.element(Role::CheckBox, name).0;
    let filter = ui.element(Role::TextInput, "Filter files").0;
    ui.press("Commit  0");
    assert!(
        ui.nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Dialog && n.is_modal())
    );
    assert!(
        !ui.nodes
            .iter()
            .any(|(id, _)| *id == background || *id == filter)
    );
    ui.event(background, Action::Click, None);
    assert!(
        ui.app.session.checked.is_empty(),
        "background checkbox changed"
    );
    ui.event(
        filter,
        Action::SetValue,
        Some(ActionData::Value("unexpected".into())),
    );
    assert!(
        ui.app.session.filter.is_empty(),
        "background filter changed"
    );
    assert_ne!(ui.element(Role::CheckBox, name).0, background);
    ui.click(Role::CheckBox, name);
    assert!(matches!(&ui.app.dialog, Some(Dialog::Choose(paths)) if paths.len() == 1));
    ui.press("Cancel");
    assert!(ui.app.session.checked.is_empty());
    ui.click(Role::CheckBox, name);
    assert_eq!(ui.app.session.checked.len(), 1);
}

#[test]
fn disabled_commit_controls_explain_why_in_both_languages() {
    let mut ui = many_changes();
    let name = "folder-000/file-0000.txt";
    ui.app.ws.as_mut().unwrap().snapshot.entries[0].status = Status::Unversioned;
    ui.idle();
    let reason = |ui: &Window, role, text: &str, expected: &str| {
        let node = &ui.element(role, text).1;
        assert!(node.is_disabled());
        assert_eq!(node.description(), Some(expected));
    };
    reason(
        &ui,
        Role::CheckBox,
        name,
        "Add this item to version control first.",
    );
    ui.press("Commit  0");
    reason(
        &ui,
        Role::CheckBox,
        name,
        "Add this item to version control first.",
    );
    ui.press("Cancel");
    ui.app.ws.as_mut().unwrap().recovery = true;
    ui.idle();
    reason(
        &ui,
        Role::Button,
        "Commit  0",
        "Check the previous write first.",
    );
    reason(&ui, Role::CheckBox, name, "Check the previous write first.");
    ui.app.prefs.english = false;
    ui.app.ws.as_mut().unwrap().recovery = false;
    ui.app.ws.as_mut().unwrap().snapshot.incomplete = true;
    ui.idle();
    reason(
        &ui,
        Role::Button,
        "提交  0",
        "请先更新，补齐未完成的工作副本。",
    );
    assert!(!ui.element(Role::Button, "更新").1.is_disabled());
    ui.app.ws.as_mut().unwrap().snapshot.wc_locked = true;
    ui.idle();
    reason(
        &ui,
        Role::Button,
        "更新",
        "工作副本有管理锁，请检查未完成的操作。",
    );
}

#[test]
fn scrolling_during_refresh_never_enables_writes() {
    let mut ui = many_changes();
    let name = "folder-000/file-0000.txt";
    let first = ui.element(Role::CheckBox, name).1.bounds().unwrap();
    let pos = pos2(first.x0 as f32 + 5., first.y0 as f32 + 5.);
    ui.app.stale = true;
    ui.idle();
    assert!(ui.element(Role::CheckBox, name).1.is_disabled());
    for _ in 0..4 {
        ui.frame(vec![
            Event::PointerMoved(pos),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., -200.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    ui.key(Key::Space, Modifiers::NONE);
    assert!(ui.app.session.checked.is_empty());
    assert!(
        !ui.nodes
            .iter()
            .any(|(_, n)| n.role() == Role::CheckBox
                && n.label().is_some_and(|s| s.starts_with(name)))
    );
    assert!(
        ui.nodes
            .iter()
            .any(|(_, n)| n.role() == Role::CheckBox && n.is_disabled())
    );
}

#[test]
fn keyboard_only_commit_review_selects_exactly_one_file() {
    let mut ui = Window::new(true);
    let wc = ui.open_changes();
    ui.key(Key::Space, Modifiers::NONE);
    ui.key(Key::Enter, Modifiers::COMMAND);
    let tab_to = |ui: &mut Window, role, label: &str| {
        for _ in 0..24 {
            let id = ui.element(role, label).0;
            if ui.focus == Some(id) {
                return;
            }
            ui.key(Key::Tab, Modifiers::NONE);
        }
        panic!("Keyboard could not reach {role:?} {label}");
    };
    tab_to(&mut ui, Role::MultilineTextInput, "");
    ui.frame(vec![Event::Text("键盘提交".into())]);
    ui.idle();
    assert_eq!(ui.app.session.draft, "键盘提交");
    tab_to(&mut ui, Role::Button, "复核路径");
    ui.key(Key::Enter, Modifiers::NONE);
    assert!(
        matches!(&ui.app.dialog, Some(Dialog::Review{plan,..}) if plan.explicit == [PathBuf::from("src/a.txt")])
    );
    tab_to(&mut ui, Role::Button, "确认提交");
    ui.key(Key::Enter, Modifiers::NONE);
    assert_eq!(ui.app.last_commit, Some(2), "{}", ui.app.notice);
    assert_eq!(
        command(&ui.app.platform.home, "svnlook", &["changed", "repo"]).trim(),
        "U   src/a.txt"
    );
    assert_eq!(fs::read(wc.join("src/b.txt")).unwrap(), b"change B\n");
}

#[test]
fn changing_account_clears_previous_password_and_consent() {
    let mut ui = Window::new(true);
    ui.press("从仓库检出");
    ui.set_text(Role::TextInput, 0, "https://localhost/svn/trunk");
    let Some(Dialog::Checkout { login, .. }) = ui.app.dialog.as_mut() else {
        panic!()
    };
    login.user = "first".into();
    login.pass = "test-password-for-first".to_owned().into();
    login.save = true;
    ui.idle();
    assert!(!ui.nodes.iter().any(|(_, n)| {
        n.label()
            .or(n.value())
            .is_some_and(|s| s.contains("test-password-for-first"))
    }));
    // Set the username using its own AccessKit node, not the password control.
    let id = ui.element(Role::TextInput, "first").0;
    ui.event(
        id,
        Action::SetValue,
        Some(ActionData::Value("second".into())),
    );
    let Some(Dialog::Checkout { login, .. }) = &ui.app.dialog else {
        panic!()
    };
    assert_eq!(login.user, "second");
    assert!(
        login.pass.is_empty(),
        "old password followed the changed account"
    );
    assert!(!login.save);
    ui.press("取消");
    assert!(ui.app.dialog.is_none() && ui.app.session.login.pass.is_empty());
}

#[test]
fn locked_credential_store_cancel_retry_and_single_use_consent() {
    use keyring::{
        Error, Result,
        credential::{Credential, CredentialBuilderApi},
        mock::MockCredential,
    };
    use std::{
        any::Any,
        process::Command,
        sync::atomic::{AtomicUsize, Ordering},
    };

    // keyring chooses its backend process-wide. Run this one fixture in a
    // separate test process, never requesting a real entry from the OS.
    const CHILD: &str = "VSCTREE_TEST_PRIVATE_STORE";
    if std::env::var_os(CHILD).is_none() {
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ui_tests::locked_credential_store_cancel_retry_and_single_use_consent",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    static REQUESTS: AtomicUsize = AtomicUsize::new(0);
    struct Store;
    impl CredentialBuilderApi for Store {
        fn build(&self, _: Option<&str>, service: &str, user: &str) -> Result<Box<Credential>> {
            assert!(service.starts_with("org.vsctree.svn."));
            assert_eq!(user, "fixture");
            let key = MockCredential::default();
            if REQUESTS.fetch_add(1, Ordering::SeqCst) < 2 {
                key.set_error(Error::NoStorageAccess(Box::new(std::io::Error::other(
                    "locked test store",
                ))));
            }
            Ok(Box::new(key))
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }
    keyring::set_default_credential_builder(Box::new(Store));
    let mut ui = many_changes();
    ui.app.ws.as_mut().unwrap().wc.url = "https://localhost/svn/test".into();
    let open = |ui: &mut Window| {
        ui.app.dialog = Some(Dialog::Login(ui.app.session.login.clone(), String::new()));
        ui.idle();
    };
    open(&mut ui);
    let Some(Dialog::Login(login, _)) = &mut ui.app.dialog else {
        panic!()
    };
    login.user = "fixture".into();
    login.pass = "session test string".to_string().into();
    ui.idle();
    ui.press("Apply");
    assert_eq!(REQUESTS.load(Ordering::SeqCst), 0);
    open(&mut ui);
    ui.press("Load saved password");
    ui.element(Role::Label, "Could not load the password");
    assert!(matches!(&ui.app.dialog, Some(Dialog::Login(_,error)) if !error.is_empty()));
    ui.press("Cancel");
    assert_eq!(REQUESTS.load(Ordering::SeqCst), 1);
    assert!(!ui.app.worker.busy());
    open(&mut ui);
    ui.click(Role::CheckBox, "Save in system credential store");
    ui.press("Apply");
    ui.element(Role::Label, "Password not saved");
    assert!(
        matches!(&ui.app.dialog, Some(Dialog::Login(login,error)) if !error.is_empty() && !login.save)
    );
    ui.press("Apply");
    assert!(ui.app.dialog.is_none());
    assert_eq!(REQUESTS.load(Ordering::SeqCst), 2);
    open(&mut ui);
    ui.click(Role::CheckBox, "Save in system credential store");
    ui.press("Apply");
    assert_eq!(REQUESTS.load(Ordering::SeqCst), 3);
    assert!(ui.app.dialog.is_none() && !ui.app.session.login.save);
    open(&mut ui);
    ui.press("Apply");
    assert_eq!(REQUESTS.load(Ordering::SeqCst), 3);
    ui.app.persist();
    let saved = fs::read_to_string(ui.app.platform.home.join("settings.json")).unwrap();
    assert!(!saved.contains("session test string"));
}

#[cfg(target_os = "macos")]
#[test]
fn kdiff3_bundle_preserves_manual_edits_until_import_and_final_review() {
    use std::os::unix::fs::PermissionsExt;
    let mut ui = Window::new(true);
    ui.press("English");
    let wc = ui.open_changes();
    let root = ui.app.platform.home.clone();
    let url = ui.app.ws.as_ref().unwrap().wc.url.clone();
    command(&root, "svn", &["checkout", &url, "other"]);
    fs::write(root.join("other/src/a.txt"), "incoming\n").unwrap();
    command(&root, "svn", &["commit", "-m", "second", "other"]);
    ui.press("Update");
    ui.press("Update");
    let file = wc.join("src/a.txt");
    let conflicted = fs::read(&file).unwrap();
    let tool = root.join("tools with spaces/KDiff3.app");
    let exe = tool.join("Contents/MacOS/kdiff3");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(
        &exe,
        r#"#!/bin/sh
set -eu
test "$1" = --auto
test "$2" = --config
test "$(cat "$4")" = original
test "$(cat "$5")" = "change A"
test "$(cat "$6")" = incoming
test "$7" = -o
test ! -e "$8"
printf 'review me\n' > "$8"
"#,
    )
    .unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    ui.app.prefs.external = Some(tool);
    ui.press("Use local");
    let edit = |ui: &mut Window| {
        ui.press("External tool");
        ui.press("Launch");
        assert!(!ui.app.failed, "{}", ui.app.notice);
        ui.element(Role::Label, "review me");
    };
    edit(&mut ui);
    ui.press("Keep draft");
    assert!(ui.app.notice.contains("Kept your draft"));
    let Some(crate::state::Detail::Merge(_, Some(editor))) = &ui.app.detail else {
        panic!()
    };
    assert_eq!(editor.result(), "change A\n");
    assert_eq!(fs::read(&file).unwrap(), conflicted);
    edit(&mut ui);
    ui.press("Import result");
    assert!(ui.app.notice.contains("Review the external result"));
    assert!(
        ui.element(Role::Button, "Review and resolve")
            .1
            .is_disabled()
    );
    assert_eq!(fs::read(&file).unwrap(), conflicted);
    ui.click(Role::CheckBox, "I reviewed");
    ui.press("Review and resolve");
    ui.press("Save and resolve");
    assert_eq!(fs::read(&file).unwrap(), b"review me\n");
    assert!(ui.app.ws.as_ref().unwrap().snapshot.conflicts.is_empty());
    assert_eq!(command(&root, "svnlook", &["youngest", "repo"]).trim(), "2");
}
