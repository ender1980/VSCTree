//! Controller regression tests with real Subversion and isolated settings.
use crate::{
    jobs::{Op, Write},
    platform::{Platform, Settings},
    state::{Desktop, Detail, Dialog},
};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};
use vsctree_svn::{Action, Plan, Status};

pub(crate) fn temp_root(temp: &tempfile::TempDir) -> PathBuf {
    // Windows TEMP may use an 8.3 alias. Journals and working copies use the long path.
    vsctree_svn::canonical_path(temp.path()).unwrap()
}

pub(crate) fn tool(name: &str) -> PathBuf {
    let key = format!("VSCTREE_TEST_{}", name.to_ascii_uppercase());
    if let Some(path) = env::var_os(&key) {
        return PathBuf::from(path).canonicalize().unwrap();
    }
    let file = format!("{name}{}", env::consts::EXE_SUFFIX);
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&file))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("Install SVN 1.15+ or set {key}"))
}

pub(crate) fn command(root: &Path, name: &str, args: &[&str]) -> String {
    let mut cmd = Command::new(tool(name));
    cmd.env("HOME", root)
        .env("LANG", "en_US.UTF-8")
        .current_dir(root)
        .arg(args[0]);
    if name == "svn" || args[0] == "create" {
        cmd.arg("--config-dir").arg(root.join("private-config"));
    }
    let output = cmd.args(&args[1..]).output().unwrap();
    assert!(
        output.status.success(),
        "{name} {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n")
}

struct Project {
    app: Desktop,
    root: PathBuf,
    a: PathBuf,
    b: PathBuf,
    _temp: tempfile::TempDir,
}

fn settle(app: &mut Desktop) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while app.worker.busy() {
        if let Some(response) = app.worker.poll() {
            app.receive(response);
        } else {
            thread::sleep(Duration::from_millis(3));
        }
        assert!(
            Instant::now() < deadline,
            "worker did not settle: {}",
            app.notice
        );
    }
}
impl Project {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp_root(&temp);
        command(&root, "svnadmin", &["create", "repo"]);
        fs::create_dir(root.join("seed")).unwrap();
        for file in ["one", "two"] {
            fs::write(root.join("seed").join(file), "base\n").unwrap();
        }
        let url = url::Url::from_directory_path(root.join("repo"))
            .unwrap()
            .to_string();
        command(
            &root,
            "svn",
            &["import", "-m", "initial import", "seed", &url],
        );
        let platform = Platform {
            exe: tool("svn"),
            home: root.clone(),
        };
        let a = platform
            .svn()
            .checkout(&url, &root.join("A"), None)
            .unwrap()
            .root;
        let b = platform
            .svn()
            .checkout(&url, &root.join("B"), None)
            .unwrap()
            .root;
        let app = Desktop::new(
            platform,
            Settings::default(),
            "1.15".into(),
            egui::Context::default(),
            None,
        );
        Self {
            app,
            root,
            a,
            b,
            _temp: temp,
        }
    }

    fn open_a(&mut self) {
        self.app.open(self.a.clone());
        settle(&mut self.app);
        assert!(self.app.ready(), "{}", self.app.notice);
    }
    fn prepare(&mut self, action: Action, path: &str) -> Plan {
        self.app.start(Op::Prepare(action, vec![path.into()]));
        settle(&mut self.app);
        let Some(Dialog::Review { plan, .. }) = self.app.dialog.take() else {
            panic!("failed to prepare: {}", self.app.notice);
        };
        plan
    }
    fn write(&mut self, write: Write) {
        self.app.start(Op::Write(write));
        settle(&mut self.app);
        assert!(!self.app.failed, "{}", self.app.notice);
        assert!(self.app.writable(), "{}", self.app.notice);
    }
}

#[test]
fn rapid_switches_discard_late_results_and_keep_sessions_separate() {
    let mut p = Project::new();
    fs::write(p.a.join("one"), "A one\n").unwrap();
    fs::write(p.a.join("two"), "A two\n").unwrap();
    fs::write(p.b.join("one"), "B\n").unwrap();
    p.open_a();
    let app = &mut p.app;
    app.session.draft = "A only".into();
    app.session.checked.insert("one".into());
    let rows = app.ws.as_ref().unwrap().snapshot.entries.clone();
    for i in 0..100 {
        app.preview(&rows[i % 2]);
    }
    settle(app);
    assert!(matches!(&app.detail, Some(Detail::Diff(..))));
    assert_eq!(app.session.focus.as_deref(), Some(Path::new("two")));
    for i in 0..20 {
        app.open(if i % 2 == 0 { p.a.clone() } else { p.b.clone() });
    }
    assert!(!app.ready());
    settle(app);
    assert_eq!(app.ws.as_ref().unwrap().wc.root, p.b);
    assert_eq!(app.session.focus.as_deref(), Some(Path::new("one")));
    assert!(app.session.draft.is_empty() && app.session.checked.is_empty());
    app.session.draft = "B only".into();
    app.open(p.a.clone());
    settle(app);
    assert_eq!(app.session.draft, "A only");
    assert_eq!(app.session.focus.as_deref(), Some(Path::new("two")));
    assert!(app.session.checked.contains(Path::new("one")));
    assert_eq!(app.prefs.recent, [p.a.clone(), p.b]);
    assert!(
        !fs::read_to_string(p.root.join("settings.json"))
            .unwrap()
            .contains("only")
    );
    app.forget(&p.a);
    assert!(p.a.join("one").is_file());
    app.open(p.a.clone());
    settle(app);
    assert!(app.session.draft.is_empty() && app.session.checked.is_empty());
}

#[test]
fn cancelled_reads_release_worker_and_failed_open_preserves_stale_guard() {
    let mut p = Project::new();
    p.open_a();
    let app = &mut p.app;
    for _ in 0..25 {
        app.start(Op::Log(".".into(), None));
    }
    app.worker.cancel();
    settle(app);
    assert!(app.failed && app.writable());
    app.open(p.root.join("missing"));
    settle(app);
    assert!(app.failed && app.writable());
    fs::rename(&p.a, p.root.join("offline")).unwrap();
    app.start(Op::Refresh);
    settle(app);
    assert!(app.failed && app.stale);
    app.open(p.root.join("missing"));
    settle(app);
    assert!(app.failed && !app.writable());
    fs::rename(p.root.join("offline"), &p.a).unwrap();
    app.start(Op::Refresh);
    settle(app);
    assert!(app.writable());
}

#[test]
fn changed_plan_blocks_commit_preserves_draft_and_rejects_duplicate_writes() {
    let mut p = Project::new();
    fs::write(p.a.join("one"), "before").unwrap();
    p.open_a();
    p.app.session.draft = "reviewed".into();
    p.app.session.checked.insert("one".into());
    let plan = p.prepare(Action::Commit, "one");
    fs::write(p.a.join("one"), "after").unwrap();
    let app = &mut p.app;
    app.start(Op::Write(Write::Apply(plan, app.session.draft.clone())));
    assert!(app.worker.writing() && !app.worker.cancellable());
    assert!(
        !app.worker
            .submit(None, Op::Write(Write::Update), Default::default())
    );
    app.open(p.b);
    settle(app);
    assert_eq!(app.ws.as_ref().unwrap().wc.root, p.a);
    assert!(matches!(app.dialog, Some(Dialog::Notice(..))));
    assert!(app.writable());
    assert_eq!(app.session.draft, "reviewed");
    assert!(app.session.checked.contains(Path::new("one")));
    assert_eq!(
        command(&p.root, "svnlook", &["youngest", "repo"]).trim(),
        "1"
    );
    assert_eq!(fs::read(p.a.join("one")).unwrap(), b"after");
}

#[test]
fn interrupted_write_requires_acknowledgement_with_exclusive_lock() {
    let mut p = Project::new();
    p.app.platform.journal(&p.a, "commit").unwrap();
    p.open_a();
    let app = &mut p.app;
    assert!(!app.writable());
    app.start(Op::Write(Write::Update));
    assert!(!app.worker.busy());
    app.history(".".into());
    settle(app);
    assert_eq!(app.history.rows[0].revision, 1);
    let lock = app.platform.lock(&p.a).unwrap();
    app.start(Op::Acknowledge);
    settle(app);
    assert!(app.failed && !app.writable() && app.platform.interrupted(&p.a));
    drop(lock);
    app.start(Op::Acknowledge);
    settle(app);
    assert!(
        app.writable() && !app.platform.interrupted(&p.a),
        "{} · {:?}",
        app.notice,
        app.write_blocker()
    );
}

#[test]
fn add_move_delete_are_local_and_commit_groups_move_endpoints() {
    let mut p = Project::new();
    p.open_a();
    fs::write(p.a.join("new"), "pending").unwrap();
    p.write(Write::Add("new".into()));
    p.write(Write::Move("one".into(), "renamed".into()));
    let deletion = p.prepare(Action::Delete, "two");
    p.write(Write::Apply(deletion, String::new()));
    assert_eq!(
        command(&p.root, "svnlook", &["youngest", "repo"]).trim(),
        "1"
    );
    let plan = p.prepare(Action::Commit, "renamed");
    assert_eq!(
        plan.targets,
        [PathBuf::from("one"), PathBuf::from("renamed")]
    );
    p.write(Write::Apply(plan, "move".into()));
    assert_eq!(p.app.last_commit, Some(2));
    let changes = &p.app.ws.as_ref().unwrap().snapshot.entries;
    assert_eq!(changes.len(), 2);
    assert!(
        changes
            .iter()
            .any(|e| e.path == Path::new("new") && e.status == Status::Added)
    );
    assert!(
        changes
            .iter()
            .any(|e| e.path == Path::new("two") && e.status == Status::Deleted)
    );
    assert_eq!(
        command(&p.root, "svnlook", &["cat", "repo", "two"]),
        "base\n"
    );
}

#[test]
fn history_pages_start_at_repository_head_without_duplicates() {
    let mut p = Project::new();
    p.open_a();
    let mut dump = String::from("SVN-fs-dump-format-version: 2\n\n");
    for i in 2..=103 {
        dump.push_str(&format!("Revision-number: {i}\nProp-content-length: 10\nContent-length: 10\n\nPROPS-END\n\nNode-path: page-{i}\nNode-kind: dir\nNode-action: add\nProp-content-length: 10\nContent-length: 10\n\nPROPS-END\n\n"));
    }
    fs::write(p.root.join("pages.dump"), dump).unwrap();
    command(
        &p.root,
        "svnadmin",
        &["load", "repo", "-F", "pages.dump", "--quiet"],
    );
    p.app.history(".".into());
    settle(&mut p.app);
    assert!(p.app.history.more, "{}", p.app.notice);
    assert_eq!(p.app.history.rows.len(), crate::jobs::PAGE);
    let next = p.app.history.rows.last().unwrap().revision - 1;
    p.app.start(Op::Log(".".into(), Some(next)));
    settle(&mut p.app);
    assert!(!p.app.history.more);
    assert!(
        p.app
            .history
            .rows
            .iter()
            .map(|r| r.revision)
            .eq((1..=103).rev())
    );
}

#[cfg(unix)]
#[test]
fn external_merge_uses_private_inputs_and_preserves_in_memory_edits() {
    use std::os::unix::fs::PermissionsExt;
    let mut p = Project::new();
    fs::write(p.a.join("one"), "mine\n").unwrap();
    fs::write(p.b.join("one"), "theirs\n").unwrap();
    command(&p.root, "svn", &["commit", "B/one", "-m", "incoming"]);
    p.open_a();
    p.write(Write::Update);
    let tool = p.root.join("merge tool");
    fs::write(
        &tool,
        r#"#!/bin/sh
set -e
test "$(cat "$1")" = base
test "$(cat "$2")" = mine
test "$(cat "$3")" = theirs
test "$(cat "$4")" = edited
printf 'checked result\n' > "$4"
"#,
    )
    .unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    let Some(Detail::Merge(m, Some(_))) = &p.app.detail else {
        panic!("{}", p.app.notice)
    };
    let original = fs::read(p.a.join("one")).unwrap();
    assert!(
        crate::platform::external(
            &p.a.join("one"),
            &p.app.ws.as_ref().unwrap().wc,
            m,
            "edited"
        )
        .is_err()
    );
    p.app.start(Op::External(tool, m.clone(), "edited".into()));
    settle(&mut p.app);
    assert!(!p.app.failed, "{}", p.app.notice);
    p.app.open(p.b.clone());
    settle(&mut p.app);
    p.open_a();
    let Some(Detail::Merge(_, Some(editor))) = &p.app.detail else {
        panic!("{}", p.app.notice)
    };
    assert_eq!(editor.result(), "checked result\n");
    assert!(!editor.ready());
    assert_eq!(fs::read(p.a.join("one")).unwrap(), original);
    assert_eq!(p.app.ws.as_ref().unwrap().snapshot.conflicts.len(), 1);
}

#[cfg(unix)]
#[test]
fn cancelled_update_after_disk_changes_stays_read_only_until_reviewed() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let mut p = Project::new();
    fs::write(p.b.join("one"), "from B\n").unwrap();
    command(&p.root, "svn", &["commit", "-m", "incoming", "B/one"]);
    // Hold the reply after a successful real update to exercise the race
    // between disk mutation and receiving a completion event.
    symlink(&p.app.platform.exe, p.root.join("real-svn")).unwrap();
    let wrapper = p.root.join("delayed-svn");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
set -eu
exe="${0%/*}/real-svn"
if [ "$1" != update ]; then exec "$exe" "$@"; fi
"$exe" "$@"
touch ../updated
exec /bin/sleep 30
"#,
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    p.app.platform.exe = wrapper;
    let mut app = Desktop::new(
        p.app.platform.clone(),
        Settings::default(),
        "1.15".into(),
        egui::Context::default(),
        None,
    );
    app.open(p.a.clone());
    settle(&mut app);
    app.start(Op::Write(Write::Update));
    let deadline = Instant::now() + Duration::from_secs(12);
    while !p.root.join("updated").exists() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    app.worker.cancel();
    settle(&mut app);
    assert_eq!(fs::read(p.a.join("one")).unwrap(), b"from B\n");
    assert!(app.ready() && !app.writable() && app.platform.interrupted(&p.a));
    app.start(Op::Acknowledge);
    settle(&mut app);
    assert!(app.writable());
    assert_eq!(
        command(&p.root, "svnlook", &["youngest", "repo"]).trim(),
        "2"
    );
}

#[cfg(unix)]
#[test]
fn lab_interrupted_checkout_requires_review_even_after_restart() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let p = Project::new();
    let url = p.app.platform.svn().open(&p.a).unwrap().url;
    let dest = p.root.join("partial");
    let wrapper = p.root.join("delayed");
    symlink(&p.app.platform.exe, p.root.join("real-svn")).unwrap();
    fs::write(
        &wrapper,
        r#"#!/bin/sh
set -eu
dir="$(dirname "$0")"
if [ "$1" != checkout ]; then exec "$dir/real-svn" "$@"; fi
"$dir/real-svn" "$@"
touch "$dir/ready"
exec /bin/sleep 30
"#,
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let mut platform = p.app.platform.clone();
    platform.exe = wrapper;
    let mut app = Desktop::new(
        platform,
        Settings::default(),
        "1.15".into(),
        egui::Context::default(),
        None,
    );
    app.start(Op::Checkout(url, dest.clone(), None));
    let deadline = Instant::now() + Duration::from_secs(15);
    while !p.root.join("ready").exists() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    app.worker.cancel();
    settle(&mut app);
    assert!(matches!(app.dialog, Some(Dialog::Checkout { .. })));
    drop(app);
    assert_eq!(fs::read(dest.join("one")).unwrap(), b"base\n");
    let mut app = p.app;
    app.open(dest.clone());
    settle(&mut app);
    assert!(
        app.ready() && !app.writable() && app.platform.interrupted(&dest),
        "unreviewed checkout became writable"
    );
    app.start(Op::Acknowledge);
    settle(&mut app);
    assert!(app.writable() && !app.platform.interrupted(&dest));
}

#[cfg(unix)]
#[test]
fn lab_failed_external_merge_preserves_disk_conflict_and_editor() {
    use std::os::unix::fs::PermissionsExt;
    let mut p = Project::new();
    fs::write(p.a.join("one"), "mine\n").unwrap();
    fs::write(p.b.join("one"), "incoming\n").unwrap();
    command(&p.root, "svn", &["commit", "B/one", "-m", "incoming"]);
    p.open_a();
    p.write(Write::Update);
    let path = p.root.join("bad-merge");
    fs::write(&path, "#!/bin/sh\nprintf 'partial' > \"$4\"\nexit 2\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let before = fs::read(p.a.join("one")).unwrap();
    let Some(Detail::Merge(m, Some(editor))) = &p.app.detail else {
        panic!()
    };
    let draft = editor.result().to_owned();
    p.app.start(Op::External(path, m.clone(), draft.clone()));
    settle(&mut p.app);
    assert!(p.app.failed);
    let Some(Detail::Merge(_, Some(editor))) = &p.app.detail else {
        panic!()
    };
    assert_eq!(editor.result(), draft);
    assert_eq!(fs::read(p.a.join("one")).unwrap(), before);
    assert_eq!(
        p.app
            .platform
            .svn()
            .status(&p.app.ws.as_ref().unwrap().wc)
            .unwrap()
            .conflicts
            .len(),
        1
    );
}

#[test]
fn lab_failed_checkout_refuses_existing_project_without_marking_it() {
    let mut p = Project::new();
    let url = p.app.platform.svn().open(&p.a).unwrap().url;
    p.app.start(Op::Checkout(url, p.b.clone(), None));
    settle(&mut p.app);
    assert!(p.app.failed && !p.app.platform.interrupted(&p.b));
    assert_eq!(fs::read(p.b.join("one")).unwrap(), b"base\n");
}

#[test]
fn lab_checkout_only_reuses_a_pending_checkout_at_an_empty_destination() {
    let mut p = Project::new();
    let url = p.app.platform.svn().open(&p.a).unwrap().url;
    let dest = p.root.join("empty");
    fs::create_dir(&dest).unwrap();
    p.app.platform.journal(&dest, "commit").unwrap();
    p.app.start(Op::Checkout(url.clone(), dest.clone(), None));
    settle(&mut p.app);
    assert!(p.app.failed && p.app.platform.interrupted(&dest));
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    p.app.platform.clear(&dest).unwrap();
    p.app.platform.journal(&dest, "checkout").unwrap();
    p.app.start(Op::Checkout(url, dest.clone(), None));
    settle(&mut p.app);
    assert!(p.app.writable() && !p.app.platform.interrupted(&dest));
    assert_eq!(fs::read(dest.join("one")).unwrap(), b"base\n");
}

#[test]
fn lab_browsing_another_directory_drops_stale_preview_focus() {
    let mut p = Project::new();
    fs::write(p.a.join("one"), "mine\n").unwrap();
    fs::create_dir(p.a.join("sub")).unwrap();
    p.open_a();
    assert_eq!(p.app.session.focus.as_deref(), Some(Path::new("one")));
    p.app.folder("sub".into());
    settle(&mut p.app);
    assert!(p.app.tree.is_empty());
    assert!(p.app.detail.is_none() && p.app.session.focus.is_none());
}

#[cfg(unix)]
#[test]
fn lab_external_commit_preserves_locked_changes_and_recovery_until_review() {
    use std::os::unix::fs::PermissionsExt;
    let mut p = Project::new();
    fs::write(p.a.join("one"), "my edit\n").unwrap();
    p.app.platform.journal(&p.a, "update").unwrap();
    // Keep a second real client in pre-commit while the desktop rescans.
    // The hook rejects the transaction even if the test fails or times out.
    let hook = p.root.join("repo/hooks/pre-commit");
    fs::write(
        &hook,
        r#"#!/bin/sh
set -eu
touch "$1/../hook-wait"
count=0
while [ "$count" -lt 200 ] && [ ! -e "$1/../hook-done" ]; do
    /bin/sleep 0.05
    count=$((count+1))
done
exit 1
"#,
    )
    .unwrap();
    fs::set_permissions(hook, fs::Permissions::from_mode(0o700)).unwrap();
    let mut other = Command::new(tool("svn"))
        .args([
            "commit",
            "-m",
            "blocked",
            "--non-interactive",
            "--config-dir",
        ])
        .arg(p.root.join("other-config"))
        .arg("one")
        .current_dir(&p.a)
        .env("HOME", &p.root)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    while !p.root.join("hook-wait").exists() {
        assert!(other.try_wait().unwrap().is_none() && Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    p.open_a();
    let read_only = !p.app.writable()
        && p.app.notice.contains("锁定")
        && p.app.ws.as_ref().unwrap().revisions.is_none();
    let preview = p.app.session.focus.as_deref() == Some(Path::new("one"))
        && matches!(p.app.detail, Some(Detail::Diff(..)));
    p.app.start(Op::Acknowledge);
    settle(&mut p.app);
    let guarded = !p.app.writable() && p.app.platform.interrupted(&p.a);
    fs::write(p.root.join("hook-done"), "").unwrap();
    let result = other.wait_with_output().unwrap();
    assert!(
        !result.status.success() && String::from_utf8_lossy(&result.stderr).contains("E165001")
    );
    assert!(read_only && preview && guarded);
    p.app.start(Op::Acknowledge);
    settle(&mut p.app);
    assert!(p.app.writable() && !p.app.platform.interrupted(&p.a));
    assert_eq!(fs::read(p.a.join("one")).unwrap(), b"my edit\n");
    assert_eq!(
        command(&p.root, "svnlook", &["youngest", "repo"]).trim(),
        "1"
    );
}

#[cfg(unix)]
#[test]
fn lab_unwritable_private_directory_aborts_commit_without_losing_selection() {
    use std::os::unix::fs::PermissionsExt;
    let mut p = Project::new();
    fs::write(p.a.join("one"), "new bytes\n").unwrap();
    p.open_a();
    p.app.session.draft = "still pending".into();
    let plan = p.prepare(Action::Commit, "one");
    let config = p.app.platform.home.join("svn");
    let old = fs::metadata(&config).unwrap().permissions();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o500)).unwrap();
    if tempfile::NamedTempFile::new_in(&config).is_ok() {
        // A privileged test runner can bypass directory permissions.
        fs::set_permissions(&config, old).unwrap();
        return;
    }
    p.app
        .start(Op::Write(Write::Apply(plan, p.app.session.draft.clone())));
    settle(&mut p.app);
    fs::set_permissions(&config, old).unwrap();
    assert!(p.app.failed && !p.app.writable());
    assert_eq!(
        command(&p.root, "svnlook", &["youngest", "repo"]).trim(),
        "1"
    );
    assert!(fs::read_dir(&config).unwrap().next().is_none());
    assert_eq!(fs::read(p.a.join("one")).unwrap(), b"new bytes\n");
    p.app.start(Op::Refresh);
    settle(&mut p.app);
    assert!(p.app.writable());
    assert!(p.app.session.checked.contains(Path::new("one")));
    assert_eq!(p.app.session.draft, "still pending");
}

#[cfg(unix)]
#[test]
fn lab_killed_update_can_resume_after_cleanup_but_cannot_commit_incomplete_nodes() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let mut p = Project::new();
    let incoming = p.root.join("incoming");
    fs::create_dir(&incoming).unwrap();
    for i in 0..320 {
        fs::write(incoming.join(format!("item-{i:03}.txt")), "new\n").unwrap();
    }
    let url = url::Url::from_directory_path(p.root.join("repo"))
        .unwrap()
        .join("incoming")
        .unwrap();
    command(
        &p.root,
        "svn",
        &["import", "-m", "add a directory", "incoming", url.as_str()],
    );
    fs::write(p.a.join("one"), "keep\n").unwrap();
    let mut child = Command::new(tool("svn"))
        .args(["update", "--non-interactive", "--config-dir"])
        .arg(p.root.join("other-config"))
        .current_dir(&p.a)
        .env("HOME", &p.root)
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while stdout.read_line(&mut line).unwrap() > 0 {
        if line.starts_with("A ") && line.contains("item-") {
            child.kill().unwrap();
            break;
        }
        line.clear();
    }
    assert!(!child.wait().unwrap().success());
    let partial = p.a.join("incoming");
    let count = || fs::read_dir(&partial).unwrap().count();
    assert!((1..320).contains(&count()));
    p.open_a();
    assert!(!p.app.writable() && p.app.ws.as_ref().unwrap().snapshot.wc_locked);
    command(&p.root, "svn", &["cleanup", "A"]);
    p.app.start(Op::Refresh);
    settle(&mut p.app);
    assert!(
        !p.app.writable() && p.app.notice.contains("未完成"),
        "{}",
        p.app.notice
    );
    let ws = p.app.ws.as_ref().unwrap();
    assert!(
        !ws.snapshot.wc_locked
            && ws.snapshot.entries.iter().any(
                |e| e.path == Path::new("incoming") && crate::ui::status(e, true).0 == "未完成"
            )
    );
    assert!(
        p.app
            .platform
            .svn()
            .plan(&ws.wc, Action::Commit, &["one".into()])
            .is_err()
    );
    p.write(Write::Update);
    assert_eq!(count(), 320);
    assert_eq!(fs::read(p.a.join("one")).unwrap(), b"keep\n");
    assert_eq!(
        command(&p.root, "svnlook", &["youngest", "repo"]).trim(),
        "2"
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "Creates and mounts a private fixed-size 48 MiB HFS+ image"]
fn disk_full_during_update_preserves_edits_and_allows_recovery() {
    use std::os::unix::fs::MetadataExt;
    let mut p = Project::new();
    let image = p.root.join("small.dmg");
    let mount = p.root.join("volume");
    let hdi = |args: &[&str]| {
        let output = Command::new("/usr/bin/hdiutil")
            .current_dir(&p.root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    hdi(&[
        "create",
        "-size",
        "48m",
        "-fs",
        "HFS+",
        "-volname",
        "VSCTreeTest",
        image.to_str().unwrap(),
    ]);
    hdi(&[
        "attach",
        "-nobrowse",
        "-mountpoint",
        mount.to_str().unwrap(),
        image.to_str().unwrap(),
    ]);
    struct Mounted(PathBuf);
    impl Drop for Mounted {
        fn drop(&mut self) {
            let detached = Command::new("/usr/bin/hdiutil")
                .arg("detach")
                .arg(&self.0)
                .status();
            assert!(detached.is_ok_and(|s| s.success()));
        }
    }
    let volume = Mounted(mount);
    assert_ne!(
        fs::metadata(&volume.0).unwrap().dev(),
        fs::metadata(&p.root).unwrap().dev()
    );
    let url = p.app.platform.svn().open(&p.a).unwrap().url;
    let wc = p
        .app
        .platform
        .svn()
        .checkout(&url, &volume.0.join("working"), None)
        .unwrap();
    p.a = wc.root;
    fs::write(p.a.join("one"), "my work\n").unwrap();
    let payload = vec![42u8; 8 * 1024 * 1024];
    fs::write(p.b.join("asset.bin"), &payload).unwrap();
    command(&p.root, "svn", &["add", "B/asset.bin"]);
    command(&p.root, "svn", &["commit", "-m", "asset", "B/asset.bin"]);
    p.open_a();
    let ballast = volume.0.join("fixture-space");
    fs::write(&ballast, vec![1; 37 * 1024 * 1024]).unwrap();
    p.app.start(Op::Write(Write::Update));
    settle(&mut p.app);
    let Some(Dialog::Notice(_, detail)) = p.app.dialog.take() else {
        panic!("Expected a disk error, got {}", p.app.notice)
    };
    eprintln!("Full volume: {detail}, after refresh: {}", p.app.notice);
    assert!(detail.contains("磁盘空间不足"));
    assert!(
        detail.contains("No space left") || detail.contains("disk is full"),
        "{detail}"
    );
    assert_eq!(fs::read(p.a.join("one")).unwrap(), b"my work\n");
    assert!(!p.app.writable());
    assert!(p.app.platform.interrupted(&p.a));
    fs::remove_file(ballast).unwrap();
    p.open_a();
    if p.app.ws.as_ref().unwrap().snapshot.wc_locked {
        p.app.start(Op::Acknowledge);
        settle(&mut p.app);
        assert!(!p.app.can_update() && p.app.platform.interrupted(&p.a));
        // Only this test, after the writer returned and free space was restored.
        command(&p.root, "svn", &["cleanup", p.a.to_str().unwrap()]);
    }
    p.app.start(Op::Acknowledge);
    settle(&mut p.app);
    assert!(p.app.can_update(), "{}", p.app.notice);
    p.write(Write::Update);
    assert!(fs::read(p.a.join("asset.bin")).unwrap() == payload);
    assert_eq!(fs::read(p.a.join("one")).unwrap(), b"my work\n");
    assert_eq!(p.app.ws.as_ref().unwrap().snapshot.entries.len(), 1);
    drop(volume);
}

#[cfg(target_os = "macos")]
#[test]
fn external_diff3_merges_only_private_files_and_keeps_conflicts_for_review() {
    use std::os::unix::fs::PermissionsExt;
    let mut p = Project::new();
    fs::write(p.a.join("one"), "mine\n").unwrap();
    fs::write(p.b.join("one"), "theirs\n").unwrap();
    command(&p.root, "svn", &["commit", "B/one", "-m", "incoming"]);
    p.open_a();
    p.write(Write::Update);
    let tool = p.root.join("diff3-adapter");
    fs::write(
        &tool,
        "#!/bin/sh\n/usr/bin/diff3 -m \"$2\" \"$1\" \"$3\" > \"$4\"\n",
    )
    .unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    let Some(Detail::Merge(m, _)) = &p.app.detail else {
        panic!("{}", p.app.notice)
    };
    let wc = &p.app.ws.as_ref().unwrap().wc;
    let original = fs::read(p.a.join("one")).unwrap();
    let mut independent = m.clone();
    independent.base = "top\nmiddle\nbottom\n".into();
    independent.local = "local\nmiddle\nbottom\n".into();
    independent.incoming = "top\nmiddle\nremote\n".into();
    let combined = crate::platform::external(&tool, wc, &independent, "").unwrap();
    assert_eq!(combined, "local\nmiddle\nremote\n");
    p.app
        .start(Op::External(tool, m.clone(), m.working.clone()));
    settle(&mut p.app);
    assert!(
        p.app.failed
            || matches!(&p.app.detail, Some(Detail::Merge(_,Some(d))) if !d.ready() && vsctree_svn::has_conflict_markers(d.result()))
    );
    assert_eq!(fs::read(p.a.join("one")).unwrap(), original);
    let ws = p.app.ws.as_ref().unwrap();
    assert_eq!(
        p.app.platform.svn().status(&ws.wc).unwrap().conflicts.len(),
        1
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "Requires an interactive Mac, swiftc and VSCTREE_TEST_KDIFF3 pointing to KDiff3.app"]
fn native_kdiff3_merges_non_overlaps_and_keeps_interrupted_svn_conflict() {
    let bundle = PathBuf::from(env::var_os("VSCTREE_TEST_KDIFF3").unwrap());
    assert!(bundle.is_absolute() && bundle.join("Contents/MacOS/kdiff3").is_file());
    let mut p = Project::new();
    let wrapper = p.root.join("kdiff3");
    assert!(
        Command::new("swiftc")
            .arg("tools/kdiff3-window.swift")
            .arg("-o")
            .arg(&wrapper)
            .status()
            .unwrap()
            .success()
    );
    fs::write(p.a.join("one"), "mine\n").unwrap();
    fs::write(p.b.join("one"), "incoming\n").unwrap();
    command(&p.root, "svn", &["commit", "B/one", "-m", "incoming"]);
    p.open_a();
    p.write(Write::Update);
    let Some(Detail::Merge(m, Some(view))) = &p.app.detail else {
        panic!("{}", p.app.notice)
    };
    let original = fs::read(p.a.join("one")).unwrap();
    let draft = view.result().to_owned();
    let mut clean = m.clone();
    clean.base = "one\nsame\nthree\n".into();
    clean.local = "one local\nsame\nthree\n".into();
    clean.incoming = "one\nsame\nthree remote\n".into();
    let combined =
        crate::platform::external(&bundle, &p.app.ws.as_ref().unwrap().wc, &clean, "old draft")
            .unwrap();
    assert_eq!(combined, "one local\nsame\nthree remote\n");
    p.app.start(Op::External(wrapper, m.clone(), draft.clone()));
    settle(&mut p.app);
    assert!(p.app.failed);
    let temp_path = fs::read_to_string(p.root.join("interrupted"))
        .expect("Did not observe the KDiff3 conflict window");
    assert!(
        !Path::new(&temp_path).exists(),
        "private inputs left behind"
    );
    let Some(Detail::Merge(_, Some(editor))) = &p.app.detail else {
        panic!()
    };
    assert_eq!(editor.result(), draft);
    assert_eq!(fs::read(p.a.join("one")).unwrap(), original);
    let snapshot = p
        .app
        .platform
        .svn()
        .status(&p.app.ws.as_ref().unwrap().wc)
        .unwrap();
    assert_eq!(snapshot.conflicts.len(), 1);
    assert_eq!(
        command(&p.root, "svnlook", &["youngest", "repo"]).trim(),
        "2"
    );
}
