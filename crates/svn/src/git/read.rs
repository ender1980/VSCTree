use super::*;
use crate::preview::{MAX_LINES, read_file, unversioned_text};
use std::collections::{BTreeMap, BTreeSet};

fn path_from(s: &str) -> Result<PathBuf> {
    let path = PathBuf::from(s.trim_end_matches('/'));
    if path == Path::new(".")
        || path
            .components()
            .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
    {
        return Err(invalid());
    }
    relative(&path)?;
    Ok(path)
}
pub(super) fn row(root: &Path, path: PathBuf, status: Status, stage: Option<Stage>) -> Entry {
    let is_dir = root.join(&path).is_dir();
    let boundary = safe(root, &path).is_err() || is_dir && status != Status::Normal;
    Entry {
        path,
        status,
        stage,
        is_dir,
        boundary,
        revision: None,
        props_modified: false,
        props_conflicted: false,
        tree_conflicted: false,
        moved_from: None,
        moved_to: None,
        copied: false,
        locked: false,
        wc_locked: false,
        switched: false,
    }
}
fn insert(map: &mut BTreeMap<PathBuf, Entry>, e: Entry) {
    // A staged deletion and a new untracked file of the same name are two
    // independent changes. Never commit the replacement as the deletion.
    map.entry(e.path.clone())
        .and_modify(|old| {
            old.stage = Some(Stage::Partial);
            old.status = Status::Replaced;
        })
        .or_insert(e);
}

impl Git {
    pub(super) fn status(
        &self,
        root: &Path,
        git_dir: PathBuf,
        focus: Option<&Path>,
    ) -> Result<(GitInfo, Snapshot)> {
        let mut git = GitInfo {
            merging: git_dir.join("MERGE_HEAD").try_exists()?,
            operation: [
                "rebase-merge",
                "rebase-apply",
                "CHERRY_PICK_HEAD",
                "REVERT_HEAD",
                "sequencer",
                "BISECT_START",
            ]
            .iter()
            .find(|file| git_dir.join(file).exists())
            .map(|s| s.to_string()),
            git_dir,
            ..Default::default()
        };
        let raw = self.run(
            root,
            &[
                "status",
                "--porcelain=v2",
                "-z",
                "--branch",
                "--untracked-files=all",
                "--find-renames",
                "--ignore-submodules=none",
            ],
            XML_LIMIT,
        )?;
        let mut records = text(&raw)?.split_terminator('\0');
        let mut entries = BTreeMap::new();
        let mut conflicts = Vec::new();
        let (mut saw_oid, mut saw_branch) = (false, false);
        while let Some(line) = records.next() {
            process::check_cancel(&self.cancel)?;
            if let Some(header) = line.strip_prefix("# ") {
                if let Some(v) = header.strip_prefix("branch.oid ") {
                    saw_oid = true;
                    if oid(v) {
                        git.head = Some(v.into())
                    } else if v != "(initial)" {
                        return Err(invalid());
                    }
                } else if let Some(v) = header.strip_prefix("branch.head ") {
                    saw_branch = true;
                    if v != "(detached)" {
                        git.branch = Some(v.into())
                    }
                } else if let Some(v) = header.strip_prefix("branch.upstream ") {
                    git.upstream = Some(v.into())
                } else if let Some(v) = header.strip_prefix("branch.ab +") {
                    let (a, b) = v.split_once(" -").ok_or_else(invalid)?;
                    git.ahead = a.parse().map_err(|_| invalid())?;
                    git.behind = b.parse().map_err(|_| invalid())?;
                }
                continue;
            }
            if let Some(name) = line.strip_prefix("? ") {
                if focus.is_none_or(|p| p == Path::new(name)) {
                    insert(
                        &mut entries,
                        row(root, path_from(name)?, Status::Unversioned, None),
                    );
                }
                continue;
            }
            let count = match line.as_bytes().first() {
                Some(b'1') => 9,
                Some(b'2') => 10,
                Some(b'u') => 11,
                _ => return Err(invalid()),
            };
            let f: Vec<_> = line.splitn(count, ' ').collect();
            if f.len() != count || f[1].len() != 2 {
                return Err(invalid());
            }
            let name = Path::new(f[count - 1]);
            let source = if f[0] == "2" {
                Some(records.next().ok_or_else(invalid)?)
            } else {
                None
            };
            if focus.is_some_and(|p| p != name && source.map(Path::new) != Some(p)) {
                continue;
            }
            let path = path_from(f[count - 1])?;
            let xy = f[1].as_bytes();
            let stage = match (xy[0], xy[1]) {
                (b'.', _) => Stage::Unstaged,
                (_, b'.') => Stage::Staged,
                _ => Stage::Partial,
            };
            let status = if f[0] == "u" {
                Status::Conflicted
            } else if xy.contains(&b'T') {
                Status::Replaced
            } else if xy[0] == b'A' {
                // AD has no HEAD entry, but its staged blob is still viewable.
                Status::Added
            } else if xy.contains(&b'D') {
                Status::Deleted
            } else if xy.contains(&b'A') || f[0] == "2" {
                Status::Added
            } else {
                Status::Modified
            };
            let mut e = row(root, path, status, Some(stage));
            if f[2].starts_with('S')
                || f[3..6]
                    .iter()
                    .any(|m| !matches!(*m, "000000" | "100644" | "100755"))
            {
                e.boundary = true;
            }
            if f[0] == "u" {
                e.tree_conflicted = f[1] != "UU" && f[1] != "AA";
                conflicts.push(Conflict {
                    path: e.path.clone(),
                    tree: e.tree_conflicted,
                    text: !e.tree_conflicted,
                    ..Default::default()
                });
                e.stage = None;
            }
            if let Some(source) = source {
                let old = path_from(source)?;
                if xy[0] == b'R' {
                    let mut src = row(root, old.clone(), Status::Deleted, Some(stage));
                    src.moved_to = Some(e.path.clone());
                    e.moved_from = Some(old);
                    src.boundary |= e.boundary;
                    e.boundary |= src.boundary;
                    insert(&mut entries, src);
                } else {
                    e.boundary = true;
                }
            }
            insert(&mut entries, e);
        }
        if !saw_oid || !saw_branch {
            return Err(invalid());
        }
        Ok((
            git,
            Snapshot {
                entries: entries.into_values().collect(),
                conflicts,
                ..Default::default()
            },
        ))
    }

    /// Build the visible tree from Git's own tracked/untracked set. It excludes
    /// ignored paths and includes missing files and deleted rename sources.
    pub fn tree(&self, wc: &WorkingCopy) -> Result<GitTree> {
        let snapshot = self.current(wc)?;
        let raw = self.run(
            &wc.root,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
                "--deduplicate",
            ],
            XML_LIMIT,
        )?;
        let changes = snapshot
            .entries
            .into_iter()
            .map(|e| (e.path.clone(), e))
            .collect::<BTreeMap<_, _>>();
        let mut children = BTreeMap::<PathBuf, BTreeSet<PathBuf>>::new();
        let mut paths: BTreeSet<_> = text(&raw)?
            .split_terminator('\0')
            .map(path_from)
            .collect::<Result<_>>()?;
        paths.extend(changes.keys().cloned());
        for mut item in paths {
            while let Some(parent) = item.parent().map(Path::to_owned) {
                let root = parent.as_os_str().is_empty();
                let key = if root { ".".into() } else { parent.clone() };
                if !children.entry(key).or_default().insert(item) || root {
                    break;
                }
                item = parent;
            }
        }
        Ok(GitTree { children, changes })
    }

    pub(super) fn blob(&self, wc: &WorkingCopy, spec: &str) -> Result<Vec<u8>> {
        self.run(&wc.root, &["cat-file", "blob", spec], PREVIEW)
    }

    pub fn diff(
        &self,
        wc: &WorkingCopy,
        path: &Path,
        mode: Comparison,
        expanded: bool,
    ) -> Result<Diff> {
        let abs = safe(&wc.root, path)?;
        if abs.is_dir() {
            return Ok(Diff::default());
        }
        // Keep the full porcelain stream for Git rename detection, but only
        // inspect the requested file and its counterpart on disk. No ref list,
        // remote configuration or author lookup per preview.
        let g = info(wc)?;
        let dir = self.verify_root(&wc.root)?;
        if dir != g.git_dir {
            return Err(Error::stale());
        }
        let (now, snap) = self.status(&wc.root, dir, Some(path))?;
        if now.branch != g.branch || now.head != g.head {
            return Err(Error::stale());
        }
        let Some(e) = snap.entries.iter().find(|e| e.path == path) else {
            return Ok(Diff::default());
        };
        if e.boundary || e.conflicted() {
            return Err(unsupported("Cannot compare this Git path."));
        }
        let path = e.moved_to.as_deref().unwrap_or(path);
        let current = safe(&wc.root, path)?;
        let new = string(path)?.replace(std::path::MAIN_SEPARATOR, "/");
        let old_path = snap
            .entries
            .iter()
            .find(|r| r.path == path)
            .and_then(|r| r.moved_from.as_deref())
            .unwrap_or(path);
        let old = string(old_path)?.replace(std::path::MAIN_SEPARATOR, "/");
        let added =
            matches!(e.status, Status::Added | Status::Unversioned) && e.moved_from.is_none();
        let deleted = e.status == Status::Deleted && e.moved_to.is_none();
        let pair = || -> Result<_> {
            let before = if mode == Comparison::Unstaged {
                if e.status == Status::Replaced || e.status == Status::Unversioned {
                    None
                } else {
                    Some(self.blob(wc, &format!(":{new}"))?)
                }
            } else if let Some(head) = &g.head
                && !added
            {
                Some(self.blob(wc, &format!("{head}:{old}"))?)
            } else {
                None
            };
            let after = if mode == Comparison::Staged {
                if e.status == Status::Replaced || (deleted && e.stage == Some(Stage::Staged)) {
                    None
                } else {
                    Some(self.blob(wc, &format!(":{new}"))?)
                }
            } else if current.try_exists()? {
                Some(read_file(&current)?)
            } else {
                None
            };
            Ok((before, after))
        };
        compare(path, expanded, pair())
    }

    pub fn history(
        &self,
        wc: &WorkingCopy,
        path: &Path,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<Commit>> {
        let Some(head) = &info(wc)?.head else {
            return Ok(vec![]);
        };
        let skip = format!("--skip={offset}");
        let max = format!("--max-count={limit}");
        let mut args = vec![
            "log",
            &skip,
            &max,
            "-z",
            "--format=%x00%H%x00%an%x00%aI%x00%B",
            "--no-ext-diff",
            "--no-textconv",
            "--name-status",
            "--find-renames",
            "--diff-merges=first-parent",
        ];
        if path != Path::new(".") && !safe(&wc.root, path)?.is_dir() {
            args.push("--follow");
        }
        args.extend([head.as_str(), "--"]);
        if path != Path::new(".") {
            args.push(string(path)?);
        }
        let bytes = self.run(&wc.root, &args, XML_LIMIT)?;
        let mut fields = text(&bytes)?.split_terminator('\0').peekable();
        let mut commits = vec![];
        while let Some(empty) = fields.next() {
            if !empty.is_empty() {
                return Err(invalid());
            }
            let id = fields.next().filter(|s| oid(s)).ok_or_else(invalid)?;
            let author = fields.next().ok_or_else(invalid)?;
            let date = fields.next().ok_or_else(invalid)?;
            let message = fields.next().ok_or_else(invalid)?.trim_end();
            let mut paths = vec![];
            while fields.peek().is_some_and(|f| !f.is_empty()) {
                let code = fields.next().ok_or_else(invalid)?.trim_start();
                let action = code.get(..1).ok_or_else(invalid)?;
                let from = if matches!(action, "R" | "C") {
                    Some(fields.next().ok_or_else(invalid)?.to_owned())
                } else {
                    None
                };
                let name = fields.next().ok_or_else(invalid)?;
                paths.push(LogPath {
                    path: name.into(),
                    action: action.into(),
                    copy_from: from,
                    copy_revision: None,
                    is_dir: false,
                });
            }
            commits.push(Commit {
                id: id.into(),
                author: author.into(),
                date: date.into(),
                message: message.into(),
                paths,
            });
        }
        Ok(commits)
    }
    pub fn historical(
        &self,
        wc: &WorkingCopy,
        id: &str,
        entry: &LogPath,
    ) -> Result<(String, Diff)> {
        if !oid(id) {
            return Err(invalid());
        }
        let rev = self.output(&wc.root, &["rev-list", "--parents", "-1", id, "--"])?;
        let parent = rev.split_whitespace().nth(1);
        let path = path_from(&entry.path)?;
        let data = || -> Result<_> {
            let old = if let Some(parent) = parent
                && entry.action != "A"
            {
                let old = entry.copy_from.as_ref().unwrap_or(&entry.path);
                Some(self.blob(wc, &format!("{parent}:{old}"))?)
            } else {
                None
            };
            let new = if entry.action == "D" {
                None
            } else {
                Some(self.blob(wc, &format!("{id}:{}", entry.path))?)
            };
            Ok((old, new))
        };
        Ok((
            parent.map_or("∅", |v| &v[..10]).into(),
            compare(&path, false, data())?,
        ))
    }
}

pub struct GitTree {
    changes: BTreeMap<PathBuf, Entry>,
    children: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
}
impl GitTree {
    pub fn children(&self, wc: &WorkingCopy, path: &Path) -> Result<Vec<Entry>> {
        safe(&wc.root, path)?;
        let mut entries = self
            .children
            .get(path)
            .into_iter()
            .flatten()
            .map(|p| {
                self.changes.get(p).cloned().unwrap_or_else(|| {
                    let mut e = row(&wc.root, p.clone(), Status::Normal, None);
                    e.is_dir |= self.children.contains_key(p);
                    e
                })
            })
            .collect::<Vec<_>>();
        entries.sort_by_key(|e| !e.is_dir);
        Ok(entries)
    }
}

type Sides = (Option<Vec<u8>>, Option<Vec<u8>>);
fn compare(path: &Path, expanded: bool, bytes: Result<Sides>) -> Result<Diff> {
    let (old, new) = match bytes {
        Err(e) if e.kind == ErrorKind::TooLarge => {
            return Ok(Diff {
                truncated: true,
                ..Default::default()
            });
        }
        other => other?,
    };
    let mut d = Diff {
        old_size: old.as_ref().map(|s| s.len() as u64),
        new_size: new.as_ref().map(|s| s.len() as u64),
        ..Default::default()
    };
    if old.as_ref().is_none_or(Vec::is_empty) && new.as_ref().is_none_or(Vec::is_empty) {
        d.empty_file = match (&old, &new) {
            (None, Some(_)) => Some(Status::Added),
            (Some(_), None) => Some(Status::Deleted),
            _ => None,
        };
        return Ok(d);
    }
    let old = old.unwrap_or_default();
    let new = new.unwrap_or_default();
    if path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("cs"))
    {
        d.binary = true;
        d.recover_source(path, expanded, || Ok((old, new)))?;
        return Ok(d);
    }
    if let (Some(a), Some(b)) = (unversioned_text(path, &old), unversioned_text(path, &new)) {
        if a.lines().count() > MAX_LINES || b.lines().count() > MAX_LINES {
            d.truncated = true;
            return Ok(d);
        }
        let patch = similar::TextDiff::configure()
            .timeout(Duration::from_millis(200))
            .diff_lines(a.as_ref(), b.as_ref())
            .unified_diff()
            .context_radius(if expanded { MAX_LINES } else { 3 })
            .header(string(path)?, string(path)?)
            .to_string();
        if d.fits_with(&patch) {
            d.unified = patch
        } else {
            d.truncated = true
        }
    } else {
        d.binary = true
    }
    Ok(d)
}
