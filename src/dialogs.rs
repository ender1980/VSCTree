use crate::{
    jobs::{Op, Write},
    platform::{Login, is_https},
    state::{Desktop, Dialog, t},
    ui::{BLUE, QUIET, RED, action, commit_blocker, fit_path, guarded_action, status},
};
use egui::{Context, Modal, RichText, ScrollArea, TextEdit, Ui};
use std::{collections::BTreeSet, path::PathBuf};
use vsctree_svn::git::Operation;
use vsctree_svn::{Action, Reason, Resolution, Status};

fn account(ui: &mut Ui, login: &mut Login, url: &str, error: &mut String, zh: bool) {
    if !is_https(url) {
        return;
    }
    ui.horizontal(|ui| {
        let label = ui.label(t(zh, "账号", "Username"));
        if ui
            .text_edit_singleline(&mut login.user)
            .labelled_by(label.id)
            .changed()
        {
            login.clear_secret();
            error.clear();
        }
    });
    ui.horizontal(|ui| {
        let label = ui.label(t(zh, "密码", "Password"));
        let mut field = TextEdit::singleline(&mut *login.pass)
            .password(true)
            .id_salt(("password", url, &login.user))
            .show(ui);
        // egui stores the unmasked value in its edit history even for a
        // password field. Do not carry it over to a later form.
        field.state.clear_undoer();
        field.response.response.labelled_by(label.id);
    });
    ui.checkbox(
        &mut login.save,
        t(zh, "保存到系统凭据库", "Save in system credential store"),
    );
    ui.horizontal_wrapped(|ui| {
        if ui
            .button(t(zh, "读取已存密码", "Load saved password"))
            .clicked()
        {
            *error = match login.load(url) {
                Ok(()) => String::new(),
                Err(e) => format!(
                    "{} · {e}",
                    t(
                        zh,
                        "无法读取已存密码，可手动输入或取消",
                        "Could not load the password. Enter it manually or cancel"
                    )
                ),
            }
        }
        if ui
            .button(t(zh, "删除已存密码", "Forget saved password"))
            .clicked()
        {
            match login.remove(url) {
                Ok(()) => {
                    login.clear_secret();
                    error.clear()
                }
                Err(e) => {
                    *error = format!(
                        "{} · {e}",
                        t(
                            zh,
                            "未能删除已存密码",
                            "Could not delete the saved password"
                        )
                    )
                }
            }
        }
    });
}
fn git_folder(ui: &mut Ui, zh: bool, value: &mut String, label: &str) {
    let name = ui.label(label);
    ui.horizontal(|ui| {
        ui.add_sized(
            [(ui.available_width() - 100.).max(110.), 28.],
            TextEdit::singleline(value),
        )
        .labelled_by(name.id);
        if ui.button(t(zh, "浏览…", "Browse…")).clicked()
            && let Some(path) = rfd::FileDialog::new().pick_folder()
        {
            *value = path.display().to_string();
        }
    });
}
fn close_button(ui: &mut Ui, zh: bool) -> bool {
    ui.button(t(zh, "取消", "Cancel")).clicked()
}

impl Desktop {
    pub(crate) fn checkout_dialog(&mut self) {
        self.dialog = Some(Dialog::Checkout {
            url: String::new(),
            folder: String::new(),
            rev: String::new(),
            login: Login::default(),
            error: String::new(),
        });
    }
    pub(crate) fn dialogs(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut close = false;
        let modal_id = egui::Id::unique((
            "dialog",
            std::mem::discriminant(&dialog),
            matches!(
                dialog,
                Dialog::Review {
                    final_step: true,
                    ..
                }
            ),
        ));
        let width = (ctx.content_rect().width() - 70.).clamp(250., 580.);
        let area = Modal::default_area(modal_id)
            .default_size(egui::vec2(
                width + 34.,
                (ctx.content_rect().height() - 40.).max(240.),
            ))
            .fade_in(false);
        let response = Modal::new(modal_id)
            .area(area)
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(16))
            .show(ctx, |ui| {
                ui.set_width(width);
                let max_height = (ctx.content_rect().height() - 100.).max(190.);
                ScrollArea::vertical()
                    .id_salt("sheet")
                    .max_height(max_height)
                    .show(ui, |ui| {
                        self.sheet(ui, ctx, &mut dialog, &mut close);
                        // Tab and accessibility focus can move past the clipped
                        // part of a sheet at high zoom. Follow focus changes
                        // once, leaving manual scrolling alone afterwards.
                        if let Some(id) = ctx.memory(|mem| mem.focused())
                            && let Some(control) = ctx.read_response(id)
                            && control.layer_id == ui.layer_id()
                            && control.gained_focus()
                        {
                            control
                                .scroll_to_me_animation(None, egui::style::ScrollAnimation::none());
                        }
                    });
            });
        ctx.accesskit_node_builder(modal_id, |node| node.set_modal());
        if !close && !response.should_close() {
            self.dialog = Some(dialog)
        }
    }
    fn sheet(&mut self, ui: &mut Ui, ctx: &Context, dialog: &mut Dialog, should_close: &mut bool) {
        let zh = self.zh();
        let mut close = false;
        ui.spacing_mut().item_spacing.y = 10.;
        match dialog {
            Dialog::GitCreate {
                clone,
                source,
                folder,
                error,
            } => {
                ui.heading(if *clone {
                    t(zh, "克隆 Git 仓库", "Clone Git repository")
                } else {
                    t(zh, "新建 Git 仓库", "New Git repository")
                });
                if *clone {
                    git_folder(
                        ui,
                        zh,
                        source,
                        t(
                            zh,
                            "仓库地址（HTTPS、file:// 或本地路径）",
                            "Source (HTTPS, file:// or local path)",
                        ),
                    );
                    ui.weak(t(
                        zh,
                        "使用 Git 已配置的凭据，无需在地址中填写账号或密码。",
                        "Use configured Git credentials. Keep passwords out of the URL.",
                    ));
                } else {
                    ui.weak(t(
                        zh,
                        "在空目录初始化 Git 仓库，默认分支为 main。",
                        "Initialize an empty Git repository with a main branch.",
                    ));
                }
                git_folder(
                    ui,
                    zh,
                    folder,
                    t(
                        zh,
                        "目标目录（空目录或新路径）",
                        "Destination (new or empty folder)",
                    ),
                );
                if !error.is_empty() {
                    ui.colored_label(RED, &*error);
                }
                ui.horizontal(|ui| {
                    close = close_button(ui, zh);
                    let label = if *clone {
                        t(zh, "开始克隆", "Clone")
                    } else {
                        t(zh, "创建仓库", "Create repository")
                    };
                    if action(
                        ui,
                        label,
                        !folder.trim().is_empty() && (!*clone || !source.trim().is_empty()),
                        BLUE,
                    ) {
                        let origin = (*clone).then(|| source.trim().to_owned());
                        if let Some(src) = &origin
                            && !std::path::Path::new(src).is_absolute()
                            && vsctree_svn::validate_url(src).is_err()
                        {
                            *error = t(
                                zh,
                                "请输入本地绝对路径、file:// 或不含凭据的 HTTPS 地址。",
                                "Enter an absolute path, file:// or HTTPS URL without credentials.",
                            )
                            .into();
                            return;
                        }
                        self.launch(
                            Op::GitCreate(origin, PathBuf::from(&*folder)),
                            Login::default(),
                        );
                        close = true;
                    }
                });
            }
            Dialog::GitIdentity(name, email) => {
                ui.heading(t(
                    zh,
                    "当前仓库的提交身份",
                    "Commit identity for this repository",
                ));
                if let Some(ws) = &self.ws {
                    ui.monospace(ws.wc.root.display().to_string());
                }
                ui.weak(t(zh,"只写入仓库的 user.name 和 user.email，同一仓库的工作树共享此设置。","Set user.name and user.email locally for this repository and its linked worktrees."));
                for (label, value) in [
                    (t(zh, "姓名", "Name"), &mut *name),
                    (t(zh, "邮箱", "Email"), &mut *email),
                ] {
                    let control = ui.label(label);
                    ui.add(TextEdit::singleline(value).desired_width(f32::INFINITY))
                        .labelled_by(control.id);
                }
                ui.horizontal(|ui| {
                    close = close_button(ui, zh);
                    if action(
                        ui,
                        t(zh, "保存到当前仓库", "Save to repository"),
                        self.writable() && !name.trim().is_empty() && email.contains('@'),
                        BLUE,
                    ) {
                        self.start(Op::Write(Write::Git(Operation::Identity(
                            name.trim().into(),
                            email.trim().into(),
                        ))));
                        close = true;
                    }
                });
            }
            Dialog::GitBranch(new) => {
                ui.heading(t(zh, "本地分支", "Local branches"));
                let Some(g) = self.git() else {
                    *should_close = true;
                    return;
                };
                let clean = self
                    .ws
                    .as_ref()
                    .is_some_and(|w| w.snapshot.entries.is_empty())
                    && !g.merging;
                ui.monospace(format!(
                    "{}  ·  {}",
                    g.branch.as_deref().unwrap_or("HEAD"),
                    g.short()
                ));
                if !clean {
                    ui.colored_label(
                        RED,
                        t(
                            zh,
                            "请先提交本地改动或在 Git 中贮藏。",
                            "Commit or stash your changes before switching branches.",
                        ),
                    );
                }
                if g.head.is_none() {
                    ui.weak(t(
                        zh,
                        "请先创建首个提交。",
                        "Create the first commit before branching.",
                    ));
                }
                let mut next = None;
                ScrollArea::vertical().max_height(200.).show(ui, |ui| {
                    for name in &g.branches {
                        ui.horizontal(|ui| {
                            let current = g.branch.as_ref() == Some(name);
                            ui.add(egui::Label::new(name).truncate())
                                .on_hover_text(name);
                            if current {
                                ui.weak(t(zh, "当前", "Current"));
                            } else if ui
                                .add_enabled(clean, egui::Button::new(t(zh, "切换", "Switch")))
                                .clicked()
                            {
                                next = Some(Operation::Switch(name.clone()));
                            }
                        });
                    }
                });
                let name = ui.label(t(zh, "从当前提交创建分支", "Branch from current commit"));
                ui.add(TextEdit::singleline(new).desired_width(f32::INFINITY))
                    .labelled_by(name.id);
                ui.horizontal(|ui| {
                    close = close_button(ui, zh);
                    if action(
                        ui,
                        t(zh, "创建并切换", "Create and switch"),
                        clean
                            && g.head.is_some()
                            && !new.trim().is_empty()
                            && !g.branches.contains(new),
                        BLUE,
                    ) {
                        next = Some(Operation::CreateBranch(new.clone()));
                    }
                });
                if let Some(op) = next {
                    self.start(Op::Write(Write::Git(op)));
                    close = true;
                }
            }
            Dialog::GitConfirm(op) => {
                let Some(g) = self.git() else {
                    *should_close = true;
                    return;
                };
                let branch = g.branch.as_deref().unwrap_or("HEAD");
                let (title, detail, button) = match op {
                    Operation::Stage(path) => (
                        t(zh, "暂存文件", "Stage file"),
                        format!(
                            "{}\n{}",
                            path.display(),
                            t(
                                zh,
                                "将工作区完整内容写入暂存区，替换此前暂存的版本。",
                                "Replace any staged version with the entire working file."
                            )
                        ),
                        t(zh, "确认暂存", "Stage"),
                    ),
                    Operation::Unstage(path) => (
                        t(zh, "取消暂存", "Unstage file"),
                        format!(
                            "{}\n{}",
                            path.display(),
                            t(
                                zh,
                                "保留工作区文件，移除该项的暂存版本。重命名会同时处理两端。",
                                "Keep the working file and remove its staged version, including both ends of a rename."
                            )
                        ),
                        t(zh, "确认取消暂存", "Unstage"),
                    ),
                    Operation::Fetch => (
                        t(zh, "获取远端", "Fetch"),
                        t(
                            zh,
                            "从 origin 获取远端引用，不改动工作区文件。",
                            "Fetch refs from origin without changing working files.",
                        )
                        .into(),
                        t(zh, "获取", "Fetch"),
                    ),
                    Operation::Pull => (
                        t(zh, "拉取（仅快进）", "Pull (fast-forward only)"),
                        format!(
                            "origin/{branch} → {branch}\n{}",
                            t(
                                zh,
                                "工作区必须干净。分支已分叉时停止，不创建合并提交。",
                                "Requires a clean working tree. Stops if the branches diverge."
                            )
                        ),
                        t(zh, "确认拉取", "Pull"),
                    ),
                    Operation::Push => (
                        t(zh, "推送当前分支", "Push current branch"),
                        format!(
                            "{} → origin/{branch}\n{}",
                            g.head.as_deref().unwrap_or("—"),
                            t(
                                zh,
                                "将发布该分支的本地提交。不会强制推送。",
                                "Publish local commits on this branch without force."
                            )
                        ),
                        t(zh, "确认推送", "Push"),
                    ),
                    _ => {
                        *should_close = true;
                        return;
                    }
                };
                ui.heading(title);
                ui.monospace(format!("{branch}  ·  {}", g.short()));
                if let Some(target) = g.target(op) {
                    ui.monospace(format!("origin · {target}"));
                }
                ui.label(detail);
                ui.horizontal(|ui| {
                    close = close_button(ui, zh);
                    if action(ui, button, self.writable(), BLUE) {
                        self.start(Op::Write(Write::Git(op.clone())));
                        close = true;
                    }
                });
            }
            Dialog::Notice(title, detail) => {
                ui.heading(title.as_str());
                ui.label(detail.as_str());
                close = ui.button(t(zh, "关闭", "Close")).clicked()
            }
            Dialog::Checkout {
                url,
                folder,
                rev,
                login,
                error,
            } => {
                ui.heading(t(zh, "检出工作副本", "Check out a working copy"));
                let address = ui.label(t(zh, "仓库地址", "Repository URL"));
                ui.horizontal(|ui| {
                    if ui
                        .add_sized(
                            [(ui.available_width() - 100.).max(120.), 28.],
                            TextEdit::singleline(url).hint_text("https://… / file:///…"),
                        )
                        .labelled_by(address.id)
                        .changed()
                    {
                        *login = Login::default();
                        error.clear();
                    }
                    if ui.button(t(zh, "本地仓库…", "Local…")).clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_folder()
                        && let Ok(u) = url::Url::from_directory_path(path)
                    {
                        *url = u.to_string();
                        *login = Login::default();
                        error.clear();
                    }
                });
                let destination = ui.label(t(
                    zh,
                    "目标目录（空目录或新路径）",
                    "Destination (new or empty directory)",
                ));
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [(ui.available_width() - 100.).max(120.), 28.],
                        TextEdit::singleline(folder),
                    )
                    .labelled_by(destination.id);
                    if ui.button(t(zh, "选择…", "Browse…")).clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_folder()
                    {
                        *folder = path.display().to_string()
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let revision = ui.label(t(zh, "修订号", "Revision"));
                    ui.add(
                        TextEdit::singleline(rev)
                            .hint_text("HEAD")
                            .desired_width(90.),
                    )
                    .labelled_by(revision.id);
                    ui.weak(t(
                        zh,
                        "完整深度，跳过外部定义",
                        "Full depth, ignore externals",
                    ));
                });
                account(ui, login, url, error, zh);
                if url
                    .split_once(':')
                    .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("file"))
                {
                    ui.colored_label(
                        QUIET,
                        t(
                            zh,
                            "只打开可信的本地仓库。写入可能执行仓库钩子。",
                            "Only use trusted local repositories. Writes can run repository hooks.",
                        ),
                    );
                }
                if !error.is_empty() {
                    ui.colored_label(RED, error.as_str());
                    ui.label(t(zh, "目标目录和已下载内容已保留。失败后可尝试打开该目录核对状态。", "Destination contents are preserved. Open the folder to inspect any partial checkout."));
                    if !folder.is_empty()
                        && ui
                            .button(t(zh, "尝试打开目标目录", "Inspect destination"))
                            .clicked()
                    {
                        self.open(PathBuf::from(&*folder));
                        close = true;
                    }
                }
                ui.horizontal(|ui| {
                    close |= close_button(ui, zh);
                    let reason = if url.is_empty() {
                        Some(t(zh, "请输入仓库地址。", "Enter a repository URL."))
                    } else if folder.is_empty() {
                        Some(t(zh, "请选择检出目录。", "Choose a checkout directory."))
                    } else {
                        None
                    };
                    if guarded_action(ui, t(zh, "检出", "Check out"), reason, BLUE) {
                        let revision =
                            if rev.trim().is_empty() || rev.trim().eq_ignore_ascii_case("HEAD") {
                                None
                            } else if let Ok(number) = rev.trim().parse() {
                                Some(number)
                            } else {
                                *error = t(
                                    zh,
                                    "请输入数字版本号或 HEAD",
                                    "Enter a numeric revision or HEAD",
                                )
                                .into();
                                return;
                            };
                        if let Err(e) = vsctree_svn::validate_url(url) {
                            *error = e.to_string();
                            return;
                        }
                        self.launch(
                            Op::Checkout(url.clone(), PathBuf::from(&*folder), revision),
                            login.clone(),
                        );
                        close = true
                    }
                });
            }
            Dialog::Login(login, error) => {
                ui.heading(t(zh, "仓库凭据", "Repository credentials"));
                if let Some(ws) = &self.ws {
                    let url = ws.wc.url.clone();
                    ui.monospace(&url);
                    account(ui, login, &url, error, zh);
                    if !error.is_empty() {
                        ui.colored_label(RED, error.as_str());
                    }
                    ui.horizontal(|ui| {
                        close = close_button(ui, zh);
                        if action(ui, t(zh, "应用", "Apply"), true, BLUE) {
                            if let Err(e) = login.store(&url) {
                                *error = format!("{} · {e}", t(zh, "密码未保存。再次应用仅用于本次会话，或点击取消", "Password not saved. Apply again for this session only, or cancel"));
                                login.save = false;
                                return;
                            }
                            self.session.login = login.for_session();
                            close = true;
                            self.failed = false;
                            self.notice = t(
                                zh,
                                "已更新本次登录信息，请手动重试",
                                "Credentials updated. Retry the operation when ready.",
                            )
                            .into();
                        }
                    });
                } else {
                    close = true
                }
            }
            Dialog::Options => {
                ui.heading(t(zh, "偏好设置", "Preferences"));
                let mut changed = false;
                ui.horizontal(|ui| {
                    ui.label(t(zh, "语言", "Language"));
                    changed |= ui
                        .selectable_value(&mut self.prefs.english, false, "简体中文")
                        .changed();
                    changed |= ui
                        .selectable_value(&mut self.prefs.english, true, "English")
                        .changed();
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(t(zh, "界面缩放", "Zoom"));
                    let mut factor = self.prefs.zoom.unwrap_or(1.);
                    if ui
                        .add(egui::Slider::new(&mut factor, 0.8..=2.).step_by(0.1))
                        .changed()
                    {
                        self.prefs.zoom = Some(factor);
                        ctx.set_zoom_factor(factor);
                        changed = true;
                    }
                    if ui.button("100%").clicked() {
                        self.prefs.zoom = None;
                        ctx.set_zoom_factor(1.);
                        changed = true
                    }
                });
                ui.separator();
                ui.strong(t(zh, "外部合并工具", "External merge tool"));
                ui.weak(t(
                    zh,
                    "选择 KDiff3 或其他会等待编辑结束的程序。自定义程序依次接收旧基线、本地、传入、结果四个文件。",
                    "Choose KDiff3 or a blocking tool. Custom tools receive base, local, incoming and result files.",
                ));
                if let Some(path) = &self.prefs.external {
                    ui.monospace(path.display().to_string());
                }
                ui.horizontal(|ui| {
                    if ui
                        .button(t(zh, "选择程序…", "Choose executable…"))
                        .clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_file()
                    {
                        self.prefs.external = Some(path);
                        changed = true
                    }
                    if ui.button(t(zh, "清除", "Clear")).clicked() {
                        self.prefs.external = None;
                        changed = true
                    }
                });
                ui.separator();
                ui.label(format!(
                    "SVN {}  ·  {}",
                    self.version,
                    self.platform.exe.display()
                ));
                if let Some(g) = self.git() {
                    ui.monospace(format!(
                        "Git {} · {}",
                        g.version,
                        g.branch.as_deref().unwrap_or("HEAD")
                    ));
                    ui.monospace(g.head.as_deref().unwrap_or("—"));
                    if let Some(up) = &g.upstream {
                        ui.label(format!("{} · {up}", t(zh, "上游", "Upstream")));
                    }
                } else if let Some(ws) = &self.ws {
                    ui.label(format!(
                        "WC {}  ·  {}  ·  {}",
                        ws.wc.format, ws.wc.relative_url, ws.wc.uuid
                    ));
                    ui.monospace(&ws.wc.url);
                    if !ws.wc.store_pristine {
                        ui.colored_label(
                            RED,
                            t(
                                zh,
                                "此副本按需下载原件。离线时差异和还原可能不可用。",
                                "On-demand pristines. Diff and revert may require a connection.",
                            ),
                        );
                    }
                    if is_https(&ws.wc.url)
                        && ui.button(t(zh, "管理凭据…", "Credentials…")).clicked()
                    {
                        self.dialog =
                            Some(Dialog::Login(self.session.login.clone(), String::new()));
                        close = true;
                    }
                }
                if changed {
                    self.persist()
                }
                close |= ui.button(t(zh, "完成", "Done")).clicked();
            }
            Dialog::Choose(paths) => {
                ui.heading(t(zh, "选择要提交的改动", "Choose changes to commit"));
                if let Some(ws) = &self.ws {
                    ui.monospace(&ws.wc.url);
                    if let Some(g) = &ws.wc.git {
                        ui.strong(format!(
                            "Git · {} · {}",
                            g.branch.as_deref().unwrap_or("HEAD"),
                            g.short()
                        ));
                        if let Some(author) = &g.author {
                            ui.label(author);
                        } else {
                            ui.colored_label(
                                RED,
                                t(
                                    zh,
                                    "请先从「Git 操作」设置提交身份。",
                                    "Set your commit identity from the Git menu first.",
                                ),
                            );
                        }
                        ui.weak(if g.merging{t(zh,"合并提交需要勾选所有已暂存路径。","Select every staged path to finish this merge.")}else{t(zh,"提交勾选文件的完整内容。未勾选的暂存项保留，不自动推送。","Commit entire selected files. Other staged files stay staged. No automatic push.")});
                    }
                    let mut checked = paths.iter().cloned().collect::<BTreeSet<_>>();
                    let entries = &ws.snapshot.entries;
                    ui.label(format!("{} / {}", checked.len(), entries.len()));
                    ScrollArea::vertical()
                        .max_height(260.)
                        .id_salt("commit-choices")
                        .show_rows(ui, 29., entries.len(), |ui, range| {
                            for i in range {
                                let e = &entries[i];
                                ui.push_id(&e.path, |ui| {
                                    ui.horizontal(|ui| {
                                        let mut yes = checked.contains(&e.path);
                                        let (state, color) = status(e, zh);
                                        ui.colored_label(color, state);
                                        if e.stage.is_some() {
                                            ui.weak(crate::ui::stage_label(e, zh));
                                        }
                                        let path = e.path.display().to_string();
                                        let text = fit_path(
                                            ui,
                                            &path,
                                            egui::TextStyle::Body.resolve(ui.style()),
                                            ui.available_width() - 40.,
                                        );
                                        let reason = commit_blocker(e, zh, ws.wc.git.is_some());
                                        let check = ui.add_enabled(
                                            reason.is_none(),
                                            egui::Checkbox::new(&mut yes, text),
                                        );
                                        check.widget_info(|| {
                                            egui::WidgetInfo::selected(
                                                egui::Role::CheckBox,
                                                reason.is_none(),
                                                yes,
                                                format!("{path} · {state}"),
                                            )
                                        });
                                        let check = if let Some(reason) = reason {
                                            vsctree_views::explain_disabled(check, reason)
                                        } else {
                                            check.on_hover_text(&path)
                                        };
                                        if check.changed() {
                                            if yes {
                                                checked.insert(e.path.clone());
                                            } else {
                                                checked.remove(&e.path);
                                            }
                                        }
                                    })
                                });
                            }
                        });
                    *paths = checked.into_iter().collect();
                }
                let note = ui.label(t(zh, "提交说明（必填）", "Commit message (required)"));
                ui.add(
                    TextEdit::multiline(&mut self.session.draft)
                        .id_salt(("commit-note", self.ws.as_ref().map(|x| &x.wc.root)))
                        .desired_width(f32::INFINITY)
                        .desired_rows(3),
                )
                .labelled_by(note.id);
                ui.horizontal(|ui| {
                    close = close_button(ui, zh);
                    let reason = if self.git().is_some_and(|g| g.author.is_none()) {
                        Some(t(
                            zh,
                            "请先设置提交身份。",
                            "Set the commit identity first.",
                        ))
                    } else if paths.is_empty() {
                        Some(t(zh, "请至少选择一项改动。", "Select at least one change."))
                    } else if self.session.draft.trim().is_empty() {
                        Some(t(zh, "请填写提交说明。", "Enter a commit message."))
                    } else {
                        None
                    };
                    if guarded_action(ui, t(zh, "复核路径…", "Review paths…"), reason, BLUE)
                    {
                        self.start(Op::Prepare(Action::Commit, paths.clone()));
                        close = true
                    }
                });
            }
            Dialog::Review {
                plan,
                accepted,
                final_step,
            } => {
                let commit = plan.action == Action::Commit;
                let revert = plan.action == Action::Revert;
                ui.heading(match (plan.action, *final_step) {
                    (Action::Commit, _) => t(zh, "复核提交", "Review commit"),
                    (Action::Delete, _) => t(zh, "计划删除", "Schedule deletion"),
                    (_, false) => t(zh, "复核还原范围", "Review revert"),
                    (_, true) => t(zh, "最后确认", "Final confirmation"),
                });
                if let Some(ws) = &self.ws {
                    ui.monospace(&ws.wc.url);
                }
                ui.strong(format!(
                    "{} {}   ·   {} {}   ·   {} {}",
                    plan.explicit.len(),
                    t(zh, "项选中", "selected"),
                    plan.impacts.len(),
                    t(zh, "条路径受影响", "paths affected"),
                    plan.remaining,
                    t(zh, "项其他改动", "remaining changes")
                ));
                if commit {
                    ui.label(&self.session.draft);
                    if let Some(g) = self.git() {
                        ui.strong(format!(
                            "Git · {} · {}",
                            g.branch.as_deref().unwrap_or("HEAD"),
                            g.short()
                        ));
                        if let Some(author) = &g.author {
                            ui.label(author);
                        }
                        ui.weak(if g.merging {
                            t(
                                zh,
                                "将提交已复核的暂存区并完成合并。",
                                "Commit the reviewed index and complete the merge.",
                            )
                        } else {
                            t(
                                zh,
                                "只在本地提交下列路径，不推送。",
                                "Commit only these paths locally. No push.",
                            )
                        });
                    } else {
                        ui.weak(t(zh,"文件和属性一同提交。保留已有锁。","Content and properties are committed together. Existing locks are kept."));
                    }
                } else if revert && self.git().is_some() {
                    ui.colored_label(RED,t(zh,"将暂存区和工作区的所选文件还原到 HEAD，不保留备份。新增文件只取消暂存，保留磁盘内容。","Restore selected files in the index and working tree to HEAD without a backup. Added files are unstaged and kept on disk."));
                } else if revert {
                    ui.colored_label(RED,t(zh,"将丢弃所列本地改动。VSCTree 不保留备份，此操作不可撤销。撤销普通添加会保留本地文件。","Listed changes will be lost. No backup or undo. Reverting a plain addition keeps the file."));
                } else {
                    ui.colored_label(RED,t(zh,"将从磁盘移除所列项目，提交之后才从仓库删除。","Listed items will be removed from disk. The repository changes only on commit."));
                }
                ScrollArea::vertical()
                    .id_salt("impacts")
                    .max_height(262.)
                    .show_rows(ui, 27., plan.impacts.len(), |ui, range| {
                        for i in range {
                            let impact = &plan.impacts[i];
                            let e = &impact.entry;
                            let (state, color) = status(e, zh);
                            let why = match impact.reason {
                                Reason::Selected => "",
                                Reason::AddedParent => t(zh, "新增父目录", "New parent"),
                                Reason::MovePair => t(zh, "移动另一端", "Move pair"),
                                Reason::Subtree => t(zh, "关联子项", "Subtree"),
                            };
                            ui.horizontal(|ui| {
                                ui.colored_label(color, state);
                                if !why.is_empty() {
                                    ui.colored_label(BLUE, why);
                                }
                                if e.props_modified {
                                    ui.label(t(zh, "属性", "Properties"));
                                }
                                if e.locked {
                                    ui.label(t(zh, "有锁", "Locked"));
                                }
                                let name = e.path.display().to_string();
                                let display = fit_path(
                                    ui,
                                    &name,
                                    egui::TextStyle::Body.resolve(ui.style()),
                                    ui.available_width(),
                                );
                                let label = ui
                                    .add(egui::Label::new(display).truncate())
                                    .on_hover_text(&name);
                                label.widget_info(|| {
                                    egui::WidgetInfo::labeled(egui::Role::Label, true, &name)
                                });
                            });
                        }
                    });
                let risky = plan.impacts.iter().any(|i| {
                    i.reason != Reason::Selected
                        || i.entry.moved_from.is_some()
                        || i.entry.moved_to.is_some()
                        || i.entry.status == Status::Deleted && i.entry.is_dir
                });
                if risky {
                    ui.checkbox(
                        accepted,
                        t(
                            zh,
                            "已检查所有关联路径和目录影响",
                            "I reviewed the linked paths and affected subtrees",
                        ),
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    let cancel = ui.button(t(zh, "取消", "Cancel"));
                    if *final_step
                        && !ctx.memory(|mem| mem.areas().visible_last_frame(&ui.layer_id()))
                    {
                        cancel.request_focus();
                    }
                    close = cancel.clicked();
                    if commit && ui.button(t(zh, "返回修改", "Edit selection")).clicked() {
                        self.choose(plan.explicit.clone());
                        close = true
                    }
                    let label = if commit {
                        t(zh, "确认提交", "Commit")
                    } else if !revert {
                        t(zh, "确认删除", "Delete")
                    } else if !*final_step {
                        t(zh, "继续…", "Continue…")
                    } else {
                        t(zh, "确认还原", "Revert now")
                    };
                    if guarded_action(
                        ui,
                        label,
                        (risky && !*accepted).then(|| {
                            t(
                                zh,
                                "请先确认关联路径和目录影响。",
                                "Confirm the linked paths and affected subtrees first.",
                            )
                        }),
                        if commit { BLUE } else { RED },
                    ) {
                        if revert && !*final_step {
                            *final_step = true
                        } else {
                            let msg = if commit {
                                self.session.draft.clone()
                            } else {
                                String::new()
                            };
                            self.start(Op::Write(Write::Apply(plan.clone(), msg)));
                            close = true
                        }
                    }
                });
            }
            Dialog::Add(path) => {
                ui.heading(t(zh, "加入版本控制", "Add to version control"));
                ui.monospace(path.display().to_string());
                ui.label(t(
                    zh,
                    "只添加此项，不递归。之后需要单独勾选并提交。",
                    "Add only this item. Select and commit it separately.",
                ));
                ui.horizontal(|ui| {
                    close = close_button(ui, zh);
                    if action(ui, t(zh, "添加", "Add"), true, BLUE) {
                        self.start(Op::Write(Write::Add(path.clone())));
                        close = true
                    }
                });
            }
            Dialog::Move(from, to) => {
                ui.heading(t(zh, "移动或重命名", "Move or rename"));
                ui.monospace(from.display().to_string());
                ui.label(t(
                    zh,
                    "新路径（相对于工作副本根目录）",
                    "New path relative to the working copy root",
                ));
                ui.add(TextEdit::singleline(to).desired_width(f32::INFINITY));
                ui.label(t(
                    zh,
                    "移动两端将同时提交。目标已存在时停止。",
                    "Both ends must be committed together. Existing destinations are refused.",
                ));
                ui.horizontal(|ui| {
                    close = close_button(ui, zh);
                    if action(
                        ui,
                        t(zh, "移动", "Move"),
                        !to.trim().is_empty() && std::path::Path::new(to) != from.as_path(),
                        BLUE,
                    ) {
                        self.start(Op::Write(Write::Move(from.clone(), PathBuf::from(&*to))));
                        close = true
                    }
                });
            }
            Dialog::Update => {
                ui.heading(t(zh, "更新到 HEAD", "Update to HEAD"));
                if let Some(ws) = &self.ws {
                    ui.monospace(ws.wc.root.display().to_string());
                    if ws.snapshot.incomplete {
                        ui.colored_label(RED, t(zh, "副本尚未完整下载。本次将更新整个副本至 HEAD，包括未完成的目录。", "This working copy is incomplete. Update the entire copy, including incomplete directories, to HEAD."));
                    }
                    ui.label(format!("{} {}",ws.snapshot.entries.len(),t(zh,"项本地变化。更新将尝试合并，跳过外部定义，保留冲突待处理。","local changes. Merge incoming changes, skip externals and postpone conflicts.")));
                }
                ui.horizontal(|ui| {
                    close = close_button(ui, zh);
                    if action(ui, t(zh, "更新", "Update"), self.can_update(), BLUE) {
                        self.start(Op::Write(Write::Update));
                        close = true
                    }
                });
            }
            Dialog::External(m, draft) => {
                ui.heading(t(zh, "外部合并", "External merge"));
                if let Some(exe) = self.prefs.external.clone() {
                    if crate::platform::is_kdiff3(&exe) {
                        ui.label(t(zh, "KDiff3 从三份临时源文件重新合并。有冲突时会打开窗口，保存结果后关闭。已有草稿会保留到确认导入。", "KDiff3 merges three temporary sources. Save and close its window if there are conflicts. Keep your draft until you choose to import."));
                    } else {
                        ui.label(t(zh,"工具将收到三方内容及当前编辑结果的临时文件。","The tool receives temporary copies of the three sources and your current edits."));
                    }
                    ui.weak(t(
                        zh,
                        "返回后仍需复核，不自动写回工作副本。",
                        "Review the result before saving. Your working file stays unchanged.",
                    ));
                    ui.monospace(exe.display().to_string());
                    ui.horizontal(|ui| {
                        close = close_button(ui, zh);
                        if action(ui, t(zh, "启动", "Launch"), true, BLUE) {
                            self.start(Op::External(exe, m.clone(), draft.clone()));
                            close = true
                        }
                    });
                } else {
                    ui.label(t(
                        zh,
                        "请先设置外部合并工具。",
                        "Configure a merge tool first.",
                    ));
                    if ui.button(t(zh, "设置…", "Settings…")).clicked() {
                        self.dialog = Some(Dialog::Options);
                        close = true
                    }
                    close |= close_button(ui, zh)
                }
            }
            Dialog::ImportMerge(candidate) => {
                ui.heading(t(zh, "导入外部合并结果？", "Import external merge result?"));
                ui.label(t(zh, "导入会替换编辑器中的草稿。工作文件保持不变，保存前仍需复核。", "Import replaces your draft in the editor. Review it before saving to the working copy."));
                ScrollArea::both()
                    .id_salt("external-result")
                    .max_height(260.)
                    .show(ui, |ui| {
                        ui.monospace(candidate.result());
                    });
                ui.horizontal_wrapped(|ui| {
                    close = ui.button(t(zh, "保留草稿", "Keep draft")).clicked();
                    if let Some(crate::state::Detail::Merge(_, Some(editor))) = &mut self.detail
                        && action(ui, t(zh, "导入结果", "Import result"), true, BLUE)
                    {
                        std::mem::swap(editor, candidate);
                        self.external_result_ready();
                        close = true;
                    }
                });
            }
            Dialog::Resolve(m, resolution) => {
                ui.heading(t(zh, "确认合并结果", "Confirm conflict resolution"));
                ui.monospace(m.conflict.path.display().to_string());
                let result = match resolution {
                    Resolution::Text(text) => text.as_str(),
                    Resolution::Local => t(zh, "保留本地文件", "Keep local file"),
                    Resolution::Incoming => {
                        t(zh, "用传入文件覆盖本地版本", "Overwrite with incoming file")
                    }
                    Resolution::Working => &m.working,
                };
                ScrollArea::both().max_height(270.).show(ui, |ui| {
                    ui.monospace(result);
                });
                ui.colored_label(
                    RED,
                    if self.git().is_some() {
                        t(
                            zh,
                            "保存结果并暂存，解决此冲突。不会自动提交。",
                            "Save and stage the resolution without committing.",
                        )
                    } else {
                        t(
                            zh,
                            "保存并标记为已解决，不自动提交。",
                            "Save and mark resolved. No automatic commit.",
                        )
                    },
                );
                ui.horizontal(|ui| {
                    close = close_button(ui, zh);
                    if action(
                        ui,
                        t(zh, "保存并标记已解决", "Save and resolve"),
                        true,
                        BLUE,
                    ) {
                        self.start(Op::Write(Write::Resolve(m.clone(), resolution.clone())));
                        close = true
                    }
                });
            }
            Dialog::Recovery => {
                ui.heading(t(zh, "核对写入结果", "Check previous write"));
                ui.label(RichText::new(t(zh,"上一次操作可能已经生效。先检查历史与本地状态，避免重复写入。","The previous operation may have succeeded. Check history and local changes before writing again.")).color(RED));
                ui.horizontal_wrapped(|ui| {
                    close = close_button(ui, zh);
                    if ui.button(t(zh, "查历史", "History")).clicked() {
                        self.history(".".into());
                        close = true
                    }
                    if action(
                        ui,
                        t(zh, "我已核对，重新扫描", "Verified, rescan"),
                        !self.worker.busy(),
                        BLUE,
                    ) {
                        self.start(Op::Acknowledge);
                        close = true
                    }
                });
            }
        }
        *should_close = close;
    }
}
