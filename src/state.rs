use crate::jobs::{Op, Output, Response, TreeRead, Worker, Workspace, expandable};
use crate::platform::{Login, Platform, Settings};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
};
use vsctree_svn::git::{Comparison, GitInfo, Operation};
use vsctree_svn::{Entry, ErrorKind, Merge, Plan, Resolution, Status};
use vsctree_views::{ConflictView, DiffView, HistoryView, LogEntry};

pub fn t(zh: bool, cn: &'static str, en: &'static str) -> &'static str {
    if zh { cn } else { en }
}

pub fn revision_label(range: Option<vsctree_svn::RevisionRange>, zh: bool) -> String {
    let Some(r) = range else {
        return t(zh, "副本版本未知", "Revision unknown").into();
    };
    let mut label = if r.low == r.high {
        format!("{} r{}", t(zh, "工作副本", "Working copy"), r.low)
    } else {
        format!("{} r{}–r{}", t(zh, "混合版本", "Mixed"), r.low, r.high)
    };
    if r.switched {
        label.push_str(t(zh, " · 含切换路径", " · Switched"));
    }
    if r.sparse {
        label.push_str(t(zh, " · 稀疏", " · Sparse"));
    }
    label
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Changes,
    Tree,
    History,
}
#[derive(Default)]
pub struct Session {
    pub checked: BTreeSet<PathBuf>,
    pub open_dirs: BTreeSet<PathBuf>,
    pub focus: Option<PathBuf>,
    pub filter: String,
    pub draft: String,
    pub login: Login,
    pub uuid: String,
    pub url: String,
    // Keep only edits, in memory. The complete SVN merge must still match
    // before restoring an editor, even when a conflict at the same path recurs.
    merge_drafts: HashMap<PathBuf, (Box<Merge>, Box<ConflictView>)>,
}
impl Session {
    fn reconcile(&mut self, ws: &Workspace) {
        if self.uuid != ws.wc.uuid || self.url != ws.wc.url {
            *self = Self {
                uuid: ws.wc.uuid.clone(),
                url: ws.wc.url.clone(),
                ..Default::default()
            };
        }
        let valid: BTreeSet<_> = ws
            .snapshot
            .entries
            .iter()
            .filter(|e| e.committable())
            .map(|e| e.path.as_path())
            .collect();
        self.checked.retain(|p| valid.contains(p.as_path()));
        self.merge_drafts
            .retain(|p, _| ws.snapshot.conflicts.iter().any(|c| c.path == *p));
    }
}
pub enum Detail {
    Diff(Box<DiffView>, bool),
    Merge(Box<Merge>, Option<Box<ConflictView>>),
}
#[derive(Default)]
pub struct History {
    pub view: HistoryView,
    pub rows: Vec<LogEntry>,
    pub more: bool,
    pub path: PathBuf,
    pub diff: Option<(String, Box<DiffView>, bool)>,
}
pub enum Dialog {
    GitCreate {
        clone: bool,
        source: String,
        folder: String,
        error: String,
    },
    GitBranch(String),
    GitIdentity(String, String),
    GitConfirm(Operation),
    Checkout {
        url: String,
        folder: String,
        rev: String,
        login: Login,
        error: String,
    },
    Login(Login, String),
    Options,
    Update,
    Move(PathBuf, String),
    Add(PathBuf),
    Choose(Vec<PathBuf>),
    Review {
        plan: Plan,
        accepted: bool,
        final_step: bool,
    },
    Resolve(Box<Merge>, Resolution),
    Recovery,
    External(Box<Merge>, String),
    ImportMerge(Box<ConflictView>),
    Notice(String, String),
}
pub struct Desktop {
    #[cfg(feature = "ui-smoke")]
    pub probe: crate::smoke::Probe,
    pub platform: Platform,
    pub prefs: Settings,
    pub version: String,
    pub worker: Worker,
    pub ws: Option<Workspace>,
    pub session: Session,
    saved: HashMap<PathBuf, Session>,
    pub tab: Tab,
    pub tree_dir: PathBuf,
    pub tree: Vec<Entry>,
    pub detail: Option<Detail>,
    pub history: History,
    pub dialog: Option<Dialog>,
    pub notice: String,
    pub failed: bool,
    pub stale: bool,
    pub hide_sidebar: bool,
    pub compact_detail: bool,
    pub activity: &'static str,
    pub filter_focus: bool,
    pub last_size: Option<[f32; 2]>,
    pub last_commit: Option<u64>,
    pub git_commit: Option<String>,
    pub comparison: Comparison,
    pub startup: Option<PathBuf>,
    pub expanded: bool,
    pub(crate) first_frame: bool,
}
impl Desktop {
    pub fn new(
        platform: Platform,
        prefs: Settings,
        version: String,
        ctx: egui::Context,
        start: Option<PathBuf>,
    ) -> Self {
        let worker = Worker::new(platform.clone(), ctx);
        let startup = start.or_else(|| prefs.recent.first().cloned());
        Self {
            platform,
            prefs,
            version,
            worker,
            ws: None,
            session: Session::default(),
            saved: HashMap::new(),
            tab: Tab::Changes,
            tree_dir: ".".into(),
            tree: vec![],
            detail: None,
            history: History::default(),
            dialog: None,
            notice: String::new(),
            failed: false,
            stale: false,
            hide_sidebar: false,
            compact_detail: false,
            activity: "",
            filter_focus: false,
            last_size: None,
            last_commit: None,
            git_commit: None,
            comparison: Comparison::Working,
            startup,
            expanded: false,
            first_frame: true,
            #[cfg(feature = "ui-smoke")]
            probe: crate::smoke::Probe::new(),
        }
    }
    pub fn git(&self) -> Option<&GitInfo> {
        self.ws.as_ref()?.wc.git.as_deref()
    }
    pub fn git_create(&mut self, clone: bool) {
        self.dialog = Some(Dialog::GitCreate {
            clone,
            source: String::new(),
            folder: String::new(),
            error: String::new(),
        })
    }
    pub fn zh(&self) -> bool {
        !self.prefs.english
    }
    pub fn persist(&mut self) {
        if let Err(e) = self.platform.save(&self.prefs) {
            self.fail(format!(
                "{} · {e}",
                t(self.zh(), "无法保存偏好设置", "Could not save settings")
            ))
        }
    }
    pub fn fail(&mut self, msg: String) {
        self.failed = true;
        self.notice = msg
    }
    pub(crate) fn external_result_ready(&mut self) {
        self.status(
            t(
                self.zh(),
                "外部结果待复核，工作文件未改动",
                "Review the external result. Working file unchanged.",
            )
            .into(),
        );
    }
    fn status(&mut self, msg: String) {
        self.failed = false;
        self.notice = msg
    }
    pub fn ready(&self) -> bool {
        self.ws.is_some() && !self.worker.writing() && !self.worker.opening() && !self.stale
    }
    pub fn update_blocker(&self) -> Option<&'static str> {
        let zh = self.zh();
        let Some(ws) = &self.ws else {
            return Some(t(zh, "请先打开工作副本。", "Open a working copy first."));
        };
        if self.worker.writing() || self.worker.opening() {
            Some(t(
                zh,
                "请等待当前操作结束。",
                "Wait for the current operation to finish.",
            ))
        } else if self.stale {
            Some(t(
                zh,
                "需要刷新完成后才能写入。",
                "Refresh the working copy before writing.",
            ))
        } else if ws.recovery {
            Some(t(
                zh,
                "请先核对上次写入结果。",
                "Check the previous write first.",
            ))
        } else if self.git().is_some_and(|g| g.operation.is_some()) {
            Some(t(
                zh,
                "请在 Git 中完成当前操作后刷新。",
                "Finish the operation in Git, then refresh.",
            ))
        } else if ws.snapshot.wc_locked {
            Some(t(
                zh,
                "工作副本有管理锁，请检查未完成的操作。",
                "Working copy locked. Check for unfinished operations.",
            ))
        } else {
            None
        }
    }
    pub fn write_blocker(&self) -> Option<&'static str> {
        self.update_blocker().or_else(|| {
            self.ws
                .as_ref()
                .is_some_and(|w| w.snapshot.incomplete)
                .then(|| {
                    t(
                        self.zh(),
                        "请先更新，补齐未完成的工作副本。",
                        "Update the incomplete working copy first.",
                    )
                })
        })
    }
    pub fn can_update(&self) -> bool {
        self.update_blocker().is_none()
    }
    pub fn writable(&self) -> bool {
        self.write_blocker().is_none()
    }
    pub fn start(&mut self, op: Op) {
        let allowed = match &op {
            Op::Write(crate::jobs::Write::Update) => self.can_update(),
            Op::Write(_) | Op::Prepare(..) => self.writable(),
            _ => true,
        };
        if !allowed {
            return;
        }
        let login = if matches!(op, Op::Open(_)) {
            Login::default()
        } else {
            self.session.login.clone()
        };
        self.launch(op, login);
    }
    pub fn launch(&mut self, op: Op, login: Login) {
        if self.worker.writing() {
            return;
        }
        let zh = self.zh();
        self.activity = match &op {
            Op::Open(_) | Op::Refresh => t(zh, "扫描工作副本…", "Scanning working copy…"),
            Op::Checkout(..) => t(zh, "正在检出…", "Checking out…"),
            Op::GitCreate(Some(_), _) => t(zh, "正在克隆 Git 仓库…", "Cloning Git repository…"),
            Op::GitCreate(None, _) => t(zh, "正在创建 Git 仓库…", "Creating Git repository…"),
            Op::Tree(..) => t(zh, "读取目录…", "Reading folder…"),
            Op::GitDiff(..) | Op::GitRevision(..) | Op::Preview(..) | Op::Revision(..) => {
                t(zh, "读取差异…", "Reading changes…")
            }
            Op::Log(..) => t(zh, "读取历史…", "Loading history…"),
            Op::Prepare(..) => t(zh, "核对路径和内容…", "Checking paths and contents…"),
            Op::Write(crate::jobs::Write::Update) => {
                t(zh, "更新并检查冲突…", "Updating and checking conflicts…")
            }
            Op::Write(write) if write.key() == "commit" => {
                t(zh, "提交并核对版本…", "Committing and verifying revision…")
            }
            Op::Write(_) => t(zh, "写入并重新扫描…", "Writing and rescanning…"),
            Op::External(..) => t(zh, "等待外部合并工具关闭…", "Waiting for merge tool…"),
            Op::Acknowledge => t(zh, "重新核对工作副本…", "Rechecking working copy…"),
        };
        if matches!(op, Op::Refresh) {
            self.stale = true
        }
        if matches!(
            op,
            Op::Open(_)
                | Op::Checkout(..)
                | Op::GitCreate(..)
                | Op::Write(_)
                | Op::Refresh
                | Op::Log(..)
        ) {
            self.git_commit = None;
            self.last_commit = None
        }
        self.worker
            .submit(self.ws.as_ref().map(|ws| ws.wc.clone()), op, login);
    }
    pub fn open(&mut self, path: PathBuf) {
        self.start(Op::Open(path))
    }
    pub fn forget(&mut self, path: &Path) {
        if self.worker.busy() {
            return;
        }
        self.prefs.recent.retain(|x| x != path);
        self.saved.remove(path);
        if self.ws.as_ref().is_some_and(|w| w.wc.root == path) {
            self.ws = None;
            self.session = Session::default();
            self.detail = None;
            self.tree.clear();
            self.history = History::default();
            self.tab = Tab::Changes;
            self.notice.clear();
            self.stale = false;
        }
        self.persist();
    }
    pub fn choose(&mut self, paths: Vec<PathBuf>) {
        if self.writable() {
            self.dialog = Some(Dialog::Choose(paths))
        }
    }
    pub fn history(&mut self, path: PathBuf) {
        if !self.ready() {
            return;
        }
        self.leave_detail();
        self.tab = Tab::History;
        self.history = History {
            path: path.clone(),
            ..Default::default()
        };
        self.start(Op::Log(path, None))
    }
    pub fn folder(&mut self, path: PathBuf) {
        if !self.ready() {
            return;
        }
        self.tab = Tab::Tree;
        self.compact_detail = false;
        self.session.filter.clear();
        self.tree_dir = path;
        self.reload_tree();
    }
    fn reload_tree(&mut self) {
        self.tree.clear();
        self.leave_detail();
        self.start(Op::Tree(
            self.tree_dir.clone(),
            self.session.open_dirs.clone(),
        ));
    }
    pub fn toggle_folder(&mut self, entry: &Entry) {
        if self.tab != Tab::Tree || !self.ready() || !expandable(entry) {
            return;
        }
        let path = &entry.path;
        if self.session.open_dirs.remove(path) {
            // Retain descendant expansion preferences, never their old SVN
            // status. A later expansion always reads fresh entries.
            self.tree
                .retain(|e| e.path == *path || !e.path.starts_with(path));
            if self
                .session
                .focus
                .as_ref()
                .is_some_and(|p| p != path && p.starts_with(path))
            {
                self.preview(entry);
            }
        } else {
            self.start(Op::Tree(path.clone(), self.session.open_dirs.clone()));
        }
    }
    fn install_tree(&mut self, read: TreeRead) {
        if self.tab != Tab::Tree {
            return;
        }
        let TreeRead {
            dir,
            rows,
            expired,
            warning,
        } = read;
        if dir != self.tree_dir {
            // A cancelled read never opens a branch. Only insert under the
            // visible parent that issued this request.
            if let Some(i) = self
                .tree
                .iter()
                .position(|e| e.path == dir && expandable(e))
                && self.session.open_dirs.insert(dir)
            {
                self.tree.splice(i + 1..i + 1, rows);
            } else {
                return;
            }
        } else {
            self.tree = rows;
        }
        for path in expired {
            self.session.open_dirs.remove(&path);
        }
        if let Some(message) = warning {
            let reason = t(
                self.zh(),
                "部分目录未能展开",
                "Could not expand all folders",
            );
            self.fail(format!("{reason} · {message}"));
        }
        if self.detail.is_none() {
            let focus = self.session.focus.as_ref();
            if let Some(e) = self.tree.iter().find(|e| Some(&e.path) == focus).cloned() {
                self.preview(&e);
            } else {
                self.session.focus = None;
            }
        }
    }
    pub fn changes(&mut self) {
        if !self.ready() {
            return;
        }
        self.tab = Tab::Changes;
        self.compact_detail = false;
        self.session.filter.clear();
        self.focus_first();
    }
    pub fn focus_first(&mut self) {
        let file = self.ws.as_ref().and_then(|w| {
            let entries = &w.snapshot.entries;
            entries
                .iter()
                .find(|e| Some(&e.path) == self.session.focus.as_ref())
                .or_else(|| entries.first())
                .cloned()
        });
        self.leave_detail();
        if let Some(e) = file {
            self.preview(&e)
        } else {
            self.session.focus = None
        }
    }
    fn leave_detail(&mut self) {
        if let Some(Detail::Merge(m, Some(editor))) = self.detail.take()
            && editor.result() != m.working
        {
            self.session
                .merge_drafts
                .insert(m.conflict.path.clone(), (m, editor));
        }
    }
    pub fn preview(&mut self, e: &Entry) {
        if !self.ready() {
            return;
        }
        self.session.focus = Some(e.path.clone());
        self.leave_detail();
        self.expanded = false;
        self.comparison = Comparison::Working;
        if e.status == Status::Incomplete {
            self.worker.cancel();
            return;
        }
        if !e.boundary
            && !e.switched
            && !matches!(
                e.status,
                Status::External | Status::Missing | Status::Obstructed
            )
        {
            if self.git().is_some() && !e.conflicted() {
                self.start(Op::GitDiff(e.path.clone(), Comparison::Working, false));
            } else {
                self.start(Op::Preview(e.path.clone(), e.conflicted(), false));
            }
        } else {
            self.worker.cancel();
            self.fail(
                t(
                    self.zh(),
                    "此路径缺失、被阻挡或位于副本边界。请检查路径后刷新。",
                    "Missing, obstructed or outside this working copy. Check the path and refresh.",
                )
                .into(),
            );
        }
    }
    fn install(&mut self, ws: Workspace, new_project: bool, login: Option<Login>) {
        self.leave_detail();
        let root = ws.wc.root.clone();
        let same = self
            .ws
            .as_ref()
            .is_some_and(|a| a.wc.root == root && a.wc.uuid == ws.wc.uuid && a.wc.url == ws.wc.url);
        if !same {
            self.dialog = None;
            if let Some(prev) = self.ws.take() {
                self.saved
                    .insert(prev.wc.root, std::mem::take(&mut self.session));
            }
            self.session = self.saved.remove(&root).unwrap_or_default();
        }
        self.session.reconcile(&ws);
        if let Some(l) = login {
            self.session.login = l
        }
        self.stale = false;
        self.ws = Some(ws);
        if new_project || !same {
            self.tab = Tab::Changes;
            self.compact_detail = false;
            self.tree.clear();
            self.tree_dir = ".".into();
            self.prefs.recent.retain(|x| x != &root);
            self.prefs.recent.insert(0, root);
            self.persist();
        }
        self.history = History::default();
        match self.tab {
            Tab::Changes => self.focus_first(),
            Tab::Tree => self.reload_tree(),
            Tab::History => self.history(".".into()),
        }
    }

    pub fn receive(&mut self, resp: Response) {
        let Response {
            op, result, login, ..
        } = resp;
        let zh = self.zh();
        match result {
            Ok(Output::Opened(ws)) => {
                let checkout = matches!(op, Op::Checkout(..));
                let msg = format!(
                    "{} · {} {}",
                    t(zh, "本地扫描完成", "Scan complete"),
                    ws.snapshot.entries.len(),
                    t(zh, "项", "items")
                );
                if ws.snapshot.wc_locked {
                    self.fail(if ws.wc.git.is_some(){t(zh,"Git 暂存区已锁定，请检查其他客户端后刷新。","Git index locked. Check other clients, then refresh.")}else{t(zh, "SVN 工作副本被锁定，当前只读。请先核对其他客户端和中断的操作，再刷新。", "SVN working copy locked. Check other clients and interrupted operations, then refresh.")}.into());
                } else if ws.snapshot.incomplete {
                    self.fail(t(zh, "工作副本未完成。请先核对上次操作，再点击“更新”补齐内容。", "Incomplete working copy. Review the last operation, then choose Update to finish.").into());
                } else {
                    self.status(msg);
                }
                if checkout && let Err(e) = login.store(&ws.wc.url) {
                    self.fail(format!(
                        "{} · {e}",
                        t(
                            zh,
                            "检出成功，凭据未保存",
                            "Checked out, credentials not saved"
                        )
                    ))
                }
                self.install(
                    ws,
                    matches!(op, Op::Open(_) | Op::Checkout(..) | Op::GitCreate(..)),
                    checkout.then(|| login.for_session()),
                );
            }
            Ok(Output::Tree(read)) => self.install_tree(read),
            Ok(Output::Preview(path, view, truncated)) => {
                if self.session.focus.as_ref() == Some(&path) {
                    self.expanded = matches!(op, Op::Preview(_, _, true) | Op::GitDiff(_, _, true));
                    let view = if let Op::GitDiff(_, mode, _) = op {
                        self.comparison = mode;
                        let index = t(zh, "暂存区", "Index");
                        let working = t(zh, "工作区", "Working tree");
                        let (left, right) = match mode {
                            Comparison::Working => ("HEAD", working),
                            Comparison::Staged => ("HEAD", index),
                            Comparison::Unstaged => (index, working),
                        };
                        Box::new(view.labels(left, right))
                    } else {
                        view
                    };
                    self.detail = Some(Detail::Diff(view, truncated))
                }
            }
            Ok(Output::Merge(m, mut editor)) => {
                if self.session.focus.as_ref() == Some(&m.conflict.path) {
                    if let Some((previous, saved)) =
                        self.session.merge_drafts.remove(&m.conflict.path)
                    {
                        if previous == m {
                            editor = Some(saved);
                        } else {
                            self.dialog = Some(Dialog::Notice(
                                t(
                                    zh,
                                    "冲突来源已变，以下为旧草稿，请按需复制",
                                    "Conflict changed. Copy previous draft if needed",
                                )
                                .into(),
                                saved.result().to_owned(),
                            ));
                        }
                    }
                    if matches!(&op, Op::External(..))
                        && let Some(Detail::Merge(original, Some(draft))) = &self.detail
                        && original == &m
                        && draft.result() != m.working
                        && let Some(candidate) = &editor
                        && draft.result() != candidate.result()
                    {
                        self.dialog = editor.map(Dialog::ImportMerge);
                        self.status(
                            t(
                                zh,
                                "已保留草稿，工作文件未改动",
                                "Kept your draft. Working file unchanged.",
                            )
                            .into(),
                        );
                    } else {
                        self.detail = Some(Detail::Merge(m, editor));
                        if matches!(&op, Op::External(..)) {
                            self.external_result_ready();
                        }
                    }
                }
            }
            Ok(Output::Log(path, rows, more)) => {
                if path == self.history.path {
                    self.history.rows.extend(rows);
                    self.history.more = more
                }
            }
            Ok(Output::Revision(title, view, truncated)) => {
                self.history.diff = Some((title, view, truncated))
            }
            Ok(Output::Prepared(plan)) => {
                self.dialog = Some(Dialog::Review {
                    plan,
                    accepted: false,
                    final_step: false,
                })
            }
            Ok(Output::Written(receipt)) => {
                self.tab = Tab::Changes;
                self.session.filter.clear();
                self.last_commit = receipt.revision;
                self.git_commit = receipt.git_commit;
                if let Some(id) = &self.git_commit {
                    self.session.draft.clear();
                    self.status(format!(
                        "{} {}",
                        t(zh, "已提交到本地", "Committed locally"),
                        &id[..10]
                    ));
                } else if let Some(r) = receipt.revision {
                    self.session.draft.clear();
                    self.status(format!("{} r{r}", t(zh, "已提交到", "Committed to")));
                } else {
                    let msg = match receipt.operation {
                        "identity" => {
                            t(zh, "已保存当前仓库的提交身份", "Repository identity saved")
                        }
                        "stage" => t(zh, "已暂存", "Staged"),
                        "unstage" => t(
                            zh,
                            "已取消暂存，工作区文件保留",
                            "Unstaged. Working files retained.",
                        ),
                        "branch" => t(zh, "已创建并切换分支", "Created and switched branch"),
                        "switch" => t(zh, "已切换分支", "Switched branch"),
                        "fetch" => t(zh, "已获取远端引用", "Fetched remote refs"),
                        "push" => t(zh, "已推送至 origin", "Pushed to origin"),
                        "pull" => t(zh, "已与远端同步", "Pulled from origin"),
                        "update" => t(zh, "更新完成", "Updated"),
                        "resolve" => t(
                            zh,
                            "已解决，请检查本地改动",
                            "Resolved. Check remaining changes",
                        ),
                        "add" => t(zh, "已添加，尚未提交", "Added, not committed"),
                        "move" => t(zh, "已移动，尚未提交", "Moved, not committed"),
                        "delete" => t(
                            zh,
                            "已计划删除，尚未提交",
                            "Scheduled deletion, not committed",
                        ),
                        _ => t(zh, "还原完成", "Reverted"),
                    };
                    self.status(msg.into());
                }
                match receipt.workspace {
                    Ok(ws) => {
                        if receipt.operation == "update" && ws.wc.git.is_none() {
                            if let Some(range) = ws.revisions
                                && range.low == range.high
                                && !range.switched
                                && !range.sparse
                            {
                                self.status(format!(
                                    "{} r{}",
                                    t(zh, "已更新至", "Updated to"),
                                    range.high
                                ));
                            } else {
                                self.notice
                                    .push_str(&format!(" · {}", revision_label(ws.revisions, zh)));
                            }
                        }
                        if let Some(c) = ws.snapshot.conflicts.first() {
                            self.compact_detail = true;
                            self.session.focus = Some(c.path.clone());
                            self.notice.push_str(&format!(
                                " · {} {}",
                                ws.snapshot.conflicts.len(),
                                t(
                                    zh,
                                    "个待解决冲突",
                                    if ws.snapshot.conflicts.len() == 1 {
                                        "unresolved conflict"
                                    } else {
                                        "unresolved conflicts"
                                    }
                                )
                            ));
                        }
                        self.install(ws, false, None);
                    }
                    Err(e) => {
                        self.stale = true;
                        self.fail(format!(
                            "{} · {} · {e}",
                            self.notice,
                            t(zh, "请重新扫描", "Refresh required")
                        ))
                    }
                }
                if let Some(msg) = receipt.warning {
                    self.fail(format!("{} · {msg}", self.notice))
                }
            }
            Err(e) => {
                // The dialog can change the selection independently of the
                // main list. Retain the exact explicit scope for a retry.
                let failed_selection = match &op {
                    Op::Write(crate::jobs::Write::Apply(plan, _))
                        if plan.action == vsctree_svn::Action::Commit =>
                    {
                        Some(&plan.explicit)
                    }
                    Op::Prepare(vsctree_svn::Action::Commit, paths) => Some(paths),
                    _ => None,
                };
                if let Some(paths) = failed_selection {
                    self.session.checked = paths.iter().cloned().collect();
                }
                let auth = e.kind == ErrorKind::Authentication;
                let reason = match e.kind {
                    ErrorKind::UpgradeRequired => t(
                        zh,
                        "旧版工作副本，未自动升级。请先备份后用可信的 SVN 客户端升级，或另行检出",
                        "Older working copy left unchanged. Back up and upgrade with a trusted SVN client, or check out a new copy",
                    ),
                    ErrorKind::OutOfDate => {
                        t(zh, "版本过期，请先更新", "Out of date. Update first")
                    }
                    ErrorKind::Locked if self.git().is_some() => {
                        t(zh, "Git 暂存区已锁定", "Git index locked")
                    }
                    ErrorKind::Git => t(zh, "Git 操作未完成", "Git operation failed"),
                    ErrorKind::Locked => t(
                        zh,
                        "副本被锁定，请检查其他 SVN 客户端",
                        "Locked. Check other SVN clients",
                    ),
                    ErrorKind::Authentication => {
                        t(zh, "登录失败，请检查账号", "Authentication failed")
                    }
                    ErrorKind::Certificate => t(
                        zh,
                        "无法验证服务器证书，已停止",
                        "Certificate verification failed",
                    ),
                    ErrorKind::UnknownOutcome => t(
                        zh,
                        "结果待核对，禁止重复提交",
                        "Unknown result. Verify before retrying",
                    ),
                    ErrorKind::Stale => t(
                        zh,
                        "副本已变化，请刷新并重新复核",
                        "Working copy changed. Refresh and review",
                    ),
                    ErrorKind::Cancelled => t(
                        zh,
                        "已取消，请检查实际状态",
                        "Cancelled. Check the actual state",
                    ),
                    ErrorKind::Permission => t(zh, "没有访问权限", "Permission denied"),
                    ErrorKind::StorageFull => t(
                        zh,
                        "磁盘空间不足。请释放空间，刷新并核对上次操作的结果后再继续",
                        "Disk full. Free space, refresh and verify the previous operation before continuing",
                    ),
                    ErrorKind::Network => t(
                        zh,
                        "连接失败，请检查网络和仓库地址",
                        "Check the network and repository URL",
                    ),
                    ErrorKind::TooLarge => t(zh, "超出安全读取上限", "Read limit exceeded"),
                    ErrorKind::Unsupported => t(
                        zh,
                        "无法安全执行，请检查路径和副本状态",
                        "Unsupported operation. Check paths and status",
                    ),
                    ErrorKind::Conflict => t(
                        zh,
                        "请检查冲突或被跳过的路径",
                        "Check conflicts or skipped paths",
                    ),
                    _ => t(zh, "操作未完成", "Operation incomplete"),
                };
                self.fail(format!("{reason} · {e}"));
                if let Op::GitCreate(source, folder) = op {
                    self.dialog = Some(Dialog::GitCreate {
                        clone: source.is_some(),
                        source: source.unwrap_or_default(),
                        folder: folder.display().to_string(),
                        error: self.notice.clone(),
                    });
                    return;
                }
                if let Op::Checkout(url, folder, rev) = op {
                    self.dialog = Some(Dialog::Checkout {
                        url,
                        folder: folder.display().to_string(),
                        rev: rev.map(|r| r.to_string()).unwrap_or_default(),
                        login: Login {
                            user: login.user,
                            ..Default::default()
                        },
                        error: self.notice.clone(),
                    });
                    return;
                }
                if matches!(op, Op::Write(_))
                    || (matches!(e.kind, ErrorKind::Stale | ErrorKind::Locked)
                        && matches!(
                            op,
                            Op::Prepare(..)
                                | Op::Preview(..)
                                | Op::Tree(..)
                                | Op::Revision(..)
                                | Op::GitRevision(..)
                                | Op::GitDiff(..)
                                | Op::Log(..)
                                | Op::External(..)
                        ))
                {
                    self.stale = true;
                    if let Some(ws) = &mut self.ws {
                        ws.recovery = self.platform.interrupted(&ws.wc.root)
                    }
                    self.tab = Tab::Changes;
                    self.leave_detail();
                    let message = self.notice.clone();
                    self.start(Op::Refresh);
                    self.notice = message.clone();
                    self.dialog = Some(Dialog::Notice(reason.into(), message));
                }
                if auth {
                    self.dialog = Some(Dialog::Login(
                        Login {
                            user: login.user,
                            ..Default::default()
                        },
                        self.notice.clone(),
                    ))
                }
            }
        }
    }
}
