//! One serial worker per application. New reads supersede obsolete ones. Once
//! a write has begun its receipt always reaches the owning window before reuse.
use crate::platform::{self, Login, Platform};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};
use vsctree_svn::git::{self, Comparison, Git, Operation};
use vsctree_svn::{
    Action, Entry, Error, ErrorKind, LogPath, Merge, Plan, Resolution, Result, Snapshot,
    WorkingCopy,
};
use vsctree_views as views;

pub const PAGE: usize = 100;

pub enum Op {
    Open(PathBuf),
    Checkout(String, PathBuf, Option<u64>),
    GitCreate(Option<String>, PathBuf),
    GitRevision(String, LogPath),
    GitDiff(PathBuf, Comparison, bool),
    Refresh,
    Tree(PathBuf, BTreeSet<PathBuf>),
    Preview(PathBuf, bool, bool),
    Log(PathBuf, Option<u64>),
    Revision(u64, LogPath),
    Prepare(Action, Vec<PathBuf>),
    Write(Write),
    External(PathBuf, Box<Merge>, String),
    Acknowledge,
}
pub enum Write {
    Git(Operation),
    Apply(Plan, String),
    Add(PathBuf),
    Move(PathBuf, PathBuf),
    Update,
    Resolve(Box<Merge>, Resolution),
}
impl Write {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Git(op) => match op {
                Operation::Identity(..) => "identity",
                Operation::Stage(_) => "stage",
                Operation::Unstage(_) => "unstage",
                Operation::CreateBranch(_) => "branch",
                Operation::Switch(_) => "switch",
                Operation::Fetch => "fetch",
                Operation::Pull => "pull",
                Operation::Push => "push",
            },
            Self::Apply(p, _) => match p.action {
                Action::Commit => "commit",
                Action::Delete => "delete",
                Action::Revert => "revert",
            },
            Self::Add(_) => "add",
            Self::Move(..) => "move",
            Self::Update => "update",
            Self::Resolve(..) => "resolve",
        }
    }
}
impl Op {
    pub fn write(&self) -> bool {
        matches!(
            self,
            Self::Write(_)
                | Self::Checkout(..)
                | Self::GitCreate(..)
                | Self::Acknowledge
                | Self::External(..)
        )
    }
    pub fn cancellable(&self) -> bool {
        !self.write()
            || matches!(
                self,
                Self::Checkout(..) | Self::GitCreate(..) | Self::Write(Write::Update)
            )
    }
}
pub struct Workspace {
    pub wc: WorkingCopy,
    pub snapshot: Snapshot,
    pub revisions: Option<vsctree_svn::RevisionRange>,
    pub recovery: bool,
}
pub struct Receipt {
    pub git_commit: Option<String>,
    pub operation: &'static str,
    pub revision: Option<u64>,
    pub warning: Option<String>,
    pub workspace: Result<Workspace>,
}
pub struct TreeRead {
    pub dir: PathBuf,
    pub rows: Vec<Entry>,
    pub expired: Vec<PathBuf>,
    pub warning: Option<String>,
}
pub enum Output {
    Opened(Workspace),
    Tree(TreeRead),
    Preview(PathBuf, Box<views::DiffView>, bool),
    Merge(Box<Merge>, Option<Box<views::ConflictView>>),
    Log(PathBuf, Vec<views::LogEntry>, bool),
    Revision(String, Box<views::DiffView>, bool),
    Prepared(Plan),
    Written(Receipt),
}
struct Request {
    id: u64,
    wc: Option<WorkingCopy>,
    op: Op,
    login: Login,
    cancel: Arc<AtomicBool>,
}
pub struct Response {
    pub op: Op,
    pub result: Result<Output>,
    pub login: Login,
    pub id: u64,
}
struct Running {
    cancel: Arc<AtomicBool>,
    write: bool,
    cancellable: bool,
    opening: bool,
}
pub struct Worker {
    tx: mpsc::Sender<Request>,
    rx: mpsc::Receiver<Response>,
    generation: u64,
    running: Option<Running>,
}
impl Worker {
    pub fn new(p: Platform, ctx: egui::Context) -> Self {
        let (tx, requests) = mpsc::channel::<Request>();
        let (responses, rx) = mpsc::channel();
        thread::spawn(move || {
            for r in requests {
                if r.cancel.load(Ordering::Acquire) {
                    let _ = responses.send(Response {
                        id: r.id,
                        op: r.op,
                        result: Err(Error {
                            kind: ErrorKind::Cancelled,
                            message: "Cancelled.".into(),
                        }),
                        login: r.login,
                    });
                    ctx.request_repaint();
                    continue;
                }
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(&p, &r)))
                        .unwrap_or_else(|_| {
                            Err(Error {
                                kind: if r.op.write() {
                                    ErrorKind::UnknownOutcome
                                } else {
                                    ErrorKind::Io
                                },
                                message: "Worker stopped. Refresh and verify before continuing."
                                    .into(),
                            })
                        });
                if responses
                    .send(Response {
                        id: r.id,
                        op: r.op,
                        result,
                        login: r.login,
                    })
                    .is_err()
                {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            tx,
            rx,
            generation: 0,
            running: None,
        }
    }
    pub fn busy(&self) -> bool {
        self.running.is_some()
    }
    pub fn writing(&self) -> bool {
        self.running.as_ref().is_some_and(|r| r.write)
    }
    pub fn opening(&self) -> bool {
        self.running.as_ref().is_some_and(|r| r.opening)
    }
    pub fn cancellable(&self) -> bool {
        self.running.as_ref().is_some_and(|r| r.cancellable)
    }
    pub fn cancel(&self) {
        if let Some(r) = &self.running
            && r.cancellable
        {
            r.cancel.store(true, Ordering::Release)
        }
    }
    pub fn submit(&mut self, wc: Option<WorkingCopy>, op: Op, login: Login) -> bool {
        if self.writing() {
            return false;
        }
        self.cancel();
        self.generation += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.running = Some(Running {
            cancel: cancel.clone(),
            write: op.write(),
            cancellable: op.cancellable(),
            opening: matches!(op, Op::Open(_)),
        });
        if self
            .tx
            .send(Request {
                id: self.generation,
                wc,
                op,
                login,
                cancel,
            })
            .is_err()
        {
            self.running = None;
            return false;
        }
        true
    }
    pub fn poll(&mut self) -> Option<Response> {
        while let Ok(r) = self.rx.try_recv() {
            if r.id == self.generation {
                self.running = None;
                return Some(r);
            }
        }
        None
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel()
    }
}

fn diff_view(d: vsctree_svn::Diff, name: &str) -> (Box<views::DiffView>, bool) {
    let view = if let Some(status) = d.empty_file {
        use vsctree_svn::Status;
        let (cn, en) = match status {
            Status::Added => ("新增空文件", "Empty file added"),
            Status::Deleted => ("删除空文件", "Empty file deleted"),
            _ => ("空文件（未纳管）", "Empty file (untracked)"),
        };
        views::DiffView::empty(cn, en)
    } else if d.binary {
        let mime = match Path::new(name)
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "pdf" => "application/pdf",
            "zip" => "application/zip",
            _ => "application/octet-stream",
        };
        views::DiffView::binary(name, mime, d.old_size, d.new_size)
    } else {
        views::DiffView::unified(&d.unified)
    };
    (Box::new(view.properties(&d.properties)), d.truncated)
}

fn history_path(a: LogPath) -> views::LogPath {
    views::LogPath {
        path: a.path,
        action: a.action,
        copy_from: a.copy_from,
        copy_revision: a.copy_revision,
        is_dir: a.is_dir,
    }
}

fn merge_view(m: Merge, result: Option<&str>) -> Output {
    let c = &m.conflict;
    let editor = (c.text && !c.binary && !c.tree && !c.properties).then(|| {
        Box::new(views::ConflictView::new(
            &m.base,
            &m.local,
            &m.incoming,
            result.unwrap_or(&m.working),
        ))
    });
    Output::Merge(Box::new(m), editor)
}

pub(crate) fn expandable(entry: &Entry) -> bool {
    use vsctree_svn::Status;
    entry.is_dir
        && !entry.boundary
        && !entry.switched
        && !entry.tree_conflicted
        && matches!(
            entry.status,
            Status::Normal | Status::Modified | Status::Added | Status::Unversioned
        )
}

// Walk only the expanded parts of this branch. Start with its immediate
// children and consult the new parent entry before visiting any saved path.
// In particular, a folder can have become an external since the last scan.
fn read_branch(
    children: impl Fn(&Path) -> Result<Vec<Entry>>,
    root: &Path,
    open: &BTreeSet<PathBuf>,
) -> Result<Output> {
    let mut rows = Vec::new();
    let mut pending = children(root)?;
    let mut restored = BTreeSet::new();
    let mut collapsed = BTreeSet::new();
    let mut warning = None;
    pending.reverse();
    while let Some(entry) = pending.pop() {
        if expandable(&entry) {
            if !open.contains(&entry.path) {
                collapsed.insert(entry.path.clone());
            } else {
                match children(&entry.path) {
                    Ok(children) => {
                        restored.insert(entry.path.clone());
                        pending.extend(children.into_iter().rev());
                    }
                    Err(e)
                        if matches!(
                            e.kind,
                            ErrorKind::Permission
                                | ErrorKind::Invalid
                                | ErrorKind::Io
                                | ErrorKind::TooLarge
                        ) =>
                    {
                        warning.get_or_insert_with(|| format!("{} · {e}", entry.path.display()));
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        rows.push(entry);
    }
    // Drop stale paths only in the branch we read. An intentionally collapsed
    // directory hides still-valid expansion preferences for its descendants.
    let expired = open
        .iter()
        .filter(|p| {
            (root == Path::new(".") || (p.starts_with(root) && p.as_path() != root))
                && !restored.contains(*p)
                && !p.ancestors().skip(1).any(|dir| collapsed.contains(dir))
        })
        .cloned()
        .collect();
    Ok(Output::Tree(TreeRead {
        dir: root.to_owned(),
        rows,
        expired,
        warning,
    }))
}

pub fn open_workspace(p: &Platform, path: &Path, cancel: Arc<AtomicBool>) -> Result<Workspace> {
    if let Some(root) = git::discover_root(path)? {
        return git_workspace(p, &Git::detect(cancel)?, &root);
    }
    let svn = p.svn().with_cancel(cancel);
    let wc = svn.open(path)?;
    let (snapshot, revisions) = svn.status_with_revisions(&wc)?;
    let recovery = p.interrupted(&wc.root);
    Ok(Workspace {
        wc,
        snapshot,
        revisions,
        recovery,
    })
}

fn git_workspace(p: &Platform, git: &Git, root: &Path) -> Result<Workspace> {
    let (wc, snapshot) = git.scan(root)?;
    Ok(Workspace {
        wc,
        snapshot,
        revisions: None,
        recovery: p.interrupted(root),
    })
}

fn git_error() -> Error {
    Error {
        kind: ErrorKind::Invalid,
        message: "This operation requires a Git worktree.".into(),
    }
}

fn execute(p: &Platform, request: &Request) -> Result<Output> {
    let op = &request.op;
    if let Op::Open(path) = op {
        return open_workspace(p, path, request.cancel.clone()).map(Output::Opened);
    }
    if let Op::GitCreate(source, dest) = op {
        let git = Git::detect(request.cancel.clone())?;
        let root = vsctree_svn::Svn::checkout_destination(dest)?;
        let _lock = p.lock(&root)?;
        p.begin_checkout(&root)?;
        let result = git
            .create(source.as_deref(), &root)
            .and_then(|_| git_workspace(p, &git, &root));
        if result.is_ok() || !root.join(".git").try_exists().unwrap_or(true) {
            p.clear(&root)?;
        }
        let mut ws = result?;
        ws.recovery = false;
        return Ok(Output::Opened(ws));
    }
    let url = match op {
        Op::Checkout(url, ..) => url.as_str(),
        Op::Open(_) => "",
        _ => request.wc.as_ref().map_or("", |wc| wc.url.as_str()),
    };
    let client = request
        .login
        .client(p, url)
        .with_cancel(request.cancel.clone());
    let workspace = |wc: WorkingCopy| -> Result<Workspace> {
        let (snapshot, revisions) = client.status_with_revisions(&wc)?;
        let recovery = p.interrupted(&wc.root);
        Ok(Workspace {
            wc,
            snapshot,
            revisions,
            recovery,
        })
    };
    if let Op::Checkout(url, dest, rev) = op {
        vsctree_svn::validate_url(url)?;
        let dest = vsctree_svn::Svn::checkout_destination(dest)?;
        let _lock = p.lock(&dest)?;
        // A prior checkout which left no contents cannot be opened for
        // review. Only an explicitly requested new checkout may reuse it.
        vsctree_svn::Svn::checkout_destination(&dest)?;
        p.begin_checkout(&dest)?;
        let mut ws = match client.checkout(url, &dest, *rev).and_then(workspace) {
            Ok(ws) => ws,
            Err(e) => {
                if !dest.join(".svn").try_exists().unwrap_or(true) {
                    p.clear(&dest)?;
                }
                return Err(e);
            }
        };
        p.clear(&dest)?;
        ws.recovery = false;
        return Ok(Output::Opened(ws));
    }
    let wc = request.wc.as_ref().ok_or_else(|| Error {
        kind: ErrorKind::Invalid,
        message: "Open a working copy first.".into(),
    })?;
    let git = wc
        .git
        .as_ref()
        .map(|_| Git::detect(request.cancel.clone()))
        .transpose()?;
    let rescan = || match &git {
        Some(g) => git_workspace(p, g, &wc.root),
        None => client.open(&wc.root).and_then(workspace),
    };
    let get_merge = |path: &Path| match &git {
        Some(g) => g.merge(wc, path),
        None => client.merge(wc, path),
    };
    match op {
        Op::Open(_) | Op::Checkout(..) | Op::GitCreate(..) => unreachable!(),
        Op::Refresh => rescan().map(Output::Opened),
        Op::Acknowledge => {
            let _lock = p.lock(&wc.root)?;
            let mut snapshot = rescan()?;
            snapshot.snapshot.require_unlocked()?;
            p.clear(&wc.root)?;
            snapshot.recovery = false;
            Ok(Output::Opened(snapshot))
        }
        Op::Tree(dir, open) => {
            if let Some(g) = &git {
                let tree = g.tree(wc)?;
                read_branch(|path| tree.children(wc, path), dir, open)
            } else {
                read_branch(|path| client.tree(wc, path), dir, open)
            }
        }
        Op::GitDiff(path, mode, expanded) => {
            let g = git.as_ref().ok_or_else(git_error)?;
            let d = g.diff(wc, path, *mode, *expanded)?;
            let (view, truncated) = diff_view(d, &path.to_string_lossy());
            Ok(Output::Preview(path.clone(), view, truncated))
        }
        Op::GitRevision(id, path) => {
            let g = git.as_ref().ok_or_else(git_error)?;
            let (parent, d) = g.historical(wc, id, path)?;
            let (view, truncated) = diff_view(d, &path.path);
            Ok(Output::Revision(
                format!("{}  {}", &id[..10], path.path),
                Box::new(view.labels(parent, &id[..10])),
                truncated,
            ))
        }
        Op::Preview(path, conflict, expanded) => {
            if *conflict {
                return Ok(merge_view(get_merge(path)?, None));
            }
            let d = if let Some(g) = &git {
                g.diff(wc, path, Comparison::Working, *expanded)?
            } else if *expanded {
                client.diff_expanded(wc, path)?
            } else {
                client.diff(wc, path)?
            };
            let (view, truncated) = diff_view(d, &path.to_string_lossy());
            Ok(Output::Preview(path.clone(), view, truncated))
        }
        Op::Log(path, start) => {
            if let Some(g) = &git {
                let offset = start.unwrap_or(0) as usize;
                let logs = g.history(wc, path, offset, PAGE + 1)?;
                let more = logs.len() > PAGE;
                let rows = logs
                    .into_iter()
                    .take(PAGE)
                    .enumerate()
                    .map(|(i, c)| views::LogEntry {
                        revision: (offset + i) as u64,
                        commit: Some(c.id),
                        author: c.author,
                        date: c.date,
                        message: c.message,
                        paths: c.paths.into_iter().map(history_path).collect(),
                    })
                    .collect();
                return Ok(Output::Log(path.clone(), rows, more));
            }
            let raw = client.log(wc, path, *start, PAGE + 1)?;
            let more = raw.len() > PAGE;
            let rows = raw
                .into_iter()
                .take(PAGE)
                .map(|l| views::LogEntry {
                    revision: l.revision,
                    commit: None,
                    author: l.author,
                    date: l.date,
                    message: l.message,
                    paths: l.paths.into_iter().map(history_path).collect(),
                })
                .collect();
            Ok(Output::Log(path.clone(), rows, more))
        }
        Op::Revision(rev, path) => {
            if git.is_some() {
                return Err(git_error());
            }
            let (view, truncated) = diff_view(client.history_diff(wc, *rev, path)?, &path.path);
            let base = path.copy_revision.unwrap_or_else(|| rev.saturating_sub(1));
            Ok(Output::Revision(
                format!("r{rev}  {}", path.path),
                Box::new(view.labels(format!("r{base}"), format!("r{rev}"))),
                truncated,
            ))
        }
        Op::Prepare(action, paths) => Ok(Output::Prepared(match &git {
            Some(g) => g.plan(wc, *action, paths)?,
            None => client.plan(wc, *action, paths)?,
        })),
        Op::External(exe, m, draft) => {
            let result = platform::external(exe, wc, m, draft)?;
            let current = get_merge(&m.conflict.path)?;
            if current != **m {
                return Err(Error {
                    kind: ErrorKind::Stale,
                    message: "The original conflict changed during external editing.".into(),
                });
            }
            Ok(merge_view(current, Some(&result)))
        }
        Op::Write(write) => {
            let _lock = p.lock(&wc.root)?;
            if p.interrupted(&wc.root) {
                return Err(Error {
                    kind: ErrorKind::UnknownOutcome,
                    message: "Check the previous operation before writing.".into(),
                });
            }
            p.journal(&wc.root, write.key())?;
            let mut revision = None;
            let mut warning = None;
            let mut git_commit = None;
            let applied = if let Some(g) = &git {
                match write {
                    Write::Apply(plan, msg) => g.apply(wc, plan, msg).map(|id| git_commit = id),
                    Write::Git(op) => g.operate(wc, op),
                    Write::Add(path) => g.operate(wc, &Operation::Stage(path.clone())),
                    Write::Move(src, dst) => g.move_path(wc, src, dst),
                    Write::Update => g.operate(wc, &Operation::Pull),
                    Write::Resolve(m, res) => g.resolve(wc, m, res),
                }
            } else {
                match write {
                    Write::Git(_) => Err(git_error()),
                    Write::Apply(plan, message) => match plan.action {
                        Action::Commit => client.commit(wc, plan, message).map(|receipt| {
                            revision = Some(receipt.revision);
                            warning = receipt.warning;
                        }),
                        Action::Delete => client.delete(wc, plan),
                        Action::Revert => client.revert(wc, plan),
                    },
                    Write::Add(path) => client.add(wc, std::slice::from_ref(path)),
                    Write::Move(src, dest) => client.move_path(wc, src, dest),
                    Write::Update => client.update(wc).map(|_| ()),
                    Write::Resolve(m, resolution) => client.resolve(wc, m, resolution.clone()),
                }
            };
            if let Err(e) = applied {
                if !matches!(
                    e.kind,
                    ErrorKind::UnknownOutcome
                        | ErrorKind::Cancelled
                        | ErrorKind::Network
                        | ErrorKind::StorageFull
                ) {
                    p.clear(&wc.root)?
                }
                return Err(e);
            }
            let mut refreshed = rescan();
            if let Ok(ws) = &mut refreshed
                && warning.is_none()
                && p.clear(&wc.root).is_ok()
            {
                ws.recovery = false
            }
            Ok(Output::Written(Receipt {
                operation: write.key(),
                git_commit,
                revision,
                warning,
                workspace: refreshed,
            }))
        }
    }
}
