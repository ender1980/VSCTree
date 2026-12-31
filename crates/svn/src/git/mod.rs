//! Git worktree adapter. The desktop shares the review, change and diff models
//! with Subversion. Git refs, the index and its write operations stay here.
mod read;
mod write;

use crate::{
    Action, Conflict, Diff, Entry, Error, ErrorKind, Impact, LogPath, Merge, Plan, Reason,
    Resolution, Result, Snapshot, Status, WorkingCopy,
    process::{self, PREVIEW, XML_LIMIT, canonical, checked, relative, string},
};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct GitInfo {
    pub git_dir: PathBuf,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub branches: Vec<String>,
    pub upstream: Option<String>,
    pub ahead: u64,
    pub behind: u64,
    pub merging: bool,
    pub operation: Option<String>,
    pub origin: bool,
    pub fetch_url: Option<String>,
    pub push_url: Option<String>,
    pub author: Option<String>,
    pub version: String,
}
impl GitInfo {
    pub fn target(&self, op: &Operation) -> Option<&str> {
        match op {
            Operation::Fetch | Operation::Pull => self.fetch_url.as_deref(),
            Operation::Push => self.push_url.as_deref(),
            _ => None,
        }
    }
    pub fn short(&self) -> &str {
        self.head.as_deref().map_or("—", |h| &h[..10])
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Staged,
    Unstaged,
    Partial,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Comparison {
    #[default]
    Working,
    Staged,
    Unstaged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Stage(PathBuf),
    Unstage(PathBuf),
    Identity(String, String),
    Switch(String),
    CreateBranch(String),
    Fetch,
    Pull,
    Push,
}

pub struct Commit {
    pub id: String,
    pub author: String,
    pub date: String,
    pub message: String,
    pub paths: Vec<LogPath>,
}

#[derive(Clone)]
pub struct Git {
    exe: PathBuf,
    cancel: Arc<AtomicBool>,
}

fn unsupported(msg: &str) -> Error {
    Error::new(ErrorKind::Unsupported, msg)
}
fn invalid() -> Error {
    Error::invalid("Invalid Git data or unsupported path.")
}
fn text(raw: &[u8]) -> Result<&str> {
    std::str::from_utf8(raw).map_err(|_| invalid())
}
fn oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit())
}

/// Look for the closest admin directory. A Git worktree can have a .git file.
/// Never fall back to the parent repository when the inner marker is broken.
pub fn discover_root(path: &Path) -> Result<Option<PathBuf>> {
    let path = canonical(path)?;
    if !path.is_dir() {
        return Err(Error::invalid("Choose a working directory."));
    }
    for dir in path.ancestors() {
        if dir
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(".git") || n.eq_ignore_ascii_case(".svn"))
        {
            return Err(unsupported(
                "Choose the worktree, not its metadata directory.",
            ));
        }
        let marker = dir.join(".git");
        if dir.join(".svn").try_exists()? {
            if marker.try_exists()? {
                return Err(unsupported("Both Git and SVN roots exist here."));
            }
            return Ok(None);
        }
        match marker.symlink_metadata() {
            Ok(m) if m.is_file() || m.is_dir() => return Ok(Some(dir.to_owned())),
            Ok(_) => return Err(unsupported("Invalid .git marker.")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(None)
}

fn safe(root: &Path, path: &Path) -> Result<PathBuf> {
    relative(path)?;
    if path == Path::new(".") {
        return Ok(root.to_owned());
    }
    let mut abs = root.to_owned();
    for part in path.components() {
        if part.as_os_str().eq_ignore_ascii_case(".git") {
            return Err(invalid());
        }
        abs.push(part);
        if let Ok(m) = abs.symlink_metadata()
            && (!m.is_file() && !m.is_dir()
                || m.is_dir()
                    && [".git", ".svn"]
                        .iter()
                        .any(|n| abs.join(n).symlink_metadata().is_ok()))
        {
            return Err(unsupported(
                "Links, special files and nested repositories are read-only.",
            ));
        }
    }
    checked(root, path)
}

fn info(wc: &WorkingCopy) -> Result<&GitInfo> {
    wc.git.as_deref().ok_or_else(invalid)
}

impl Git {
    pub fn detect(cancel: Arc<AtomicBool>) -> Result<Self> {
        let mut options = Vec::new();
        if let Some(path) = env::var_os("VSCTREE_GIT") {
            let exe = PathBuf::from(path);
            if !exe.is_absolute() || !exe.is_file() {
                return Err(Error::invalid(
                    "VSCTREE_GIT 需要指向 Git 可执行文件的绝对路径。 / Set VSCTREE_GIT to an absolute path to Git.",
                ));
            }
            return Ok(Self { exe, cancel });
        }
        #[cfg(target_os = "macos")]
        options.extend(
            [
                "/opt/homebrew/bin/git",
                "/usr/local/bin/git",
                "/usr/bin/git",
            ]
            .map(PathBuf::from),
        );
        #[cfg(windows)]
        for key in ["ProgramFiles", "ProgramW6432"] {
            if let Some(dir) = env::var_os(key) {
                options.push(PathBuf::from(dir).join("Git/cmd/git.exe"))
            }
        }
        options.extend(
            env::split_paths(&env::var_os("PATH").unwrap_or_default())
                .map(|d| d.join(if cfg!(windows) { "git.exe" } else { "git" })),
        );
        let exe = options
            .into_iter()
            .find(|p| p.is_absolute() && p.is_file())
            .ok_or_else(|| {
                unsupported(
                    "Git 未安装。请安装 Git 或设置 VSCTREE_GIT。 / Install Git or set VSCTREE_GIT.",
                )
            })?;
        Ok(Self { exe, cancel })
    }

    fn run(&self, cwd: &Path, args: &[&str], limit: usize) -> Result<Vec<u8>> {
        let mut cmd = Command::new(&self.exe);
        // Do not inherit GIT_DIR, GIT_INDEX_FILE or config overrides from
        // the launcher. Use the user's normal Git identity and credential helper.
        for (key, _) in env::vars_os() {
            let name = key.to_string_lossy().to_ascii_uppercase();
            if name.starts_with("GIT_") {
                cmd.env_remove(key);
            }
        }
        cmd.current_dir(cwd)
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", "file:https")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_MERGE_AUTOEDIT", "no")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .args([
                "--no-pager",
                "--literal-pathspecs",
                "-c",
                "color.ui=false",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "submodule.recurse=false",
                "-c",
                "log.showSignature=false",
            ])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let result = process::collect_process(
            &self.cancel,
            None,
            cmd,
            None,
            limit,
            Duration::from_secs(300),
        )?;
        if result.success {
            return Ok(result.stdout);
        }
        let err = result.stderr;
        let kind = if err.contains("index.lock") {
            ErrorKind::Locked
        } else if err.contains("No space left") {
            ErrorKind::StorageFull
        } else {
            ErrorKind::Git
        };
        let msg = if err.contains("://") || err.contains("Authorization:") {
            "Git 远端操作失败，请检查地址、权限和凭据。 / Check Git remote, access and credentials."
                .into()
        } else if err.contains("Author identity unknown")
            || err.contains("auto-detection is disabled")
        {
            "请在「Git 操作」中设置当前仓库的提交身份。 / Set the repository author from the Git menu.".into()
        } else if err.is_empty() {
            "Git command failed.".into()
        } else {
            err
        };
        Err(Error::new(kind, msg))
    }
    fn output(&self, root: &Path, args: &[&str]) -> Result<String> {
        let bytes = self.run(root, args, XML_LIMIT)?;
        Ok(text(&bytes)?.trim_end_matches(['\n', '\r']).to_owned())
    }

    pub fn create(&self, source: Option<&str>, dest: &Path) -> Result<()> {
        let dest = crate::Svn::checkout_destination(dest)?;
        let parent = dest.parent().ok_or_else(invalid)?;
        if discover_root(parent)?.is_some()
            || dest
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(".git"))
        {
            return Err(unsupported(
                "Choose a folder outside existing repositories.",
            ));
        }
        if let Some(source) = source {
            let src = if Path::new(source).is_absolute() {
                string(&canonical(Path::new(source))?)?.to_owned()
            } else {
                crate::validate_url(source)?;
                source.to_owned()
            };
            self.output(
                parent,
                &[
                    "clone",
                    "--no-local",
                    "--no-recurse-submodules",
                    "--",
                    &src,
                    string(&dest)?,
                ],
            )?;
        } else {
            self.output(
                parent,
                &["init", "--initial-branch=main", "--", string(&dest)?],
            )?;
        }
        Ok(())
    }

    fn verify_root(&self, root: &Path) -> Result<PathBuf> {
        if discover_root(root)?.as_deref() != Some(root) {
            return Err(Error::stale());
        }
        let fields = self.output(
            root,
            &["rev-parse", "--show-toplevel", "--absolute-git-dir"],
        )?;
        let (top, dir) = fields.split_once('\n').ok_or_else(invalid)?;
        if canonical(Path::new(top))? != root {
            return Err(Error::stale());
        }
        canonical(Path::new(dir))
    }
    // Never show credential-bearing URLs in a confirmation dialog. The effective
    // targets (after Git URL rewriting) are part of the pre-write equality check.
    fn remote_url(&self, root: &Path, push: bool) -> Result<Option<String>> {
        let mut args = vec!["remote", "get-url", "--all"];
        if push {
            args.push("--push");
        }
        args.push("origin");
        let raw = self.run(root, &args, PREVIEW)?;
        let url = text(&raw)?
            .strip_suffix('\n')
            .unwrap_or_default()
            .trim_end_matches('\r');
        if url.is_empty() || url.chars().any(char::is_control) {
            return Ok(None);
        }
        if Path::new(url).is_absolute() || crate::validate_url(url).is_ok() {
            return Ok(Some(url.to_owned()));
        }
        if !url.contains(':') && !url.starts_with('-') && root.join(url).is_dir() {
            return Ok(Some(string(&canonical(&root.join(url))?)?.to_owned()));
        }
        Ok(None)
    }

    pub fn scan(&self, root: &Path) -> Result<(WorkingCopy, Snapshot)> {
        let root = canonical(root)?;
        let dir = self.verify_root(&root)?;
        let (mut git, mut snap) = self.status(&root, dir, None)?;
        git.version = self
            .output(&root, &["--version"])?
            .split_whitespace()
            .nth(2)
            .unwrap_or("?")
            .to_owned();
        git.branches = self
            .output(
                &root,
                &["for-each-ref", "--format=%(refname:strip=2)", "refs/heads/"],
            )?
            .lines()
            .map(String::from)
            .collect();
        git.origin = self
            .output(&root, &["remote"])?
            .lines()
            .any(|s| s == "origin");
        if git.origin {
            git.fetch_url = self.remote_url(&root, false)?;
            git.push_url = self.remote_url(&root, true)?;
        }
        git.author = match self.output(
            &root,
            &["-c", "user.useConfigOnly=true", "var", "GIT_AUTHOR_IDENT"],
        ) {
            Ok(ident) => ident.rsplit_once('>').map(|(value, _)| format!("{value}>")),
            Err(e) if e.kind == ErrorKind::Git => None,
            Err(e) => return Err(e),
        };
        snap.wc_locked = git.git_dir.join("index.lock").try_exists()?;
        let branch = git.branch.as_deref().unwrap_or("HEAD");
        let wc = WorkingCopy {
            uuid: format!("git:{}:{branch}", git.git_dir.display()),
            url: string(&root)?.to_owned(),
            repository_root: string(&root)?.to_owned(),
            relative_url: format!("Git · {branch}"),
            revision: 0,
            format: 0,
            store_pristine: true,
            root,
            git: Some(Box::new(git)),
        };
        Ok((wc, snap))
    }
    fn current(&self, wc: &WorkingCopy) -> Result<Snapshot> {
        let (now, snapshot) = self.scan(&wc.root)?;
        if now.git != wc.git {
            return Err(Error::stale());
        }
        Ok(snapshot)
    }
}
