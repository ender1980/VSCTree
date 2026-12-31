use crate::{
    process::{XML_LIMIT, checked, peg, string},
    read::{as_args, batches, root_path, url_target},
    *,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::Write,
    sync::Mutex,
};
use tempfile::NamedTempFile;

static WRITERS: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
pub(crate) struct Writer(PathBuf);
impl Writer {
    pub(crate) fn acquire(root: &Path) -> Result<Self> {
        let root = root.canonicalize()?;
        if !WRITERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(root.clone())
        {
            return Err(Error::new(
                ErrorKind::Locked,
                "A write is already in progress in this working copy.",
            ));
        }
        Ok(Self(root))
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        WRITERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

fn require_targets(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        return Err(Error::invalid("Select at least one path."));
    }
    Ok(())
}

// Windows SVN reads --targets in the active ANSI code page, independently of
// --encoding (which only applies to the commit message). Reject lossy mappings,
// including "best fit" substitutions, before SVN can touch a different path.
#[cfg(windows)]
fn native_target(path: &str) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn WideCharToMultiByte(
            cp: u32,
            flags: u32,
            src: *const u16,
            len: i32,
            dst: *mut u8,
            size: i32,
            default_char: *const u8,
            used_default: *mut i32,
        ) -> i32;
        fn MultiByteToWideChar(
            cp: u32,
            flags: u32,
            src: *const u8,
            len: i32,
            dst: *mut u16,
            size: i32,
        ) -> i32;
    }
    const CP_ACP: u32 = 0;
    let invalid = || {
        Error::new(
            ErrorKind::Unsupported,
            "SVN cannot represent this path in the current Windows code page.",
        )
    };
    let wide: Vec<u16> = path.encode_utf16().collect();
    let size = i32::try_from(wide.len()).map_err(|_| invalid())?;
    let mut bytes = vec![0; size.checked_mul(4).ok_or_else(invalid)? as usize];
    let mut check = vec![0; wide.len()];
    // SAFETY: All buffers are disjoint, sized in bytes or UTF-16 units as
    // specified by the API, and remain live for the synchronous calls.
    let n = unsafe {
        WideCharToMultiByte(
            CP_ACP,
            0,
            wide.as_ptr(),
            size,
            bytes.as_mut_ptr(),
            bytes.len() as i32,
            null(),
            null_mut(),
        )
    };
    if n <= 0 {
        return Err(invalid());
    }
    // SAFETY: n is the number of bytes just written and check holds size units.
    let decoded =
        unsafe { MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), n, check.as_mut_ptr(), size) };
    if decoded != size || check != wide {
        return Err(invalid());
    }
    bytes.truncate(n as usize);
    Ok(bytes)
}
fn unsupported() -> Error {
    Error::new(
        ErrorKind::Unsupported,
        "Cannot establish the complete scope of this operation. Inspect nested, sparse, copied or switched paths.",
    )
}
fn unknown() -> Error {
    Error::new(
        ErrorKind::UnknownOutcome,
        "Commit outcome unknown. Review repository history and refresh before trying again.",
    )
}
fn ensure_safe(entries: &[Entry], path: &Path) -> Result<()> {
    if entries.iter().any(|e| {
        path.starts_with(&e.path)
            && (e.boundary || e.switched || e.conflicted() || e.copied && e.moved_from.is_none())
    }) {
        return Err(unsupported());
    }
    Ok(())
}

impl Svn {
    pub(crate) fn add_paths(&self, wc: &WorkingCopy, paths: &[PathBuf]) -> Result<()> {
        require_targets(paths)?;
        let _guard = Writer::acquire(&wc.root)?;
        let snapshot = self.writable_snapshot(wc)?;
        let mut selected = BTreeSet::new();
        let mut args = Vec::new();
        let unversioned = snapshot
            .entries
            .iter()
            .filter(|e| e.status == Status::Unversioned && !e.boundary)
            .map(|e| &e.path)
            .collect::<BTreeSet<_>>();
        let blocked = snapshot
            .entries
            .iter()
            .filter(|e| e.conflicted() || e.boundary || e.switched)
            .map(|e| e.path.clone())
            .collect::<BTreeSet<_>>();
        for path in paths.iter().collect::<BTreeSet<_>>() {
            let abs = checked(&wc.root, path)?;
            if !abs.try_exists()? || root_path(path) {
                return Err(Error::invalid(
                    "Choose an existing unversioned file or folder.",
                ));
            }
            if path.ancestors().any(|p| blocked.contains(p)) {
                return Err(unsupported());
            }
            if !unversioned.contains(path)
                && !path
                    .parent()
                    .is_some_and(|parent| selected.contains(parent))
            {
                return Err(Error::invalid(
                    "Add the unversioned parent directory first. Conflict helpers cannot be added.",
                ));
            }
            selected.insert(path.to_owned());
            #[cfg(windows)]
            if !string(path)?.is_ascii() {
                native_target(string(path)?)?;
            }
            args.push(peg(path)?);
        }
        for chunk in batches(&args) {
            let mut argv = vec!["--depth", "empty", "--"];
            argv.extend(as_args(chunk));
            self.bytes(&wc.root, "add", &argv, None)?;
        }
        let added = self
            .snapshot(wc)?
            .entries
            .into_iter()
            .filter(|e| e.status == Status::Added)
            .map(|e| e.path)
            .collect::<BTreeSet<_>>();
        if !selected.is_subset(&added) {
            return Err(Error::stale());
        }
        Ok(())
    }

    // A locally excluded descendant need not appear in "info -R" even if
    // its parent says depth=infinity. Compare against the exact BASE revision.
    fn complete_directory(&self, wc: &WorkingCopy, path: &Path, infos: &[xml::Info]) -> Result<()> {
        let root = infos
            .iter()
            .find(|i| i.path == path)
            .ok_or_else(unsupported)?;
        if root.repository.root != wc.repository_root
            || root.repository.uuid != wc.uuid
            || root.revision.parse::<u64>().is_err()
            || root.wc_info.depth != "infinity"
        {
            return Err(unsupported());
        }
        crate::process::url_check(&root.url)?;
        let expected = infos
            .iter()
            .filter(|i| i.path != path)
            .map(|i| {
                let child = i.path.strip_prefix(path).map_err(|_| unsupported())?;
                if i.revision != root.revision
                    || i.wc_info.depth != "infinity"
                    || !i.url.starts_with(&format!("{}/", root.url))
                {
                    return Err(unsupported());
                }
                Ok((child.to_owned(), i.kind == "dir"))
            })
            .collect::<Result<BTreeSet<_>>>()?;
        let data = self.bytes(
            &wc.root,
            "list",
            &[
                "--xml",
                "--recursive",
                "-r",
                &root.revision,
                "--",
                &url_target(&root.url, &root.revision),
            ],
            Some(&wc.url),
        )?;
        if xml::descendants(&data)? != expected {
            return Err(unsupported());
        }
        Ok(())
    }

    fn clean_tree(&self, wc: &WorkingCopy, path: &Path) -> Result<Vec<Entry>> {
        let abs = checked(&wc.root, path)?;
        if !abs.try_exists()? || root_path(path) {
            return Err(Error::invalid(
                "Select a versioned item below the working copy root.",
            ));
        }
        let entries = self.scan(
            wc,
            path,
            &["--verbose", "--no-ignore", "--depth", "infinity"],
        )?;
        let first = entries
            .iter()
            .find(|e| e.path == path)
            .ok_or_else(unsupported)?;
        if first.revision.is_none()
            || entries.iter().any(|e| {
                e.boundary
                    || e.wc_locked
                    || e.switched
                    || e.conflicted()
                    || e.status != Status::Normal
                    || e.props_modified
                    || e.copied
                    || e.revision != first.revision
                    || !e.path.starts_with(path)
            })
        {
            return Err(Error::invalid(
                "The path contains local changes, mixed revisions, unversioned or external items.",
            ));
        }
        if first.is_dir {
            let infos = self.infos(&wc.root, path, true)?;
            self.complete_directory(wc, path, &infos)?;
            if infos.len() != entries.len()
                || infos.iter().any(|i| {
                    i.wc_info.depth != "infinity"
                        || i.repository.uuid != wc.uuid
                        || i.wc_info.wcroot_abspath != wc.root
                })
            {
                return Err(unsupported());
            }
        }
        Ok(entries)
    }

    pub(crate) fn move_local(&self, wc: &WorkingCopy, from: &Path, to: &Path) -> Result<()> {
        // SVN canonicalizes the portion before the last '@' separately,
        // stripping a trailing space or dot even for literal move targets.
        #[cfg(windows)]
        if to.components().any(|part| {
            let s = part.as_os_str().to_string_lossy();
            s.ends_with([' ', '.'])
                || s.rsplit_once('@')
                    .is_some_and(|(base, _)| base.ends_with([' ', '.']))
        }) {
            return Err(Error::invalid("Ambiguous Windows move destination."));
        }
        let _guard = Writer::acquire(&wc.root)?;
        let snapshot = self.writable_snapshot(wc)?;
        ensure_safe(&snapshot.entries, from)?;
        ensure_safe(&snapshot.entries, to)?;
        let dest = checked(&wc.root, to)?;
        self.clean_tree(wc, from)?;
        let parent = dest.parent().ok_or_else(unsupported)?;
        let name = string(Path::new(dest.file_name().ok_or_else(unsupported)?))?.to_lowercase();
        if to.starts_with(from)
            || dest.try_exists()?
            || root_path(to)
            || !parent.is_dir()
            || parent.read_dir()?.any(|f| {
                f.map_or(true, |x| {
                    x.file_name().to_string_lossy().to_lowercase() == name
                })
            })
        {
            return Err(Error::invalid(
                "The destination already exists or is not a safe move target.",
            ));
        }
        self.bytes(&wc.root, "move", &["--", &peg(from)?, string(to)?], None)?;
        let now = self.snapshot(wc)?;
        if !now
            .entries
            .iter()
            .any(|e| e.path == from && e.moved_to.as_deref() == Some(to))
            || !now
                .entries
                .iter()
                .any(|e| e.path == to && e.moved_from.as_deref() == Some(from))
        {
            return Err(Error::stale());
        }
        Ok(())
    }

    fn deleted_tree(&self, wc: &WorkingCopy, entry: &Entry) -> Result<Vec<Entry>> {
        let infos = self.infos(&wc.root, &entry.path, true)?;
        self.complete_directory(wc, &entry.path, &infos)?;
        let mut nodes = Vec::new();
        for i in infos {
            checked(&wc.root, &i.path)?;
            if i.wc_info.depth != "infinity"
                || i.wc_info.schedule != "delete"
                || i.wc_info.wcroot_abspath != wc.root
                || i.repository.uuid != wc.uuid
                || !i.path.starts_with(&entry.path)
                || i.revision.parse::<u64>().ok() != entry.revision
                || !matches!(i.kind.as_str(), "file" | "dir")
            {
                return Err(unsupported());
            }
            if i.path == entry.path {
                continue;
            }
            let mut node = entry.clone();
            node.path = i.path;
            node.is_dir = i.kind == "dir";
            if let Some(destination) = &entry.moved_to {
                let suffix = node
                    .path
                    .strip_prefix(&entry.path)
                    .map_err(|_| unsupported())?;
                node.moved_to = Some(destination.join(suffix));
            }
            nodes.push(node);
        }
        Ok(nodes)
    }

    pub(crate) fn make_plan(
        &self,
        wc: &WorkingCopy,
        action: Action,
        paths: &[PathBuf],
    ) -> Result<Plan> {
        require_targets(paths)?;
        let snapshot = self.writable_snapshot(wc)?;
        let entries = &snapshot.entries;
        let lookup = entries
            .iter()
            .map(|e| (e.path.clone(), e))
            .collect::<BTreeMap<_, _>>();
        let explicit = paths.iter().cloned().collect::<BTreeSet<_>>();
        let mut targets = BTreeSet::new();
        let mut impacts = BTreeMap::new();
        let mut pending: VecDeque<_> = explicit
            .iter()
            .map(|p| (p.clone(), Reason::Selected))
            .collect();
        while let Some((path, reason)) = pending.pop_front() {
            if impacts.contains_key(&path) {
                continue;
            }
            checked(&wc.root, &path)?;
            for e in path.ancestors().filter_map(|ancestor| lookup.get(ancestor)) {
                if e.boundary || e.switched || e.conflicted() || e.copied && e.moved_from.is_none()
                {
                    return Err(unsupported());
                }
            }
            targets.insert(path.clone());
            if action == Action::Delete {
                for e in self.clean_tree(wc, &path)? {
                    let why = if e.path == path {
                        reason
                    } else {
                        Reason::Subtree
                    };
                    impacts.insert(
                        e.path.clone(),
                        Impact {
                            entry: e,
                            reason: why,
                        },
                    );
                }
                continue;
            }
            let entry = lookup.get(&path).copied().ok_or_else(Error::stale)?;
            if !entry.committable() || entry.copied && entry.moved_from.is_none() {
                return Err(unsupported());
            }
            if action == Action::Commit {
                for p in path.ancestors().skip(1) {
                    if let Some(parent) = lookup.get(p)
                        && parent.status == Status::Added
                    {
                        pending.push_back((p.to_owned(), Reason::AddedParent))
                    }
                }
            }
            if let Some(other) = entry.moved_from.as_ref().or(entry.moved_to.as_ref()) {
                let pair = lookup.get(other).ok_or_else(unsupported)?;
                if pair.moved_to.as_ref().or(pair.moved_from.as_ref()) != Some(&path) {
                    return Err(unsupported());
                }
                if action == Action::Revert && (entry.is_dir || pair.is_dir) {
                    return Err(unsupported());
                }
                pending.push_back((other.clone(), Reason::MovePair))
            }
            if entry.is_dir && entry.status == Status::Deleted {
                for e in self.deleted_tree(wc, entry)? {
                    impacts.insert(
                        e.path.clone(),
                        Impact {
                            entry: e,
                            reason: Reason::Subtree,
                        },
                    );
                }
            }
            if entry.is_dir && entry.status == Status::Added && action == Action::Revert {
                for e in entries
                    .iter()
                    .filter(|e| e.path != path && e.path.starts_with(&path))
                {
                    if e.status == Status::Unversioned {
                        continue;
                    }
                    if e.status != Status::Added || e.copied || e.conflicted() || e.boundary {
                        return Err(unsupported());
                    }
                    checked(&wc.root, &e.path)?;
                    impacts.insert(
                        e.path.clone(),
                        Impact {
                            entry: e.clone(),
                            reason: Reason::Subtree,
                        },
                    );
                }
            }
            if entry.is_dir
                && entry.moved_from.is_some()
                && entries
                    .iter()
                    .any(|e| e.path != path && e.path.starts_with(&path))
            {
                return Err(unsupported());
            }
            impacts.insert(
                path,
                Impact {
                    entry: entry.clone(),
                    reason,
                },
            );
        }
        let mut hasher = blake3::Hasher::new();
        hasher.update(string(&wc.root)?.as_bytes());
        hasher.update(wc.uuid.as_bytes());
        hasher.update(wc.url.as_bytes());
        let mut props = Vec::new();
        for (path, impact) in &impacts {
            let abs = checked(&wc.root, path)?;
            let e = &impact.entry;
            hasher.update(string(path)?.as_bytes());
            if e.status == Status::Deleted {
                if impact.reason == Reason::Subtree
                    && let Some(moved) = &e.moved_to
                {
                    let moved = checked(&wc.root, moved)?;
                    let meta = moved.symlink_metadata()?;
                    if e.is_dir != meta.is_dir() {
                        return Err(Error::stale());
                    }
                    if meta.is_file() {
                        self.sign_file(&mut hasher, &moved, false)?
                    }
                }
                if abs.try_exists()? {
                    return Err(Error::invalid(
                        "A deleted path has reappeared on disk. Refresh and inspect it.",
                    ));
                }
            } else {
                let m = abs.symlink_metadata()?;
                if m.is_dir() != e.is_dir {
                    return Err(Error::stale());
                }
                if m.is_file() {
                    self.sign_file(&mut hasher, &abs, action == Action::Commit)?
                }
                if e.props_modified || e.status == Status::Added {
                    props.push(peg(path)?)
                }
            }
        }
        for chunk in batches(&props) {
            let mut args = vec!["--xml", "-v", "--depth", "empty", "--"];
            args.extend(as_args(chunk));
            hasher.update(&self.bytes(&wc.root, "proplist", &args, None)?);
        }
        // Match the working copy list, including unversioned or blocked
        // entries. A directory impact can also contain paths absent there.
        let remaining = entries
            .iter()
            .filter(|e| !impacts.contains_key(&e.path))
            .count();
        Ok(Plan {
            action,
            explicit: explicit.into_iter().collect(),
            targets: targets.into_iter().collect(),
            impacts: impacts.into_values().collect(),
            remaining,
            guard: *hasher.finalize().as_bytes(),
        })
    }

    fn recheck(&self, wc: &WorkingCopy, plan: &Plan, action: Action) -> Result<()> {
        if plan.action != action || plan.targets.is_empty() {
            return Err(Error::invalid("Wrong action or empty plan."));
        }
        if self.make_plan(wc, action, &plan.explicit)? != *plan {
            return Err(Error::stale());
        }
        Ok(())
    }
    pub(crate) fn delete_plan(&self, wc: &WorkingCopy, plan: &Plan) -> Result<()> {
        let _guard = Writer::acquire(&wc.root)?;
        self.recheck(wc, plan, Action::Delete)?;
        let paths = plan
            .targets
            .iter()
            .map(|p| peg(p))
            .collect::<Result<Vec<_>>>()?;
        let mut args = vec!["--"];
        args.extend(as_args(&paths));
        self.bytes(&wc.root, "delete", &args, None)?;
        let now = self.snapshot(wc)?;
        if !plan.targets.iter().all(|p| {
            now.entries
                .iter()
                .any(|e| &e.path == p && e.status == Status::Deleted)
        }) {
            return Err(Error::stale());
        }
        Ok(())
    }

    pub(crate) fn revert_plan(&self, wc: &WorkingCopy, plan: &Plan) -> Result<()> {
        let _guard = Writer::acquire(&wc.root)?;
        self.recheck(wc, plan, Action::Revert)?;
        let mut recursive = Vec::new();
        let mut single = Vec::new();
        let targets = plan.targets.iter().cloned().collect::<BTreeSet<_>>();
        for impact in &plan.impacts {
            let e = &impact.entry;
            if !targets.contains(&e.path) {
                continue;
            }
            if e.is_dir && matches!(e.status, Status::Added | Status::Deleted) {
                if root_path(&e.path) {
                    return Err(unsupported());
                }
                recursive.push(peg(&e.path)?)
            } else {
                single.push(peg(&e.path)?)
            }
        }
        if !wc.store_pristine {
            for impact in &plan.impacts {
                let e = &impact.entry;
                if !e.is_dir && e.status != Status::Added {
                    self.bytes(
                        &wc.root,
                        "cat",
                        &["-r", "BASE", "--", &peg(&e.path)?],
                        Some(&wc.url),
                    )?;
                }
            }
        }
        for (depth, paths) in [("empty", single), ("infinity", recursive)] {
            if paths.is_empty() {
                continue;
            }
            let mut args = vec!["--depth", depth, "--"];
            args.extend(as_args(&paths));
            self.bytes(&wc.root, "revert", &args, Some(&wc.url))?;
        }
        let now = self.writable_snapshot(wc)?;
        if now
            .entries
            .iter()
            .any(|e| targets.contains(&e.path) && (e.committable() || e.conflicted()))
        {
            return Err(Error::new(
                ErrorKind::Stale,
                "Some targets still have changes. Refresh before continuing.",
            ));
        }
        Ok(())
    }

    pub(crate) fn commit_plan(
        &self,
        wc: &WorkingCopy,
        plan: &Plan,
        message: &str,
    ) -> Result<CommitResult> {
        if message.trim().is_empty() || message.contains('\0') {
            return Err(Error::invalid("Enter a commit message."));
        }
        let _guard = Writer::acquire(&wc.root)?;
        self.recheck(wc, plan, Action::Commit)?;
        let mut msg = NamedTempFile::new_in(&self.config_dir)?;
        msg.write_all(message.as_bytes())?;
        msg.flush()?;
        let paths = plan
            .targets
            .iter()
            .map(|p| peg(p))
            .collect::<Result<Vec<_>>>()?;
        let mut args = vec![
            "--depth",
            "empty",
            "--no-unlock",
            "--encoding",
            "UTF-8",
            "-F",
            string(msg.path())?,
        ];
        let mut file;
        if paths.iter().map(|s| s.len() + 1).sum::<usize>() > 24000 {
            file = NamedTempFile::new_in(&self.config_dir)?;
            for path in &paths {
                if path.trim() != path || path.contains(['\r', '\n']) {
                    return Err(Error::invalid("Ambiguous target file. Select fewer paths."));
                }
                #[cfg(windows)]
                {
                    file.write_all(&native_target(path)?)?;
                    file.write_all(b"\n")?;
                }
                #[cfg(not(windows))]
                writeln!(file, "{path}")?;
            }
            file.flush()?;
            args.extend(["--targets", string(file.path())?]);
        } else {
            args.push("--");
            args.extend(as_args(&paths));
        }
        let output = self
            .run(&wc.root, "commit", &args, Some(&wc.url), XML_LIMIT)
            .map_err(|e| {
                if matches!(
                    e.kind,
                    ErrorKind::Cancelled | ErrorKind::Network | ErrorKind::TooLarge
                ) {
                    unknown()
                } else {
                    e
                }
            })?;
        drop(msg);
        let text = String::from_utf8_lossy(&output.stdout);
        let revision = text.lines().find_map(|l| {
            l.strip_prefix("Committed revision ")?
                .strip_suffix('.')?
                .parse::<u64>()
                .ok()
        });
        let Some(revision) = revision else {
            let err = output.error();
            if output.success
                || output.stderr.is_empty()
                || err.kind == ErrorKind::Network
                || output.stderr.contains("Commit succeeded")
            {
                return Err(unknown());
            }
            return Err(err);
        };
        let mut warning = if output.stderr.is_empty() && output.success {
            None
        } else {
            Some(output.error().message)
        };
        if text.contains("Warning:") || text.contains("post-commit hook failed") {
            warning = Some(
                "A post-commit hook reported a warning. Inspect the repository before continuing."
                    .into(),
            )
        }
        match self.confirm_revision(wc, plan, revision) {
            Ok(true) => (),
            Ok(false) => {
                warning = Some(
                    "Committed remotely, but local state needs review. Refresh before continuing."
                        .into(),
                )
            }
            Err(_) => {
                return Err(Error::new(
                    ErrorKind::UnknownOutcome,
                    format!(
                        "SVN reported r{revision}. The repository paths could not be verified. Check history and refresh before continuing."
                    ),
                ));
            }
        }
        Ok(CommitResult { revision, warning })
    }

    fn confirm_revision(&self, wc: &WorkingCopy, plan: &Plan, revision: u64) -> Result<bool> {
        let rev = revision.to_string();
        let target = url_target(&wc.url, &rev);
        let bytes = self.bytes(
            &wc.root,
            "log",
            &["--xml", "-v", "-r", &rev, "--", &target],
            Some(&wc.url),
        )?;
        let log = xml::logs(&bytes)?;
        let Some(record) = log.first().filter(|l| l.revision == revision) else {
            return Err(unknown());
        };
        let prefix = percent_encoding::percent_decode_str(wc.relative_url.trim_start_matches('^'))
            .decode_utf8()
            .map_err(|_| unsupported())?;
        let expected = plan
            .targets
            .iter()
            .map(|p| {
                if root_path(p) {
                    prefix.to_string()
                } else {
                    format!(
                        "{}/{}",
                        prefix.trim_end_matches('/'),
                        p.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")
                    )
                }
            })
            .collect::<BTreeSet<_>>();
        let actual = record
            .paths
            .iter()
            .map(|p| p.path.clone())
            .collect::<BTreeSet<_>>();
        if expected != actual {
            return Err(unknown());
        }
        let Ok(now) = self.writable_snapshot(wc) else {
            return Ok(false);
        };
        Ok(!now.entries.iter().any(|e| {
            (e.committable() || e.conflicted()) && plan.targets.binary_search(&e.path).is_ok()
        }))
    }
}
