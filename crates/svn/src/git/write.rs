use super::*;
use crate::{conflict, plan::Writer, preview::read_file};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
};

fn unknown() -> Error {
    Error::new(
        ErrorKind::UnknownOutcome,
        "Check Git status and history before retrying.",
    )
}
fn blocked() -> Error {
    unsupported("请先处理未完成的 Git 操作或冲突。 / Finish the current Git operation first.")
}
fn clean_only() -> Error {
    unsupported(
        "请先提交或收起本地改动。 / Commit or stash local changes before switching branches or pulling.",
    )
}
fn path_arg(path: &Path) -> Result<String> {
    Ok(string(path)?.replace(std::path::MAIN_SEPARATOR, "/"))
}

impl Git {
    fn writable(&self, wc: &WorkingCopy) -> Result<Snapshot> {
        let snap = self.current(wc)?;
        if snap.wc_locked {
            return Err(Error::new(ErrorKind::Locked, "Git index.lock"));
        }
        if info(wc)?.operation.is_some() {
            return Err(blocked());
        }
        Ok(snap)
    }

    pub fn plan(&self, wc: &WorkingCopy, action: Action, paths: &[PathBuf]) -> Result<Plan> {
        if paths.is_empty() {
            return Err(invalid());
        }
        let snap = self.writable(wc)?;
        let git = info(wc)?;
        if action == Action::Commit && git.author.is_none() {
            return Err(unsupported(
                "请在「Git 操作」中设置当前仓库的提交身份。 / Set the repository author from the Git menu.",
            ));
        }
        if !snap.conflicts.is_empty() || git.merging && action != Action::Commit {
            return Err(blocked());
        }
        let explicit = paths.iter().cloned().collect::<BTreeSet<_>>();
        let entries = snap
            .entries
            .iter()
            .map(|e| (e.path.clone(), e))
            .collect::<BTreeMap<_, _>>();
        let mut targets = explicit.clone();
        for path in &explicit {
            if let Some(e) = entries.get(path)
                && let Some(other) = e.moved_from.as_ref().or(e.moved_to.as_ref())
            {
                targets.insert(other.clone());
            }
        }
        let mut impacts = Vec::with_capacity(targets.len());
        let mut hash = blake3::Hasher::new();
        hash.update(wc.uuid.as_bytes());
        hash.update(git.head.as_deref().unwrap_or("").as_bytes());
        hash.update(&self.run(&wc.root, &["ls-files", "--stage", "-z"], XML_LIMIT)?);
        if git.merging {
            hash.update(&fs::read(git.git_dir.join("MERGE_HEAD"))?);
            let staged = snap
                .entries
                .iter()
                .filter(|e| matches!(e.stage, Some(Stage::Staged | Stage::Partial)))
                .map(|e| e.path.clone())
                .collect::<BTreeSet<_>>();
            if staged != targets {
                return Err(unsupported(
                    "合并提交必须明确选择全部已暂存路径。 / Select all staged paths for the merge commit.",
                ));
            }
        }
        for path in &targets {
            let abs = safe(&wc.root, path)?;
            if path == Path::new(".") || abs.is_dir() {
                return Err(unsupported("Select individual Git files."));
            }
            let e = if action == Action::Delete {
                if entries.contains_key(path) || !abs.is_file() {
                    return Err(Error::stale());
                }
                self.output(
                    &wc.root,
                    &["ls-files", "--error-unmatch", "--", string(path)?],
                )?;
                read::row(&wc.root, path.clone(), Status::Normal, None)
            } else {
                let e = entries.get(path).copied().ok_or_else(Error::stale)?;
                if !e.committable() || e.is_dir || git.merging && e.stage != Some(Stage::Staged) {
                    return Err(unsupported(
                        "请核对暂存区和工作区。 / Check the index and working tree.",
                    ));
                }
                e.clone()
            };
            hash.update(string(path)?.as_bytes());
            hash.update(&[0]);
            if e.status == Status::Deleted {
                if abs.try_exists()? {
                    return Err(Error::stale());
                }
            } else {
                if !abs.is_file() {
                    return Err(Error::stale());
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    hash.update(&abs.metadata()?.permissions().mode().to_le_bytes());
                }
                conflict::sign_file(&self.cancel, &mut hash, &abs, action == Action::Commit)?;
            }
            impacts.push(Impact {
                entry: e,
                reason: if explicit.contains(path) {
                    Reason::Selected
                } else {
                    Reason::MovePair
                },
            });
        }
        let remaining = entries.keys().filter(|p| !targets.contains(*p)).count();
        Ok(Plan {
            action,
            explicit: explicit.into_iter().collect(),
            targets: targets.into_iter().collect(),
            impacts,
            remaining,
            guard: *hash.finalize().as_bytes(),
        })
    }

    /// File matching is literal, and only the reviewed paths go into the
    /// commit, regardless of other staged files. A merge must use the index.
    pub fn apply(&self, wc: &WorkingCopy, plan: &Plan, message: &str) -> Result<Option<String>> {
        let _writer = Writer::acquire(&wc.root)?;
        let git = info(wc)?;
        if plan.action == Action::Commit && (message.trim().is_empty() || message.contains('\0')) {
            return Err(Error::invalid("Enter a commit message."));
        }
        let temp = tempfile::tempdir()?;
        let list = temp.path().join("paths");
        let mut file = fs::File::create_new(&list)?;
        for path in &plan.targets {
            file.write_all(path_arg(path)?.as_bytes())?;
            file.write_all(&[0])?;
        }
        drop(file);
        let names = format!("--pathspec-from-file={}", string(&list)?);
        let msg = temp.path().join("message");
        if plan.action == Action::Commit {
            fs::write(&msg, message)?;
        }
        if self.plan(wc, plan.action, &plan.explicit)? != *plan {
            return Err(Error::stale());
        }
        match plan.action {
            Action::Commit => {
                let mut args = vec![
                    "-c",
                    "user.useConfigOnly=true",
                    "commit",
                    "--file",
                    string(&msg)?,
                    "--cleanup=whitespace",
                ];
                if !git.merging {
                    args.extend(["--only", &names, "--pathspec-file-nul"]);
                }
                let result = self.output(&wc.root, &args);
                let head = self.output(&wc.root, &["rev-parse", "--verify", "HEAD"]);
                if let Err(e) = result {
                    if head.ok() != git.head {
                        return Err(unknown());
                    }
                    return Err(e);
                }
                let id = head.map_err(|_| unknown())?;
                if !oid(&id) || Some(&id) == git.head.as_ref() {
                    return Err(unknown());
                }
                let changed = self
                    .run(
                        &wc.root,
                        &[
                            "diff-tree",
                            "-r",
                            "--root",
                            "--no-renames",
                            "--no-commit-id",
                            "--name-only",
                            "-z",
                            "--diff-merges=first-parent",
                            &id,
                            "--",
                        ],
                        XML_LIMIT,
                    )
                    .map_err(|_| unknown())?;
                let actual = text(&changed)?
                    .split_terminator('\0')
                    .map(PathBuf::from)
                    .collect::<BTreeSet<_>>();
                if !actual.iter().eq(plan.targets.iter()) {
                    return Err(unknown());
                }
                Ok(Some(id))
            }
            Action::Delete => {
                self.output(&wc.root, &["rm", &names, "--pathspec-file-nul"])?;
                Ok(None)
            }
            Action::Revert => {
                if plan
                    .impacts
                    .iter()
                    .any(|i| i.entry.status == Status::Added && i.entry.moved_from.is_none())
                {
                    if plan.impacts.len() != 1 {
                        return Err(unsupported("Unstage new files individually."));
                    }
                    self.unstage(wc, &plan.targets)?;
                } else {
                    // Restoring a rename to HEAD would delete the new end,
                    // including edits made after the rename. Refuse that case.
                    if plan.impacts.iter().any(|i| i.entry.moved_from.is_some()) {
                        return Err(unsupported(
                            "请先取消暂存重命名，再分别处理两端。 / Unstage the rename and review both paths separately.",
                        ));
                    }
                    self.output(
                        &wc.root,
                        &[
                            "restore",
                            "--source=HEAD",
                            "--staged",
                            "--worktree",
                            &names,
                            "--pathspec-file-nul",
                        ],
                    )?;
                }
                Ok(None)
            }
        }
    }

    fn unstage(&self, wc: &WorkingCopy, paths: &[PathBuf]) -> Result<()> {
        let mut args = if info(wc)?.head.is_some() {
            vec!["restore", "--staged", "--"]
        } else {
            vec!["rm", "--cached", "--"]
        };
        for path in paths {
            args.push(string(path)?);
        }
        self.output(&wc.root, &args)?;
        Ok(())
    }

    pub fn move_path(&self, wc: &WorkingCopy, src: &Path, dst: &Path) -> Result<()> {
        let _writer = Writer::acquire(&wc.root)?;
        let snap = self.writable(wc)?;
        let to = safe(&wc.root, dst)?;
        if info(wc)?.merging
            || !snap.conflicts.is_empty()
            || snap.entries.iter().any(|e| e.path == src || e.path == dst)
            || !safe(&wc.root, src)?.is_file()
            || to.try_exists()?
            || !to.parent().is_some_and(Path::is_dir)
        {
            return Err(unsupported("Only move clean files to unused paths."));
        }
        self.output(&wc.root, &["mv", "--", string(src)?, string(dst)?])?;
        Ok(())
    }
    pub fn operate(&self, wc: &WorkingCopy, op: &Operation) -> Result<()> {
        let _writer = Writer::acquire(&wc.root)?;
        let snap = self.writable(wc)?;
        let git = info(wc)?;
        if let Operation::Identity(name, email) = op {
            if [name, email].iter().any(|s| {
                s.trim().is_empty()
                    || s.trim() != s.as_str()
                    || s.contains(['<', '>'])
                    || s.chars().any(char::is_control)
                    || s.len() > 512
            }) || email.chars().any(char::is_whitespace)
                || !email
                    .split_once('@')
                    .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@'))
            {
                return Err(Error::invalid(
                    "请输入姓名和邮箱。 / Enter a name and email address.",
                ));
            }
            self.output(&wc.root, &["config", "--local", "user.name", name])?;
            self.output(&wc.root, &["config", "--local", "user.email", email])
                .map_err(|_| unknown())?;
            return Ok(());
        }
        if !snap.conflicts.is_empty()
            || git.merging && !matches!(op, Operation::Stage(_) | Operation::Unstage(_))
        {
            return Err(blocked());
        }
        match op {
            Operation::Identity(..) => unreachable!(),
            Operation::Stage(path) | Operation::Unstage(path) => {
                let e = snap
                    .entries
                    .iter()
                    .find(|e| e.path == *path)
                    .ok_or_else(Error::stale)?;
                if e.is_dir || e.boundary || e.conflicted() || path == Path::new(".") {
                    return Err(invalid());
                }
                let mut paths = vec![path.clone()];
                if let Some(other) = e.moved_from.as_ref().or(e.moved_to.as_ref()) {
                    paths.push(other.clone());
                }
                for p in &paths {
                    if safe(&wc.root, p)?.is_dir() {
                        return Err(invalid());
                    }
                }
                if matches!(op, Operation::Unstage(_)) {
                    if !matches!(e.stage, Some(Stage::Staged | Stage::Partial)) {
                        return Err(Error::stale());
                    }
                    self.unstage(wc, &paths)?;
                } else {
                    let mut args = vec!["add", "--"];
                    for p in &paths {
                        // A staged rename source already disappeared from the index.
                        if let Some(item) = snap.entries.iter().find(|i| i.path == *p)
                            && item.moved_to.is_none()
                        {
                            args.push(string(p)?);
                        }
                    }
                    if args.len() == 2 {
                        return Err(invalid());
                    }
                    self.output(&wc.root, &args)?;
                }
            }
            Operation::Switch(name) | Operation::CreateBranch(name) => {
                if !snap.entries.is_empty() {
                    return Err(clean_only());
                }
                if git.head.is_none()
                    || name.starts_with('-')
                    || name.trim() != name
                    || name.is_empty()
                    || name.contains("@{")
                    || name == "HEAD"
                {
                    return Err(invalid());
                }
                self.output(
                    &wc.root,
                    &["check-ref-format", &format!("refs/heads/{name}")],
                )?;
                let mut args = vec!["switch", "--no-guess", "--no-overwrite-ignore"];
                if matches!(op, Operation::CreateBranch(_)) {
                    args.push("-c")
                } else if !git.branches.contains(name) {
                    return Err(Error::stale());
                }
                args.push(name);
                self.output(&wc.root, &args)?;
            }
            Operation::Fetch | Operation::Pull | Operation::Push => {
                if git.target(op).is_none() {
                    return Err(unsupported(
                        "请为 origin 配置单个本地或 HTTPS 地址，不含凭据。 / Use a single local or HTTPS origin without credentials.",
                    ));
                }
                let branch = git
                    .branch
                    .as_deref()
                    .ok_or_else(|| unsupported("Switch to a branch first."))?;
                let upstream = format!("origin/{branch}");
                if git.upstream.as_ref().is_some_and(|v| v != &upstream)
                    && !matches!(op, Operation::Fetch)
                {
                    return Err(unsupported(
                        "当前上游与 origin 同名分支不一致。 / Upstream differs from the matching origin branch.",
                    ));
                }
                match op {
                    Operation::Fetch => {
                        self.output(&wc.root, &["fetch", "--no-recurse-submodules", "origin"])?;
                    }
                    Operation::Pull => {
                        if !snap.entries.is_empty() {
                            return Err(clean_only());
                        }
                        // Fetch the exact branch. Refuse overwriting ignored local files
                        // as well as non-fast-forward changes during integration.
                        self.output(
                            &wc.root,
                            &[
                                "fetch",
                                "--no-recurse-submodules",
                                "origin",
                                &format!("refs/heads/{branch}"),
                            ],
                        )?;
                        let tip = self
                            .output(&wc.root, &["rev-parse", "--verify", "FETCH_HEAD^{commit}"])?;
                        if !oid(&tip) {
                            return Err(invalid());
                        }
                        let (now, after) = self.scan(&wc.root)?;
                        let current = info(&now)?;
                        if current.head != git.head
                            || current.branch != git.branch
                            || current.git_dir != git.git_dir
                            || current.operation.is_some()
                            || current.merging
                            || current.fetch_url != git.fetch_url
                            || after.wc_locked
                            || !after.entries.is_empty()
                        {
                            return Err(Error::stale());
                        }
                        self.output(
                            &wc.root,
                            &[
                                "merge",
                                "--ff-only",
                                "--no-autostash",
                                "--no-overwrite-ignore",
                                &tip,
                            ],
                        )?;
                    }
                    Operation::Push => {
                        let id = git.head.as_deref().ok_or_else(invalid)?;
                        self.output(
                            &wc.root,
                            &[
                                "-c",
                                "remote.origin.mirror=false",
                                "push",
                                "--no-follow-tags",
                                "--recurse-submodules=no",
                                "origin",
                                &format!("{id}:refs/heads/{branch}"),
                            ],
                        ).map_err(|_| Error::new(ErrorKind::UnknownOutcome,"推送未确认，请核对 origin 上的分支后再继续。 / Push unconfirmed. Verify the branch on origin before retrying."))?;
                    }
                    _ => unreachable!(),
                }
            }
        }
        Ok(())
    }

    pub fn merge(&self, wc: &WorkingCopy, path: &Path) -> Result<Merge> {
        let snap = self.current(wc)?;
        let mut conflict = snap
            .conflicts
            .into_iter()
            .find(|c| c.path == path)
            .ok_or_else(Error::stale)?;
        let mut h = blake3::Hasher::new();
        h.update(&self.run(
            &wc.root,
            &["ls-files", "-u", "-z", "--", string(path)?],
            PREVIEW,
        )?);
        let mut m = Merge {
            can_accept_working: false,
            conflict: conflict.clone(),
            base: String::new(),
            local: String::new(),
            incoming: String::new(),
            working: String::new(),
            guard: [0; 32],
        };
        if conflict.tree || info(wc)?.operation.is_some() {
            m.conflict.details = "Git · 请在外部处理此冲突 / Resolve this operation in Git".into();
            m.conflict.tree = true;
            return Ok(m);
        }
        let name = path_arg(path)?;
        let abs = safe(&wc.root, path)?;
        let stages = self.output(&wc.root, &["ls-files", "-u", "--", string(path)?])?;
        let base = if stages.lines().any(|l| l.contains(" 1\t")) {
            self.blob(wc, &format!(":1:{name}"))?
        } else {
            vec![]
        };
        let ours = self.blob(wc, &format!(":2:{name}"))?;
        let theirs = self.blob(wc, &format!(":3:{name}"))?;
        let working = read_file(&abs)?;
        h.update(&working);
        conflict.binary = [&base, &ours, &theirs, &working]
            .iter()
            .any(|b| text(b).is_err() || b.contains(&0));
        conflict.text = !conflict.binary;
        conflict.details = "Git · BASE / Ours / Theirs".into();
        if conflict.text {
            m.base = text(&base)?.into();
            m.local = text(&ours)?.into();
            m.incoming = text(&theirs)?.into();
            m.working = text(&working)?.into();
        }
        m.guard = *h.finalize().as_bytes();
        m.conflict = conflict;
        Ok(m)
    }
    pub fn resolve(&self, wc: &WorkingCopy, m: &Merge, resolution: &Resolution) -> Result<()> {
        let _writer = Writer::acquire(&wc.root)?;
        self.writable(wc)?;
        let path = &m.conflict.path;
        if m.conflict.tree || self.merge(wc, path)? != *m {
            return Err(Error::stale());
        }
        let bytes = match resolution {
            Resolution::Text(s)
                if m.conflict.text && !crate::has_conflict_markers(s) && s.len() <= PREVIEW =>
            {
                conflict::restore_format(&m.working, s)?.into_bytes()
            }
            Resolution::Local | Resolution::Incoming if m.conflict.binary => {
                let stage = if *resolution == Resolution::Local {
                    2
                } else {
                    3
                };
                self.blob(wc, &format!(":{stage}:{}", path_arg(path)?))?
            }
            _ => return Err(blocked()),
        };
        let target = safe(&wc.root, path)?;
        let mut temp = tempfile::NamedTempFile::new_in(target.parent().ok_or_else(invalid)?)?;
        temp.as_file()
            .set_permissions(target.metadata()?.permissions())?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        if self.merge(wc, path)? != *m {
            return Err(Error::stale());
        }
        temp.persist(&target).map_err(|e| Error::from(e.error))?;
        self.output(&wc.root, &["add", "--", string(path)?])
            .map_err(|_| unknown())?;
        Ok(())
    }
}
