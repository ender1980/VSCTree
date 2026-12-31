//! All writes including pushes are confined to a new private local repository.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use vsctree_svn::{
    Action, ErrorKind, Resolution, Status, WorkingCopy,
    git::{self, Comparison, Git, Operation, Stage},
};
struct Lab {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    git: Git,
}
fn cmd(root: &Path, args: &[&str]) -> String {
    let exe = if cfg!(target_os = "macos") {
        "/usr/bin/git"
    } else {
        "git"
    };
    let out = Command::new(exe)
        .current_dir(root)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().into()
}
fn identity(root: &Path) {
    cmd(root, &["config", "user.name", "VSCTree QA"]);
    cmd(root, &["config", "user.email", "qa@example.invalid"]);
    cmd(root, &["config", "commit.gpgsign", "false"]);
    cmd(root, &["config", "core.autocrlf", "false"]);
}
impl Lab {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = vsctree_svn::canonical_path(temp.path())
            .unwrap()
            .join("工作 副本");
        let git = Git::detect(Default::default()).unwrap();
        git.create(None, &root).unwrap();
        identity(&root);
        Self {
            _tmp: temp,
            root,
            git,
        }
    }
    fn wc(&self) -> WorkingCopy {
        self.git.scan(&self.root).unwrap().0
    }
    fn run(&self, args: &[&str]) -> String {
        cmd(&self.root, args)
    }
    fn put(&self, p: &str, content: impl AsRef<[u8]>) {
        fs::write(self.root.join(p), content).unwrap()
    }
    fn seed(&self) {
        self.put("a.cs", "class Old {}\n");
        self.put("b", "other\n");
        self.run(&["add", "."]);
        self.run(&["commit", "-qm", "seed"]);
    }
    fn commit(&self, path: &str) -> String {
        let wc = self.wc();
        let plan = self.git.plan(&wc, Action::Commit, &[path.into()]).unwrap();
        self.git.apply(&wc, &plan, "只提交选中项").unwrap().unwrap()
    }
}
#[test]
fn initial_commit_literal_paths_and_history() {
    let l = Lab::new();
    let wc = l.wc();
    assert!(wc.git.as_ref().unwrap().head.is_none());
    assert!(
        l.git
            .history(&wc, Path::new("."), 0, 10)
            .unwrap()
            .is_empty()
    );
    for p in ["-新 [1].cs", "-新 1.cs"] {
        l.put(p, "class 新 {}\n");
        l.git.operate(&wc, &Operation::Stage(p.into())).unwrap();
    }
    let id = l.commit("-新 [1].cs");
    assert_eq!(
        l.run(&["ls-tree", "--name-only", "-z", "HEAD"]),
        "-新 [1].cs\0"
    );
    assert_eq!(
        l.run(&["diff", "--cached", "--name-only", "-z"]),
        "-新 1.cs\0"
    );
    let wc = l.wc();
    let h = l.git.history(&wc, Path::new("."), 0, 10).unwrap();
    assert_eq!(h[0].id, id);
    assert!(
        l.git
            .historical(&wc, &id, &h[0].paths[0])
            .unwrap()
            .1
            .unified
            .contains("+class 新")
    );
    l.git
        .operate(&wc, &Operation::Unstage("-新 1.cs".into()))
        .unwrap();
    assert!(l.root.join("-新 1.cs").is_file());
}
#[test]
fn partially_staged_changes_cannot_be_silently_committed() {
    let l = Lab::new();
    l.seed();
    l.put("a.cs", "index\n");
    l.run(&["add", "a.cs"]);
    l.put("a.cs", "working\n");
    l.put("b", "selected\n");
    let wc = l.wc();
    assert_eq!(
        l.git.scan(&l.root).unwrap().1.entries[0].stage,
        Some(Stage::Partial)
    );
    assert!(l.git.plan(&wc, Action::Commit, &["a.cs".into()]).is_err());
    for (mode, removed, added) in [
        (Comparison::Staged, "-class Old", "+index"),
        (Comparison::Unstaged, "-index", "+working"),
        (Comparison::Working, "-class Old", "+working"),
    ] {
        let diff = l.git.diff(&wc, Path::new("a.cs"), mode, false).unwrap();
        assert!(diff.unified.contains(removed) && diff.unified.contains(added));
    }
    l.commit("b");
    assert_eq!(l.run(&["show", ":a.cs"]), "index");
    assert_eq!(l.run(&["show", "HEAD:a.cs"]), "class Old {}");
    assert_eq!(
        fs::read_to_string(l.root.join("a.cs")).unwrap(),
        "working\n"
    );
}
#[test]
fn rename_history_revert_delete_and_stale_guard() {
    let l = Lab::new();
    l.seed();
    let wc = l.wc();
    l.git
        .move_path(&wc, Path::new("a.cs"), Path::new("A 改名.cs"))
        .unwrap();
    let plan = l
        .git
        .plan(&wc, Action::Commit, &["A 改名.cs".into()])
        .unwrap();
    assert_eq!(plan.targets.len(), 2);
    let id = l.git.apply(&wc, &plan, "move").unwrap().unwrap();
    let wc = l.wc();
    let h = l.git.history(&wc, Path::new("A 改名.cs"), 0, 10).unwrap();
    assert_eq!(h.len(), 2);
    assert_eq!(h[0].id, id);
    assert_eq!(h[0].paths[0].copy_from.as_deref(), Some("a.cs"));
    l.put("b", "v2");
    let plan = l.git.plan(&wc, Action::Revert, &["b".into()]).unwrap();
    l.put("b", "v3");
    assert_eq!(
        l.git.apply(&wc, &plan, "").unwrap_err().kind,
        ErrorKind::Stale
    );
    assert_eq!(fs::read(l.root.join("b")).unwrap(), b"v3");
    for action in [Action::Revert, Action::Delete, Action::Revert] {
        let plan = l.git.plan(&wc, action, &["b".into()]).unwrap();
        l.git.apply(&wc, &plan, "").unwrap();
    }
    assert_eq!(fs::read(l.root.join("b")).unwrap(), b"other\n");
    assert!(l.run(&["status", "--porcelain"]).is_empty());
}
#[test]
fn clone_push_fetch_pull_and_branch_safety() {
    let l = Lab::new();
    l.seed();
    let dir = l.root.parent().unwrap();
    let remote = dir.join("origin.git");
    cmd(
        dir,
        &[
            "init",
            "-q",
            "--bare",
            "--initial-branch=main",
            "origin.git",
        ],
    );
    l.run(&["remote", "add", "origin", remote.to_str().unwrap()]);
    l.git.operate(&l.wc(), &Operation::Push).unwrap();
    let dst = dir.join("B");
    l.git.create(Some(remote.to_str().unwrap()), &dst).unwrap();
    let b = l.git.scan(&dst).unwrap().0;
    assert_eq!(
        b.git.as_ref().unwrap().upstream.as_deref(),
        Some("origin/main")
    );
    assert!(l.git.create(Some(remote.to_str().unwrap()), &dst).is_err());
    l.put("b", "next\n");
    l.commit("b");
    l.git.operate(&l.wc(), &Operation::Push).unwrap();
    l.git.operate(&b, &Operation::Fetch).unwrap();
    let b = l.git.scan(&dst).unwrap().0;
    assert_eq!(b.git.as_ref().unwrap().behind, 1);
    l.git.operate(&b, &Operation::Pull).unwrap();
    assert_eq!(
        cmd(&dst, &["rev-parse", "HEAD"]),
        l.run(&["rev-parse", "HEAD"])
    );
    l.git
        .operate(&l.wc(), &Operation::CreateBranch("dev".into()))
        .unwrap();
    l.put("b", "keep");
    assert!(
        l.git
            .operate(&l.wc(), &Operation::Switch("main".into()))
            .is_err()
    );
    l.commit("b");
    l.git
        .operate(&l.wc(), &Operation::Switch("main".into()))
        .unwrap();
    assert_eq!(l.run(&["branch", "--show-current"]), "main");
    assert!(
        l.git
            .create(Some("https://u:pw@example.invalid/repo"), &dir.join("C"))
            .is_err()
    );
}
#[test]
fn conflict_review_then_merge_commit() {
    let l = Lab::new();
    l.seed();
    l.run(&["switch", "-qc", "feature"]);
    l.put("a.cs", "theirs\n");
    l.commit("a.cs");
    l.run(&["switch", "-q", "main"]);
    l.put("a.cs", "ours\n");
    l.commit("a.cs");
    assert!(
        !Command::new("git")
            .current_dir(&l.root)
            .args(["merge", "--no-edit", "feature"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let wc = l.wc();
    assert!(wc.git.as_ref().unwrap().merging);
    let merge = l.git.merge(&wc, Path::new("a.cs")).unwrap();
    assert_eq!(merge.local, "ours\n");
    assert_eq!(merge.incoming, "theirs\n");
    assert!(
        l.git
            .resolve(&wc, &merge, &Resolution::Text("<<<<<<< local\n".into()))
            .is_err()
    );
    l.git
        .resolve(&wc, &merge, &Resolution::Text("resolved\n".into()))
        .unwrap();
    assert_eq!(l.run(&["show", ":a.cs"]), "resolved");
    assert_eq!(l.run(&["show", "HEAD:a.cs"]), "ours");
    l.commit("a.cs");
    assert_eq!(l.run(&["show", "HEAD:a.cs"]), "resolved");
    assert_eq!(
        l.run(&["rev-list", "--parents", "-1", "HEAD"])
            .split_whitespace()
            .count(),
        3
    );
}
#[test]
fn utf16_untracked_binary_boundaries_and_worktrees() {
    let l = Lab::new();
    l.seed();
    let encode = |s: &str| {
        s.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    };
    l.put("a.cs", encode("\u{feff}// 中文\r\nclass 更新 {}\r\n"));
    l.put("blob.cs", [0, 1, 2, 3, 4]);
    l.put(".gitignore", "hidden\n");
    l.put("hidden", "ignore");
    fs::create_dir(l.root.join("src")).unwrap();
    l.put("src/b.txt", "new\n");
    l.run(&["init", "-q", "nested"]);
    l.put("nested/a", "untouched");
    assert_eq!(
        git::discover_root(&l.root.join("src")).unwrap().unwrap(),
        l.root
    );
    let wc = l.wc();
    let tree = l.git.tree(&wc).unwrap();
    let rows = tree.children(&wc, Path::new(".")).unwrap();
    assert!(
        !rows
            .iter()
            .any(|r| r.path == Path::new(".git") || r.path == Path::new("hidden"))
    );
    assert!(
        rows.iter()
            .any(|r| r.path == Path::new("nested") && r.boundary)
    );
    assert_eq!(
        tree.children(&wc, Path::new("src")).unwrap()[0].status,
        Status::Unversioned
    );
    assert!(
        l.git
            .diff(&wc, Path::new("a.cs"), Comparison::Working, false)
            .unwrap()
            .unified
            .contains("中文")
    );
    assert!(
        l.git
            .diff(&wc, Path::new("blob.cs"), Comparison::Working, false)
            .unwrap()
            .binary
    );
    for path in [".git/config", "nested/a", "../name", "."] {
        assert!(l.git.operate(&wc, &Operation::Stage(path.into())).is_err());
    }
    l.run(&["worktree", "add", "-qb", "linked", "../linked"]);
    let linked = l.root.parent().unwrap().join("linked");
    assert_eq!(git::discover_root(&linked).unwrap().unwrap(), linked);
    assert_eq!(
        l.git
            .scan(&linked)
            .unwrap()
            .0
            .git
            .unwrap()
            .branch
            .as_deref(),
        Some("linked")
    );
}

#[test]
fn changed_origin_multiple_urls_and_credentials_block_push() {
    let l = Lab::new();
    l.seed();
    let dir = l.root.parent().unwrap();
    for repo in ["first.git", "second.git"] {
        cmd(
            dir,
            &["init", "-q", "--bare", "--initial-branch=main", repo],
        );
    }
    let first = dir.join("first.git");
    let second = dir.join("second.git");
    l.run(&["remote", "add", "origin", first.to_str().unwrap()]);
    let reviewed = l.wc();
    l.run(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        second.to_str().unwrap(),
    ]);
    assert_eq!(
        l.git.operate(&reviewed, &Operation::Push).unwrap_err().kind,
        ErrorKind::Stale
    );
    l.run(&[
        "remote",
        "set-url",
        "--add",
        "--push",
        "origin",
        first.to_str().unwrap(),
    ]);
    assert!(l.git.operate(&l.wc(), &Operation::Push).is_err());
    for repo in [first, second] {
        assert!(cmd(&repo, &["branch", "--list"]).is_empty());
    }
    l.run(&[
        "remote",
        "set-url",
        "origin",
        "https://user:SECRET@example.invalid/repo",
    ]);
    let wc = l.wc();
    assert!(wc.git.as_ref().unwrap().fetch_url.is_none());
    assert!(!format!("{wc:?}").contains("SECRET"));
    assert_eq!(
        l.git.operate(&wc, &Operation::Fetch).unwrap_err().kind,
        ErrorKind::Unsupported
    );
}

#[test]
fn diverged_pull_and_push_do_not_rewrite_history() {
    let l = Lab::new();
    l.seed();
    let b = l.root.parent().unwrap().join("other");
    let url = url::Url::from_directory_path(&l.root).unwrap().to_string();
    l.git.create(Some(&url), &b).unwrap();
    identity(&b);
    fs::write(b.join("b"), "remote\n").unwrap();
    cmd(&b, &["commit", "-qam", "other side"]);
    l.put("b", "local\n");
    let id = l.commit("b");
    let remote = cmd(&b, &["rev-parse", "HEAD"]);
    let wc = l.git.scan(&b).unwrap().0;
    assert!(l.git.operate(&wc, &Operation::Pull).is_err());
    let wc = l.git.scan(&b).unwrap().0;
    let g = wc.git.as_ref().unwrap();
    assert_eq!((g.ahead, g.behind), (1, 1));
    assert!(l.git.operate(&wc, &Operation::Push).is_err());
    assert_eq!(cmd(&b, &["rev-parse", "HEAD"]), remote);
    assert_eq!(l.run(&["rev-parse", "HEAD"]), id);
    assert_eq!(fs::read(b.join("b")).unwrap(), b"remote\n");
    assert!(cmd(&b, &["status", "--porcelain"]).is_empty());
}

#[test]
fn added_then_missing_recreated_deletion_and_empty_history_page() {
    let l = Lab::new();
    l.seed();
    l.run(&["commit", "--allow-empty", "-qm", "empty"]);
    l.put("new", "staged only\n");
    l.run(&["add", "new"]);
    fs::remove_file(l.root.join("new")).unwrap();
    l.run(&["rm", "-q", "b"]);
    l.put("b", "replacement\n");
    let wc = l.wc();
    let page = l.git.history(&wc, Path::new("."), 0, 1).unwrap();
    assert_eq!(page[0].message, "empty");
    assert!(page[0].paths.is_empty());
    assert_eq!(
        l.git.history(&wc, Path::new("."), 1, 1).unwrap()[0].message,
        "seed"
    );
    for (file, staged, unstaged) in [
        ("new", "+staged only", "-staged only"),
        ("b", "-other", "+replacement"),
    ] {
        let path = Path::new(file);
        assert!(
            l.git
                .diff(&wc, path, Comparison::Staged, false)
                .unwrap()
                .unified
                .contains(staged)
        );
        assert!(
            l.git
                .diff(&wc, path, Comparison::Unstaged, false)
                .unwrap()
                .unified
                .contains(unstaged)
        );
        assert!(l.git.plan(&wc, Action::Commit, &[file.into()]).is_err());
    }
    l.git.operate(&wc, &Operation::Unstage("b".into())).unwrap();
    assert_eq!(fs::read(l.root.join("b")).unwrap(), b"replacement\n");
}

#[test]
fn metadata_locks_detached_head_and_ignored_files_are_protected() {
    let l = Lab::new();
    l.seed();
    l.run(&["switch", "-qc", "test"]);
    l.put("ignored", "tracked\n");
    l.run(&["add", "ignored"]);
    l.run(&["commit", "-qm", "track"]);
    l.run(&["switch", "-q", "main"]);
    l.put(".git/info/exclude", "ignored\n");
    l.put("ignored", "private\n");
    assert!(
        l.git
            .operate(&l.wc(), &Operation::Switch("test".into()))
            .is_err()
    );
    assert_eq!(fs::read(l.root.join("ignored")).unwrap(), b"private\n");
    l.run(&["switch", "-q", "--detach"]);
    l.put("b", "a change\n");
    let wc = l.wc();
    assert!(wc.git.as_ref().unwrap().branch.is_none());
    let plan = l.git.plan(&wc, Action::Commit, &["b".into()]).unwrap();
    l.put(".git/index.lock", "lock");
    assert_eq!(
        l.git.apply(&wc, &plan, "keep").unwrap_err().kind,
        ErrorKind::Locked
    );
    fs::remove_file(l.root.join(".git/index.lock")).unwrap();
    l.put(".git/CHERRY_PICK_HEAD", l.run(&["rev-parse", "HEAD"]));
    assert!(l.git.plan(&l.wc(), Action::Commit, &["b".into()]).is_err());
    assert_eq!(l.run(&["show", "HEAD:b"]), "other");
}

#[test]
#[ignore = "Run python3 -B tools/git-https-lab.py with a temporary HOME and loopback origin"]
fn git_https_loopback() {
    let port: u16 = std::env::var("VSCTREE_GIT_LAB_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert!(home.join("origin.git").is_dir());
    let cert = home.join("cert.pem");
    assert!(cert.is_file());
    let address = format!("https://127.0.0.1:{port}/origin.git");
    let git = Git::detect(Default::default()).unwrap();
    assert!(git.create(Some(&address), &home.join("untrusted")).is_err());
    // Empty HTTP remotes can omit the unborn HEAD. Match the fixture's main
    // branch even when the client Git defaults to another name.
    let config = home.join(".gitconfig");
    let mut file = fs::File::create_new(config).unwrap();
    use std::io::Write;
    writeln!(
        file,
        "[init]\n\tdefaultBranch = main\n[http \"https://127.0.0.1:{port}/\"]\n\tsslCAInfo = {}",
        cert.display()
    )
    .unwrap();
    drop(file);
    let a = home.join("one");
    let b = home.join("two");
    git.create(Some(&address), &a).unwrap();
    identity(&a);
    let wc = git.scan(&a).unwrap().0;
    git.create(Some(&address), &b).unwrap();
    fs::write(a.join("file.txt"), "HTTPS test\n").unwrap();
    git.operate(&wc, &Operation::Stage("file.txt".into()))
        .unwrap();
    let plan = git.plan(&wc, Action::Commit, &["file.txt".into()]).unwrap();
    let id = git
        .apply(&wc, &plan, "Git HTTPS loopback")
        .unwrap()
        .unwrap();
    git.operate(&git.scan(&a).unwrap().0, &Operation::Push)
        .unwrap();
    assert_eq!(
        cmd(&home.join("origin.git"), &["rev-parse", "refs/heads/main"]),
        id
    );
    git.operate(&git.scan(&b).unwrap().0, &Operation::Pull)
        .unwrap();
    assert_eq!(cmd(&b, &["rev-parse", "HEAD"]), id);
    assert_eq!(fs::read(b.join("file.txt")).unwrap(), b"HTTPS test\n");
}

#[test]
#[ignore = "Creates 100,000 tracked files and edits 5,000 files in a temporary Git repository"]
fn git_large_scan_and_preview() {
    use std::time::Instant;
    let l = Lab::new();
    let start = Instant::now();
    let path = |i: usize| PathBuf::from(format!("group-{:03}/File{i:06}.cs", i / 1000));
    for i in 0..100_000 {
        let p = l.root.join(path(i));
        if i % 1000 == 0 {
            fs::create_dir(p.parent().unwrap()).unwrap();
        }
        fs::write(p, b"class Before {}\n").unwrap();
    }
    l.run(&["add", "--all"]);
    l.run(&["commit", "-qm", "seed 100000"]);
    let tracked = l.run(&["ls-files", "-z"]);
    assert_eq!(tracked.split_terminator('\0').count(), 100_000);
    let edits: Vec<_> = (0..100_000).step_by(20).map(path).collect();
    for file in &edits {
        fs::write(l.root.join(file), b"class After {}\n").unwrap();
    }
    println!("Git setup: {:.2} s", start.elapsed().as_secs_f64());
    let mut scans = Vec::new();
    let mut previews = Vec::new();
    for i in 0..5 {
        let start = Instant::now();
        let (wc, snapshot) = l.git.scan(&l.root).unwrap();
        scans.push(start.elapsed().as_millis());
        assert_eq!(snapshot.entries.len(), 5_000);
        assert!(snapshot.entries.iter().map(|e| &e.path).eq(edits.iter()));
        assert!(
            snapshot
                .entries
                .iter()
                .all(|e| e.stage == Some(Stage::Unstaged))
        );
        let start = Instant::now();
        let diff = l
            .git
            .diff(&wc, &edits[i * 999], Comparison::Working, false)
            .unwrap();
        previews.push(start.elapsed().as_millis());
        assert!(diff.unified.contains("-class Before") && diff.unified.contains("+class After"));
    }
    println!("Git scan 100000/5000 (ms): {scans:?}");
    println!("Git preview C# (ms): {previews:?}");
    let wc = l.wc();
    let start = Instant::now();
    let tree = l.git.tree(&wc).unwrap();
    assert_eq!(tree.children(&wc, Path::new(".")).unwrap().len(), 100);
    let rows = tree.children(&wc, Path::new("group-099")).unwrap();
    assert_eq!(rows.len(), 1000);
    assert_eq!(rows.iter().filter(|e| e.committable()).count(), 50);
    println!(
        "Git build tree and expand one folder (ms): {}",
        start.elapsed().as_millis()
    );
}
