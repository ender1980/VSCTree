use crate::{
    process::{PREVIEW, checked, peg},
    *,
};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{Read, Write},
};

// SVN 1.15 can repeat the incoming text filename in <prop-file> when
// both the text and properties conflict. Match only adjacent, unversioned
// reject files (including the numbered form SVN creates on a collision).
pub(crate) fn filter_helpers(
    wc: &WorkingCopy,
    entries: &mut Vec<Entry>,
    helpers: &BTreeSet<PathBuf>,
) -> Result<()> {
    let combined = entries
        .iter()
        .filter(|e| e.props_conflicted && e.status == Status::Conflicted)
        .map(|e| e.path.clone())
        .collect::<BTreeSet<_>>();
    let mut rejects = BTreeSet::new();
    for entry in entries.iter_mut().filter(|e| {
        !combined.is_empty()
            && !e.boundary
            && !e.is_dir
            && e.status == Status::Unversioned
            && e.path.extension().is_some_and(|ext| ext == "prej")
    }) {
        let stem = entry.path.with_extension("");
        if !combined.contains(&stem)
            && !(stem
                .extension()
                .and_then(|v| v.to_str())
                .is_some_and(|v| v.parse::<u32>().is_ok())
                && combined.contains(&stem.with_extension("")))
        {
            continue;
        }
        // If the format is unknown, leave the file visible but read-only.
        // Never add an ambiguous reject as part of a user's changes.
        entry.boundary = true;
        let path = checked(&wc.root, &entry.path)?;
        let mut header = vec![];
        if File::open(path)
            .and_then(|file| file.take(512).read_to_end(&mut header))
            .is_ok()
            && header.starts_with(b"Trying to ")
            && header.windows(8).any(|s| s == b"property")
        {
            rejects.insert(entry.path.clone());
        }
    }
    entries.retain(|e| !helpers.contains(&e.path) && !rejects.contains(&e.path));
    Ok(())
}

pub(crate) fn markers(bytes: &[u8]) -> bool {
    bytes.split(|b| *b == b'\n').any(|line| {
        let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        line.starts_with(b"<<<<<<<")
            || line.starts_with(b">>>>>>>")
            || line.starts_with(b"|||||||")
            || line == b"======="
            || line == b"=======\r"
            || line
                .windows(10)
                .any(|w| w == b">>>>>>> .r" || w == b"||||||| .r")
    })
}
fn review_required() -> Error {
    Error::new(
        ErrorKind::Conflict,
        "Review all conflict markers and verify the result before resolving.",
    )
}
fn unsupported() -> Error {
    Error::new(
        ErrorKind::Unsupported,
        "Resolve tree, property or ambiguous conflicts in a trusted SVN client, then refresh.",
    )
}
fn text_file(path: &Path) -> Result<String> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((PREVIEW + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > PREVIEW {
        return Err(Error::too_large());
    }
    if bytes.contains(&0) {
        return Err(unsupported());
    }
    String::from_utf8(bytes).map_err(|_| unsupported())
}

impl Svn {
    pub(crate) fn conflict_info(
        &self,
        wc: &WorkingCopy,
        e: &Entry,
        helpers: &mut BTreeSet<PathBuf>,
        info: xml::Info,
    ) -> Result<Conflict> {
        let mut c = Conflict {
            path: e.path.clone(),
            properties: e.props_conflicted,
            tree: e.tree_conflicted,
            ..Conflict::default()
        };
        if checked(&wc.root, &e.path).is_err() {
            c.details = "Unsafe conflict target. Use an external SVN client.".into();
            return Ok(c);
        }
        let mut helper = |p: Option<PathBuf>| -> Option<PathBuf> {
            let p = p?;
            let relative = p.strip_prefix(&wc.root).ok()?;
            let abs = checked(&wc.root, relative).ok()?;
            if relative == e.path || !abs.is_file() {
                return None;
            }
            helpers.insert(relative.to_owned());
            Some(abs)
        };
        if let Some(t) = info.tree_conflict {
            c.tree = true;
            c.details = format!(
                "{} · local {} → incoming {}",
                t.operation, t.reason, t.action
            );
            for v in t.version {
                c.details
                    .push_str(&format!(" · {} r{}", v.side, v.revision));
            }
        }
        for data in info.conflict {
            let mut detail = format!("{} · {}", data.operation, data.kind);
            for v in data.version {
                detail.push_str(&format!(" · {} r{}", v.side, v.revision));
            }
            // SVN may repeat both descriptions for a combined conflict.
            // Still inspect every record for helper files and source data.
            if !c.details.lines().any(|line| line == detail) {
                if !c.details.is_empty() {
                    c.details.push('\n');
                }
                c.details.push_str(&detail);
            }
            match data.kind.as_str() {
                "text" => {
                    let has_local = data.prev_wc_file.is_some();
                    c.base = helper(data.prev_base_file);
                    c.local = helper(data.prev_wc_file);
                    c.incoming = helper(data.cur_base_file);
                    c.text = has_local;
                    c.binary = !has_local;
                }
                "property" => {
                    c.properties = true;
                    helper(data.prop_file);
                }
                _ => c.tree = true,
            }
        }
        Ok(c)
    }

    pub(crate) fn merge_inputs(&self, wc: &WorkingCopy, path: &Path) -> Result<Merge> {
        self.read_merge(wc, path, false)
    }

    fn read_merge(&self, wc: &WorkingCopy, path: &Path, writing: bool) -> Result<Merge> {
        let target = checked(&wc.root, path)?;
        let snapshot = self.snapshot(wc)?;
        if writing {
            snapshot.require_complete()?;
        }
        let c = snapshot
            .conflicts
            .into_iter()
            .find(|c| c.path == path)
            .ok_or_else(Error::stale)?;
        if snapshot
            .entries
            .iter()
            .any(|e| e.path == path && e.boundary)
        {
            return Err(unsupported());
        }
        let mut merge = Merge {
            can_accept_working: false,
            conflict: c,
            base: String::new(),
            local: String::new(),
            incoming: String::new(),
            working: String::new(),
            guard: [0; 32],
        };
        let c = &merge.conflict;
        if c.tree || c.properties {
            let e = snapshot
                .entries
                .iter()
                .find(|e| e.path == path)
                .ok_or_else(Error::stale)?;
            self.review_metadata(wc, e, &mut merge)?;
            return Ok(merge);
        }
        if !c.text && !c.binary {
            return Ok(merge);
        }
        let base = c.base.as_ref().ok_or_else(unsupported)?;
        let local = if c.binary {
            &target
        } else {
            c.local.as_ref().ok_or_else(unsupported)?
        };
        let incoming = c.incoming.as_ref().ok_or_else(unsupported)?;
        let mut hasher = blake3::Hasher::new();
        if !target.is_file() || base == incoming || base == local || incoming == local {
            return Err(unsupported());
        }
        for p in [base, local, incoming, &target] {
            self.sign_file(&mut hasher, p, false)?;
        }
        hasher.update(&self.bytes(
            &wc.root,
            "proplist",
            &["--xml", "-v", "--", &peg(path)?],
            None,
        )?);
        merge.guard = *hasher.finalize().as_bytes();
        if c.text {
            merge.base = text_file(base)?;
            merge.local = text_file(local)?;
            merge.incoming = text_file(incoming)?;
            merge.working = text_file(&target)?;
        }
        merge.can_accept_working = c.binary || !markers(merge.working.as_bytes());
        if c.binary {
            let sizes = format!(
                "\nBASE {} B · local {} B · incoming {} B",
                base.metadata()?.len(),
                local.metadata()?.len(),
                incoming.metadata()?.len()
            );
            merge.conflict.details.push_str(&sizes);
        }
        Ok(merge)
    }

    // Only offer "working" where SVN describes exactly one conflict and
    // accepting it leaves the reviewed structure or property value untouched.
    fn review_metadata(&self, wc: &WorkingCopy, e: &Entry, merge: &mut Merge) -> Result<()> {
        let c = &mut merge.conflict;
        if c.text
            || c.binary
            || c.tree == c.properties
            || e.is_dir
            || e.moved_from.is_some()
            || e.moved_to.is_some()
        {
            return Ok(());
        }
        let info = self.info(&wc.root, &c.path)?;
        if info.repository.uuid != wc.uuid
            || info.kind != "file"
            || info.wc_info.wcroot_abspath != wc.root
        {
            return Ok(());
        }
        let path = checked(&wc.root, &c.path)?;
        let target = peg(&c.path)?;
        let mut h = blake3::Hasher::new();
        h.update(wc.uuid.as_bytes());
        h.update(info.url.as_bytes());
        h.update(info.revision.as_bytes());
        if c.tree {
            let Some(t) = info.tree_conflict else {
                return Ok(());
            };
            if !info.conflict.is_empty()
                || t.operation != "update"
                || t.reason != "delete"
                || t.action != "edit"
                || t.version.len() != 2
                || e.status != Status::Deleted
                || e.props_modified
                || path.try_exists()?
            {
                return Ok(());
            }
            merge.working =
                "Keep the local file deletion scheduled. Incoming changes will not be restored."
                    .into();
            merge.incoming = "Modified in the repository.".into();
            merge.can_accept_working = true;
        } else {
            if info.conflict.len() != 1
                || info.tree_conflict.is_some()
                || e.status != Status::Normal
            {
                return Ok(());
            }
            let data = &info.conflict[0];
            if data.kind != "property" || data.operation != "update" || data.version.len() != 2 {
                return Ok(());
            }
            let Some(helper) = data
                .prop_file
                .as_ref()
                .and_then(|p| p.strip_prefix(&wc.root).ok())
            else {
                return Ok(());
            };
            let helper = checked(&wc.root, helper)?;
            if !helper.is_file() || helper == path {
                return Ok(());
            }
            self.sign_file(&mut h, &helper, false)?;
            self.sign_file(&mut h, &path, true)?;
            let Some(old) = data
                .version
                .iter()
                .find(|v| v.side == "source-left")
                .and_then(|v| v.revision.parse::<u64>().ok())
            else {
                return Ok(());
            };
            let props = |rev: Option<&str>| {
                let mut args = vec!["--xml", "-v"];
                if let Some(rev) = rev {
                    args.extend(["-r", rev])
                }
                args.extend(["--", &target]);
                xml::properties(
                    &self
                        .run(&wc.root, "proplist", &args, Some(&wc.url), PREVIEW)?
                        .require()?,
                )
            };
            let base = props(Some(&old.to_string()))?;
            let local = props(None)?;
            let incoming = props(Some("BASE"))?;
            let names = base
                .keys()
                .chain(local.keys())
                .chain(incoming.keys())
                .collect::<BTreeSet<_>>();
            let conflicted = names
                .into_iter()
                .filter(|k| {
                    base.get(*k) != local.get(*k)
                        && base.get(*k) != incoming.get(*k)
                        && local.get(*k) != incoming.get(*k)
                })
                .collect::<Vec<_>>();
            if conflicted.len() != 1 {
                return Ok(());
            }
            let key = conflicted[0];
            if key.starts_with("svn:") {
                return Ok(());
            }
            let display =
                |v: Option<&String>| v.map_or_else(|| "(absent)".to_owned(), |s| format!("{s:?}"));
            merge.base = display(base.get(key));
            merge.local = display(local.get(key));
            merge.incoming = display(incoming.get(key));
            merge.working = format!("{key} = {}", merge.local);
            c.details.push_str(&format!(
                "\n{key} · BASE {} · local {} · incoming {}",
                merge.base, merge.local, merge.incoming
            ));
            h.update(format!("{local:?}").as_bytes());
            merge.can_accept_working = true;
        }
        merge.guard = *h.finalize().as_bytes();
        Ok(())
    }

    pub(crate) fn accept_merge(
        &self,
        wc: &WorkingCopy,
        merge: &Merge,
        resolution: Resolution,
    ) -> Result<()> {
        let _guard = crate::plan::Writer::acquire(&wc.root)?;
        let c = &merge.conflict;
        let current = self.read_merge(wc, &c.path, true)?;
        if current != *merge {
            return Err(Error::stale());
        }
        if c.tree || c.properties {
            if !merge.can_accept_working || resolution != Resolution::Working {
                return Err(unsupported());
            }
            return self.mark_resolved(wc, c);
        }
        if !c.text && !c.binary {
            return Err(unsupported());
        }
        let path = checked(&wc.root, &c.path)?;
        let metadata = path.symlink_metadata()?;
        if !metadata.is_file() || metadata.permissions().readonly() {
            return Err(unsupported());
        }
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or_else(unsupported)?)?;
        if c.text {
            let text = match resolution {
                Resolution::Text(result) => result,
                Resolution::Working => merge.working.clone(),
                _ => return Err(review_required()),
            };
            if markers(text.as_bytes()) || text.contains('\0') {
                return Err(review_required());
            }
            let output = restore_format(&merge.local, &text)?;
            temp.write_all(output.as_bytes())?;
        } else {
            let source = match resolution {
                Resolution::Local | Resolution::Working => &path,
                Resolution::Incoming => c.incoming.as_ref().ok_or_else(unsupported)?,
                Resolution::Text(_) => return Err(unsupported()),
            };
            std::io::copy(&mut File::open(source)?, &mut temp)?;
        }
        #[cfg(target_os = "macos")]
        for attr in xattr::list(&path)? {
            if let Some(value) = xattr::get(&path, &attr)? {
                xattr::set(temp.path(), &attr, &value)?;
            }
        }
        temp.as_file().set_permissions(metadata.permissions())?;
        temp.as_file().sync_all()?;
        if self.read_merge(wc, &c.path, true)? != *merge {
            return Err(Error::stale());
        }
        self.check_cancel()?;
        temp.persist(&path).map_err(|e| Error::from(e.error))?;
        self.mark_resolved(wc, c).map_err(|e| {
            Error::new(
                e.kind,
                format!(
                    "Result saved, but conflict still needs review. {}",
                    e.message
                ),
            )
        })
    }

    fn mark_resolved(&self, wc: &WorkingCopy, c: &Conflict) -> Result<()> {
        let target = peg(&c.path)?;
        self.bytes(
            &wc.root,
            "resolve",
            &["--accept", "working", "--depth", "empty", "--", &target],
            None,
        )?;
        let info = self.info(&wc.root, &c.path)?;
        if self
            .snapshot(wc)?
            .conflicts
            .iter()
            .any(|it| it.path == c.path)
            || !info.conflict.is_empty()
            || info.tree_conflict.is_some()
        {
            return Err(review_required());
        }
        Ok(())
    }

    pub(crate) fn sign_file(
        &self,
        h: &mut blake3::Hasher,
        path: &Path,
        check_markers: bool,
    ) -> Result<()> {
        sign_file(&self.cancel, h, path, check_markers)
    }
}

pub(crate) fn sign_file(
    cancel: &std::sync::atomic::AtomicBool,
    h: &mut blake3::Hasher,
    path: &Path,
    check_markers: bool,
) -> Result<()> {
    let mut file = File::open(path)?;
    let mut chunk = [0u8; 64 * 1024];
    let mut tail = Vec::new();
    let mut content = blake3::Hasher::new();
    let mut utf16_le = None;
    let mut pending = None;
    let mut first = true;
    loop {
        crate::process::check_cancel(cancel)?;
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        content.update(&chunk[..n]);
        if check_markers {
            let mut data = &chunk[..n];
            if first {
                first = false;
                if data.starts_with(b"\xff\xfe") || data.starts_with(b"\xfe\xff") {
                    utf16_le = Some(data[0] == 0xff);
                    data = &data[2..];
                } else if path
                    .extension()
                    .is_some_and(|v| v.eq_ignore_ascii_case("cs"))
                {
                    utf16_le = crate::preview::unmarked_utf16(data)
                        .map(|enc| enc == encoding_rs::UTF_16LE);
                }
            }
            if let Some(le) = utf16_le {
                // Markers are ASCII. Project only complete UTF-16 code units
                // for the check, while hashing the exact original bytes.
                let project = |[a, b]: [u8; 2]| {
                    let (lo, hi) = if le { (a, b) } else { (b, a) };
                    if hi == 0 && lo.is_ascii() { lo } else { b'?' }
                };
                if let Some(byte) = pending.take() {
                    tail.push(project([byte, data[0]]));
                    data = &data[1..];
                }
                let (pairs, rest) = data.as_chunks::<2>();
                tail.extend(pairs.iter().copied().map(project));
                pending = rest.first().copied();
            } else {
                tail.extend_from_slice(data);
            }
            if let Some(i) = tail.iter().rposition(|b| *b == b'\n') {
                if markers(&tail[..i]) {
                    return Err(review_required());
                }
                tail.drain(..=i);
            }
            if tail.len() > 64 {
                if markers(&tail) {
                    return Err(review_required());
                }
                // Retain a marker that straddles the read boundary.
                tail.drain(..tail.len() - 16);
            }
        }
    }
    if check_markers && markers(&tail) {
        return Err(review_required());
    }
    h.update(content.finalize().as_bytes());
    Ok(())
}

pub(crate) fn restore_format(original: &str, edited: &str) -> Result<String> {
    let had_bom = original.starts_with('\u{feff}') || edited.starts_with('\u{feff}');
    let raw = edited.strip_prefix('\u{feff}').unwrap_or(edited);
    let normalize = |s: &str| s.replace("\r\n", "\n");
    let normalized = normalize(raw);
    let source = normalize(original);
    if source.contains('\r')
        || normalized.contains('\r')
        || (original.contains("\r\n")
            && original.matches("\r\n").count() != original.matches('\n').count())
    {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "Mixed line endings require an external merge.",
        ));
    }
    let mut out = if original.contains("\r\n") {
        normalized.replace('\n', "\r\n")
    } else {
        normalized
    };
    if had_bom {
        out.insert(0, '\u{feff}')
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn line_endings() {
        assert_eq!(
            restore_format("\u{feff}a\r\nb\r\n", "b\nc\n").unwrap(),
            "\u{feff}b\r\nc\r\n"
        );
        assert!(restore_format("a\r\nb\n", "done").is_err());
    }
}
