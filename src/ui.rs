use crate::{
    jobs::{Op, expandable},
    state::{Desktop, Detail, Dialog, Tab, revision_label, t},
};
use egui::{
    Align, Button, Color32, Context, FontId, Frame, Key, Layout, Margin, Panel, RichText,
    ScrollArea, TextEdit, Ui, vec2,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use vsctree_svn::git::{Comparison, Operation, Stage};
use vsctree_svn::{Action, Entry, LogPath, Resolution, Status};
use vsctree_views::{ConflictEvent, HistoryEvent, explain_disabled};

pub const BLUE: Color32 = Color32::from_rgb(18, 97, 208);
pub const RED: Color32 = Color32::from_rgb(180, 46, 64);
pub const QUIET: Color32 = Color32::from_rgb(88, 105, 130);
const INK: Color32 = Color32::from_rgb(31, 46, 66);
const SURFACE: Color32 = Color32::from_rgb(244, 247, 251);
const ACTIVE: Color32 = Color32::from_rgb(222, 236, 255);
const GREEN: Color32 = Color32::from_rgb(11, 116, 75);
const ORANGE: Color32 = Color32::from_rgb(163, 84, 5);

pub fn configure(ctx: &Context, zoom: Option<f32>) {
    ctx.set_theme(egui::ThemePreference::Light);
    ctx.set_visuals(egui::Visuals::light());
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = vec2(8., 7.);
        style.spacing.button_padding = vec2(11., 6.);
        style.spacing.interact_size.y = 27.;
        style.visuals.panel_fill = Color32::WHITE;
        style.visuals.window_fill = Color32::WHITE;
        style.visuals.faint_bg_color = SURFACE;
        style.visuals.text_edit_bg_color = Some(Color32::from_rgb(237, 242, 249));
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(237, 241, 247);
        style.visuals.widgets.noninteractive.fg_stroke.color = INK;
        style.visuals.widgets.inactive.fg_stroke.color = INK;
        style.visuals.selection.bg_fill = ACTIVE;
        style.visuals.selection.stroke.color = BLUE;
        style.visuals.hyperlink_color = BLUE;
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(14.));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(14.));
        style
            .text_styles
            .insert(egui::TextStyle::Heading, FontId::proportional(20.));
    });
    if let Some(z) = zoom {
        ctx.set_zoom_factor(z.clamp(0.8, 2.0))
    }
}
pub fn action(ui: &mut Ui, title: impl Into<String>, ok: bool, color: Color32) -> bool {
    action_button(ui, title, ok, color).clicked()
}
fn action_button(
    ui: &mut Ui,
    title: impl Into<String>,
    ok: bool,
    color: Color32,
) -> egui::Response {
    ui.add_enabled(
        ok,
        Button::new(RichText::new(title.into()).color(Color32::WHITE).strong())
            .fill(color)
            .min_size(vec2(74., 29.)),
    )
}
pub fn guarded_action(
    ui: &mut Ui,
    title: impl Into<String>,
    blocker: Option<&str>,
    color: Color32,
) -> bool {
    let button = action_button(ui, title, blocker.is_none(), color);
    if let Some(reason) = blocker {
        explain_disabled(button, reason);
        false
    } else {
        button.clicked()
    }
}
pub fn stage_label(e: &Entry, zh: bool) -> &'static str {
    match e.stage {
        Some(Stage::Staged) => t(zh, "已暂存", "Staged"),
        Some(Stage::Unstaged) => t(zh, "未暂存", "Unstaged"),
        Some(Stage::Partial) => t(zh, "部分暂存", "Partially staged"),
        None if e.conflicted() => t(zh, "冲突", "Conflict"),
        None if e.status == Status::Unversioned => t(zh, "未跟踪", "Untracked"),
        None => "",
    }
}
pub fn commit_blocker(e: &Entry, zh: bool, git: bool) -> Option<&'static str> {
    if e.committable() {
        return None;
    }
    Some(if e.conflicted() {
        t(zh, "请先解决冲突。", "Resolve this conflict first.")
    } else if e.boundary || e.switched || e.status == Status::External {
        t(
            zh,
            "不能跨工作副本或切换路径提交。",
            "Cannot commit across working copies or switched paths.",
        )
    } else if e.stage == Some(Stage::Partial) {
        t(
            zh,
            "此项有两份改动。请先暂存全部或取消暂存。",
            "Stage the whole file or unstage it before committing.",
        )
    } else if e.wc_locked {
        t(
            zh,
            "路径有管理锁，请检查未完成的操作。",
            "Path locked. Check for unfinished operations.",
        )
    } else if e.copied && e.moved_from.is_none() {
        t(
            zh,
            "当前不支持提交独立复制项。",
            "Committing standalone copies is unsupported.",
        )
    } else {
        match e.status {
            Status::Unversioned if git => t(zh, "请先暂存新文件。", "Stage this new file first."),
            Status::Unversioned => t(
                zh,
                "请先加入版本控制。",
                "Add this item to version control first.",
            ),
            Status::Missing => t(
                zh,
                "文件缺失，请先恢复或安排删除。",
                "Restore the missing item or schedule deletion first.",
            ),
            Status::Normal => t(
                zh,
                "此项没有可提交的改动。",
                "No changes to commit for this item.",
            ),
            Status::Incomplete => t(
                zh,
                "请先更新，补齐此项。",
                "Update this incomplete item first.",
            ),
            _ => t(
                zh,
                "当前状态不支持提交，请检查路径。",
                "Cannot commit this status. Check the path.",
            ),
        }
    })
}
fn panel(bg: Color32, x: i8, y: i8) -> Frame {
    Frame::new().fill(bg).inner_margin(Margin::symmetric(x, y))
}
fn title(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
// A checkout often ends in "trunk". Include just enough parent components
// to distinguish it from every other recent root without touching the disk.
fn root_title(path: &Path, recent: &[PathBuf]) -> String {
    let common = recent
        .iter()
        .filter(|other| other.as_path() != path && other.file_name() == path.file_name())
        .map(|other| {
            path.components()
                .rev()
                .zip(other.components().rev())
                .take_while(|(left, right)| left == right)
                .count()
        })
        .max()
        .unwrap_or(0);
    if common == 0 {
        return title(path);
    }
    path.ancestors()
        .nth(common + 1)
        .and_then(|prefix| path.strip_prefix(prefix).ok())
        .unwrap_or(path)
        .display()
        .to_string()
}
// Keep both the beginning and the distinguishing suffix visible. Only the
// painted label is shortened. Callers retain full paths for input and access.
pub fn fit_path(ui: &Ui, name: &str, font: FontId, width: f32) -> String {
    let fits = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.into(), font.clone(), INK)
            .size()
            .x
            <= width
    };
    if fits(name) {
        return name.into();
    }
    let indices: Vec<_> = name
        .char_indices()
        .map(|(i, _)| i)
        .chain([name.len()])
        .collect();
    let shortened = |n: usize| {
        let first = n / 3;
        let last = indices.len() - 1 - (n - first);
        format!("{}…{}", &name[..indices[first]], &name[indices[last]..])
    };
    let mut low = 0;
    let mut high = indices.len() - 1;
    while high > low + 1 {
        let mid = (low + high) / 2;
        if fits(&shortened(mid)) {
            low = mid;
        } else {
            high = mid;
        }
    }
    shortened(low)
}
pub fn status(e: &Entry, zh: bool) -> (&'static str, Color32) {
    let (name, color, _) = status_badge(e, zh);
    (name, color)
}

// Match the order of the localized status, including conflict and move
// overrides. The glyph is decorative, the text remains accessible.
pub(crate) fn status_badge(e: &Entry, zh: bool) -> (&'static str, Color32, &'static str) {
    if e.conflicted() {
        return (t(zh, "冲突", "Conflict"), ORANGE, "C");
    }
    if e.boundary || e.switched {
        return (t(zh, "边界", "Boundary"), QUIET, "X");
    }
    if e.moved_from.is_some() {
        return (t(zh, "移入", "Moved to"), BLUE, "→");
    }
    if e.moved_to.is_some() {
        return (t(zh, "移出", "Moved from"), BLUE, "←");
    }
    match e.status {
        Status::Normal if e.props_modified => (t(zh, "属性", "Props"), BLUE, "P"),
        Status::Normal => (t(zh, "正常", "Normal"), QUIET, "✓"),
        Status::Modified => (t(zh, "修改", "Modified"), BLUE, "M"),
        Status::Added => (t(zh, "新增", "Added"), GREEN, "A"),
        Status::Deleted => (t(zh, "删除", "Deleted"), RED, "D"),
        Status::Unversioned => (t(zh, "未纳管", "Untracked"), QUIET, "?"),
        Status::Incomplete => (t(zh, "未完成", "Incomplete"), ORANGE, "!"),
        Status::Missing => (t(zh, "缺失", "Missing"), RED, "!"),
        Status::Conflicted => (t(zh, "冲突", "Conflict"), ORANGE, "C"),
        Status::Replaced => (t(zh, "替换", "Replaced"), ORANGE, "R"),
        Status::Obstructed => (t(zh, "阻挡", "Obstructed"), ORANGE, "~"),
        Status::Ignored => (t(zh, "忽略", "Ignored"), QUIET, "I"),
        Status::External => (t(zh, "外部", "External"), QUIET, "X"),
        Status::Unknown => (t(zh, "未知", "Unknown"), QUIET, "?"),
    }
}

impl eframe::App for Desktop {
    #[cfg(feature = "ui-smoke")]
    fn raw_input_hook(&mut self, _: &Context, input: &mut egui::RawInput) {
        self.probe.inject(input);
    }
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if let Some(response) = self.worker.poll() {
            self.receive(response)
        }
        if self.worker.writing() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.fail(
                t(
                    self.zh(),
                    "正在写入，完成后再关闭窗口",
                    "A write is in progress. Close the window after completion.",
                )
                .into(),
            );
        }
    }
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.draw(ui);
        #[cfg(feature = "ui-smoke")]
        {
            crate::smoke::capture(self, ui.ctx());
            crate::smoke::probe(self, ui.ctx());
        }
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.prefs.window = self.last_size;
        self.persist();
    }
}
enum RowAction {
    Preview,
    Folder,
    ToggleFolder,
    History,
    Commit,
    Revert,
    Delete,
    Move,
    Add,
    Stage,
    Unstage,
}

const DISCLOSURE_WIDTH: f32 = 19.;
fn disclosure(ui: &mut Ui, path: &str, open: bool, zh: bool) -> bool {
    let verb = if open {
        t(zh, "折叠", "Collapse")
    } else {
        t(zh, "展开", "Expand")
    };
    let name = format!("{verb} {path}");
    let (rect, button) = ui.allocate_exact_size(vec2(DISCLOSURE_WIDTH, 30.), egui::Sense::click());
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &name));
    ui.ctx()
        .accesskit_node_builder(button.id, |node| node.set_expanded(open));
    if button.hovered() || button.has_focus() {
        ui.painter().rect_filled(rect, 4., ACTIVE);
    }
    let center = rect.center();
    let (a, b) = if open {
        (vec2(4., 0.), vec2(0., 2.))
    } else {
        (vec2(0., 4.), vec2(2., 0.))
    };
    ui.painter().line(
        vec![center - a - b, center + b, center + a - b],
        (
            1.6,
            if button.has_focus() || button.hovered() {
                BLUE
            } else {
                QUIET
            },
        ),
    );
    button.on_hover_text(name).clicked()
}

impl Desktop {
    pub fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if self.first_frame {
            self.first_frame = false;
            if let Some(path) = self.startup.take() {
                self.open(path)
            }
        }
        let rect = ctx.content_rect();
        let factor = ctx.zoom_factor();
        self.last_size = Some([rect.width() * factor, rect.height() * factor]);
        if self.worker.busy() {
            ctx.request_repaint_after(Duration::from_millis(100))
        }
        if self.dialog.is_none() && !self.worker.writing() {
            if let Some(path) =
                ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()))
            {
                self.open(path)
            }
            self.shortcuts(&ctx);
        }
        // The modal has its own layer. Keep its input out of the underlying
        // controls, including direct AccessKit clicks and text replacements.
        let modal_events = self.dialog.is_some().then(|| {
            let opacity = ui.opacity();
            ui.disable();
            ui.set_opacity(opacity);
            ctx.input_mut(|input| std::mem::take(&mut input.events))
        });
        Panel::top("toolbar")
            .exact_size(42.)
            .resizable(false)
            .frame(panel(Color32::WHITE, 14, 6))
            .show(ui, |ui| self.toolbar(ui));
        Panel::bottom("footer")
            .exact_size(31.)
            .resizable(false)
            .frame(panel(SURFACE, 12, 3))
            .show(ui, |ui| self.footer(ui));
        if !self.hide_sidebar && ui.available_width() >= 840. {
            Panel::left("navigation")
                .resizable(true)
                .size_range(152.0..=320.0)
                .default_size(190.)
                .frame(panel(SURFACE, 11, 14))
                .show(ui, |ui| self.sidebar(ui));
        }
        let stacked = ui.available_width() < 660.;
        if self.ws.is_some() && self.tab != Tab::History && !stacked {
            Panel::left("files")
                .size_range(210.0..=450.)
                .default_size(284.)
                .resizable(true)
                .frame(panel(Color32::from_rgb(251, 252, 254), 10, 12))
                .show(ui, |ui| self.files(ui));
        }
        egui::CentralPanel::default()
            .frame(panel(Color32::WHITE, 16, 14))
            .show(ui, |ui| {
                if self.ws.is_none() {
                    ScrollArea::vertical()
                        .id_salt("welcome")
                        .show(ui, |ui| self.welcome(ui));
                } else if self.tab == Tab::History {
                    self.show_history(ui)
                } else if stacked {
                    let zh = self.zh();
                    ui.horizontal(|ui| {
                        ui.selectable_value(
                            &mut self.compact_detail,
                            false,
                            t(zh, "文件列表", "File list"),
                        );
                        ui.add_enabled_ui(self.session.focus.is_some(), |ui| {
                            ui.selectable_value(
                                &mut self.compact_detail,
                                true,
                                t(zh, "差异与冲突", "Diff and conflicts"),
                            );
                        });
                    });
                    if self.compact_detail && self.session.focus.is_some() {
                        ScrollArea::vertical()
                            .id_salt("compact-detail")
                            .show(ui, |ui| self.show_detail(ui));
                    } else {
                        self.files(ui);
                    }
                } else {
                    self.show_detail(ui)
                }
            });
        if let Some(events) = modal_events {
            ctx.input_mut(|input| input.events = events);
        }
        if self.dialog.is_some() {
            ctx.accesskit_node_builder(ui.unique_id(), |node| node.set_hidden());
        }
        self.dialogs(&ctx);
    }
    fn shortcuts(&mut self, ctx: &Context) {
        let command = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, key));
        if command(Key::O) {
            self.pick_open()
        }
        if self.ws.is_none() {
            return;
        }
        if command(Key::R) {
            self.start(Op::Refresh)
        }
        if command(Key::F) {
            self.compact_detail = false;
            self.filter_focus = true
        }
        if !ctx.egui_wants_keyboard_input() && command(Key::Enter) {
            self.choose(self.session.checked.iter().cloned().collect())
        }
    }
    fn pick_open(&mut self) {
        if let Some(p) = rfd::FileDialog::new()
            .set_title(t(
                self.zh(),
                "打开 Git 或 SVN 工作副本",
                "Open a Git or SVN working copy",
            ))
            .pick_folder()
        {
            self.open(p)
        }
    }
    fn toolbar(&mut self, ui: &mut Ui) {
        let zh = self.zh();
        let compact = ui.available_width() < 530.;
        if compact {
            ui.spacing_mut().button_padding.x = 5.;
            ui.spacing_mut().item_spacing.x = 4.;
        }
        ui.horizontal_centered(|ui| {
            ui.add_enabled_ui(!self.worker.writing(), |ui| {
                ui.menu_button(
                    RichText::new("VSCTree").size(18.).color(BLUE).strong(),
                    |ui| {
                        if ui
                            .button(t(zh, "打开工作副本…", "Open working copy…"))
                            .clicked()
                        {
                            ui.close();
                            self.pick_open()
                        }
                        if ui.button(t(zh, "从仓库检出…", "Check out…")).clicked() {
                            ui.close();
                            self.checkout_dialog()
                        }
                        if ui
                            .button(t(zh, "克隆 Git 仓库…", "Clone Git repository…"))
                            .clicked()
                        {
                            ui.close();
                            self.git_create(true)
                        }
                        if ui
                            .button(t(zh, "新建 Git 仓库…", "New Git repository…"))
                            .clicked()
                        {
                            ui.close();
                            self.git_create(false)
                        }
                        if !self.prefs.recent.is_empty() {
                            let mut open = None;
                            ui.menu_button(
                                t(zh, "最近的工作副本", "Recent working copies"),
                                |ui| {
                                    ScrollArea::vertical().max_height(182.).show(ui, |ui| {
                                        for path in &self.prefs.recent {
                                            if ui
                                                .button(root_title(path, &self.prefs.recent))
                                                .on_hover_text(path.display().to_string())
                                                .clicked()
                                            {
                                                ui.close();
                                                open = Some(path.clone());
                                            }
                                        }
                                    });
                                },
                            );
                            if let Some(path) = open {
                                self.open(path)
                            }
                        }
                        ui.separator();
                        self.nav(ui);
                        if ui
                            .button(t(zh, "显示或隐藏侧栏", "Toggle sidebar"))
                            .clicked()
                        {
                            ui.close();
                            self.hide_sidebar = !self.hide_sidebar
                        }
                        if ui.button(t(zh, "偏好设置…", "Preferences…")).clicked() {
                            ui.close();
                            self.dialog = Some(Dialog::Options)
                        }
                    },
                );
            });
            if !compact && let Some(ws) = &self.ws {
                let label = format!(
                    "{}   /   {}",
                    root_title(&ws.wc.root, &self.prefs.recent),
                    ws.wc.relative_url.trim_start_matches("^/")
                );
                let width = (ui.available_width() - if zh { 360. } else { 420. }).max(35.);
                ui.add_sized(
                    [width.min(460.), 26.],
                    egui::Label::new(RichText::new(label.trim_end_matches("   /   ")).strong())
                        .truncate(),
                )
                .on_hover_text(ws.wc.root.display().to_string());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.ws.is_none() {
                    if ui.button(if zh { "English" } else { "简体中文" }).clicked() {
                        self.prefs.english = zh;
                        self.persist()
                    }
                    return;
                }
                if guarded_action(
                    ui,
                    format!(
                        "{}  {}",
                        t(zh, "提交", "Commit"),
                        self.session.checked.len()
                    ),
                    self.write_blocker(),
                    BLUE,
                ) {
                    self.choose(self.session.checked.iter().cloned().collect())
                }
                if self.git().is_some() {
                    ui.add_enabled_ui(self.writable(), |ui| {
                        ui.menu_button(
                            if compact {
                                "Git"
                            } else {
                                t(zh, "Git 操作", "Git")
                            },
                            |ui| {
                                let g = self.git().unwrap();
                                ui.strong(format!(
                                    "Git · {}",
                                    g.branch.as_deref().unwrap_or("HEAD")
                                ));
                                if let Some(up) = &g.upstream {
                                    ui.weak(format!("{up}    ↑{}  ↓{}", g.ahead, g.behind));
                                }
                                let can_sync = g.origin && g.branch.is_some() && !g.merging;
                                let author = g.author.clone();
                                let fetch = g.fetch_url.is_some();
                                let push = g.push_url.is_some() && g.head.is_some();
                                if ui.button(t(zh, "管理分支…", "Branches…")).clicked() {
                                    self.dialog = Some(Dialog::GitBranch(String::new()));
                                    ui.close();
                                }
                                if ui.button(t(zh, "提交身份…", "Commit identity…")).clicked() {
                                    let (name, email) = author.as_deref()
                                        .and_then(|a| a.strip_suffix('>'))
                                        .and_then(|a| a.rsplit_once(" <"))
                                        .unwrap_or_default();
                                    self.dialog = Some(Dialog::GitIdentity(name.into(), email.into()));
                                    ui.close();
                                }
                                ui.separator();
                                for (label, op) in [
                                    (t(zh, "获取远端…", "Fetch…"), Operation::Fetch),
                                    (
                                        t(zh, "拉取（仅快进）…", "Pull (fast-forward)…"),
                                        Operation::Pull,
                                    ),
                                    (
                                        t(zh, "推送当前分支…", "Push current branch…"),
                                        Operation::Push,
                                    ),
                                ] {
                                    let enabled = can_sync && if op == Operation::Push { push } else { fetch };
                                    if ui.add_enabled(enabled, Button::new(label)).clicked() {
                                        self.dialog = Some(Dialog::GitConfirm(op));
                                        ui.close();
                                    }
                                }
                                if !can_sync || !fetch || !push {
                                    ui.weak(t(
                                        zh,
                                        "同步需要已提交的分支和单个本地或 HTTPS 地址。",
                                        "Sync needs a committed branch and a single local or HTTPS URL.",
                                    ));
                                }
                            },
                        );
                    });
                } else {
                    let update =
                        ui.add_enabled(self.can_update(), Button::new(t(zh, "更新", "Update")));
                    if let Some(reason) = self.update_blocker() {
                        explain_disabled(update, reason);
                    } else if update.clicked() {
                        self.dialog = Some(Dialog::Update)
                    }
                }
                if ui
                    .add_enabled(
                        !self.worker.writing(),
                        Button::new(t(zh, "刷新", "Refresh")),
                    )
                    .clicked()
                {
                    self.start(Op::Refresh)
                }
                if ui
                    .add_enabled(
                        !self.worker.opening() && !self.worker.writing(),
                        Button::new(t(zh, "设置", "Settings")),
                    )
                    .clicked()
                {
                    self.dialog = Some(Dialog::Options)
                }
            });
        });
    }
    fn nav(&mut self, ui: &mut Ui) {
        let zh = self.zh();
        ui.add_enabled_ui(self.ready(), |ui| {
            for (tab, label) in [
                (Tab::Changes, t(zh, "本地改动", "Changes")),
                (Tab::Tree, t(zh, "文件树", "Files")),
                (Tab::History, t(zh, "提交历史", "History")),
            ] {
                let text = if tab == Tab::Changes {
                    format!(
                        "{label}    {}",
                        self.ws.as_ref().map_or(0, |w| w.snapshot.entries.len())
                    )
                } else {
                    label.into()
                };
                if ui
                    .add_sized(
                        [ui.available_width(), 33.],
                        Button::selectable(self.tab == tab, RichText::new(text).strong()),
                    )
                    .clicked()
                {
                    match tab {
                        Tab::Changes => self.changes(),
                        Tab::Tree => self.folder(".".into()),
                        Tab::History => self.history(".".into()),
                    }
                }
            }
        });
    }
    fn sidebar(&mut self, ui: &mut Ui) {
        let zh = self.zh();
        ui.colored_label(QUIET, t(zh, "工作区", "Workspace"));
        self.nav(ui);
        ui.add_space(10.);
        ui.separator();
        ui.add_space(6.);
        ui.colored_label(QUIET, t(zh, "工作副本", "Working copies"));
        let mut open = None;
        let mut remove = None;
        ui.add_enabled_ui(!self.worker.writing(), |ui| {
            ScrollArea::vertical()
                .id_salt("roots")
                .max_height((ui.available_height() - 155.).max(65.))
                .show(ui, |ui| {
                    for root in &self.prefs.recent {
                        let current = self.ws.as_ref().is_some_and(|w| w.wc.root == *root);
                        let r = ui
                            .add_sized(
                                [ui.available_width(), 32.],
                                Button::selectable(current, root_title(root, &self.prefs.recent))
                                    .truncate(),
                            )
                            .on_hover_text(root.display().to_string());
                        if r.clicked() {
                            open = Some(root.clone())
                        }
                        r.context_menu(|ui| {
                            ui.label(root.display().to_string());
                            if ui
                                .add_enabled(
                                    !self.worker.busy(),
                                    Button::new(t(
                                        zh,
                                        "从列表移除（保留文件）",
                                        "Remove from list, keep files",
                                    )),
                                )
                                .clicked()
                            {
                                remove = Some(root.clone());
                                ui.close()
                            }
                        });
                    }
                });
            if let Some(p) = open {
                self.open(p)
            }
            if let Some(p) = remove {
                self.forget(&p)
            }
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                if ui
                    .add_sized(
                        [ui.available_width(), 31.],
                        Button::new(t(zh, "克隆 Git 仓库…", "Clone Git repository…")),
                    )
                    .clicked()
                {
                    self.git_create(true)
                }
                if ui
                    .add_sized(
                        [ui.available_width(), 31.],
                        Button::new(t(zh, "从仓库检出…", "Check out…")),
                    )
                    .clicked()
                {
                    self.checkout_dialog()
                }
                if ui
                    .add_sized(
                        [ui.available_width(), 31.],
                        Button::new(t(zh, "打开副本…", "Open folder…")),
                    )
                    .clicked()
                {
                    self.pick_open()
                }
            });
        });
    }
    fn footer(&mut self, ui: &mut Ui) {
        let zh = self.zh();
        ui.horizontal_centered(|ui| {
            if self.worker.busy() {
                ui.spinner();
                if self.worker.cancellable() && ui.small_button(t(zh, "取消", "Cancel")).clicked()
                {
                    self.worker.cancel()
                }
            }
            if self.ws.as_ref().is_some_and(|ws| ws.recovery)
                && ui
                    .button(RichText::new(t(zh, "核对上次写入…", "Check last write…")).color(RED))
                    .clicked()
            {
                self.dialog = Some(Dialog::Recovery)
            }
            if (self.last_commit.is_some() || self.git_commit.is_some())
                && ui.link(t(zh, "查看历史", "History")).clicked()
            {
                self.history(".".into())
            }
            if self.failed && ui.link(t(zh, "详情", "Details")).clicked() {
                self.dialog = Some(Dialog::Notice(
                    t(zh, "操作详情", "Details").into(),
                    self.notice.clone(),
                ))
            }
            let notice = if self.worker.busy() {
                self.activity
            } else if self.notice.is_empty() {
                t(zh, "已就绪", "Ready")
            } else {
                &self.notice
            };
            // Leave the notice readable at 200% zoom. The CLI version can
            // move to the tooltip, the working copy revision stays visible.
            let revision = self.ws.as_ref().filter(|_| self.ready()).map(|ws| {
                if let Some(g) = &ws.wc.git {
                    let label = if g.merging {
                        format!("MERGE · {}", g.short())
                    } else if let Some(op) = &g.operation {
                        format!("{op} · {}", g.short())
                    } else if g.head.is_none() {
                        t(zh, "尚无提交", "No commits").to_owned()
                    } else if g.upstream.is_some() {
                        format!("{}  ↑{}  ↓{}", g.short(), g.ahead, g.behind)
                    } else {
                        g.short().into()
                    };
                    (
                        label,
                        format!(
                            "{} · {}",
                            g.branch.as_deref().unwrap_or("HEAD"),
                            g.head.as_deref().unwrap_or("—")
                        ),
                    )
                } else {
                    (
                        revision_label(ws.revisions, zh),
                        format!("{} r{}", t(zh, "根目录", "Root"), ws.wc.revision),
                    )
                }
            });
            let available = ui.available_width();
            let show_engine = available >= 600. || revision.is_none();
            let engine_width = if show_engine { 120. } else { 0. };
            let revision_width = if revision.is_some() {
                ((available - engine_width) * 0.48).min(320.)
            } else {
                0.
            };
            ui.add_sized(
                [
                    (available - engine_width - revision_width - 8.).max(1.),
                    24.,
                ],
                egui::Label::new(RichText::new(notice).color(if self.failed {
                    RED
                } else {
                    QUIET
                }))
                .truncate(),
            )
            .on_hover_text(notice);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let engine = self.git().map_or_else(
                    || format!("SVN {}", self.version),
                    |g| format!("Git {}", g.version),
                );
                if show_engine {
                    ui.monospace(&engine);
                }
                if let Some((label, root)) = revision {
                    ui.add(egui::Label::new(RichText::new(&label).color(INK)).truncate())
                        .on_hover_text(format!("{label}\n{root}\n{engine}"));
                }
            });
        });
    }
    fn welcome(&mut self, ui: &mut Ui) {
        let zh = self.zh();
        ui.add_space(((ui.available_height() - 240.) * 0.38).max(1.));
        ui.vertical_centered(|ui| {
            ui.heading(RichText::new("VSCTree").size(32.).strong().color(INK));
            ui.add_space(5.);
            if self.worker.busy() {
                ui.spinner();
                ui.label(t(zh, "正在读取工作副本…", "Reading working copy…"));
                return;
            }
            ui.label(t(
                zh,
                "打开 Git 仓库或 SVN 工作副本，也可以从远端开始。",
                "Open a Git or SVN working copy, or start from a remote.",
            ));
            ui.add_space(12.);
            if action(ui, t(zh, "打开工作副本…", "Open working copy…"), true, BLUE) {
                self.pick_open()
            }
            if ui
                .button(t(zh, "从仓库检出…", "Check out from repository…"))
                .clicked()
            {
                self.checkout_dialog()
            }
            if ui
                .button(t(zh, "克隆 Git 仓库…", "Clone Git repository…"))
                .clicked()
            {
                self.git_create(true)
            }
            if ui
                .link(t(zh, "新建 Git 仓库…", "New Git repository…"))
                .clicked()
            {
                self.git_create(false)
            }
            ui.add_space(6.);
            ui.weak(t(
                zh,
                "也可以将文件夹拖到这里",
                "You can also drop a folder here",
            ));
            if self.failed {
                ui.colored_label(RED, &self.notice);
            }
        });
    }
    fn filter_field(&mut self, ui: &mut Ui) -> egui::Response {
        let hint = t(self.zh(), "过滤文件或路径", "Filter files or paths");
        ui.add(
            TextEdit::singleline(&mut self.session.filter)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        )
        .accessible_name(hint)
    }
    fn files(&mut self, ui: &mut Ui) {
        let zh = self.zh();
        let git = self.git().is_some();
        let tree = self.tab == Tab::Tree;
        let enabled = self.ready();
        let blocker = self.write_blocker();
        let writable = blocker.is_none();
        let compact = ui.available_height() < 200.;
        let subdir = tree && self.tree_dir != Path::new(".");
        let heading = if tree {
            t(zh, "文件树", "Files")
        } else {
            t(zh, "本地改动", "Changes")
        };
        let search = ui
            .horizontal(|ui| {
                if compact {
                    ui.strong(heading);
                } else {
                    ui.heading(heading);
                }
                if subdir && ui.small_button(t(zh, "上一级", "Up")).clicked() {
                    let parent = self
                        .tree_dir
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or(Path::new("."))
                        .to_owned();
                    self.folder(parent);
                }
                compact.then(|| self.filter_field(ui))
            })
            .inner;
        if tree && (!compact || subdir) {
            ui.add(egui::Label::new(self.tree_dir.display().to_string()).truncate());
        }
        let search = search.unwrap_or_else(|| self.filter_field(ui));
        if self.filter_focus {
            search.request_focus();
            self.filter_focus = false
        }
        let rows = if tree {
            &self.tree
        } else {
            &self.ws.as_ref().unwrap().snapshot.entries
        };
        let query = self.session.filter.trim().to_lowercase();
        let shown: Vec<_> = rows
            .iter()
            .filter(|x| {
                query.is_empty() || x.path.to_string_lossy().to_lowercase().contains(&query)
            })
            .collect();
        let visible = shown
            .iter()
            .filter(|e| self.session.checked.contains(&e.path))
            .count();
        let hidden = self.session.checked.len().saturating_sub(visible);
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!("{} / {}", visible, shown.len()));
            if hidden > 0 {
                ui.colored_label(
                    ORANGE,
                    format!("{} {hidden}", t(zh, "已选隐藏", "Hidden selected")),
                );
            }
            if ui
                .add_enabled(
                    writable,
                    Button::new(t(zh, "选可提交项", "Select eligible")).small(),
                )
                .clicked()
            {
                self.session.checked.extend(
                    shown
                        .iter()
                        .filter(|x| x.committable())
                        .map(|x| x.path.clone()),
                );
            }
            if !self.session.checked.is_empty() && ui.small_button(t(zh, "清空", "Clear")).clicked()
            {
                self.session.checked.clear()
            }
        });
        if !compact {
            ui.separator();
        }
        if shown.is_empty() && !self.worker.busy() {
            ui.weak(if self.failed || self.stale {
                t(zh, "请检查操作详情", "Check operation details")
            } else if !query.is_empty() {
                t(zh, "没有匹配项", "No matches")
            } else if tree {
                t(zh, "目录为空", "Empty directory")
            } else {
                t(zh, "没有本地改动", "No local changes")
            });
        }
        let mut pending = None;
        let mut scroll = ScrollArea::vertical()
            .id_salt(("entries", tree, &self.tree_dir))
            .auto_shrink([false, false]);
        if search.changed() {
            scroll = scroll.vertical_scroll_offset(0.)
        }
        let mut key_target = None;
        if search.changed()
            && !shown
                .iter()
                .any(|e| Some(&e.path) == self.session.focus.as_ref())
            && !shown.is_empty()
        {
            key_target = Some(0);
        }
        let stride = 43. + ui.spacing().item_spacing.y;
        if !ui.ctx().egui_wants_keyboard_input()
            && self.dialog.is_none()
            && enabled
            && !shown.is_empty()
        {
            let index = shown
                .iter()
                .position(|x| self.session.focus.as_ref() == Some(&x.path));
            let pressed = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
            if pressed(Key::ArrowUp) {
                key_target = Some(index.unwrap_or(0).saturating_sub(1))
            }
            if pressed(Key::ArrowDown) {
                key_target = Some(index.map_or(0, |i| (i + 1).min(shown.len() - 1)))
            }
            if tree && let Some(i) = index {
                let e = shown[i];
                let open = expandable(e) && self.session.open_dirs.contains(&e.path);
                if pressed(Key::ArrowRight) && expandable(e) {
                    if !open {
                        pending = Some((RowAction::ToggleFolder, e.clone()));
                    } else if shown
                        .get(i + 1)
                        .is_some_and(|next| next.path.starts_with(&e.path))
                    {
                        key_target = Some(i + 1);
                    }
                } else if pressed(Key::ArrowLeft) {
                    if open {
                        pending = Some((RowAction::ToggleFolder, e.clone()));
                    } else {
                        key_target = shown[..i].iter().rposition(|p| e.path.starts_with(&p.path));
                    }
                }
            }
            if writable
                && pressed(Key::Space)
                && let Some(index) = index
                && shown[index].committable()
            {
                let p = &shown[index].path;
                if !self.session.checked.remove(p) {
                    self.session.checked.insert(p.clone());
                }
            }
        }
        if let Some(i) = key_target {
            let margin = (ui.available_height() - stride).max(0.) * 0.45;
            scroll = scroll.vertical_scroll_offset((i as f32 * stride - margin).max(0.));
            pending = Some((RowAction::Preview, shown[i].clone()));
        }
        // During a refresh or write, keep the viewport scrollable while the
        // rows themselves remain read-only until the new snapshot arrives.
        scroll.show_rows(ui, 43., shown.len(), |ui, range| {
            ui.add_enabled_ui(enabled, |ui| {
                #[cfg(feature = "ui-smoke")]
                {
                    self.probe.first_row = range.start;
                }
                for index in range {
                    let e = shown[index];
                    let focused = self.session.focus.as_ref() == Some(&e.path);
                    let (state, color, badge) = status_badge(e, zh);
                    let file = title(&e.path);
                    let path = e.path.display().to_string();
                    ui.push_id(&e.path, |ui| {
                        let w = ui.available_width();
                        ui.allocate_ui_with_layout(
                            vec2(w, 43.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                let mut select = |kind| {
                                    pending = Some((kind, e.clone()));
                                };
                                let mut checked = self.session.checked.contains(&e.path);
                                let reason = blocker.or_else(|| commit_blocker(e, zh, git));
                                let check = ui.add_enabled(
                                    reason.is_none(),
                                    egui::Checkbox::without_text(&mut checked),
                                );
                                check.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::Role::CheckBox,
                                        reason.is_none(),
                                        checked,
                                        format!("{path} · {state}"),
                                    )
                                });
                                if let Some(reason) = reason {
                                    explain_disabled(check, reason);
                                } else if check.changed() {
                                    if checked {
                                        self.session.checked.insert(e.path.clone());
                                    } else {
                                        self.session.checked.remove(&e.path);
                                    }
                                }
                                let label_width = if zh { 50. } else { 82. };
                                let can_expand = expandable(e);
                                if tree {
                                    // Leave space for the status and a filename even on deep paths.
                                    let parent_levels =
                                        e.path.components().count().saturating_sub(1);
                                    let root_levels = if self.tree_dir == Path::new(".") {
                                        0
                                    } else {
                                        self.tree_dir.components().count()
                                    };
                                    let indent =
                                        parent_levels.saturating_sub(root_levels) as f32 * 13.;
                                    let max_indent =
                                        (ui.available_width() - label_width - 101.).max(0.);
                                    ui.add_space(indent.min(max_indent));
                                    if !can_expand {
                                        ui.add_space(
                                            DISCLOSURE_WIDTH + ui.spacing().item_spacing.x,
                                        );
                                    } else if disclosure(
                                        ui,
                                        &path,
                                        self.session.open_dirs.contains(&e.path),
                                        zh,
                                    ) {
                                        select(RowAction::ToggleFolder);
                                    }
                                }
                                let prefix = if e.is_dir && !(tree && can_expand) {
                                    "▸ "
                                } else {
                                    ""
                                };
                                let old = e
                                    .moved_from
                                    .as_ref()
                                    .map(|p| format!("← {}", p.display()))
                                    .or_else(|| {
                                        e.moved_to.as_ref().map(|p| format!("→ {}", p.display()))
                                    });
                                let subtitle = old.unwrap_or_else(|| {
                                    e.path
                                        .parent()
                                        .filter(|p| !p.as_os_str().is_empty())
                                        .map_or_else(|| ".".into(), |x| x.display().to_string())
                                });
                                let subtitle = if git && e.stage.is_some() {
                                    if subtitle == "." {
                                        stage_label(e, zh).to_owned()
                                    } else {
                                        format!("{} · {subtitle}", stage_label(e, zh))
                                    }
                                } else {
                                    subtitle
                                };
                                let (rect, r) = ui.allocate_exact_size(
                                    vec2((ui.available_width() - label_width).max(36.), 42.),
                                    egui::Sense::click(),
                                );
                                let caption = if focused {
                                    t(zh, "当前预览", "Current preview")
                                } else {
                                    t(zh, "预览", "Preview")
                                };
                                let r = r.on_hover_text(format!("{path} · {state} · {caption}"));
                                r.widget_info(|| {
                                    // A toggled button is an AXCheckBox on macOS. Only
                                    // the adjacent commit checkbox has a checked state.
                                    egui::WidgetInfo::labeled(
                                        egui::Role::Button,
                                        ui.is_enabled(),
                                        format!("{prefix}{file}\n{subtitle}"),
                                    )
                                });
                                let painter = ui.painter().with_clip_rect(rect);
                                if focused || r.hovered() || r.has_focus() {
                                    painter.rect_filled(
                                        rect,
                                        6,
                                        if focused {
                                            ACTIVE
                                        } else {
                                            Color32::from_rgb(235, 240, 247)
                                        },
                                    );
                                }
                                if r.has_focus() {
                                    painter.line_segment(
                                        [rect.left_top(), rect.left_bottom()],
                                        (4., BLUE),
                                    );
                                }
                                let origin = rect.left_center() + vec2(9., 0.);
                                painter.text(
                                    origin - vec2(0., 8.),
                                    egui::Align2::LEFT_CENTER,
                                    fit_path(
                                        ui,
                                        &format!("{prefix}{file}"),
                                        FontId::proportional(14.),
                                        rect.width() - 16.,
                                    ),
                                    FontId::proportional(14.),
                                    if focused { BLUE } else { INK },
                                );
                                painter.text(
                                    origin + vec2(0., 9.),
                                    egui::Align2::LEFT_CENTER,
                                    fit_path(
                                        ui,
                                        &subtitle,
                                        FontId::proportional(11.5),
                                        rect.width() - 16.,
                                    ),
                                    FontId::proportional(11.5),
                                    QUIET,
                                );
                                if r.double_clicked() && can_expand {
                                    select(RowAction::Folder)
                                } else if r.clicked() {
                                    select(RowAction::Preview)
                                }
                                let menu = |ui: &mut Ui| {
                                    ui.strong(&file);
                                    let mut item = |ok: bool, label: &str, kind| {
                                        if ui.add_enabled(ok, Button::new(label)).clicked() {
                                            select(kind);
                                            ui.close()
                                        }
                                    };
                                    if e.is_dir {
                                        item(
                                            can_expand,
                                            t(zh, "进入目录", "Open folder"),
                                            RowAction::Folder,
                                        )
                                    }
                                    item(
                                        true,
                                        t(zh, "查看差异", "View changes"),
                                        RowAction::Preview,
                                    );
                                    item(
                                        !e.boundary && e.status != Status::Unversioned,
                                        t(zh, "查看历史", "Show history"),
                                        RowAction::History,
                                    );
                                    if git && !e.boundary && !e.is_dir && !e.conflicted() {
                                        if e.status == Status::Unversioned
                                            || matches!(
                                                e.stage,
                                                Some(Stage::Unstaged | Stage::Partial)
                                            )
                                        {
                                            item(
                                                writable,
                                                t(zh, "暂存文件…", "Stage file…"),
                                                RowAction::Stage,
                                            );
                                        }
                                        if matches!(e.stage, Some(Stage::Staged | Stage::Partial)) {
                                            item(
                                                writable,
                                                t(zh, "取消暂存…", "Unstage…"),
                                                RowAction::Unstage,
                                            );
                                        }
                                    }
                                    if git && (e.status == Status::Unversioned || e.is_dir) {
                                        return;
                                    }
                                    if e.status == Status::Unversioned {
                                        item(
                                            writable && !e.boundary,
                                            t(zh, "加入版本控制…", "Add to version control…"),
                                            RowAction::Add,
                                        );
                                    } else if e.status == Status::Normal && !e.props_modified {
                                        item(
                                            writable && !e.boundary && !e.switched,
                                            t(zh, "移动或重命名…", "Move or rename…"),
                                            RowAction::Move,
                                        );
                                        item(
                                            writable && !e.boundary && !e.switched,
                                            t(zh, "计划删除…", "Schedule deletion…"),
                                            RowAction::Delete,
                                        );
                                    } else {
                                        item(
                                            writable && e.committable(),
                                            t(zh, "仅提交此项…", "Commit only this…"),
                                            RowAction::Commit,
                                        );
                                        item(
                                            writable
                                                && e.committable()
                                                && (!git
                                                    || e.moved_from.is_none()
                                                        && e.moved_to.is_none()),
                                            t(zh, "还原…", "Revert…"),
                                            RowAction::Revert,
                                        );
                                    }
                                };
                                let keyboard = focused
                                    && ui.input_mut(|i| {
                                        i.consume_key(egui::Modifiers::SHIFT, Key::F10)
                                    });
                                let mut popup = egui::Popup::context_menu(&r);
                                if keyboard
                                    || (popup.is_open()
                                        && egui::Popup::position_of_id(ui.ctx(), popup.get_id())
                                            .is_none())
                                {
                                    popup = popup.anchor(rect);
                                }
                                if keyboard {
                                    popup = popup.open_memory(egui::SetOpenCommand::Bool(true));
                                }
                                popup.show(menu);
                                ui.allocate_ui_with_layout(
                                    vec2(ui.available_width(), 42.),
                                    Layout::top_down(Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.y = 2.;
                                        ui.add_space(3.);
                                        let (icon, _) = ui.allocate_exact_size(
                                            vec2(22., 19.),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().rect_filled(
                                            icon,
                                            5.,
                                            color.gamma_multiply(0.11),
                                        );
                                        ui.painter().text(
                                            icon.center(),
                                            egui::Align2::CENTER_CENTER,
                                            badge,
                                            FontId::proportional(13.),
                                            color,
                                        );
                                        ui.colored_label(color, RichText::new(state).size(12.));
                                    },
                                );
                            },
                        );
                    });
                }
            });
        });
        if let Some((kind, e)) = pending {
            match kind {
                RowAction::Preview => {
                    self.compact_detail = key_target.is_none();
                    self.preview(&e)
                }
                RowAction::Folder => self.folder(e.path),
                RowAction::ToggleFolder => self.toggle_folder(&e),
                RowAction::History => self.history(e.path),
                RowAction::Commit => self.choose(vec![e.path]),
                RowAction::Revert => self.start(Op::Prepare(Action::Revert, vec![e.path])),
                RowAction::Delete => self.start(Op::Prepare(Action::Delete, vec![e.path])),
                RowAction::Move => {
                    self.dialog = Some(Dialog::Move(e.path.clone(), e.path.display().to_string()))
                }
                RowAction::Stage => {
                    self.dialog = Some(Dialog::GitConfirm(Operation::Stage(e.path)))
                }
                RowAction::Unstage => {
                    self.dialog = Some(Dialog::GitConfirm(Operation::Unstage(e.path)))
                }
                RowAction::Add => self.dialog = Some(Dialog::Add(e.path)),
            }
        }
    }
    fn show_history(&mut self, ui: &mut Ui) {
        let zh = self.zh();
        if self.history.diff.is_some() {
            if ui
                .button(t(zh, "返回版本列表", "Back to revisions"))
                .clicked()
            {
                self.history.diff = None;
                return;
            }
            if let Some((title, diff, cut)) = &mut self.history.diff {
                ui.strong(title.as_str());
                if *cut {
                    size_warning(ui, zh)
                }
                diff.show_preview(ui, zh, *cut)
            }
            return;
        }
        if ui
            .horizontal(|ui| {
                ui.label(format!(
                    "{}  {}",
                    t(zh, "历史范围", "History for"),
                    self.history.path.display()
                ));
                if self.history.path != Path::new(".") {
                    return ui.link(t(zh, "整个副本", "Entire copy")).clicked();
                }
                false
            })
            .inner
        {
            self.history(".".into());
            return;
        }
        if self.history.rows.is_empty() && self.worker.busy() {
            ui.spinner();
            return;
        }
        if self.failed && self.history.rows.is_empty() {
            ui.colored_label(RED, &self.notice);
            return;
        }
        let history = &mut self.history;
        match history.view.show(ui, zh, &history.rows, history.more) {
            Some(HistoryEvent::LoadMore) if !self.worker.busy() => {
                if let Some(last) = self.history.rows.last() {
                    self.start(Op::Log(
                        self.history.path.clone(),
                        Some(if last.commit.is_some() {
                            self.history.rows.len() as u64
                        } else {
                            last.revision.saturating_sub(1)
                        }),
                    ))
                }
            }
            Some(HistoryEvent::Diff {
                revision,
                path_index,
            }) => {
                if let Some(row) = self
                    .history
                    .rows
                    .iter()
                    .find(|row| row.revision == revision)
                    && let Some(p) = row.paths.get(path_index)
                {
                    let path = LogPath {
                        path: p.path.clone(),
                        action: p.action.clone(),
                        copy_from: p.copy_from.clone(),
                        copy_revision: p.copy_revision,
                        is_dir: p.is_dir,
                    };
                    let op = if let Some(id) = &row.commit {
                        Op::GitRevision(id.clone(), path)
                    } else {
                        Op::Revision(revision, path)
                    };
                    self.start(op);
                }
            }
            _ => {}
        }
    }
    fn show_detail(&mut self, ui: &mut Ui) {
        let zh = self.zh();
        let Some(path) = self.session.focus.clone() else {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.3);
                if self.worker.busy() {
                    ui.spinner();
                } else if self.failed || self.stale {
                    ui.colored_label(RED, &self.notice);
                } else if self.tab == Tab::Tree {
                    ui.heading(t(
                        zh,
                        "选择文件或双击目录",
                        "Select a file or double-click a folder",
                    ));
                } else {
                    if self.git().is_some_and(|g| g.merging) {
                        ui.heading(t(
                            zh,
                            "合并中，暂无文件差异",
                            "Merge in progress with no file changes",
                        ));
                        ui.label(t(
                            zh,
                            "请在 Git 中完成无差异的合并提交后刷新。",
                            "Complete the empty merge in Git, then refresh.",
                        ));
                    } else {
                        ui.heading(t(zh, "工作副本干净", "No local changes"));
                    }
                    if ui.link(t(zh, "浏览文件树", "Browse files")).clicked() {
                        self.folder(".".into())
                    }
                }
            });
            return;
        };
        let rows = if self.tab == Tab::Tree {
            &self.tree
        } else {
            &self.ws.as_ref().unwrap().snapshot.entries
        };
        let focused = rows.iter().find(|e| e.path == path).cloned();
        let enabled = self.writable();
        let git = self.git().is_some();
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::Label::new(RichText::new(title(&path)).heading()).truncate())
                .on_hover_text(path.display().to_string());
            if let Some(e) = &focused {
                let (label, color) = status(e, zh);
                ui.colored_label(color, label);
                if let Some(rev) = e.revision {
                    ui.weak(format!("BASE r{rev}"));
                }
                if expandable(e) && ui.button(t(zh, "进入目录", "Open folder")).clicked() {
                    self.folder(path.clone())
                }
                if git && !e.boundary && !e.is_dir && !e.conflicted() {
                    if e.stage.is_some() {
                        ui.weak(stage_label(e, zh));
                    }
                    if (e.status == Status::Unversioned
                        || matches!(e.stage, Some(Stage::Unstaged | Stage::Partial)))
                        && ui
                            .add_enabled(enabled, Button::new(t(zh, "暂存文件…", "Stage file…")))
                            .clicked()
                    {
                        self.dialog = Some(Dialog::GitConfirm(Operation::Stage(path.clone())));
                    }
                    if matches!(e.stage, Some(Stage::Staged | Stage::Partial))
                        && ui
                            .add_enabled(enabled, Button::new(t(zh, "取消暂存…", "Unstage…")))
                            .clicked()
                    {
                        self.dialog = Some(Dialog::GitConfirm(Operation::Unstage(path.clone())));
                    }
                }
                if enabled
                    && e.committable()
                    && (!git || e.moved_from.is_none() && e.moved_to.is_none())
                    && ui.button(t(zh, "还原…", "Revert…")).clicked()
                {
                    self.start(Op::Prepare(Action::Revert, vec![e.path.clone()]))
                }
                if enabled
                    && !git
                    && e.status == Status::Unversioned
                    && !e.boundary
                    && ui.button(t(zh, "加入版本控制…", "Add…")).clicked()
                {
                    self.dialog = Some(Dialog::Add(path.clone()))
                }
            }
        });
        let name = path.display().to_string();
        let display = fit_path(
            ui,
            &name,
            egui::TextStyle::Body.resolve(ui.style()),
            ui.available_width(),
        );
        if display != name {
            ui.horizontal(|ui| {
                if ui.small_button(t(zh, "完整路径", "Full path")).clicked() {
                    self.dialog = Some(Dialog::Notice(
                        t(zh, "完整路径", "Full path").into(),
                        name.clone(),
                    ));
                }
                let display = fit_path(
                    ui,
                    &name,
                    egui::TextStyle::Body.resolve(ui.style()),
                    ui.available_width(),
                );
                ui.add(egui::Label::new(RichText::new(display).color(QUIET)).truncate())
                    .on_hover_text(&name);
            });
        } else {
            ui.label(RichText::new(name).color(QUIET));
        }
        if git
            && let Some(e) = &focused
            && e.stage == Some(Stage::Partial)
            && !e.boundary
        {
            ui.horizontal_wrapped(|ui| {
                for (mode, label) in [
                    (Comparison::Working, t(zh, "全部改动", "All changes")),
                    (Comparison::Staged, t(zh, "已暂存差异", "Staged diff")),
                    (Comparison::Unstaged, t(zh, "未暂存差异", "Unstaged diff")),
                ] {
                    if ui
                        .selectable_label(self.comparison == mode, label)
                        .clicked()
                    {
                        self.detail = None;
                        self.start(Op::GitDiff(path.clone(), mode, false));
                    }
                }
            });
            ui.weak(t(
                zh,
                "暂存区和工作区都有改动，请先核对两份内容。",
                "Review both versions before staging or unstaging.",
            ));
        }
        ui.separator();
        let mut expand = false;
        match &mut self.detail {
            Some(Detail::Diff(view, truncated)) => {
                if *truncated {
                    size_warning(ui, zh)
                }
                if !*truncated
                    && view.has_text_hunks()
                    && !self.expanded
                    && ui
                        .small_button(t(zh, "展开上下文", "Expand context"))
                        .clicked()
                {
                    expand = true
                }
                view.show_preview(ui, zh, *truncated)
            }
            Some(Detail::Merge(m, editor)) => {
                ui.colored_label(ORANGE, &m.conflict.details);
                if let Some(editor) = editor {
                    if let Some(event) = ui
                        .push_id(
                            (
                                &self.session.uuid,
                                self.ws.as_ref().map(|ws| &ws.wc.root),
                                &path,
                            ),
                            |ui| ui.add_enabled_ui(enabled, |ui| editor.show(ui, zh)).inner,
                        )
                        .inner
                        && enabled
                    {
                        match event {
                            ConflictEvent::Review if editor.ready() => {
                                self.dialog = Some(Dialog::Resolve(
                                    m.clone(),
                                    Resolution::Text(editor.result().into()),
                                ))
                            }
                            ConflictEvent::External => {
                                self.dialog =
                                    Some(Dialog::External(m.clone(), editor.result().to_owned()))
                            }
                            _ => {}
                        }
                    }
                } else if m.conflict.binary && !m.conflict.properties && !m.conflict.tree {
                    ui.label(t(
                        zh,
                        "二进制冲突。请选择完整文件并复核覆盖范围。",
                        "Binary conflict. Choose the complete file to keep.",
                    ));
                    for (label, r) in [
                        (t(zh, "保留本地…", "Keep local…"), Resolution::Local),
                        (t(zh, "采用传入…", "Use incoming…"), Resolution::Incoming),
                    ] {
                        if ui.add_enabled(enabled, Button::new(label)).clicked() {
                            self.dialog = Some(Dialog::Resolve(m.clone(), r))
                        }
                    }
                } else {
                    if m.conflict.text {
                        ui.strong(t(zh, "文本冲突", "Text conflict"));
                    }
                    if m.conflict.binary {
                        ui.strong(t(zh, "二进制冲突", "Binary conflict"));
                    }
                    if m.conflict.tree {
                        ui.strong(t(zh, "目录树冲突", "Tree conflict"));
                    }
                    if m.conflict.properties {
                        ui.strong(t(zh, "属性冲突", "Property conflict"));
                    }
                    if m.can_accept_working {
                        ui.monospace(&m.working);
                        if ui
                            .add_enabled(
                                enabled,
                                Button::new(t(
                                    zh,
                                    "复核并保留当前状态…",
                                    "Review and keep working state…",
                                )),
                            )
                            .clicked()
                        {
                            self.dialog = Some(Dialog::Resolve(m.clone(), Resolution::Working))
                        }
                    } else {
                        ui.label(t(zh,"无法安全判定所有来源。请检查历史，在外部版本控制工具处理后刷新。","Cannot verify all sources. Inspect history, resolve externally, then refresh."));
                    }
                }
            }
            None => {
                if self.worker.busy() {
                    ui.spinner();
                } else if self.failed {
                    ui.colored_label(RED, &self.notice);
                } else {
                    ui.weak(t(zh, "请选择文件", "Select a file"));
                }
            }
        }
        if expand {
            self.start(if git {
                Op::GitDiff(path, self.comparison, true)
            } else {
                Op::Preview(path, false, true)
            })
        }
    }
}
fn size_warning(ui: &mut Ui, zh: bool) {
    ui.colored_label(
        ORANGE,
        t(
            zh,
            "文件超过预览上限（2 MiB 或 20,000 行）。请用外部编辑器查看。",
            "Preview limit exceeded (2 MiB or 20,000 lines). Open in an external editor.",
        ),
    );
}
