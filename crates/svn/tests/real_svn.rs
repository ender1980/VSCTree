//! Each test owns a fresh file:// repository, private SVN configuration and working copies.
//! Set VSCTREE_TEST_SVN and VSCTREE_TEST_SVNADMIN to test a different build.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;
use vsctree_svn::*;

fn executable(name: &str) -> PathBuf {
    if let Some(p) = std::env::var_os(format!("VSCTREE_TEST_{}", name.to_uppercase())) {
        return p.into();
    }
    let filename = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|p| p.join(&filename))
        .find(|p| p.is_file())
        .unwrap_or_else(|| {
            panic!(
                "Install SVN 1.15 or set VSCTREE_TEST_{}",
                name.to_uppercase()
            )
        })
}

struct Repo {
    root: TempDir,
    client: Svn,
    url: String,
    a: WorkingCopy,
}
fn fixture_command(cwd: &Path, tmp: &Path, tool: &str, args: &[&str]) -> String {
    let output = Command::new(executable(tool))
        .current_dir(cwd)
        .env("HOME", tmp)
        .env("LANG", "en_US.UTF-8")
        .arg(args[0])
        .arg("--config-dir")
        .arg(tmp.join("fixture-cfg"))
        .args(&args[1..])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "fixture {:?}: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
impl Repo {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        fixture_command(dir, dir, "svnadmin", &["create", "repo"]);
        let url = url::Url::from_directory_path(dir.join("repo"))
            .unwrap()
            .to_string();
        let client = Svn::new(executable("svn"), dir.join("app-cfg"));
        assert!(client.version().unwrap().starts_with("1."));
        let a = client.checkout(&url, &dir.join("A"), None).unwrap();
        assert!(a.store_pristine && a.format == 31);
        Self {
            root,
            client,
            url,
            a,
        }
    }
    fn second(&self) -> WorkingCopy {
        self.client
            .checkout(&self.url, &self.root.path().join("B"), None)
            .unwrap()
    }
    fn svn(&self, args: &[&str]) -> String {
        fixture_command(&self.a.root, self.root.path(), "svn", args)
    }
    fn write(&self, path: &str, content: &str) {
        let abs = self.a.root.join(path);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, content).unwrap();
    }
    fn commit(&self, paths: &[&str]) -> u64 {
        let plan = self
            .client
            .plan(&self.a, Action::Commit, &targets(paths))
            .unwrap();
        let result = self
            .client
            .commit(&self.a, &plan, "中文说明 & <message>")
            .unwrap();
        assert_eq!(result.warning, None);
        result.revision
    }
    fn seed(&self, paths: &[&str]) {
        for p in paths {
            self.write(p, "base\n");
        }
        self.svn(&["add", "--force", "."]);
        self.svn(&["commit", "-m", "seed", "."]);
        self.svn(&["update"]);
    }
}
fn targets(items: &[&str]) -> Vec<PathBuf> {
    items.iter().map(PathBuf::from).collect()
}

#[test]
fn selective_commit_and_stale_revert() {
    let r = Repo::new();
    let s = &r.client;
    let a = &r.a;
    r.seed(&["x", "y", "dir/z"]);
    assert_eq!(s.open(&a.root.join("dir")).unwrap().root, a.root);
    r.write("x", "new\n");
    r.write("y", "keep\n");
    r.write("scratch.cs", "class Scratch {}\n");
    let diff = s.diff(a, Path::new("x")).unwrap();
    assert!(diff.unified.contains("-base\n+new"), "{diff:?}");
    assert!(s.plan(a, Action::Commit, &[]).is_err());
    let p = s.plan(a, Action::Commit, &targets(&["x"])).unwrap();
    assert_eq!(p.remaining, 2, "both y and the untracked file stay local");
    assert!(s.commit(a, &p, "  \n").is_err());
    assert_eq!(r.commit(&["x"]), 2);
    assert_eq!(r.svn(&["cat", "-r", "HEAD", "y"]), "base\n");
    assert_eq!(r.svn(&["cat", "-r", "HEAD", "x"]), "new\n");
    let logs = s.log(a, Path::new("."), None, 1).unwrap();
    assert_eq!(logs[0].revision, 2);
    assert!(logs[0].message.contains("中文说明 & <message>"));
    assert_eq!(s.log(a, Path::new("."), Some(1), 1).unwrap()[0].revision, 1);
    assert!(
        s.history_diff(a, 2, &logs[0].paths[0])
            .unwrap()
            .unified
            .contains("+new")
    );
    let plan = s.plan(a, Action::Revert, &targets(&["y"])).unwrap();
    assert_eq!(plan.remaining, 1);
    r.write("y", "different\n");
    assert_eq!(s.revert(a, &plan).unwrap_err().kind, ErrorKind::Stale);
    assert_eq!(fs::read_to_string(a.root.join("y")).unwrap(), "different\n");
    s.revert(a, &s.plan(a, Action::Revert, &targets(&["y"])).unwrap())
        .unwrap();
    assert_eq!(fs::read_to_string(a.root.join("y")).unwrap(), "base\n");
    assert_eq!(
        fs::read(a.root.join("scratch.cs")).unwrap(),
        b"class Scratch {}\n"
    );
}

#[test]
fn add_and_move_special_names() {
    let r = Repo::new();
    let s = &r.client;
    let a = &r.a;
    let dir = "新建";
    #[cfg(windows)]
    let dir = if supports_path(&r, dir) { dir } else { "new" };
    let name = &*format!("{dir}/-x@ & a.txt");
    let other = &*format!("{dir}/not selected");
    r.write(name, "one\n");
    r.write(other, "two\n");
    s.add(a, &targets(&[dir, name, other])).unwrap();
    let plan = s.plan(a, Action::Commit, &targets(&[name])).unwrap();
    assert_eq!(plan.impacts.len(), 2);
    assert!(plan.impacts.iter().any(|i| i.reason == Reason::AddedParent));
    assert_eq!(r.commit(&[name]), 1);
    assert!(
        !r.svn(&["list", "--xml", "-R", &r.url])
            .contains("not selected")
    );
    s.revert(a, &s.plan(a, Action::Revert, &targets(&[other])).unwrap())
        .unwrap();
    assert_eq!(fs::read_to_string(a.root.join(other)).unwrap(), "two\n");
    let dest = "-moved@x.txt";
    s.move_path(a, Path::new(name), Path::new(dest)).unwrap();
    for selected in [name, dest] {
        let plan = s.plan(a, Action::Commit, &targets(&[selected])).unwrap();
        assert_eq!(plan.impacts.len(), 2);
        assert!(plan.impacts.iter().any(|i| i.reason == Reason::MovePair));
    }
    assert_eq!(r.commit(&[dest]), 2);
    let history = s.log(a, Path::new(dest), None, 20).unwrap();
    assert_eq!(history.len(), 2);
    assert!(history[0].paths.iter().any(|p| p.copy_from.is_some()));
}

#[cfg(windows)]
fn supports_path(r: &Repo, path: &str) -> bool {
    let out = Command::new(executable("svn"))
        .current_dir(&r.a.root)
        .args(["status", "--config-dir"])
        .arg(r.root.path().join("fixture-cfg"))
        .args(["--xml", "--", path])
        .output()
        .unwrap();
    if !out.status.success() {
        assert!(String::from_utf8_lossy(&out.stderr).contains("E721113"));
    }
    out.status.success()
}

#[cfg(windows)]
#[test]
fn windows_ambiguous_move_destinations_leave_source_untouched() {
    let r = Repo::new();
    r.seed(&["from"]);
    for dest in ["move @test", "move.@test", "move.", "move "] {
        let err = r
            .client
            .move_path(&r.a, Path::new("from"), Path::new(dest))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
    }
    assert!(r.client.status(&r.a).unwrap().entries.is_empty());
    assert_eq!(fs::read_to_string(r.a.root.join("from")).unwrap(), "base\n");
}

#[cfg(windows)]
#[test]
fn windows_bulk_commit_uses_the_cli_code_page_without_substitution() {
    let r = Repo::new();
    let supports_chinese = supports_path(&r, "测试");
    let names: Vec<_> = (0..150)
        .map(|i| format!("测试 @ {}-{i}", "x".repeat(160)))
        .collect();
    // CP936 interprets the UTF-8 bytes of 测试 as 娴嬭瘯. Both names exist
    // and both have pending edits, so a mis-encoded list could really commit.
    let decoys = names
        .iter()
        .map(|p| p.replace("测试", "娴嬭瘯"))
        .collect::<Vec<_>>();
    for p in names.iter().chain(&decoys) {
        r.write(p, "base\n");
    }
    r.svn(&["add", "--quiet", "--force", "."]);
    r.svn(&["commit", "--quiet", "-m", "seed", "."]);
    for p in names.iter().chain(&decoys) {
        r.write(p, "modified\n");
    }
    let paths = names.iter().map(PathBuf::from).collect::<Vec<_>>();
    let plan = r.client.plan(&r.a, Action::Commit, &paths).unwrap();
    let result = r.client.commit(&r.a, &plan, "中文说明");
    let log = r.client.log(&r.a, Path::new("."), None, 1).unwrap();
    if !supports_chinese {
        assert_eq!(result.unwrap_err().kind, ErrorKind::Unsupported);
        assert_eq!(log[0].revision, 1);
        assert_eq!(
            r.client.status(&r.a).unwrap().entries.len(),
            names.len() * 2
        );
        return;
    }
    assert_eq!(result.unwrap().revision, 2);
    assert_eq!(log[0].revision, 2);
    assert_eq!(log[0].message, "中文说明");
    let mut changed = log[0]
        .paths
        .iter()
        .map(|p| p.path.clone())
        .collect::<Vec<_>>();
    changed.sort();
    let mut expected = names.iter().map(|p| format!("/{p}")).collect::<Vec<_>>();
    expected.sort();
    assert_eq!(changed, expected);
    assert_eq!(r.client.status(&r.a).unwrap().entries.len(), decoys.len());
}

#[test]
fn deleted_directory_is_one_target_and_full_impact() {
    let r = Repo::new();
    let s = &r.client;
    let a = &r.a;
    r.seed(&["tree/a", "tree/sub/b", "other"]);
    let paths = targets(&["tree"]);
    r.write("tree/local", "keep");
    assert!(s.plan(a, Action::Delete, &paths).is_err());
    fs::remove_file(a.root.join("tree/local")).unwrap();
    for revert in [true, false] {
        let delete = s.plan(a, Action::Delete, &paths).unwrap();
        assert_eq!(delete.impacts.len(), 4);
        s.delete(a, &delete).unwrap();
        let plan = s
            .plan(
                a,
                if revert {
                    Action::Revert
                } else {
                    Action::Commit
                },
                &paths,
            )
            .unwrap();
        assert_eq!(plan.targets.len(), 1);
        assert_eq!(plan.impacts.len(), 4);
        if revert {
            s.revert(a, &plan).unwrap();
            assert!(a.root.join("tree/sub/b").is_file());
        } else {
            r.commit(&["tree"]);
            assert!(!r.svn(&["list", "-R", &r.url]).contains("tree"))
        }
    }
}

#[test]
fn conflict_metadata_isolation_and_resolution() {
    let r = Repo::new();
    let s = &r.client;
    let a = &r.a;
    r.seed(&["x"]);
    let b = r.second();
    r.write("x", "from A\n");
    fs::write(b.root.join("x"), "from B\n").unwrap();
    r.commit(&["x"]);
    let p = s.plan(&b, Action::Commit, &targets(&["x"])).unwrap();
    assert_eq!(
        s.commit(&b, &p, "stale").unwrap_err().kind,
        ErrorKind::OutOfDate
    );
    let snap = s.update(&b).unwrap();
    assert_eq!(snap.entries.len(), 1);
    assert!(snap.entries[0].conflicted());
    assert_eq!(snap.conflicts.len(), 1);
    assert!(s.plan(&b, Action::Commit, &targets(&["x"])).is_err());
    assert!(s.add(&b, &targets(&["x.mine"])).is_err());
    let m = s.merge(&b, Path::new("x")).unwrap();
    assert_eq!(m.base, "base\n");
    assert_eq!(m.local, "from B\n");
    assert_eq!(m.incoming, "from A\n");
    assert_eq!(
        s.resolve(&b, &m, Resolution::Working).unwrap_err().kind,
        ErrorKind::Conflict
    );
    fs::write(b.root.join("x"), "external\n").unwrap();
    assert_eq!(
        s.resolve(&b, &m, Resolution::Text("combined\n".into()))
            .unwrap_err()
            .kind,
        ErrorKind::Stale
    );
    let m = s.merge(&b, Path::new("x")).unwrap();
    s.resolve(&b, &m, Resolution::Text("combined\n".into()))
        .unwrap();
    assert!(s.status(&b).unwrap().conflicts.is_empty());
    assert_eq!(fs::read_to_string(b.root.join("x")).unwrap(), "combined\n");
    assert_eq!(s.status(&a.clone()).unwrap().entries.len(), 0);
}

#[test]
fn boundary_and_private_config() {
    let r = Repo::new();
    let s = &r.client;
    let a = &r.a;
    for url in [
        "http://insecure/repo",
        "https://name:secret@example.org/svn",
        "file://server/share",
        "svn://example.com/",
    ] {
        assert!(validate_url(url).is_err());
    }
    for p in ["../repo", "/tmp", ".svn/wc.db", "^/repo"] {
        assert!(s.diff(a, Path::new(p)).is_err());
        assert!(s.add(a, &targets(&[p])).is_err());
    }
    assert!(s.checkout(&r.url, &a.root, None).is_err());
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    assert_eq!(
        s.clone().with_cancel(cancel).status(a).unwrap_err().kind,
        ErrorKind::Cancelled
    );
    assert_eq!(r.root.path().join("app-cfg").read_dir().unwrap().count(), 0);
}

#[test]
fn property_only_changes_are_guarded() {
    let r = Repo::new();
    let s = &r.client;
    let a = &r.a;
    r.seed(&["x"]);
    r.svn(&["propset", "example", "first", "x"]);
    let initial = s.plan(a, Action::Commit, &targets(&["x"])).unwrap();
    assert!(initial.impacts[0].entry.props_modified);
    assert!(
        s.diff(a, Path::new("x"))
            .unwrap()
            .properties
            .contains("first")
    );
    r.svn(&["propset", "example", "second", "x"]);
    assert_eq!(
        s.commit(a, &initial, "changed externally")
            .unwrap_err()
            .kind,
        ErrorKind::Stale
    );
    r.commit(&["x"]);
    let b = r.second();
    r.svn(&["propset", "example", "third", "x"]);
    fixture_command(
        &b.root,
        r.root.path(),
        "svn",
        &["propset", "example", "different", "x"],
    );
    r.commit(&["x"]);
    let snap = s.update(&b).unwrap();
    assert_eq!(snap.entries.len(), 1);
    assert!(snap.conflicts[0].properties);
    let m = s.merge(&b, Path::new("x")).unwrap();
    assert!(m.can_accept_working, "{m:?}");
    assert!(m.working.contains("different"));
    s.resolve(&b, &m, Resolution::Working).unwrap();
    assert!(s.status(&b).unwrap().conflicts.is_empty());
    assert_eq!(
        fixture_command(&b.root, r.root.path(), "svn", &["propget", "example", "x"]).trim(),
        "different"
    );
}
#[test]
fn binary_conflict_uses_whole_file() {
    let r = Repo::new();
    let s = &r.client;
    let a = &r.a;
    r.write("binary", "base\0bin");
    s.add(a, &targets(&["binary"])).unwrap();
    r.svn(&[
        "propset",
        "svn:mime-type",
        "application/octet-stream",
        "binary",
    ]);
    r.commit(&["binary"]);
    let b = r.second();
    r.write("binary", "new\0a");
    fs::write(b.root.join("binary"), "new\0b").unwrap();
    let d = s.diff(a, Path::new("binary")).unwrap();
    assert!(d.binary, "{d:?}");
    r.commit(&["binary"]);
    let snap = s.update(&b).unwrap();
    assert_eq!(snap.entries.len(), 1);
    assert!(snap.conflicts[0].binary);
    let m = s.merge(&b, Path::new("binary")).unwrap();
    s.resolve(&b, &m, Resolution::Incoming).unwrap();
    assert_eq!(fs::read(b.root.join("binary")).unwrap(), b"new\0a");
    assert!(s.status(&b).unwrap().conflicts.is_empty());
}

#[test]
fn history_of_deleted_and_added_files() {
    let r = Repo::new();
    let s = &r.client;
    let a = &r.a;
    r.seed(&["old@file"]);
    let p = s.plan(a, Action::Delete, &targets(&["old@file"])).unwrap();
    s.delete(a, &p).unwrap();
    let rev = r.commit(&["old@file"]);
    let log = s.log(a, Path::new("."), None, 2).unwrap();
    let removed = s.history_diff(a, rev, &log[0].paths[0]).unwrap();
    let added = s.history_diff(a, 1, &log[1].paths[0]).unwrap();
    assert!(removed.unified.contains("-base"), "{removed:?}");
    assert!(added.unified.contains("+base"), "{added:?}");
}
#[test]
fn directory_move_and_complete_revert() {
    let r = Repo::new();
    let s = &r.client;
    let a = &r.a;
    r.seed(&["folder/a", "folder/nested/b"]);
    s.move_path(a, Path::new("folder"), Path::new("moved"))
        .unwrap();
    let plan = s.plan(a, Action::Commit, &targets(&["moved"])).unwrap();
    assert_eq!(plan.targets.len(), 2);
    assert!(
        plan.impacts
            .iter()
            .any(|i| i.entry.path == Path::new("folder/nested/b")),
        "{plan:?}"
    );
    assert_eq!(r.commit(&["moved"]), 2);
    r.write("local/child", "keep");
    s.add(a, &targets(&["local", "local/child"])).unwrap();
    let plan = s.plan(a, Action::Revert, &targets(&["local"])).unwrap();
    assert_eq!(plan.impacts.len(), 2);
    s.revert(a, &plan).unwrap();
    assert_eq!(
        fs::read_to_string(a.root.join("local/child")).unwrap(),
        "keep"
    );
}

#[test]
fn long_selection_is_a_single_commit() {
    let r = Repo::new();
    let s = &r.client;
    let a = &r.a;
    let paths: Vec<_> = (0..150)
        .map(|n| PathBuf::from(format!("-item @ {}-{n}", "x".repeat(160))))
        .collect();
    for p in &paths {
        fs::write(a.root.join(p), "sample\n").unwrap();
    }
    s.add(a, &paths).unwrap();
    let plan = s.plan(a, Action::Commit, &paths).unwrap();
    let result = s.commit(a, &plan, "bulk selection").unwrap();
    assert_eq!(result.revision, 1);
    assert_eq!(result.warning, None);
    assert_eq!(r.svn(&["list", "-R", &r.url]).lines().count(), paths.len());
    assert_eq!(r.root.path().join("app-cfg").read_dir().unwrap().count(), 0);
}

#[test]
fn review_only_unambiguous_tree_conflict() {
    let r = Repo::new();
    let s = &r.client;
    r.seed(&["local-delete", "local-move"]);
    let b = r.second();
    r.write("local-delete", "incoming\n");
    r.svn(&["delete", "local-move"]);
    fixture_command(&b.root, r.root.path(), "svn", &["delete", "local-delete"]);
    fixture_command(
        &b.root,
        r.root.path(),
        "svn",
        &["move", "local-move", "new-name"],
    );
    r.commit(&["local-delete", "local-move"]);
    let snap = s.update(&b).unwrap();
    assert_eq!(snap.conflicts.len(), 2);
    let removed = s.merge(&b, Path::new("local-delete")).unwrap();
    assert!(removed.can_accept_working, "{removed:?}");
    s.resolve(&b, &removed, Resolution::Working).unwrap();
    let moved = s.merge(&b, Path::new("local-move")).unwrap();
    assert!(!moved.can_accept_working);
    assert!(s.resolve(&b, &moved, Resolution::Working).is_err());
    assert_eq!(s.status(&b).unwrap().conflicts.len(), 1);
}

#[test]
#[ignore = "creates and commits 5000 files in an isolated local repository"]
fn five_thousand_changed_files() {
    let r = Repo::new();
    let paths: Vec<_> = (0..5000)
        .map(|i| PathBuf::from(format!("dir-{:03}/file {i:04}.txt", i / 100)))
        .collect();
    let original = "0".repeat(4095) + "\n";
    let changed = "1".repeat(4095) + "\n";
    for p in &paths {
        r.write(p.to_str().unwrap(), &original);
    }
    r.svn(&["add", "--force", "."]);
    r.svn(&["commit", "-m", "seed", "."]);
    for p in &paths {
        r.write(p.to_str().unwrap(), &changed);
    }
    let started = std::time::Instant::now();
    let snap = r.client.status(&r.a).unwrap();
    let scanned = started.elapsed();
    assert_eq!(snap.entries.len(), paths.len());
    let started = std::time::Instant::now();
    let plan = r.client.plan(&r.a, Action::Commit, &paths).unwrap();
    println!(
        "local status {scanned:?}, plan with rescan and signatures {:?}",
        started.elapsed()
    );
    assert_eq!(plan.impacts.len(), 5000);
    let result = r.client.commit(&r.a, &plan, "all changes").unwrap();
    assert_eq!(result.revision, 2);
    assert_eq!(result.warning, None);
    assert!(r.client.status(&r.a).unwrap().entries.is_empty());
}

#[test]
#[ignore = "large local benchmark: creates 100000 versioned nodes, measures 20 warm scans"]
fn large_working_copy_measurements() {
    use std::time::Instant;
    let r = Repo::new();
    let original = "a".repeat(4095) + "\n";
    let changed = "b".repeat(4095) + "\n";
    for dir in 0..1000 {
        let folder = r.a.root.join(format!("group-{dir:04}"));
        fs::create_dir(&folder).unwrap();
        for n in 0..99 {
            fs::write(folder.join(format!("{n:02}.txt")), &original).unwrap();
        }
    }
    eprintln!("created local fixture");
    r.svn(&["add", "--force", "--quiet", "."]);
    r.svn(&["commit", "--quiet", "-m", "initial", "."]);
    eprintln!("committed local fixture");
    let mut changes = Vec::new();
    for dir in 0..1000 {
        for n in 0..5 {
            let path = PathBuf::from(format!("group-{dir:04}/{n:02}.txt"));
            fs::write(r.a.root.join(&path), &changed).unwrap();
            changes.push(path);
        }
    }
    let mut scans = Vec::new();
    let mut cli = Vec::new();
    let mut diffs = Vec::new();
    let mut plans = Vec::new();
    let excluded = changes.pop().unwrap();
    let mut final_plan = None;
    for _ in 0..20 {
        let started = Instant::now();
        let xml = r.svn(&["status", "--xml", "--ignore-externals", "--", "."]);
        cli.push(started.elapsed());
        assert_eq!(xml.matches("<target").count(), 1);
        assert_eq!(xml.matches("<entry").count(), 5000);
        let started = Instant::now();
        let (status, revisions) = r.client.status_with_revisions(&r.a).unwrap();
        scans.push(started.elapsed());
        assert_eq!(status.entries.len(), 5000);
        let revisions = revisions.unwrap();
        assert_eq!((revisions.low, revisions.high), (0, 1));
        let started = Instant::now();
        let d = r.client.diff(&r.a, &changes[diffs.len() * 201]).unwrap();
        diffs.push(started.elapsed());
        assert!(!d.binary && !d.truncated && d.unified.contains(&changed));
        let started = Instant::now();
        let plan = r.client.plan(&r.a, Action::Commit, &changes).unwrap();
        plans.push(started.elapsed());
        assert_eq!(plan.impacts.len(), 4999);
        assert_eq!(plan.remaining, 1);
        final_plan = Some(plan);
    }
    for (name, mut times) in [
        ("svn status", cli),
        ("adapter status with revisions", scans),
        ("adapter diff", diffs),
        ("commit plan", plans),
    ] {
        times.sort();
        eprintln!(
            "{name}: median {:?}, P95 {:?}",
            (times[9] + times[10]) / 2,
            times[18]
        );
    }
    let started = Instant::now();
    let result = r
        .client
        .commit(&r.a, &final_plan.unwrap(), "selected 4999 paths")
        .unwrap();
    eprintln!(
        "commit including recheck and verification {:?}",
        started.elapsed()
    );
    assert_eq!(result.revision, 2);
    assert_eq!(result.warning, None);
    let (pending, revisions) = r.client.status_with_revisions(&r.a).unwrap();
    let revisions = revisions.unwrap();
    assert_eq!((revisions.low, revisions.high), (0, 2));
    assert_eq!(pending.entries.len(), 1);
    assert_eq!(pending.entries[0].path, excluded);
    assert_eq!(
        fs::read_to_string(r.a.root.join(&excluded)).unwrap(),
        changed
    );
    assert_eq!(
        r.svn(&["cat", "-r", "HEAD", excluded.to_str().unwrap()]),
        original
    );
    assert_eq!(
        r.svn(&["cat", "-r", "HEAD", changes[0].to_str().unwrap()]),
        changed
    );
    let log = r.client.log(&r.a, Path::new("."), None, 1).unwrap();
    assert_eq!(log[0].revision, 2);
    assert_eq!(log[0].paths.len(), 4999);
}

#[test]
fn clean_mixed_and_switched_sparse_working_copy_revisions() {
    let r = Repo::new();
    r.seed(&["first/a.cs", "second/a.cs"]);
    let range = || r.client.status_with_revisions(&r.a).unwrap().1.unwrap();
    r.write("first/a.cs", "changed\n");
    assert_eq!(r.commit(&["first/a.cs"]), 2);
    let (clean, versions) = r.client.status_with_revisions(&r.a).unwrap();
    assert!(clean.entries.is_empty());
    assert_eq!(
        versions,
        Some(RevisionRange {
            low: 1,
            high: 2,
            sparse: false,
            switched: false
        })
    );
    r.write("local file.cs", "uncommitted");
    r.svn(&["add", "local file.cs"]);
    assert_eq!(Some(range()), versions);
    r.client.update(&r.a).unwrap();
    assert_eq!(
        range(),
        RevisionRange {
            low: 2,
            high: 2,
            sparse: false,
            switched: false
        }
    );
    r.svn(&["switch", "--ignore-ancestry", "^/second", "first"]);
    r.svn(&["update", "--set-depth", "empty", "second"]);
    assert_eq!(
        range(),
        RevisionRange {
            low: 2,
            high: 2,
            sparse: true,
            switched: true
        }
    );
}

#[cfg(unix)]
#[test]
fn missing_revision_tool_never_searches_working_copy_or_path() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let r = Repo::new();
    r.seed(&["test.cs"]);
    let bin = r.root.path().join("isolated-bin");
    fs::create_dir(&bin).unwrap();
    symlink(executable("svn"), bin.join("svn")).unwrap();
    let client = Svn::new(bin.join("svn"), r.root.path().join("private"));
    r.write("svnversion", "#!/bin/sh\ntouch ran\necho 999\n");
    fs::set_permissions(
        r.a.root.join("svnversion"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let (status, range) = client.status_with_revisions(&r.a).unwrap();
    assert_eq!(range, None);
    assert_eq!(status.entries.len(), 1);
    assert!(!r.a.root.join("ran").exists());
}

#[test]
fn incomplete_sparse_tree_is_read_only() {
    let r = Repo::new();
    r.seed(&["folder/f", "folder/skipped/sub/file"]);
    r.svn(&["update", "--set-depth", "exclude", "folder/skipped"]);
    assert!(
        r.client
            .plan(&r.a, Action::Delete, &targets(&["folder"]))
            .is_err()
    );
    assert!(r.a.root.join("folder/f").is_file());
}

#[test]
fn unversioned_and_special_nodes_are_never_followed() {
    let r = Repo::new();
    let s = &r.client;
    r.write("to-add/sub/file", "content\n");
    let dir = s.tree(&r.a, Path::new("to-add")).unwrap();
    assert_eq!(dir[0].path, Path::new("to-add/sub"));
    assert_eq!(dir[0].status, Status::Unversioned);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(r.root.path().join("repo"), r.a.root.join("linked")).unwrap();
        assert!(s.add(&r.a, &targets(&["linked"])).is_err());
        assert!(s.diff(&r.a, Path::new("linked/format")).is_err());
    }
}

#[test]
fn expanded_preview_loads_context() {
    let r = Repo::new();
    let initial = "context\n".repeat(20) + "base\n";
    r.write("x", &initial);
    r.svn(&["add", "x"]);
    r.svn(&["commit", "-m", "seed"]);
    r.write("x", &initial.replace("base", "changed"));
    let compact = r.client.diff(&r.a, Path::new("x")).unwrap();
    let expanded = r.client.diff_expanded(&r.a, Path::new("x")).unwrap();
    assert_eq!(compact.unified.matches("context\n").count(), 3);
    assert_eq!(expanded.unified.matches("context\n").count(), 20);
}

#[cfg(unix)]
fn test_program(root: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join("fixture-svn");
    fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn cancelled_read_reaps_the_child() {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };
    let dir = tempfile::tempdir().unwrap();
    let exe = test_program(dir.path(), "echo ready > ready\nexec /bin/sleep 30");
    let token = Arc::new(AtomicBool::new(false));
    let client = Svn::new(exe, dir.path().join("config")).with_cancel(token.clone());
    let target = dir.path().to_path_buf();
    let start = Instant::now();
    let execution = thread::spawn(move || client.open(&target));
    while !dir.path().join("ready").exists() && start.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(10));
    }
    token.store(true, Ordering::Release);
    assert_eq!(
        execution.join().unwrap().unwrap_err().kind,
        ErrorKind::Cancelled
    );
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(dir.path().join("config").read_dir().unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn isolated_credentials_on_stdin_and_redacted_error() {
    let dir = tempfile::tempdir().unwrap();
    let exe = test_program(
        dir.path(),
        r#"
case "$*" in
  *--non-interactive*--no-auth-cache*--password-from-stdin*) ;;
  *) exit 7;;
esac
IFS= read -r value
test -n "$value"
case "$*" in *"$value"*) exit 8;; esac
if /usr/bin/env | /usr/bin/grep -qF "$value"; then exit 9; fi
/usr/bin/grep -q '^vsctree = svn.example.invalid$' "$HOME/servers"
/usr/bin/grep -q '^http-auth-types =$' "$HOME/servers"
echo "svn: E170001: authentication failed: $value" >&2
exit 1
"#,
    );
    let client = Svn::new(exe, dir.path().join("config"))
        .with_credentials("example".into(), "sample-pass-42".into());
    let error = client
        .checkout(
            "https://svn.example.invalid/repo",
            &dir.path().join("dest"),
            None,
        )
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Authentication, "{error:?}");
    assert!(!error.message.contains("sample-pass-42"));
    assert!(error.message.contains("[redacted]"));
    assert_eq!(dir.path().join("config").read_dir().unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn commit_replies_distinguish_warning_and_unknown() {
    let r = Repo::new();
    r.seed(&["x"]);
    let exe = executable("svn").canonicalize().unwrap();
    std::os::unix::fs::symlink(exe, r.root.path().join("real-svn")).unwrap();
    let wrapper = test_program(
        r.root.path(),
        r#"
real="${0%/*}/real-svn"
if test "$1" != commit; then exec "$real" "$@"; fi
if test -f ../suppress-reply; then
    "$real" "$@" >/dev/null
    echo 'svn: E170013: connection closed after sending request' >&2
    exit 1
fi
"$real" "$@"
echo 'Warning: post-commit hook failed' >&2
exit 1
"#,
    );
    let client = Svn::new(wrapper, r.root.path().join("app-cfg"));
    r.write("x", "v2\n");
    let plan = client.plan(&r.a, Action::Commit, &targets(&["x"])).unwrap();
    let result = client.commit(&r.a, &plan, "r2").unwrap();
    assert_eq!(result.revision, 2);
    assert!(result.warning.is_some());
    fs::write(r.root.path().join("suppress-reply"), "").unwrap();
    r.write("x", "v3\n");
    let plan = client.plan(&r.a, Action::Commit, &targets(&["x"])).unwrap();
    assert_eq!(
        client.commit(&r.a, &plan, "r3").unwrap_err().kind,
        ErrorKind::UnknownOutcome
    );
    assert_eq!(r.svn(&["cat", "-r", "HEAD", "x"]), "v3\n");
    assert_eq!(
        r.client.log(&r.a, Path::new("."), None, 1).unwrap()[0].revision,
        3
    );
    assert_eq!(r.root.path().join("app-cfg").read_dir().unwrap().count(), 0);
}

#[test]
fn on_demand_working_copy_reports_network_need_and_preserves_offline_changes() {
    let r = Repo::new();
    r.seed(&["tracked"]);
    fixture_command(
        r.root.path(),
        r.root.path(),
        "svn",
        &[
            "checkout",
            "--compatible-version",
            "1.15",
            "--store-pristine",
            "no",
            &r.url,
            "demand",
        ],
    );
    let wc = r.client.open(&r.root.path().join("demand")).unwrap();
    assert_eq!(wc.format, 32);
    assert!(!wc.store_pristine);
    let path = wc.root.join("tracked");
    fs::write(&path, "modified offline\n").unwrap();
    let plan = r
        .client
        .plan(&wc, Action::Revert, &targets(&["tracked"]))
        .unwrap();
    fs::rename(
        r.root.path().join("repo"),
        r.root.path().join("unavailable"),
    )
    .unwrap();
    assert!(r.client.revert(&wc, &plan).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "modified offline\n");
    fs::rename(
        r.root.path().join("unavailable"),
        r.root.path().join("repo"),
    )
    .unwrap();
    r.client.revert(&wc, &plan).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "base\n");
}

#[test]
fn checkout_with_peg_characters_respects_the_requested_revision() {
    let r = Repo::new();
    r.seed(&["dir@work/x"]);
    r.write("dir@work/x", "new\n");
    r.commit(&["dir@work/x"]);
    let dest = r.root.path().join("checkout @test");
    let wc = r
        .client
        .checkout(&format!("{}dir@work", r.url), &dest, Some(1))
        .unwrap();
    assert_eq!(wc.revision, 1);
    assert_eq!(fs::read_to_string(wc.root.join("x")).unwrap(), "base\n");
    assert_eq!(
        wc.root.canonicalize().unwrap(),
        dest.canonicalize().unwrap()
    );
}

#[test]
fn pending_file_move_revert_keeps_original() {
    let r = Repo::new();
    r.seed(&["old", "other"]);
    let s = &r.client;
    s.move_path(&r.a, Path::new("old"), Path::new("renamed"))
        .unwrap();
    let plan = s.plan(&r.a, Action::Revert, &targets(&["old"])).unwrap();
    assert_eq!(plan.impacts.len(), 2);
    s.revert(&r.a, &plan).unwrap();
    assert_eq!(fs::read_to_string(r.a.root.join("old")).unwrap(), "base\n");
    assert_eq!(
        fs::read_to_string(r.a.root.join("other")).unwrap(),
        "base\n"
    );
    assert!(
        s.status(&r.a)
            .unwrap()
            .entries
            .iter()
            .all(|e| e.status == Status::Unversioned)
    );
}

#[test]
fn stale_markers_and_preview_limit() {
    let r = Repo::new();
    r.seed(&["x"]);
    r.write("x", "useful text\nend>>>>>>> .r2\n");
    let p = r.client.plan(&r.a, Action::Commit, &targets(&["x"]));
    assert_eq!(p.unwrap_err().kind, ErrorKind::Conflict);
    r.write("x", &"line\n".repeat(20_001));
    let d = r.client.diff(&r.a, Path::new("x")).unwrap();
    assert!(d.truncated);
    r.write("x", &"a".repeat(2 * 1024 * 1024 + 1));
    let d = r.client.diff(&r.a, Path::new("x")).unwrap();
    assert!(d.truncated);
}

#[test]
fn missing_nested_and_external_paths_are_excluded_and_lock_is_retained() {
    let r = Repo::new();
    r.seed(&["source/file", "missing", "locked"]);
    r.svn(&["propset", "svn:externals", "^/source external", "."]);
    r.svn(&["commit", "-m", "declare external", "."]);
    r.svn(&["update"]);
    assert!(r.a.root.join("external/file").is_file());
    r.svn(&["checkout", &format!("{}source", r.url), "nested"]);
    r.write("external/file", "outside A\n");
    r.write("nested/file", "outside B\n");
    fs::remove_file(r.a.root.join("missing")).unwrap();
    r.svn(&["lock", "-m", "test lock", "locked"]);
    r.write("locked", "only this\n");
    let state = r.client.status(&r.a).unwrap();
    for name in ["external", "nested", "missing"] {
        let e = state
            .entries
            .iter()
            .find(|e| e.path == Path::new(name))
            .unwrap();
        assert!(!e.committable());
    }
    for name in ["external/file", "nested/file", "missing"] {
        assert!(
            r.client
                .plan(&r.a, Action::Commit, &targets(&[name]))
                .is_err()
        );
    }
    let plan = r
        .client
        .plan(&r.a, Action::Commit, &targets(&["locked"]))
        .unwrap();
    assert!(plan.impacts[0].entry.locked);
    assert_eq!(
        r.client.commit(&r.a, &plan, "keep lock").unwrap().revision,
        3
    );
    assert!(r.svn(&["info", "--xml", "locked"]).contains("<lock>"));
    assert_eq!(r.svn(&["cat", "-r", "HEAD", "source/file"]), "base\n");
    assert_eq!(r.svn(&["cat", "-r", "HEAD", "missing"]), "base\n");
}

#[test]
fn mixed_revisions_and_case_collisions_keep_source_and_destination_intact() {
    let r = Repo::new();
    r.seed(&["folder/item", "target"]);
    r.write("folder/item", "new revision\n");
    r.commit(&["folder/item"]);
    assert!(
        r.client
            .move_path(&r.a, Path::new("folder"), Path::new("other"))
            .is_err()
    );
    assert!(
        r.client
            .plan(&r.a, Action::Delete, &targets(&["folder"]))
            .is_err()
    );
    for name in ["target", "TARGET"] {
        assert!(
            r.client
                .move_path(&r.a, Path::new("folder/item"), Path::new(name))
                .is_err()
        );
    }
    assert_eq!(fs::read(r.a.root.join("target")).unwrap(), b"base\n");
    assert_eq!(
        fs::read(r.a.root.join("folder/item")).unwrap(),
        b"new revision\n"
    );
    assert!(r.client.status(&r.a).unwrap().entries.is_empty());
}

#[test]
fn csharp_text_with_binary_mime_has_a_readable_diff() {
    let r = Repo::new();
    let path = Path::new("Player.cs");
    r.write("Player.cs", "class Player { int speed = 1; }\n");
    r.svn(&["add", "Player.cs"]);
    r.svn(&[
        "propset",
        "svn:mime-type",
        "application/octet-stream",
        "Player.cs",
    ]);
    r.commit(&["Player.cs"]);
    r.write("Player.cs", "class Player { int speed = 2; }\n");
    let diff = r.client.diff(&r.a, path).unwrap();
    assert!(!diff.binary, "C# text shown as binary");
    assert!(diff.unified.contains("-class Player { int speed = 1; }"));
    assert!(diff.unified.contains("+class Player { int speed = 2; }"));
    assert_eq!(
        r.svn(&["propget", "svn:mime-type", "Player.cs"]).trim(),
        "application/octet-stream"
    );
    let before = fs::read(r.a.root.join(path)).unwrap();
    r.svn(&["propset", "custom:note", "review", "Player.cs"]);
    let diff = r.client.diff(&r.a, path).unwrap();
    assert!(!diff.binary && diff.unified.contains("+class Player"));
    assert!(diff.properties.contains("custom:note"));
    assert_eq!(fs::read(r.a.root.join(path)).unwrap(), before);
}

fn utf16_source(text: &str, big_endian: bool) -> Vec<u8> {
    "\u{feff}"
        .encode_utf16()
        .chain(text.encode_utf16())
        .flat_map(|u| {
            if big_endian {
                u.to_be_bytes()
            } else {
                u.to_le_bytes()
            }
        })
        .collect()
}

#[test]
fn csharp_encodings_across_unversioned_added_modified_and_deleted() {
    let r = Repo::new();
    let name = "Player@1.CS";
    let path = Path::new(name);
    let file = r.a.root.join(name);
    let base = "// 中文上下文\r\n".repeat(10) + "class Player { int speed = 1; }\r\n";
    fs::write(&file, utf16_source(&base, false)).unwrap();
    let untracked = r.client.diff(&r.a, path).unwrap();
    assert!(!untracked.binary && untracked.unified.contains("+// 中文上下文"));
    r.svn(&["add", "Player@1.CS@"]);
    let added = r.client.diff(&r.a, path).unwrap();
    assert!(
        !added.binary && added.unified.contains("+class Player"),
        "{added:?}"
    );
    r.svn(&["commit", "-m", "add UTF-16"]);
    let changed = utf16_source(&base.replace("= 1", "= 2"), true);
    fs::write(&file, &changed).unwrap();
    let compact = r.client.diff(&r.a, path).unwrap();
    assert_eq!(
        compact.unified.matches("中文上下文").count(),
        3,
        "{compact:?}"
    );
    assert!(compact.unified.contains("-class Player { int speed = 1; }"));
    let expanded = r.client.diff_expanded(&r.a, path).unwrap();
    assert_eq!(expanded.unified.matches("中文上下文").count(), 10);
    assert!(
        expanded
            .unified
            .contains("+class Player { int speed = 2; }")
    );
    assert_eq!(fs::read(&file).unwrap(), changed);
    r.svn(&["commit", "-m", "edit UTF-16"]);
    r.svn(&["delete", "Player@1.CS@"]);
    let removed = r.client.diff(&r.a, path).unwrap();
    assert!(!removed.binary && removed.unified.contains("-class Player"));
    r.svn(&["commit", "-m", "delete"]);
    let history = r.client.log(&r.a, Path::new("."), None, 3).unwrap();
    for (rev, expected) in [
        (1, "+class Player { int speed = 1; }"),
        (2, "+class Player { int speed = 2; }"),
        (3, "-class Player { int speed = 2; }"),
    ] {
        let d = r
            .client
            .history_diff(&r.a, rev, &history[3 - rev as usize].paths[0])
            .unwrap();
        assert!(!d.binary && d.unified.contains(expected), "r{rev}: {d:?}");
    }
}

#[test]
fn csharp_gbk_comments_and_copy_history_use_the_right_sources() {
    let r = Repo::new();
    let path = Path::new("Copy.cs");
    fs::write(
        r.a.root.join("Source.cs"),
        b"// \xd6\xd0\xce\xc4\nclass Old {}\n",
    )
    .unwrap();
    r.svn(&["add", "Source.cs"]);
    r.svn(&["commit", "-m", "seed"]);
    r.svn(&["copy", "Source.cs", "Copy.cs"]);
    let changed = b"// \xd6\xd0\xce\xc4\nclass New {}\n";
    fs::write(r.a.root.join(path), changed).unwrap();
    let diff = r.client.diff(&r.a, path).unwrap();
    assert!(
        diff.unified
            .contains(" // 中文\n-class Old {}\n+class New {}"),
        "{diff:?}"
    );
    assert_eq!(fs::read(r.a.root.join(path)).unwrap(), changed);
    r.svn(&["commit", "-m", "copy and edit"]);
    r.write("Copy.cs", "class LocalOnly {}\n");
    let log = r.client.log(&r.a, Path::new("."), None, 1).unwrap();
    let d = r.client.history_diff(&r.a, 2, &log[0].paths[0]).unwrap();
    assert!(
        d.unified.contains(" // 中文\n-class Old {}\n+class New {}"),
        "{d:?}"
    );
    assert!(!d.unified.contains("LocalOnly"));
}

#[test]
fn csharp_binary_property_does_not_hide_text_and_binary_data_stays_binary() {
    let r = Repo::new();
    r.seed(&["Code.cs", "Image.cs", "data.bin"]);
    r.write("Code.cs", "class Changed {}\n");
    fs::write(r.a.root.join("value"), b"\0\xff").unwrap();
    r.svn(&["propset", "custom:data", "-F", "value", "Code.cs"]);
    let d = r.client.diff(&r.a, Path::new("Code.cs")).unwrap();
    assert!(
        !d.binary && d.unified.contains("+class Changed {}"),
        "{d:?}"
    );
    assert!(d.properties.contains("custom:data") && !d.properties.contains('\0'));
    for name in ["Image.cs", "data.bin"] {
        r.svn(&["propset", "svn:mime-type", "application/octet-stream", name]);
        r.write(
            name,
            if name == "Image.cs" {
                "a\0b\0\0\u{1}binary"
            } else {
                "class Example {}"
            },
        );
        assert!(
            r.client.diff(&r.a, Path::new(name)).unwrap().binary,
            "{name}"
        );
    }
    r.write("Image.cs", &"class C {}\n".repeat(20_001));
    assert!(
        r.client
            .diff(&r.a, Path::new("Image.cs"))
            .unwrap()
            .truncated
    );
    r.write("Image.cs", &"x".repeat(2 * 1024 * 1024 + 1));
    assert!(
        r.client
            .diff(&r.a, Path::new("Image.cs"))
            .unwrap()
            .truncated
    );
}

#[test]
fn lab_untracked_nested_tree_previews_without_adding_or_crossing_boundaries() {
    let r = Repo::new();
    let directory = Path::new("work/sub");
    let file = directory.join("Player@1.cs");
    r.write("work/sub/Player@1.cs", "class Player {}\n");
    r.svn(&["checkout", &r.url, "work/sub/nested"]);
    let children = r.client.tree(&r.a, directory).unwrap();
    assert!(
        children
            .iter()
            .any(|e| e.path == file && e.status == Status::Unversioned)
    );
    let nested = directory.join("nested");
    assert!(children.iter().any(|e| e.path == nested && e.boundary));
    assert!(r.client.tree(&r.a, &nested).is_err());
    assert!(
        r.client
            .diff(&r.a, &file)
            .unwrap()
            .unified
            .contains("+class Player {}")
    );
    assert!(r.client.add(&r.a, std::slice::from_ref(&file)).is_err());
    assert_eq!(r.client.status(&r.a).unwrap().entries.len(), 1);
    assert_eq!(
        r.client.log(&r.a, Path::new("."), None, 10).unwrap().len(),
        0
    );
}

#[test]
fn lab_pending_rename_history_traces_original_and_new_add_has_no_history() {
    let r = Repo::new();
    r.seed(&["src/Old@name.cs", "dest/other"]);
    let dest = Path::new("dest/New.cs");
    r.client
        .move_path(&r.a, Path::new("src/Old@name.cs"), dest)
        .unwrap();
    let log = r.client.log(&r.a, dest, None, 20).unwrap();
    assert_eq!(log.len(), 1);
    assert!(log[0].paths.iter().any(|p| p.path == "/src/Old@name.cs"));
    let rows = r.client.tree(&r.a, Path::new("dest")).unwrap();
    assert_eq!(
        rows.iter()
            .find(|e| e.path == dest)
            .unwrap()
            .moved_from
            .as_deref(),
        Some(Path::new("src/Old@name.cs"))
    );
    r.write("fresh.cs", "new");
    r.client.add(&r.a, &targets(&["fresh.cs"])).unwrap();
    assert!(
        r.client
            .log(&r.a, Path::new("fresh.cs"), None, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn lab_utf16_conflict_markers_cannot_enter_a_commit() {
    let r = Repo::new();
    r.seed(&["Player.cs"]);
    let file = r.a.root.join("Player.cs");
    for big_endian in [false, true] {
        for text in [
            "<<<<<<< .mine\nclass New {}\n=======\nclass Old {}\n>>>>>>> .r1\n".to_string(),
            format!("{} \r\n<<<<<<< .mine\r\n", "a".repeat(32_760)),
        ] {
            let bytes = utf16_source(&text, big_endian);
            fs::write(&file, &bytes).unwrap();
            let plan = r
                .client
                .plan(&r.a, Action::Commit, &targets(&["Player.cs"]));
            assert_eq!(plan.unwrap_err().kind, ErrorKind::Conflict);
            assert_eq!(fs::read(&file).unwrap(), bytes);
        }
        fs::write(
            &file,
            utf16_source("class Example { string s = \"<<<<<<<\"; }\r\n", big_endian),
        )
        .unwrap();
        r.client
            .plan(&r.a, Action::Commit, &targets(&["Player.cs"]))
            .unwrap();
    }
}

#[test]
fn lab_tree_hides_combined_conflict_helpers_and_never_auto_resolves() {
    combined_conflict(false);
}

#[test]
fn lab_numbered_property_reject_preserves_an_existing_file() {
    combined_conflict(true);
}

fn combined_conflict(collision: bool) {
    let r = Repo::new();
    r.seed(&["src/logic"]);
    let b = r.second();
    r.write("src/logic", "incoming\n");
    r.svn(&["propset", "team", "incoming", "src/logic"]);
    fs::write(b.root.join("src/logic"), b"local\n").unwrap();
    fixture_command(
        &b.root,
        r.root.path(),
        "svn",
        &["propset", "team", "local", "src/logic"],
    );
    r.commit(&["src/logic"]);
    let user_file = b.root.join("src/logic.prej");
    if collision {
        fs::write(&user_file, b"keep my work").unwrap();
    }
    let snap = r.client.update(&b).unwrap();
    assert_eq!(snap.conflicts.len(), 1);
    let expected = if collision { 2 } else { 1 };
    assert_eq!(snap.entries.len(), expected, "{snap:?}");
    if collision {
        assert!(
            snap.entries
                .iter()
                .any(|e| e.path == Path::new("src/logic.prej") && e.boundary)
        );
        assert_eq!(fs::read(&user_file).unwrap(), b"keep my work");
        let reject = PathBuf::from("src/logic.2.prej");
        assert!(b.root.join(&reject).is_file());
        assert!(r.client.add(&b, &[reject]).is_err());
    }
    let state = r.client.merge(&b, Path::new("src/logic")).unwrap();
    assert!(state.conflict.text && state.conflict.properties && !state.can_accept_working);
    assert_eq!(
        state.conflict.details.lines().count(),
        2,
        "{}",
        state.conflict.details
    );
    let before = fs::read(b.root.join("src/logic")).unwrap();
    for res in [Resolution::Working, Resolution::Text("discard".to_string())] {
        assert!(r.client.resolve(&b, &state, res).is_err());
    }
    assert_eq!(fs::read(b.root.join("src/logic")).unwrap(), before);
    assert_eq!(r.client.tree(&b, Path::new("src")).unwrap().len(), expected);
    assert_eq!(r.client.status(&b).unwrap().conflicts.len(), 1);
}

#[test]
fn lab_no_changes_and_unrelated_selection_survive_empty_root_history() {
    let r = Repo::new();
    let log = r.client.log(&r.a, Path::new("."), None, 1).unwrap();
    assert!(log.is_empty(), "{log:?}");
    assert!(r.client.status(&r.a).unwrap().entries.is_empty());
    r.write("local", "kept");
    assert!(r.client.checkout(&r.url, &r.a.root, None).is_err());
    assert_eq!(fs::read(r.a.root.join("local")).unwrap(), b"kept");
}

#[test]
fn lab_root_administrative_lock_blocks_review_even_for_top_level_files() {
    let r = Repo::new();
    r.seed(&["top"]);
    r.write("top", "local\n");
    r.svn(&["lock", "-m", "retained lock", "top"]);
    assert!(
        r.client
            .plan(&r.a, Action::Commit, &targets(&["top"]))
            .is_ok()
    );
    r.svn(&["unlock", "top"]);
    if let Some(exe) = std::env::var_os("VSCTREE_TEST_WC_LOCK") {
        assert!(
            Command::new(exe)
                .args(["-r", "."])
                .current_dir(&r.a.root)
                .env("HOME", r.root.path())
                .status()
                .unwrap()
                .success()
        );
    } else {
        // Live administrative locks are also covered on Unix by the
        // controller's external commit test without the SVN test utility.
        return;
    }
    let state = r.client.status(&r.a).unwrap();
    assert!(state.wc_locked);
    assert_eq!(
        state.entries.len(),
        1,
        "lock metadata counted as a local edit"
    );
    assert!(
        !state
            .entries
            .iter()
            .find(|e| e.path == Path::new("top"))
            .unwrap()
            .committable()
    );
    for action in [Action::Commit, Action::Revert] {
        assert_eq!(
            r.client
                .plan(&r.a, action, &targets(&["top"]))
                .unwrap_err()
                .kind,
            ErrorKind::Locked
        );
    }
    assert!(r.svn(&["status", "--xml"]).contains("wc-locked=\"true\""));
    assert_eq!(fs::read(r.a.root.join("top")).unwrap(), b"local\n");
    r.svn(&["cleanup"]);
    assert!(
        r.client
            .plan(&r.a, Action::Commit, &targets(&["top"]))
            .is_ok()
    );
}

#[test]
fn empty_file_history_and_binary_revision_sizes() {
    let r = Repo::new();
    r.write("empty.cs", "");
    r.write("data.bin", "a\0b");
    r.svn(&["add", "empty.cs", "data.bin"]);
    r.svn(&["commit", "-m", "add"]);
    r.svn(&["delete", "empty.cs"]);
    r.write("data.bin", "a\0bc");
    r.svn(&["commit", "-m", "remove"]);
    let log = r.client.log(&r.a, Path::new("."), None, 10).unwrap();
    assert_eq!(log.len(), 2);
    for change in log {
        for path in &change.paths {
            let d = r.client.history_diff(&r.a, change.revision, path).unwrap();
            if path.path == "/empty.cs" {
                let expected = if change.revision == 1 {
                    Status::Added
                } else {
                    Status::Deleted
                };
                assert_eq!(d.empty_file, Some(expected), "{d:?}");
            } else {
                assert!(d.binary);
                let sizes = if change.revision == 1 {
                    (None, Some(3))
                } else {
                    (Some(3), Some(4))
                };
                assert_eq!((d.old_size, d.new_size), sizes);
            }
        }
    }
}
