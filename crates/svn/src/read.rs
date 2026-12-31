use crate::{
    process::{PREVIEW, canonical, checked, peg, relative, string, url_check},
    xml::{self, Info, Infos},
    *,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

pub(crate) fn root_path(path: &Path) -> bool {
    path == Path::new(".")
}
pub(crate) fn as_args(strings: &[String]) -> Vec<&str> {
    strings.iter().map(String::as_str).collect()
}
pub(crate) fn url_target(url: &str, peg: &str) -> String {
    format!("{url}@{peg}")
}

// status reports move endpoints relative to the command target, even
// when that target is a file. The desktop always expects WC-relative paths.
fn move_endpoint(target: &Path, endpoint: &Path) -> Result<PathBuf> {
    use std::path::Component;
    let mut path = PathBuf::new();
    for part in target.components().chain(endpoint.components()) {
        match part {
            Component::CurDir => (),
            Component::Normal(name) => path.push(name),
            Component::ParentDir if path.pop() => (),
            _ => return Err(Error::invalid("Move endpoint outside the working copy.")),
        }
    }
    relative(&path)?;
    Ok(path)
}

// Keep each read-only command below Windows' UTF-16 command-line limit.
// The commit command uses a single --targets file when it reaches this budget.
pub(crate) fn batches(paths: &[String]) -> impl Iterator<Item = &[String]> {
    let mut rest = paths;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut size = 0;
        let mut count = 0;
        for item in rest.iter() {
            let n = item.len() + 4;
            if count != 0 && size + n > 24000 {
                break;
            }
            size += n;
            count += 1;
        }
        let (chunk, tail) = rest.split_at(count);
        rest = tail;
        Some(chunk)
    })
}

impl Svn {
    pub(crate) fn infos(&self, root: &Path, path: &Path, recursive: bool) -> Result<Vec<Info>> {
        let target = peg(path)?;
        let args = [
            "--xml",
            "--depth",
            if recursive { "infinity" } else { "empty" },
            "--",
            &target,
        ];
        let doc: Infos = xml::parse(&self.bytes(root, "info", &args, None)?, b"info")?;
        if doc.entry.is_empty() {
            return Err(Error::invalid("Cannot identify this working copy."));
        }
        Ok(doc.entry)
    }
    pub(crate) fn info(&self, root: &Path, path: &Path) -> Result<Info> {
        self.infos(root, path, false)?
            .pop()
            .ok_or_else(|| Error::invalid("No SVN information."))
    }
    pub(crate) fn identify(&self, path: &Path) -> Result<WorkingCopy> {
        let dir = canonical(path)?;
        if !dir.is_dir() {
            return Err(Error::invalid("Select a working copy directory."));
        }
        let info = self.info(&dir, Path::new("."))?;
        let root = canonical(&info.wc_info.wcroot_abspath)?;
        if !dir.starts_with(&root) || !root.join(".svn").symlink_metadata()?.is_dir() {
            return Err(Error::invalid("Invalid working copy root."));
        }
        let info = if root != dir {
            self.info(&root, Path::new("."))?
        } else {
            info
        };
        let format = info.wc_info.wc_format.unwrap_or_default();
        if !matches!(format, 31 | 32) {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "Unsupported SVN working copy format. Use SVN 1.15 or later.",
            ));
        }
        url_check(&info.url)?;
        url_check(&info.repository.root)?;
        if info.repository.uuid.is_empty() || !info.relative_url.starts_with("^/") {
            return Err(Error::invalid("Missing repository identity."));
        }
        Ok(WorkingCopy {
            git: None,
            root,
            uuid: info.repository.uuid,
            url: info.url,
            repository_root: info.repository.root,
            relative_url: info.relative_url,
            revision: info
                .revision
                .parse()
                .map_err(|_| Error::invalid("Cannot read root revision."))?,
            format,
            store_pristine: info.wc_info.store_pristine != "no",
        })
    }
    pub(crate) fn verify(&self, wc: &WorkingCopy) -> Result<()> {
        let now = self.identify(&wc.root)?;
        if now.root != wc.root
            || now.uuid != wc.uuid
            || now.url != wc.url
            || now.repository_root != wc.repository_root
            || now.relative_url != wc.relative_url
            || now.format != wc.format
            || now.store_pristine != wc.store_pristine
        {
            return Err(Error::stale());
        }
        Ok(())
    }
    /// Resolve the parent before the desktop acquires the destination lock.
    /// Checkout repeats these checks under the lock before starting SVN.
    pub fn checkout_destination(dest: &Path) -> Result<PathBuf> {
        if !dest.is_absolute() {
            return Err(Error::invalid("Choose an absolute checkout destination."));
        }
        let parent = canonical(
            dest.parent()
                .ok_or_else(|| Error::invalid("Invalid destination."))?,
        )?;
        let name = dest
            .file_name()
            .ok_or_else(|| Error::invalid("Select an empty destination directory."))?;
        relative(Path::new(name))?;
        let dest = parent.join(name);
        if parent.ancestors().any(|p| p.join(".svn").exists()) {
            return Err(Error::invalid(
                "Cannot check out inside another working copy.",
            ));
        }
        match dest.symlink_metadata() {
            Ok(m) if !m.is_dir() || dest.read_dir()?.next().is_some() => {
                return Err(Error::invalid("Checkout destination must be empty."));
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => (),
        }
        Ok(dest)
    }
    pub(crate) fn check_out(
        &self,
        url: &str,
        dest: &Path,
        revision: Option<u64>,
    ) -> Result<WorkingCopy> {
        let endpoint = url_check(url)?;
        let dest = Self::checkout_destination(dest)?;
        let rev = revision.map_or_else(|| "HEAD".into(), |v| v.to_string());
        let url = url_target(endpoint.as_str(), &rev);
        // On Windows SVN can trim spaces immediately before the last '@'
        // while canonicalizing the destination. Use the exact directory as
        // the working directory so the CLI never reparses its name.
        #[cfg(windows)]
        let (cwd, target) = {
            if !dest.try_exists()? {
                fs::create_dir(&dest)?;
            }
            if !dest.symlink_metadata()?.is_dir() || dest.read_dir()?.next().is_some() {
                return Err(Error::invalid("Checkout destination must be empty."));
            }
            (&dest, ".")
        };
        #[cfg(not(windows))]
        let (cwd, target) = (
            dest.parent().ok_or_else(Error::stale)?,
            string(Path::new(dest.file_name().ok_or_else(Error::stale)?))?,
        );
        self.bytes(
            cwd,
            "checkout",
            &[
                "--ignore-externals",
                "--compatible-version",
                "1.8",
                "--store-pristine",
                "yes",
                "-r",
                &rev,
                "--",
                &url,
                target,
            ],
            Some(endpoint.as_str()),
        )?;
        let wc = self.identify(&dest)?;
        if wc.root != canonical(&dest)?
            || wc.format != 31
            || !wc.store_pristine
            || url_check(&wc.url)?.origin() != endpoint.origin() && endpoint.scheme() == "https"
        {
            return Err(Error::invalid(
                "Check the destination and server identity before continuing.",
            ));
        }
        self.snapshot(&wc)?;
        Ok(wc)
    }

    pub(crate) fn scan(
        &self,
        wc: &WorkingCopy,
        path: &Path,
        options: &[&str],
    ) -> Result<Vec<Entry>> {
        checked(&wc.root, path)?;
        let target = peg(path)?;
        let mut args = vec!["--xml", "--ignore-externals"];
        args.extend_from_slice(options);
        args.extend_from_slice(&["--", &target]);
        let mut entries = xml::entries(&self.bytes(&wc.root, "status", &args, None)?, &wc.root)?;
        let mut blocked = BTreeSet::new();
        for entry in &mut entries {
            for other in [&mut entry.moved_from, &mut entry.moved_to]
                .into_iter()
                .flatten()
            {
                *other = move_endpoint(path, other)?;
            }
            if entry.path.ancestors().skip(1).any(|p| blocked.contains(p)) {
                entry.boundary = true;
            }
            if entry.boundary || entry.tree_conflicted {
                blocked.insert(entry.path.clone());
            }
        }
        Ok(entries)
    }

    // SVN lists an unversioned directory but returns W155010 for paths
    // inside it. Only bypass status after verifying the parent in this WC.
    fn preview_entries(
        &self,
        wc: &WorkingCopy,
        path: &Path,
        options: &[&str],
    ) -> Result<Option<Vec<Entry>>> {
        match self.scan(wc, path, options) {
            Ok(entries)
                if entries
                    .iter()
                    .any(|e| e.path == path && e.status == Status::Unversioned && !e.boundary) =>
            {
                Ok(None)
            }
            Ok(entries) => Ok(Some(entries)),
            Err(e) if e.kind == ErrorKind::Svn && e.message.contains("W155010") => {
                if self.scan(wc, Path::new("."), &[])?.iter().any(|p| {
                    p.is_dir
                        && p.status == Status::Unversioned
                        && !p.boundary
                        && path.starts_with(&p.path)
                }) {
                    checked(&wc.root, path)?;
                    return Ok(None);
                }
                Err(e)
            }
            Err(e) => Err(e),
        }
    }
    pub(crate) fn snapshot(&self, wc: &WorkingCopy) -> Result<Snapshot> {
        self.verify(wc)?;
        let mut entries = self.scan(wc, Path::new("."), &[])?;
        let wc_locked = entries.iter().any(|e| e.wc_locked);
        let incomplete = entries
            .iter()
            .any(|e| e.status == Status::Incomplete && !e.boundary);
        // Non-verbose status also reports unchanged directories that only
        // carry an administrative lock. Keep the lock even for an empty list.
        entries.retain(|e| {
            !e.wc_locked
                || e.status != Status::Normal
                || e.props_modified
                || e.conflicted()
                || e.boundary
                || e.locked
                || e.copied
        });
        let mut conflicts = Vec::new();
        let mut helpers = BTreeSet::new();
        let mut info_paths = Vec::new();
        for e in &mut entries {
            // A lock on any subtree blocks writes throughout this snapshot.
            e.wc_locked = wc_locked;
            if (e.conflicted() || e.status == Status::Deleted) && !e.boundary {
                if checked(&wc.root, &e.path).is_err() {
                    e.boundary = true;
                    continue;
                }
                info_paths.push(peg(&e.path)?);
            }
        }
        let mut info_by_path = BTreeMap::new();
        for chunk in batches(&info_paths) {
            let mut args = vec!["--xml", "--depth", "empty", "--"];
            args.extend(as_args(chunk));
            let doc: Infos = xml::parse(&self.bytes(&wc.root, "info", &args, None)?, b"info")?;
            for info in doc.entry {
                info_by_path.insert(info.path.clone(), info);
            }
        }
        for e in &mut entries {
            if e.conflicted() {
                if e.boundary {
                    conflicts.push(Conflict {
                        path: e.path.clone(),
                        tree: e.tree_conflicted,
                        properties: e.props_conflicted,
                        details: "Conflict at a read-only boundary.".into(),
                        ..Conflict::default()
                    });
                    continue;
                }
                let info = info_by_path.remove(&e.path).ok_or_else(Error::stale)?;
                conflicts.push(self.conflict_info(wc, e, &mut helpers, info)?);
            } else if e.status == Status::Deleted && !e.boundary {
                e.is_dir = info_by_path.get(&e.path).ok_or_else(Error::stale)?.kind == "dir";
            }
        }
        crate::conflict::filter_helpers(wc, &mut entries, &helpers)?;
        Ok(Snapshot {
            entries,
            conflicts,
            wc_locked,
            incomplete,
        })
    }
    pub(crate) fn writable_snapshot(&self, wc: &WorkingCopy) -> Result<Snapshot> {
        let snapshot = self.snapshot(wc)?;
        snapshot.require_complete()?;
        Ok(snapshot)
    }
    pub(crate) fn children(&self, wc: &WorkingCopy, path: &Path) -> Result<Vec<Entry>> {
        self.verify(wc)?;
        let dir = checked(&wc.root, path)?;
        if !dir.is_dir() {
            return Err(Error::invalid("Not an accessible directory."));
        }
        let scanned = self.preview_entries(wc, path, &["-v", "--depth", "immediates"])?;
        let untracked = scanned.is_none();
        let mut entries = scanned.unwrap_or_default();
        if untracked {
            for f in dir.read_dir()? {
                let f = f?;
                let child = path.join(f.file_name());
                if relative(&child).is_err() {
                    continue;
                }
                entries.push(Entry {
                    stage: None,
                    path: child.clone(),
                    is_dir: f.file_type()?.is_dir(),
                    status: Status::Unversioned,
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
                    boundary: checked(&wc.root, &child).is_err(),
                });
            }
        }
        let mut helpers = BTreeSet::new();
        for e in &entries {
            if e.conflicted() && !e.boundary {
                let info = self.info(&wc.root, &e.path)?;
                self.conflict_info(wc, e, &mut helpers, info)?;
            }
        }
        crate::conflict::filter_helpers(wc, &mut entries, &helpers)?;
        entries.retain(|e| e.path != path);
        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.path.cmp(&b.path)));
        Ok(entries)
    }
    pub(crate) fn update_root(&self, wc: &WorkingCopy) -> Result<Snapshot> {
        let _guard = crate::plan::Writer::acquire(&wc.root)?;
        // An explicit update is how SVN resumes incomplete directories
        // once any administrative lock has been released.
        self.snapshot(wc)?.require_unlocked()?;
        let report = self.bytes(
            &wc.root,
            "update",
            &["--accept", "postpone", "--ignore-externals", "--", "."],
            Some(&wc.url),
        )?;
        let snapshot = self.snapshot(wc)?;
        // Subversion may exit successfully even with skipped, unupdated paths.
        let skipped = String::from_utf8_lossy(&report)
            .lines()
            .filter(|line| line.starts_with("Skipped "))
            .take(32)
            .collect::<Vec<_>>()
            .join("\n");
        if !skipped.is_empty() {
            return Err(Error::new(
                ErrorKind::Conflict,
                format!("Update incomplete. Check the working copy.\n{skipped}"),
            ));
        }
        snapshot.require_complete()?;
        Ok(snapshot)
    }

    pub(crate) fn history(
        &self,
        wc: &WorkingCopy,
        path: &Path,
        start: Option<u64>,
        limit: usize,
    ) -> Result<Vec<LogEntry>> {
        self.verify(wc)?;
        if start == Some(0) || limit == 0 {
            return Ok(Vec::new());
        }
        checked(&wc.root, path)?;
        let (url, peg) = if root_path(path) {
            (wc.url.clone(), "HEAD".to_string())
        } else {
            let info = self.info(&wc.root, path)?;
            if info.repository.uuid != wc.uuid || info.wc_info.wcroot_abspath != wc.root {
                return Err(Error::stale());
            }
            match info.wc_info.schedule.as_str() {
                "add" => match (info.wc_info.copy_from_url, info.wc_info.copy_from_rev) {
                    (None, None) => return Ok(Vec::new()),
                    (Some(source), Some(rev))
                        if source.starts_with(&format!(
                            "{}/",
                            wc.repository_root.trim_end_matches('/')
                        )) =>
                    {
                        (source, rev.to_string())
                    }
                    _ => return Err(Error::stale()),
                },
                "delete" => (info.url, info.revision),
                _ => (info.url, "HEAD".to_string()),
            }
        };
        url_check(&url)?;
        let range = format!("{}:0", start.map_or_else(|| peg.clone(), |x| x.to_string()));
        let data = self.bytes(
            &wc.root,
            "log",
            &[
                "--xml",
                "-v",
                "-r",
                &range,
                "--limit",
                &limit.min(1000).to_string(),
                "--",
                &url_target(&url, &peg),
            ],
            Some(&wc.url),
        )?;
        xml::logs(&data)
    }
    pub(crate) fn revision_diff(
        &self,
        wc: &WorkingCopy,
        revision: u64,
        path: &LogPath,
    ) -> Result<Diff> {
        self.verify(wc)?;
        if !path.path.starts_with('/') || revision == 0 {
            return Err(Error::invalid("Invalid historical revision or path."));
        }
        let mut url = url_check(&wc.repository_root)?;
        {
            let mut segs = url
                .path_segments_mut()
                .map_err(|_| Error::invalid("Invalid repository path."))?;
            segs.pop_if_empty();
            for part in path.path[1..].split('/') {
                if part == "." || part == ".." || part.contains('\\') {
                    return Err(Error::invalid("Invalid historical path."));
                }
                segs.push(part);
            }
        }
        let peg = if path.action == "D" {
            revision - 1
        } else {
            revision
        };
        let target = url_target(url.as_str(), &peg.to_string());
        // A copy can come from a much older revision. Asking only for -c N
        // may show a brand new file and omit the source side entirely.
        let (option, range) = match path.copy_revision {
            Some(from) if from < revision => ("-r", format!("{from}:{revision}")),
            Some(_) => return Err(Error::invalid("Invalid copy revision.")),
            None => ("-c", revision.to_string()),
        };
        let mut diff = self.unified(wc, &target, &[option, &range], true)?;
        if !path.is_dir {
            diff.recover_source(Path::new(&path.path), false, || {
                self.revision_sources(wc, &target, revision, path)
            })?;
            let added = path.action == "A" && path.copy_from.is_none();
            let deleted = path.action == "D";
            if diff.binary || (!diff.truncated && diff.no_text_hunks() && (added || deleted)) {
                if !added {
                    let old = path.copy_revision.unwrap_or(revision - 1);
                    diff.old_size = self.repository_size(wc, &target, &old.to_string());
                }
                if !deleted {
                    diff.new_size = self.repository_size(wc, &target, &revision.to_string());
                }
                if added && diff.new_size == Some(0) {
                    diff.empty_file = Some(Status::Added);
                } else if deleted && diff.old_size == Some(0) {
                    diff.empty_file = Some(Status::Deleted);
                }
            }
        }
        Ok(diff)
    }

    fn repository_size(&self, wc: &WorkingCopy, target: &str, revision: &str) -> Option<u64> {
        self.bytes(
            &wc.root,
            "info",
            &["--show-item", "repos-size", "-r", revision, "--", target],
            Some(&wc.url),
        )
        .ok()
        .and_then(|b| std::str::from_utf8(&b).ok()?.trim().parse().ok())
    }

    fn unified(
        &self,
        wc: &WorkingCopy,
        target: &str,
        options: &[&str],
        properties: bool,
    ) -> Result<Diff> {
        let mut diff = Diff::default();
        for mode in ["--ignore-properties", "--properties-only"] {
            if !properties && mode == "--properties-only" {
                continue;
            }
            let mut args = vec!["--internal-diff", mode];
            args.extend_from_slice(options);
            args.extend_from_slice(&["--", target]);
            let result = self
                .run(&wc.root, "diff", &args, Some(&wc.url), PREVIEW)
                .and_then(|o| o.require());
            let bytes = match result {
                Err(e) if e.kind == ErrorKind::TooLarge => {
                    diff.truncated = true;
                    continue;
                }
                other => other?,
            };
            let text = if mode == "--properties-only" {
                preview::property_text(&bytes)
            } else {
                let Ok(text) = String::from_utf8(bytes) else {
                    diff.binary = true;
                    continue;
                };
                if text.contains('\0')
                    || text
                        .lines()
                        .any(|s| s.starts_with("Cannot display: file marked as a binary type."))
                {
                    diff.binary = true;
                    continue;
                }
                text
            };
            if !diff.fits_with(&text) {
                diff.truncated = true;
                continue;
            }
            if mode == "--ignore-properties" {
                diff.unified = text
            } else {
                diff.properties = text
            }
        }
        Ok(diff)
    }
    pub(crate) fn local_diff(&self, wc: &WorkingCopy, path: &Path, expanded: bool) -> Result<Diff> {
        self.verify(wc)?;
        let abs = checked(&wc.root, path)?;
        let metadata = fs::symlink_metadata(&abs).ok();
        let new_size = metadata.as_ref().filter(|m| m.is_file()).map(|m| m.len());
        let target = peg(path)?;
        let entries = self.preview_entries(wc, path, &["--depth", "empty"])?;
        let entry = entries
            .as_ref()
            .and_then(|rows| rows.iter().find(|e| e.path == path));
        if entry.is_some_and(|e| e.boundary) {
            return Err(Error::invalid(
                "Cannot preview across a working copy boundary.",
            ));
        }
        if entries.is_none() {
            let mut d = Diff {
                new_size,
                ..Diff::default()
            };
            if metadata.is_some_and(|m| m.is_file()) {
                if new_size.is_some_and(|n| n > PREVIEW as u64) {
                    d.truncated = true;
                    return Ok(d);
                }
                let bytes = match preview::read_file(&abs) {
                    Err(e) if e.kind == ErrorKind::TooLarge => {
                        d.truncated = true;
                        return Ok(d);
                    }
                    result => result?,
                };
                if bytes.is_empty() {
                    d.empty_file = Some(Status::Unversioned);
                    return Ok(d);
                }
                let Some(text) = preview::unversioned_text(path, &bytes) else {
                    d.binary = true;
                    return Ok(d);
                };
                let count = text.lines().count();
                if count + 3 > preview::MAX_LINES
                    || text.len() + count + target.len() + 80 > PREVIEW
                {
                    d.truncated = true;
                    return Ok(d);
                }
                d.unified = format!(
                    "--- /dev/null\n+++ {}\n@@ -0,0 +1,{count} @@\n",
                    string(path)?
                );
                for line in text.lines() {
                    d.unified.push('+');
                    d.unified.push_str(line);
                    d.unified.push('\n')
                }
            }
            return Ok(d);
        }
        let properties = entry.is_some_and(|e| {
            e.props_modified
                || e.props_conflicted
                || matches!(e.status, Status::Added | Status::Deleted | Status::Replaced)
        });
        let options: &[&str] = if expanded {
            &["--depth", "empty", "-x", "-U20000"]
        } else {
            &["--depth", "empty"]
        };
        // Unlike status and cat, local svn diff without -r treats @ literally.
        let mut d = self.unified(wc, string(path)?, options, properties)?;
        d.new_size = new_size;
        if !entry.is_some_and(|e| e.is_dir) {
            d.recover_source(path, expanded, || self.local_sources(wc, path, entry))?;
        }
        if let Some(e) = entry
            && !d.truncated
            && !e.copied
        {
            if e.status == Status::Added && new_size == Some(0) {
                d.empty_file = Some(Status::Added);
            } else if e.status == Status::Deleted
                && d.no_text_hunks()
                && self.info(&wc.root, path)?.kind == "file"
                && self
                    .run(
                        &wc.root,
                        "cat",
                        &["-r", "BASE", "--", &target],
                        Some(&wc.url),
                        1,
                    )
                    .and_then(|o| o.require())
                    .is_ok_and(|bytes| bytes.is_empty())
            {
                d.old_size = Some(0);
                d.empty_file = Some(Status::Deleted);
            }
        }
        if d.binary && d.old_size.is_none() && !entry.is_some_and(|e| e.status == Status::Added) {
            d.old_size = self.repository_size(wc, &target, "BASE");
        }
        Ok(d)
    }
}
